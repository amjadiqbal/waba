//! Route inbound messages to handlers, chatbot-style, with conversation state and
//! "wait for the next reply".
//!
//! ```no_run
//! # async fn run(client: waba::Client, events: Vec<waba::webhook::Event>) -> waba::Result<()> {
//! use std::sync::Arc;
//! use std::time::Duration;
//! use waba::router::{Ctx, Filter, Router};
//! use waba::store::MemoryStore;
//! use waba::Message;
//!
//! let router = Router::new(client, Arc::new(MemoryStore::new()))
//!     .on(Filter::command("menu").or(Filter::text_eq("hi")), |ctx: Ctx| async move {
//!         ctx.reply(Message::buttons("What do you need?", [
//!             waba::message::Button::new("track", "Track order"),
//!             waba::message::Button::new("human", "Talk to us"),
//!         ])).await?;
//!         Ok(())
//!     })
//!     .on(Filter::button("track"), |ctx: Ctx| async move {
//!         ctx.set_state("ask_order").await?;
//!         ctx.reply(Message::text("Send your order number.")).await?;
//!         Ok(())
//!     })
//!     .on(Filter::in_state("ask_order"), |ctx: Ctx| async move {
//!         let order = ctx.message.text().unwrap_or_default().to_owned();
//!         ctx.clear_state().await?;
//!         ctx.reply(Message::text(format!("Order {order} is on its way."))).await?;
//!         Ok(())
//!     })
//!     .on(Filter::command("survey"), |ctx: Ctx| async move {
//!         ctx.reply(Message::text("Rate us 1-5")).await?;
//!         if let Some(answer) = ctx.wait_for_reply(Duration::from_secs(300)).await {
//!             ctx.reply(Message::text(format!("Thanks for the {}", answer.text().unwrap_or("reply")))).await?;
//!         }
//!         Ok(())
//!     })
//!     .fallback(|ctx: Ctx| async move {
//!         ctx.reply(Message::text("Type *menu* to start.")).await?;
//!         Ok(())
//!     });
//!
//! // In your webhook handler, after verifying and deduplicating:
//! router.spawn(events);
//! # Ok(()) }
//! ```
//!
//! The first matching route wins. State lives in the [`Store`] (Redis or SQL to share it
//! between servers); [`Ctx::wait_for_reply`] waits in this process only, so with several
//! servers route a customer's webhooks to one of them, or use state instead.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::client::{BoxFuture, Client, SendResponse};
use crate::error::{Error, Result};
use crate::message::{MediaKind, Message};
use crate::store::Store;
use crate::webhook::{Content, Event, Inbound};

type Predicate = Arc<dyn Fn(&Inbound, Option<&str>) -> bool + Send + Sync>;

/// A condition on an inbound message (and the sender's conversation state).
#[derive(Clone)]
pub struct Filter(Predicate);

impl std::fmt::Debug for Filter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Filter")
    }
}

fn norm(text: &str) -> String {
    text.trim().to_lowercase()
}

impl Filter {
    /// Any condition you write.
    pub fn custom(predicate: impl Fn(&Inbound, Option<&str>) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(predicate))
    }

    /// Every message.
    pub fn any() -> Self {
        Self::custom(|_, _| true)
    }

    /// Text equal to `text`, ignoring case and outer spaces.
    pub fn text_eq(text: &str) -> Self {
        let text = norm(text);
        Self::custom(move |m, _| matches!(&m.content, Content::Text { body } if norm(body) == text))
    }

    /// Text equal to any of `words` (case-insensitive).
    pub fn keywords<I: IntoIterator<Item = S>, S: AsRef<str>>(words: I) -> Self {
        let words: Vec<String> = words.into_iter().map(|w| norm(w.as_ref())).collect();
        Self::custom(move |m, _| matches!(&m.content, Content::Text { body } if words.contains(&norm(body))))
    }

    /// Text containing `needle` (case-insensitive).
    pub fn contains(needle: &str) -> Self {
        let needle = norm(needle);
        Self::custom(move |m, _| matches!(&m.content, Content::Text { body } if body.to_lowercase().contains(&needle)))
    }

    /// Text starting with `/name` or `!name` (or exactly `name`), as in `/start` or `menu`.
    pub fn command(name: &str) -> Self {
        let name = norm(name).trim_start_matches(['/', '!']).to_owned();
        Self::custom(move |m, _| {
            let Content::Text { body } = &m.content else { return false };
            norm(body).split_whitespace().next().is_some_and(|word| word.trim_start_matches(['/', '!']) == name)
        })
    }

    /// Text matching a regular expression.
    #[cfg(feature = "regex")]
    pub fn regex(pattern: &str) -> Result<Self> {
        let re = regex::Regex::new(pattern).map_err(|e| Error::Invalid(format!("regex: {e}")))?;
        Ok(Self::custom(move |m, _| matches!(&m.content, Content::Text { body } if re.is_match(body))))
    }

    /// A reply button, list row or template quick reply whose id is `id`, or starts with `id`
    /// followed by `:` (so `button("cod")` matches `cod:1042`).
    pub fn button(id: &str) -> Self {
        let id = id.to_owned();
        Self::custom(move |m, _| {
            m.reply_id()
                .is_some_and(|got| got == id || got.strip_prefix(id.as_str()).is_some_and(|r| r.starts_with(':')))
        })
    }

    /// Any media of this kind.
    pub fn media(kind: MediaKind) -> Self {
        Self::custom(move |m, _| matches!(&m.content, Content::Media { kind: k, .. } if *k == kind))
    }

    /// Any image, video, audio, document or sticker.
    pub fn any_media() -> Self {
        Self::custom(|m, _| matches!(m.content, Content::Media { .. }))
    }

    /// A shared location.
    pub fn location() -> Self {
        Self::custom(|m, _| matches!(m.content, Content::Location { .. }))
    }

    /// A cart from your catalog.
    pub fn order() -> Self {
        Self::custom(|m, _| matches!(m.content, Content::Order(_)))
    }

    /// A completed flow.
    pub fn flow_reply() -> Self {
        Self::custom(|m, _| matches!(m.content, Content::FlowReply { .. }))
    }

    /// The sender's conversation state is `state`.
    pub fn in_state(state: &str) -> Self {
        let state = state.to_owned();
        Self::custom(move |_, current| current == Some(state.as_str()))
    }

    /// The sender has no conversation state.
    pub fn no_state() -> Self {
        Self::custom(|_, current| current.is_none())
    }

    /// Sent to this business number.
    pub fn to_number(phone_number_id: &str) -> Self {
        let id = phone_number_id.to_owned();
        Self::custom(move |m, _| m.phone_number_id == id)
    }

    /// Both conditions.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        Self::custom(move |m, s| (self.0)(m, s) && (other.0)(m, s))
    }

    /// Either condition.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self::custom(move |m, s| (self.0)(m, s) || (other.0)(m, s))
    }

    /// The opposite.
    #[must_use]
    pub fn not(self) -> Self {
        Self::custom(move |m, s| !(self.0)(m, s))
    }

    /// Check a message.
    pub fn matches(&self, message: &Inbound, state: Option<&str>) -> bool {
        (self.0)(message, state)
    }
}

type Handler = Arc<dyn Fn(Ctx) -> BoxFuture<'static, Result<()>> + Send + Sync>;
type Waiters = Arc<Mutex<HashMap<String, oneshot::Sender<Inbound>>>>;

/// What a handler gets: the message, the client and the sender's state.
#[derive(Clone)]
pub struct Ctx {
    /// The message.
    pub message: Inbound,
    /// The client for the number it was sent to.
    pub client: Client,
    /// The sender's state when the message arrived.
    pub state: Option<String>,
    store: Arc<dyn Store>,
    state_ttl: Duration,
    waiters: Waiters,
}

impl std::fmt::Debug for Ctx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx").field("message", &self.message.id).field("state", &self.state).finish_non_exhaustive()
    }
}

fn conversation_key(message: &Inbound) -> String {
    format!("{}:{}", message.phone_number_id, message.from)
}

impl Ctx {
    /// Send to the sender.
    pub async fn send(&self, message: impl Into<Message>) -> Result<SendResponse> {
        self.client.send(&self.message.from, message).await
    }

    /// Reply to the message (quoted).
    pub async fn reply(&self, message: impl Into<Message>) -> Result<SendResponse> {
        self.client.reply(&self.message.from, &self.message.id, message).await
    }

    /// Mark it read.
    pub async fn mark_read(&self) -> Result<()> {
        self.client.mark_read(&self.message.id).await
    }

    /// Show "typing…" while you work (also marks it read).
    pub async fn typing(&self) -> Result<()> {
        self.client.typing(&self.message.id).await
    }

    fn state_key(&self) -> String {
        format!("waba:state:{}", conversation_key(&self.message))
    }

    /// Set the sender's conversation state (kept for the router's state TTL).
    pub async fn set_state(&self, state: &str) -> Result<()> {
        self.store.put(&self.state_key(), state, Some(self.state_ttl)).await
    }

    /// Clear it.
    pub async fn clear_state(&self) -> Result<()> {
        self.store.remove(&self.state_key()).await
    }

    /// Store a value for this conversation (an answer collected along the way).
    pub async fn remember(&self, name: &str, value: &str) -> Result<()> {
        self.store.put(&format!("{}:{name}", self.state_key()), value, Some(self.state_ttl)).await
    }

    /// Read a remembered value.
    pub async fn recall(&self, name: &str) -> Result<Option<String>> {
        self.store.get(&format!("{}:{name}", self.state_key())).await
    }

    /// Wait for the sender's next message (it skips the routes). `None` after `timeout`.
    pub async fn wait_for_reply(&self, timeout: Duration) -> Option<Inbound> {
        let (tx, rx) = oneshot::channel();
        let key = conversation_key(&self.message);
        self.waiters.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key.clone(), tx);
        let answer = tokio::time::timeout(timeout, rx).await.ok().and_then(Result::ok);
        if answer.is_none() {
            self.waiters.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&key);
        }
        answer
    }

    /// Send `question`, then wait for the answer.
    pub async fn ask(&self, question: impl Into<Message>, timeout: Duration) -> Result<Option<Inbound>> {
        self.send(question).await?;
        Ok(self.wait_for_reply(timeout).await)
    }
}

/// Routes inbound messages.
#[derive(Clone)]
pub struct Router {
    client: Client,
    clients: Arc<HashMap<String, Client>>,
    store: Arc<dyn Store>,
    routes: Arc<Vec<(Filter, Handler)>>,
    fallback: Option<Handler>,
    state_ttl: Duration,
    waiters: Waiters,
    mark_read: bool,
}

impl std::fmt::Debug for Router {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Router").field("routes", &self.routes.len()).finish_non_exhaustive()
    }
}

fn boxed<F, Fut>(handler: F) -> Handler
where
    F: Fn(Ctx) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    Arc::new(move |ctx| Box::pin(handler(ctx)))
}

impl Router {
    /// A router that replies with `client` and keeps state in `store`.
    pub fn new(client: Client, store: Arc<dyn Store>) -> Self {
        Self {
            client,
            clients: Arc::new(HashMap::new()),
            store,
            routes: Arc::new(Vec::new()),
            fallback: None,
            state_ttl: Duration::from_secs(24 * 3600),
            waiters: Arc::default(),
            mark_read: false,
        }
    }

    /// Reply from the number each message was sent to (several numbers).
    pub fn numbers(mut self, numbers: &crate::Numbers) -> Self {
        let mut map = HashMap::new();
        for name in numbers.names() {
            if let Ok(client) = numbers.get(name) {
                map.insert(client.phone_number_id().to_owned(), client.clone());
            }
        }
        self.clients = Arc::new(map);
        self
    }

    /// How long conversation state is kept (24 hours by default).
    pub fn state_ttl(mut self, ttl: Duration) -> Self {
        self.state_ttl = ttl;
        self
    }

    /// Mark every routed message read.
    pub fn mark_read(mut self, enabled: bool) -> Self {
        self.mark_read = enabled;
        self
    }

    /// Add a route.
    pub fn on<F, Fut>(mut self, filter: Filter, handler: F) -> Self
    where
        F: Fn(Ctx) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Arc::make_mut(&mut self.routes).push((filter, boxed(handler)));
        self
    }

    /// What to do when nothing matches.
    pub fn fallback<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(Ctx) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.fallback = Some(boxed(handler));
        self
    }

    /// Handle one message and wait for its handler. `Ok(false)` if nothing handled it.
    pub async fn handle(&self, message: Inbound) -> Result<bool> {
        let key = conversation_key(&message);
        let waiter = self.waiters.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&key);
        if let Some(waiter) = waiter {
            match waiter.send(message) {
                Ok(()) => return Ok(true),
                Err(message) => return Box::pin(self.handle(message)).await,
            }
        }
        let client = self.clients.get(&message.phone_number_id).cloned().unwrap_or_else(|| self.client.clone());
        let state = self.store.get(&format!("waba:state:{key}")).await?;
        let handler = self
            .routes
            .iter()
            .find(|(filter, _)| filter.matches(&message, state.as_deref()))
            .map(|(_, handler)| handler.clone())
            .or_else(|| self.fallback.clone());
        let Some(handler) = handler else { return Ok(false) };
        if self.mark_read
            && let Err(error) = client.mark_read(&message.id).await
        {
            tracing::debug!(%error, "waba: mark_read failed");
        }
        let ctx = Ctx {
            message,
            client,
            state,
            store: self.store.clone(),
            state_ttl: self.state_ttl,
            waiters: self.waiters.clone(),
        };
        handler(ctx).await?;
        Ok(true)
    }

    /// Handle every message among `events`, one after another; returns the errors.
    pub async fn dispatch(&self, events: Vec<Event>) -> Vec<Error> {
        let mut errors = Vec::new();
        for event in events {
            if let Event::Message(message) = event
                && let Err(error) = self.handle(message).await
            {
                errors.push(error);
            }
        }
        errors
    }

    /// Handle them in the background, so your webhook answers Meta at once (needed for
    /// [`Ctx::wait_for_reply`]). Messages from one sender keep their order within a batch.
    pub fn spawn(&self, events: Vec<Event>) {
        let mut by_sender: HashMap<String, Vec<Inbound>> = HashMap::new();
        for event in events {
            if let Event::Message(message) = event {
                by_sender.entry(conversation_key(&message)).or_default().push(message);
            }
        }
        for (_, messages) in by_sender {
            let router = self.clone();
            tokio::spawn(async move {
                for message in messages {
                    if let Err(error) = router.handle(message).await {
                        tracing::warn!(%error, "waba: route handler failed");
                    }
                }
            });
        }
    }
}
