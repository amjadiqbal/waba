//! A small key-value store that dedupe, opt-outs, conversation state and campaigns share.
//!
//! [`MemoryStore`] is for one process and tests. With several servers, use a shared one:
//! `RedisStore` (feature `redis`) or `SqlStore` (features `sqlite`, `postgres`), or implement
//! [`Store`] over anything that can set a key only if it is absent.
//!
//! ```
//! # async fn run() -> waba::Result<()> {
//! use std::time::Duration;
//! use waba::store::{MemoryStore, Store};
//!
//! let store = MemoryStore::new();
//! assert!(store.put_new("k", "1", Some(Duration::from_secs(60))).await?);
//! assert!(!store.put_new("k", "2", None).await?);
//! assert_eq!(store.get("k").await?.as_deref(), Some("1"));
//! # Ok(()) }
//! ```

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client::BoxFuture;
use crate::dedupe::Dedupe;
use crate::error::Result;

/// A key-value store with optional time-to-live.
pub trait Store: Send + Sync {
    /// The value of `key`, if set and not expired.
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>>;
    /// Set `key`, replacing any value.
    fn put<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<()>>;
    /// Set `key` only if it is absent (atomically); `true` if it was set.
    fn put_new<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<bool>>;
    /// Delete `key`.
    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>>;
}

impl<S: Store + ?Sized> Store for Arc<S> {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        (**self).get(key)
    }
    fn put<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<()>> {
        (**self).put(key, value, ttl)
    }
    fn put_new<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<bool>> {
        (**self).put_new(key, value, ttl)
    }
    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
        (**self).remove(key)
    }
}

/// An in-process store. Expired keys are dropped lazily, and on every 1,024th write.
#[derive(Debug, Default)]
pub struct MemoryStore {
    map: Mutex<Entries>,
}

type Entries = (HashMap<String, (String, Option<Instant>)>, u32);

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many keys are stored (expired ones included until swept).
    pub fn len(&self) -> usize {
        self.lock().0.len()
    }

    /// Whether none are.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.map.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn live(entry: Option<&(String, Option<Instant>)>, now: Instant) -> Option<&String> {
        entry.filter(|(_, until)| until.is_none_or(|until| until > now)).map(|(value, _)| value)
    }

    fn write(&self, key: &str, value: &str, ttl: Option<Duration>, only_new: bool) -> bool {
        let now = Instant::now();
        let mut guard = self.lock();
        let (map, writes) = &mut *guard;
        if only_new && Self::live(map.get(key), now).is_some() {
            return false;
        }
        map.insert(key.to_owned(), (value.to_owned(), ttl.map(|ttl| now + ttl)));
        *writes = writes.wrapping_add(1);
        if *writes % 1024 == 0 {
            map.retain(|_, (_, until)| until.is_none_or(|until| until > now));
        }
        true
    }
}

impl Store for MemoryStore {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move { Ok(Self::live(self.lock().0.get(key), Instant::now()).cloned()) })
    }
    fn put<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.write(key, value, ttl, false);
            Ok(())
        })
    }
    fn put_new<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move { Ok(self.write(key, value, ttl, true)) })
    }
    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.lock().0.remove(key);
            Ok(())
        })
    }
}

/// [`Dedupe`] over any [`Store`], with keys under `prefix`.
///
/// If the store fails, the event is treated as new (handled twice rather than lost).
#[derive(Debug, Clone)]
pub struct StoreDedupe<S> {
    store: S,
    ttl: Duration,
    prefix: String,
}

impl<S: Store> StoreDedupe<S> {
    /// Keys live for `ttl` (Meta redelivers for up to 7 days; 24 hours covers nearly all).
    pub fn new(store: S, ttl: Duration) -> Self {
        Self { store, ttl, prefix: "waba:seen:".into() }
    }

    /// Use another key prefix.
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }
}

impl<S: Store> Dedupe for StoreDedupe<S> {
    fn first_time<'a>(&'a self, key: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let key = format!("{}{key}", self.prefix);
            match self.store.put_new(&key, "1", Some(self.ttl)).await {
                Ok(new) => new,
                Err(error) => {
                    tracing::warn!(%error, "waba: dedupe store failed; handling the event");
                    true
                }
            }
        })
    }

    fn forget<'a>(&'a self, key: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let key = format!("{}{key}", self.prefix);
            if let Err(error) = self.store.remove(&key).await {
                tracing::warn!(%error, "waba: dedupe store failed to forget a key");
            }
        })
    }
}

#[cfg(feature = "redis")]
pub use self::redis_store::RedisStore;

#[cfg(feature = "redis")]
mod redis_store {
    use super::{BoxFuture, Duration, Result, Store};
    use crate::error::Error;

    /// A [`Store`] on Redis (or Valkey), over a reconnecting connection manager.
    #[derive(Clone)]
    pub struct RedisStore {
        connection: redis::aio::ConnectionManager,
    }

    impl std::fmt::Debug for RedisStore {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("RedisStore")
        }
    }

    fn store_error(error: &redis::RedisError) -> Error {
        // The category only: the full text can hold the connection URL.
        Error::Store(format!("redis: {:?}", error.kind()))
    }

    impl RedisStore {
        /// Connect with a `redis://` URL.
        pub async fn connect(url: &str) -> Result<Self> {
            let client = redis::Client::open(url).map_err(|error| store_error(&error))?;
            let connection = client.get_connection_manager().await.map_err(|error| store_error(&error))?;
            Ok(Self { connection })
        }

        /// Use a connection manager you already have.
        pub fn from_manager(connection: redis::aio::ConnectionManager) -> Self {
            Self { connection }
        }

        async fn set(&self, key: &str, value: &str, ttl: Option<Duration>, only_new: bool) -> Result<bool> {
            let mut command = redis::cmd("SET");
            command.arg(key).arg(value);
            if only_new {
                command.arg("NX");
            }
            if let Some(ttl) = ttl {
                command.arg("PX").arg(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1));
            }
            let mut connection = self.connection.clone();
            let answer: Option<String> =
                command.query_async(&mut connection).await.map_err(|error| store_error(&error))?;
            Ok(answer.is_some())
        }
    }

    impl Store for RedisStore {
        fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
            Box::pin(async move {
                let mut connection = self.connection.clone();
                redis::cmd("GET").arg(key).query_async(&mut connection).await.map_err(|error| store_error(&error))
            })
        }
        fn put<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<()>> {
            Box::pin(async move { self.set(key, value, ttl, false).await.map(|_| ()) })
        }
        fn put_new<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<bool>> {
            Box::pin(async move { self.set(key, value, ttl, true).await })
        }
        fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
            Box::pin(async move {
                let mut connection = self.connection.clone();
                let _: i64 = redis::cmd("DEL")
                    .arg(key)
                    .query_async(&mut connection)
                    .await
                    .map_err(|error| store_error(&error))?;
                Ok(())
            })
        }
    }
}

#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub use self::sql_store::SqlStore;

#[cfg(any(feature = "sqlite", feature = "postgres"))]
mod sql_store {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{BoxFuture, Duration, Result, Store};
    use crate::error::Error;

    /// A [`Store`] in one SQL table (`waba_store` by default), on SQLite or PostgreSQL.
    ///
    /// Call [`SqlStore::migrate`] once to create the table. Expired rows are ignored on read and
    /// deleted by [`SqlStore::sweep`]; run it now and then.
    #[derive(Debug, Clone)]
    pub struct SqlStore<DB: sqlx::Database> {
        pool: sqlx::Pool<DB>,
        table: String,
    }

    fn sql_error(error: &sqlx::Error) -> Error {
        // No query text or connection details, just the kind.
        let kind = match error {
            sqlx::Error::Database(_) => "database error",
            sqlx::Error::PoolTimedOut => "pool timed out",
            sqlx::Error::Io(_) => "i/o error",
            _ => "query failed",
        };
        Error::Store(format!("sql: {kind}"))
    }

    fn now() -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    }

    fn until(ttl: Option<Duration>) -> Option<i64> {
        ttl.map(|ttl| now().saturating_add(i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX)))
    }

    impl<DB: sqlx::Database> SqlStore<DB> {
        /// Use `pool`, with the default table name.
        pub fn new(pool: sqlx::Pool<DB>) -> Self {
            Self { pool, table: "waba_store".into() }
        }

        /// Use another table name (letters, digits and `_` only).
        pub fn table(mut self, table: impl Into<String>) -> Result<Self> {
            let table = table.into();
            if table.is_empty() || !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(Error::Invalid(format!("bad table name: {table}")));
            }
            self.table = table;
            Ok(self)
        }
    }

    // Table names are checked to be [A-Za-z0-9_]; every value is bound, never formatted in.
    macro_rules! sql_backend {
        ($db:ty, $p1:literal, $p2:literal, $p3:literal, $p4:literal) => {
            impl SqlStore<$db> {
                /// Create the table if it does not exist.
                pub async fn migrate(&self) -> Result<()> {
                    let sql = format!(
                        "CREATE TABLE IF NOT EXISTS {} (k VARCHAR(255) PRIMARY KEY, v TEXT NOT NULL, expires_at BIGINT)",
                        self.table
                    );
                    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&self.pool).await.map_err(|e| sql_error(&e))?;
                    Ok(())
                }

                /// Delete expired rows; returns how many.
                pub async fn sweep(&self) -> Result<u64> {
                    let sql = format!("DELETE FROM {} WHERE expires_at IS NOT NULL AND expires_at <= {}", self.table, $p1);
                    let done = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(now()).execute(&self.pool).await.map_err(|e| sql_error(&e))?;
                    Ok(done.rows_affected())
                }

                async fn write(&self, key: &str, value: &str, ttl: Option<Duration>, only_new: bool) -> Result<bool> {
                    let table = &self.table;
                    let sql = if only_new {
                        // Insert, or take over an expired row; a live row is left alone.
                        format!(
                            "INSERT INTO {table} (k, v, expires_at) VALUES ({}, {}, {}) ON CONFLICT (k) DO UPDATE \
                             SET v = excluded.v, expires_at = excluded.expires_at \
                             WHERE {table}.expires_at IS NOT NULL AND {table}.expires_at <= {}",
                            $p1, $p2, $p3, $p4
                        )
                    } else {
                        format!(
                            "INSERT INTO {table} (k, v, expires_at) VALUES ({}, {}, {}) ON CONFLICT (k) DO UPDATE \
                             SET v = excluded.v, expires_at = excluded.expires_at",
                            $p1, $p2, $p3
                        )
                    };
                    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(key.to_owned()).bind(value.to_owned()).bind(until(ttl));
                    if only_new {
                        query = query.bind(now());
                    }
                    let done = query.execute(&self.pool).await.map_err(|e| sql_error(&e))?;
                    Ok(done.rows_affected() > 0)
                }
            }

            impl Store for SqlStore<$db> {
                fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
                    Box::pin(async move {
                        let sql = format!(
                            "SELECT v FROM {} WHERE k = {} AND (expires_at IS NULL OR expires_at > {})",
                            self.table, $p1, $p2
                        );
                        let row: Option<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
                            .bind(key.to_owned())
                            .bind(now())
                            .fetch_optional(&self.pool)
                            .await
                            .map_err(|e| sql_error(&e))?;
                        Ok(row.map(|(v,)| v))
                    })
                }
                fn put<'a>(&'a self, key: &'a str, value: &'a str, ttl: Option<Duration>) -> BoxFuture<'a, Result<()>> {
                    Box::pin(async move { self.write(key, value, ttl, false).await.map(|_| ()) })
                }
                fn put_new<'a>(
                    &'a self,
                    key: &'a str,
                    value: &'a str,
                    ttl: Option<Duration>,
                ) -> BoxFuture<'a, Result<bool>> {
                    Box::pin(async move { self.write(key, value, ttl, true).await })
                }
                fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
                    Box::pin(async move {
                        let sql = format!("DELETE FROM {} WHERE k = {}", self.table, $p1);
                        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(key.to_owned()).execute(&self.pool).await.map_err(|e| sql_error(&e))?;
                        Ok(())
                    })
                }
            }
        };
    }

    #[cfg(feature = "sqlite")]
    sql_backend!(sqlx::Sqlite, "?", "?", "?", "?");
    #[cfg(feature = "postgres")]
    sql_backend!(sqlx::Postgres, "$1", "$2", "$3", "$4");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_store_ttl_and_put_new() {
        let store = MemoryStore::new();
        assert!(store.put_new("a", "1", Some(Duration::ZERO)).await.unwrap());
        // expired immediately, so it can be taken again
        assert!(store.put_new("a", "2", None).await.unwrap());
        assert!(!store.put_new("a", "3", None).await.unwrap());
        assert_eq!(store.get("a").await.unwrap().as_deref(), Some("2"));
        store.remove("a").await.unwrap();
        assert_eq!(store.get("a").await.unwrap(), None);
    }

    #[tokio::test]
    async fn store_dedupe() {
        let dedupe = StoreDedupe::new(MemoryStore::new(), Duration::from_secs(60));
        assert!(dedupe.first_time("m:1").await);
        assert!(!dedupe.first_time("m:1").await);
        dedupe.forget("m:1").await;
        assert!(dedupe.first_time("m:1").await);
    }
}
