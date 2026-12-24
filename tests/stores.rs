//! The shared stores against real backends. SQLite runs in memory; Redis and PostgreSQL run
//! when `WABA_TEST_REDIS_URL` / `WABA_TEST_POSTGRES_URL` are set (CI starts both).

#![allow(unused_imports)]

use std::time::Duration;

use waba::store::Store;

#[allow(dead_code)]
async fn exercise(store: &dyn Store, prefix: &str) {
    let k = format!("{prefix}:a");
    store.remove(&k).await.unwrap();
    assert!(store.put_new(&k, "1", Some(Duration::from_secs(60))).await.unwrap());
    assert!(!store.put_new(&k, "2", None).await.unwrap());
    assert_eq!(store.get(&k).await.unwrap().as_deref(), Some("1"));
    store.put(&k, "3", None).await.unwrap();
    assert_eq!(store.get(&k).await.unwrap().as_deref(), Some("3"));
    store.remove(&k).await.unwrap();
    assert_eq!(store.get(&k).await.unwrap(), None);

    // An expired key can be taken again.
    let e = format!("{prefix}:expiring");
    store.remove(&e).await.unwrap();
    assert!(store.put_new(&e, "1", Some(Duration::from_millis(50))).await.unwrap());
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(store.get(&e).await.unwrap(), None);
    assert!(store.put_new(&e, "2", None).await.unwrap());
    store.remove(&e).await.unwrap();
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_store() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    let store = waba::store::SqlStore::new(pool).table("waba_test").unwrap();
    store.migrate().await.unwrap();
    exercise(&store, "sqlite").await;
    assert!(
        waba::store::SqlStore::new(sqlx::SqlitePool::connect_lazy("sqlite::memory:").unwrap()).table("x;drop").is_err()
    );
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_store() {
    let Ok(url) = std::env::var("WABA_TEST_POSTGRES_URL") else { return };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    let store = waba::store::SqlStore::new(pool);
    store.migrate().await.unwrap();
    exercise(&store, "pg").await;
    store.sweep().await.unwrap();
}

#[cfg(feature = "redis")]
#[tokio::test]
async fn redis_store() {
    let Ok(url) = std::env::var("WABA_TEST_REDIS_URL") else { return };
    let store = waba::store::RedisStore::connect(&url).await.unwrap();
    exercise(&store, "waba-test").await;
}
