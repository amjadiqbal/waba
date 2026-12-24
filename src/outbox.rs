//! A rate-limited outbox that keeps you inside Meta's limits instead of hitting them.
//!
//! Meta limits a business number's **throughput** (80 messages a second by default, up to 1,000
//! after an upgrade; error 130429) and the **pair rate** to one customer (bursts of up to 45,
//! then about one message every 6 seconds; error 131056). The outbox waits for a slot before
//! each send, so a broadcast or a chatty bot slows down instead of failing. Errors that still
//! happen are retried by the client's [`RetryPolicy`](crate::RetryPolicy).
//!
//! ```no_run
//! # async fn run(client: waba::Client) -> waba::Result<()> {
//! use waba::outbox::{Limits, Outbox};
//!
//! let outbox = Outbox::new(client, Limits::default());
//! let results = outbox
//!     .broadcast(["+15550001111", "+15550002222"], waba::Message::template("weekly_offer", "en_US"))
//!     .await;
//! # let _ = results; Ok(()) }
//! ```

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, Semaphore};
use tokio::time::Instant;

use crate::client::{Client, SendResponse, normalize_recipient};
use crate::error::Result;
use crate::message::Message;

/// The limits the outbox keeps to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Messages per second for the business number.
    pub per_second: f64,
    /// Burst allowed to one customer.
    pub pair_burst: u32,
    /// Refill interval for one customer after the burst.
    pub pair_interval: Duration,
    /// Sends in flight at once.
    pub concurrency: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { per_second: 80.0, pair_burst: 45, pair_interval: Duration::from_secs(6), concurrency: 16 }
    }
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    capacity: f64,
    per_second: f64,
    updated: Instant,
}

impl Bucket {
    fn new(capacity: f64, per_second: f64) -> Self {
        Self { tokens: capacity, capacity, per_second, updated: Instant::now() }
    }

    /// Take a token now, or say how long until one is free.
    fn take(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let elapsed = now.duration_since(self.updated).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.capacity);
        self.updated = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            None
        } else {
            Some(Duration::from_secs_f64((1.0 - self.tokens) / self.per_second))
        }
    }
}

/// A [`Client`] that waits for a slot before each send. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Outbox {
    client: Client,
    limits: Limits,
    number: Arc<Mutex<Bucket>>,
    pairs: Arc<Mutex<HashMap<String, Bucket>>>,
    in_flight: Arc<Semaphore>,
}

impl Outbox {
    /// An outbox for one number.
    pub fn new(client: Client, limits: Limits) -> Self {
        let per_second = limits.per_second.max(0.001);
        Self {
            client,
            number: Arc::new(Mutex::new(Bucket::new(per_second.max(1.0), per_second))),
            pairs: Arc::new(Mutex::new(HashMap::new())),
            in_flight: Arc::new(Semaphore::new(limits.concurrency.max(1))),
            limits,
        }
    }

    /// The client.
    pub fn client(&self) -> &Client {
        &self.client
    }

    async fn wait_for(bucket: &Mutex<Bucket>) {
        loop {
            let wait = bucket.lock().await.take();
            match wait {
                None => return,
                Some(wait) => tokio::time::sleep(wait).await,
            }
        }
    }

    async fn wait_for_pair(&self, to: &str) {
        loop {
            let wait = {
                let mut pairs = self.pairs.lock().await;
                let interval = self.limits.pair_interval.as_secs_f64().max(0.001);
                let bucket = pairs
                    .entry(to.to_owned())
                    .or_insert_with(|| Bucket::new(f64::from(self.limits.pair_burst.max(1)), 1.0 / interval));
                let wait = bucket.take();
                if pairs.len() > 10_000 {
                    let full: Vec<String> = pairs
                        .iter()
                        .filter(|(_, bucket)| bucket.tokens >= bucket.capacity)
                        .map(|(key, _)| key.clone())
                        .collect();
                    for key in full {
                        pairs.remove(&key);
                    }
                }
                wait
            };
            match wait {
                None => return,
                Some(wait) => tokio::time::sleep(wait).await,
            }
        }
    }

    /// Send once both limits allow it.
    pub async fn send(&self, to: &str, message: impl Into<Message>) -> Result<SendResponse> {
        let message = message.into();
        message.validate()?;
        let key = normalize_recipient(to)?;
        let _permit = self.in_flight.acquire().await.expect("semaphore is never closed");
        self.wait_for_pair(&key).await;
        Self::wait_for(&self.number).await;
        self.client.send(&key, message).await
    }

    /// Send the same message to many customers, in order, within the limits. One result each.
    pub async fn broadcast<I, S>(&self, recipients: I, message: Message) -> Vec<(String, Result<SendResponse>)>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut tasks = tokio::task::JoinSet::new();
        for (index, to) in recipients.into_iter().map(Into::into).enumerate() {
            let outbox = self.clone();
            let message = message.clone();
            tasks.spawn(async move {
                let result = outbox.send(&to, message).await;
                (index, to, result)
            });
        }
        let mut results: Vec<(usize, String, Result<SendResponse>)> = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok(item) = joined {
                results.push(item);
            }
        }
        results.sort_by_key(|(index, _, _)| *index);
        results.into_iter().map(|(_, to, result)| (to, result)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn bucket_waits_when_empty() {
        let mut bucket = Bucket::new(1.0, 2.0);
        assert!(bucket.take().is_none());
        let wait = bucket.take().expect("empty");
        assert!(wait <= Duration::from_millis(500) && wait > Duration::ZERO);
    }
}
