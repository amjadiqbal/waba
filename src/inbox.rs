//! A conversation inbox that tracks the 24-hour customer service window.
//!
//! WhatsApp lets you send free-form messages only within 24 hours of the customer's last message;
//! outside it, only templates (error 131047). The inbox records what comes in and goes out, and
//! picks the right message for you:
//!
//! ```
//! use waba::inbox::Inbox;
//! use waba::Message;
//!
//! let inbox = Inbox::new();
//! let message = inbox.choose("15550001111", Message::text("Thanks, on it!"), Message::template("follow_up", "en_US"));
//! assert!(message.is_template()); // no inbound message yet, so the window is closed
//! ```
//!
//! It keeps everything in memory, which suits a small shop or a test; persist
//! [`Conversation`]s yourself for more.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::client::{SendResponse, normalize_recipient};
use crate::message::{Kind, Message};
use crate::webhook::{Content, Event, Inbound, Status, StatusKind};

/// The customer service window.
pub const WINDOW_SECONDS: i64 = 24 * 3600;

/// Who sent an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The customer.
    In,
    /// You.
    Out,
}

/// One message in a conversation.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Entry {
    /// The message id.
    pub id: String,
    /// Who sent it.
    pub direction: Direction,
    /// Unix seconds.
    pub at: i64,
    /// A one-line summary (text, caption or kind).
    pub summary: String,
    /// The latest status, for outbound messages.
    pub status: Option<StatusKind>,
}

/// A conversation with one customer.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Conversation {
    /// The customer's WhatsApp id.
    pub wa_id: String,
    /// Their profile name.
    pub name: Option<String>,
    /// When they last wrote (unix seconds).
    pub last_inbound_at: Option<i64>,
    /// Inbound messages not yet marked read.
    pub unread: usize,
    /// The messages, oldest first.
    pub entries: Vec<Entry>,
}

impl Conversation {
    /// Whether free-form messages are allowed at `now`.
    pub fn window_open_at(&self, now: i64) -> bool {
        self.last_inbound_at.is_some_and(|at| now - at < WINDOW_SECONDS)
    }

    /// When the window closes, if open.
    pub fn window_closes_at(&self) -> Option<i64> {
        self.last_inbound_at.map(|at| at + WINDOW_SECONDS)
    }

    fn last_activity(&self) -> i64 {
        self.entries.last().map_or(0, |entry| entry.at)
    }
}

/// The inbox. Share it behind an `Arc`.
#[derive(Debug, Default)]
pub struct Inbox {
    conversations: RwLock<HashMap<String, Conversation>>,
    max_entries: Option<usize>,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn summarize_inbound(message: &Inbound) -> String {
    match &message.content {
        Content::Text { body } => body.clone(),
        Content::Media { kind, caption, .. } => caption.clone().unwrap_or_else(|| format!("[{}]", kind.as_str())),
        Content::ButtonReply { title, .. } | Content::ListReply { title, .. } => title.clone(),
        Content::TemplateButton { text, .. } => text.clone(),
        Content::Reaction { emoji, .. } => format!("[reaction {emoji}]"),
        Content::Location { .. } => "[location]".into(),
        Content::Contacts(_) => "[contacts]".into(),
        Content::FlowReply { .. } => "[flow reply]".into(),
        Content::Order(_) => "[order]".into(),
        Content::Other { kind } => format!("[{kind}]"),
    }
}

fn summarize_outbound(message: &Message) -> String {
    match &message.kind {
        Kind::Text { body, .. } => body.clone(),
        Kind::Media { media, caption, .. } => caption.clone().unwrap_or_else(|| format!("[{}]", media.as_str())),
        Kind::Interactive(interactive) => interactive.body.clone(),
        Kind::Template(template) => format!("[template {}]", template.name),
        Kind::Reaction { emoji, .. } => format!("[reaction {emoji}]"),
        Kind::Location { .. } => "[location]".into(),
        Kind::Contacts { .. } => "[contacts]".into(),
    }
}

impl Inbox {
    /// An empty inbox.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep at most `n` entries per conversation (the oldest go first).
    #[must_use]
    pub fn keep_last(mut self, n: usize) -> Self {
        self.max_entries = Some(n.max(1));
        self
    }

    fn with<R>(&self, wa_id: &str, f: impl FnOnce(&mut Conversation) -> R) -> R {
        let mut map = self.conversations.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        let conversation = map.entry(wa_id.to_owned()).or_insert_with(|| Conversation {
            wa_id: wa_id.to_owned(),
            name: None,
            last_inbound_at: None,
            unread: 0,
            entries: Vec::new(),
        });
        let result = f(conversation);
        if let Some(max) = self.max_entries {
            let extra = conversation.entries.len().saturating_sub(max);
            conversation.entries.drain(..extra);
        }
        result
    }

    /// Record a webhook event (messages and statuses; others are ignored).
    pub fn record(&self, event: &Event) {
        match event {
            Event::Message(message) => self.record_inbound(message),
            Event::Status(status) => self.record_status(status),
            _ => {}
        }
    }

    /// Record an inbound message.
    pub fn record_inbound(&self, message: &Inbound) {
        let at = if message.timestamp > 0 { message.timestamp } else { now() };
        self.with(&message.from, |conversation| {
            if message.profile_name.is_some() {
                conversation.name.clone_from(&message.profile_name);
            }
            conversation.last_inbound_at = Some(conversation.last_inbound_at.map_or(at, |last| last.max(at)));
            conversation.unread += 1;
            conversation.entries.push(Entry {
                id: message.id.clone(),
                direction: Direction::In,
                at,
                summary: summarize_inbound(message),
                status: None,
            });
        });
    }

    /// Record a message you sent.
    pub fn record_outbound(&self, to: &str, response: &SendResponse, message: &Message) {
        let wa_id = response.wa_id.clone().or_else(|| normalize_recipient(to).ok()).unwrap_or_else(|| to.to_owned());
        self.with(&wa_id, |conversation| {
            conversation.entries.push(Entry {
                id: response.message_id.clone(),
                direction: Direction::Out,
                at: now(),
                summary: summarize_outbound(message),
                status: None,
            });
        });
    }

    /// Record a status update for a message you sent.
    pub fn record_status(&self, status: &Status) {
        self.with(&status.recipient_id, |conversation| {
            if let Some(entry) = conversation.entries.iter_mut().rev().find(|entry| entry.id == status.id) {
                entry.status = Some(status.status.clone());
            }
        });
    }

    /// Mark a conversation read.
    pub fn mark_read(&self, wa_id: &str) {
        if let Some(conversation) =
            self.conversations.write().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(wa_id)
        {
            conversation.unread = 0;
        }
    }

    /// One conversation.
    pub fn conversation(&self, wa_id: &str) -> Option<Conversation> {
        let key = normalize_recipient(wa_id).unwrap_or_else(|_| wa_id.to_owned());
        self.conversations.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key).cloned()
    }

    /// Every conversation, most recent first.
    pub fn conversations(&self) -> Vec<Conversation> {
        let mut all: Vec<Conversation> =
            self.conversations.read().unwrap_or_else(std::sync::PoisonError::into_inner).values().cloned().collect();
        all.sort_by_key(|conversation| std::cmp::Reverse(conversation.last_activity()));
        all
    }

    /// Whether free-form messages to this customer are allowed now.
    pub fn window_open(&self, wa_id: &str) -> bool {
        self.conversation(wa_id).is_some_and(|conversation| conversation.window_open_at(now()))
    }

    /// `freeform` while the window is open, otherwise `template`.
    pub fn choose(&self, wa_id: &str, freeform: Message, template: Message) -> Message {
        if self.window_open(wa_id) { freeform } else { template }
    }
}
