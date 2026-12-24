//! [Laravel Rust](https://laravel.com/rust) integration, behind the `laravel` feature.
//!
//! 1. Register the provider in `src/app.rs`:
//!
//! ```ignore
//! Application::configure().with_providers(|providers| {
//!     providers.add(waba::laravel::WabaServiceProvider);
//! })
//! ```
//!
//! 2. Set `WABA_ACCESS_TOKEN`, `WABA_PHONE_NUMBER_ID`, `WABA_VERIFY_TOKEN` and `WABA_APP_SECRET`
//!    in `.env` (see [`WabaConfig`]).
//!
//! 3. Mount the webhook outside CSRF protection:
//!
//! ```ignore
//! routing.api(|route| {
//!     route.get("/whatsapp/webhook", waba::laravel::verify_webhook);
//!     route.post("/whatsapp/webhook", waba::laravel::handle_webhook);
//! });
//! ```
//!
//! 4. Send from notifications with `#[via(WhatsApp)]`, or inject [`crate::Client`],
//!    [`crate::Numbers`], [`crate::outbox::Outbox`] or [`crate::inbox::Inbox`] anywhere.
//!
//! Everything that touches the framework lives in this module, so framework changes during its
//! beta stay here.

mod channel;
mod command;
mod config;
mod provider;
mod webhook;

pub use channel::{WabaMessage, WhatsApp};
pub use config::WabaConfig;
pub use provider::WabaServiceProvider;
pub use webhook::{WabaMessageReceived, WabaStatusUpdated, WabaWebhookReceived, handle_webhook, verify_webhook};
