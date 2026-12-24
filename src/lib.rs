//! # waba
//!
//! An all-in-one crate for Meta's **WhatsApp Business Cloud API**: typed messages, media,
//! templates, signed webhooks, a duplicate-event guard, a rate-limited outbox, an inbox that
//! tracks the 24-hour customer service window, several phone numbers, order-update helpers for
//! shops, a fake client for tests and, behind the `laravel` feature, a
//! [Laravel Rust](https://laravel.com/rust) notification channel.
//!
//! ```no_run
//! # async fn run() -> waba::Result<()> {
//! let client = waba::Client::new(std::env::var("WABA_TOKEN").unwrap_or_default(), "123456789012345")?;
//! client.send("+15550001111", waba::Message::text("Your order #1042 has shipped.")).await?;
//! # Ok(()) }
//! ```
//!
//! This crate is **unofficial** and not affiliated with, endorsed by or sponsored by Meta or
//! WhatsApp. It only uses Meta's official, documented Cloud API, never WhatsApp Web.
//!
//! The access token, app secret and verify token are never logged; [`Secret`] redacts them in
//! `Debug` output, and transport errors are stripped of URLs.

mod client;
mod error;
mod retry;
mod secret;

pub mod analytics;
pub mod business;
#[cfg(feature = "calling")]
pub mod calling;
pub mod campaign;
pub mod dedupe;
pub mod fake;
pub mod flows;
#[cfg(feature = "groups")]
pub mod groups;
pub mod inbox;
pub mod media;
pub mod message;
pub mod numbers;
pub mod optout;
pub mod outbox;
pub mod paylink;
pub mod router;
pub mod shop;
pub mod signup;
pub mod store;
pub mod templates;
pub mod webhook;

#[cfg(feature = "laravel")]
pub mod laravel;

pub use client::{BoxFuture, Client, ClientBuilder, DEFAULT_BASE_URL, DEFAULT_GRAPH_VERSION, SendResponse};
pub use error::{ApiError, Error, Result};
pub use message::Message;
pub use numbers::Numbers;
pub use retry::RetryPolicy;
pub use secret::Secret;
/// The README's examples, compiled as doc tests.
#[cfg(doctest)]
mod readme_check;
