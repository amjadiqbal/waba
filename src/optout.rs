//! Marketing opt-outs: remember who said STOP, and never send them promotions again.
//!
//! Customers opt out in three ways, and [`OptOuts`] handles all of them:
//!
//! - they type a keyword such as `STOP` or `UNSUBSCRIBE` ([`OptOuts::observe`]);
//! - they tap "Stop promotions" on a marketing template, which Meta reports in the
//!   `user_preferences` webhook ([`OptOuts::observe_event`]);
//! - a send fails with error 131050 ([`OptOuts::observe_error`]).
//!
//! ```
//! # async fn run(event: waba::webhook::Event) -> waba::Result<()> {
//! use waba::optout::OptOuts;
//! use waba::store::MemoryStore;
//!
//! let optouts = OptOuts::new(MemoryStore::new());
//! if let Some(change) = optouts.observe_event(&event).await? {
//!     println!("{} opted {}", change.wa_id, if change.opted_out { "out" } else { "back in" });
//! }
//! assert!(!optouts.is_opted_out("15550001111").await?);
//! # Ok(()) }
//! ```
//!
//! Opt-outs apply to marketing only: order updates and replies inside the service window are
//! still allowed.

use crate::error::{Error, Result};
use crate::store::Store;
use crate::webhook::{Event, Inbound};

/// Words that opt a customer out (matched on the whole message, case-insensitive).
pub const DEFAULT_STOP_WORDS: &[&str] = &["stop", "unsubscribe", "stop promotions", "opt out", "optout", "cancel"];
/// Words that opt a customer back in.
pub const DEFAULT_START_WORDS: &[&str] = &["start", "subscribe", "resume", "opt in", "optin", "unstop"];

/// A change of a customer's marketing preference.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Change {
    /// The customer's WhatsApp id.
    pub wa_id: String,
    /// `true` if they opted out, `false` if they opted back in.
    pub opted_out: bool,
    /// What caused it: `keyword`, `user_preferences` or `131050`.
    pub source: &'static str,
}

/// Opt-out records in a [`Store`], under `waba:optout:{wa_id}`.
#[derive(Debug, Clone)]
pub struct OptOuts<S> {
    store: S,
    stop: Vec<String>,
    start: Vec<String>,
    prefix: String,
}

impl<S: Store> OptOuts<S> {
    /// With the default keywords.
    pub fn new(store: S) -> Self {
        Self {
            store,
            stop: DEFAULT_STOP_WORDS.iter().map(|w| (*w).to_owned()).collect(),
            start: DEFAULT_START_WORDS.iter().map(|w| (*w).to_owned()).collect(),
            prefix: "waba:optout:".into(),
        }
    }

    /// Replace the opt-out keywords (for other languages, say `["band karo", "stop"]`).
    pub fn stop_words<I: IntoIterator<Item = T>, T: Into<String>>(mut self, words: I) -> Self {
        self.stop = words.into_iter().map(|w| normalize(&w.into())).collect();
        self
    }

    /// Replace the opt-in keywords.
    pub fn start_words<I: IntoIterator<Item = T>, T: Into<String>>(mut self, words: I) -> Self {
        self.start = words.into_iter().map(|w| normalize(&w.into())).collect();
        self
    }

    fn key(&self, wa_id: &str) -> String {
        format!("{}{}", self.prefix, wa_id.trim_start_matches('+'))
    }

    /// Whether the customer opted out of marketing.
    pub async fn is_opted_out(&self, wa_id: &str) -> Result<bool> {
        Ok(self.store.get(&self.key(wa_id)).await?.is_some())
    }

    /// Record an opt-out.
    pub async fn opt_out(&self, wa_id: &str) -> Result<()> {
        self.store.put(&self.key(wa_id), "1", None).await
    }

    /// Remove an opt-out.
    pub async fn opt_in(&self, wa_id: &str) -> Result<()> {
        self.store.remove(&self.key(wa_id)).await
    }

    /// Look at an inbound message for a STOP or START keyword and record it.
    pub async fn observe(&self, message: &Inbound) -> Result<Option<Change>> {
        let Some(text) = message.text() else { return Ok(None) };
        let said = normalize(text);
        let opted_out = if self.stop.contains(&said) {
            true
        } else if self.start.contains(&said) {
            false
        } else {
            return Ok(None);
        };
        self.apply(&message.from, opted_out, "keyword").await.map(Some)
    }

    /// Look at any webhook event: keywords in messages, and Meta's `user_preferences` field.
    pub async fn observe_event(&self, event: &Event) -> Result<Option<Change>> {
        match event {
            Event::Message(message) => self.observe(message).await,
            Event::UserPreference(preference) if preference.category == "marketing_messages" => {
                let opted_out = match preference.value.as_str() {
                    "stop" => true,
                    "resume" => false,
                    _ => return Ok(None),
                };
                self.apply(&preference.wa_id, opted_out, "user_preferences").await.map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Record an opt-out if a send failed with 131050.
    pub async fn observe_error(&self, to: &str, error: &Error) -> Result<Option<Change>> {
        if error.api().is_some_and(crate::ApiError::is_marketing_opt_out) {
            return self.apply(to, true, "131050").await.map(Some);
        }
        Ok(None)
    }

    async fn apply(&self, wa_id: &str, opted_out: bool, source: &'static str) -> Result<Change> {
        if opted_out {
            self.opt_out(wa_id).await?;
        } else {
            self.opt_in(wa_id).await?;
        }
        Ok(Change { wa_id: wa_id.trim_start_matches('+').to_owned(), opted_out, source })
    }
}

fn normalize(text: &str) -> String {
    text.trim()
        .trim_matches(|c: char| c.is_ascii_punctuation())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes() {
        assert_eq!(normalize("  STOP! "), "stop");
        assert_eq!(normalize("Stop   Promotions"), "stop promotions");
    }
}
