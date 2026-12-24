//! Drop events Meta delivers more than once.
//!
//! Meta retries a notification when your endpoint is slow or fails, and sometimes repeats one on
//! its own. Handle each message and status once by asking a [`Dedupe`] store first:
//!
//! ```
//! # async fn run(events: Vec<waba::webhook::Event>) {
//! use waba::dedupe::{MemoryDedupe, only_new};
//!
//! let seen = MemoryDedupe::new(std::time::Duration::from_secs(24 * 3600), 100_000);
//! for event in only_new(&seen, events).await {
//!     // handled exactly once per process
//! #   let _ = event;
//! }
//! # }
//! ```
//!
//! [`MemoryDedupe`] works for one process. With several servers, implement [`Dedupe`] over a
//! shared store (Redis `SET NX EX`, a unique database index).

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::client::BoxFuture;
use crate::webhook::Event;

/// A store of keys already handled.
pub trait Dedupe: Send + Sync {
    /// Record `key`; `true` the first time it is seen, `false` after.
    fn first_time<'a>(&'a self, key: &'a str) -> BoxFuture<'a, bool>;

    /// Forget `key`, so a redelivery is handled again (call it when handling failed).
    fn forget<'a>(&'a self, key: &'a str) -> BoxFuture<'a, ()>;
}

/// An in-memory store with a time-to-live and a size cap.
#[derive(Debug)]
pub struct MemoryDedupe {
    ttl: Duration,
    capacity: usize,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    seen: HashMap<String, Instant>,
    order: VecDeque<(Instant, String)>,
}

impl MemoryDedupe {
    /// Keys are forgotten after `ttl`, or oldest-first beyond `capacity`.
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Self { ttl, capacity: capacity.max(1), state: Mutex::new(State::default()) }
    }

    /// Synchronous version of [`Dedupe::first_time`].
    pub fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while let Some((at, _)) = state.order.front() {
            if now.duration_since(*at) < self.ttl && state.order.len() < self.capacity {
                break;
            }
            let (at, old) = state.order.pop_front().expect("front exists");
            if state.seen.get(&old) == Some(&at) {
                state.seen.remove(&old);
            }
        }
        if state.seen.contains_key(key) {
            return false;
        }
        state.seen.insert(key.to_owned(), now);
        state.order.push_back((now, key.to_owned()));
        true
    }

    /// Synchronous version of [`Dedupe::forget`].
    pub fn remove(&self, key: &str) {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).seen.remove(key);
    }

    /// How many keys are remembered.
    pub fn len(&self) -> usize {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).seen.len()
    }

    /// Whether none are.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for MemoryDedupe {
    /// 24 hours, 100,000 keys.
    fn default() -> Self {
        Self::new(Duration::from_secs(24 * 3600), 100_000)
    }
}

impl Dedupe for MemoryDedupe {
    fn first_time<'a>(&'a self, key: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async move { self.check(key) })
    }

    fn forget<'a>(&'a self, key: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move { self.remove(key) })
    }
}

/// Forget every event's key after handling them failed, so Meta's redelivery is handled.
pub async fn forget_all<D: Dedupe + ?Sized>(store: &D, events: &[Event]) {
    for key in events.iter().filter_map(Event::dedupe_key) {
        store.forget(&key).await;
    }
}

/// Keep only events not seen before. Events without a key (account updates) always pass.
pub async fn only_new<D: Dedupe + ?Sized>(store: &D, events: Vec<Event>) -> Vec<Event> {
    let mut fresh = Vec::with_capacity(events.len());
    for event in events {
        match event.dedupe_key() {
            Some(key) if !store.first_time(&key).await => tracing::debug!(%key, "waba: duplicate event dropped"),
            _ => fresh.push(event),
        }
    }
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_forgets() {
        let store = MemoryDedupe::new(Duration::from_secs(60), 2);
        assert!(store.check("a"));
        assert!(!store.check("a"));
        assert!(store.check("b"));
        assert!(store.check("c")); // evicts "a"
        assert!(store.check("a"));
        assert!(store.len() <= 2);
        store.remove("a");
        assert!(store.check("a"));
    }

    #[test]
    fn expires() {
        let store = MemoryDedupe::new(Duration::ZERO, 10);
        assert!(store.check("a"));
        assert!(store.check("a"));
    }
}
