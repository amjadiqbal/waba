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
//!    [`crate::Numbers`], [`crate::outbox::Outbox`], [`crate::inbox::Inbox`],
//!    [`crate::optout::OptOuts`] or the `Arc<dyn Store>` anywhere.
//!
//! 5. Optional routes: a chatbot (`app.instance(router)` with a [`crate::router::Router`]), a
//!    flow data endpoint ([`flows_endpoint`] with a [`WabaFlows`] instance), embedded signup
//!    ([`signup_callback`], behind your auth) and, with `pk-payments`, pay links ([`pay_page`]):
//!
//! ```ignore
//! routing.api(|route| {
//!     route.post("/whatsapp/flows", waba::laravel::flows_endpoint);
//!     route.post("/whatsapp/signup", waba::laravel::signup_callback);
//! });
//! routing.web(|route| route.get("/whatsapp/pay/{order}", waba::laravel::pay_page));
//! ```
//!
//! `WABA_STORE=redis` (or `sqlite`, `postgres`, with the crate feature) shares dedupe,
//! opt-outs and conversation state between servers.
//!
//! Everything that touches the framework lives in this module, so framework changes during its
//! beta stay here.

mod channel;
mod command;
mod config;
mod provider;
mod routes;
mod webhook;

pub use channel::{WabaMessage, WhatsApp};
pub use config::WabaConfig;
pub use provider::WabaServiceProvider;
pub use routes::{WabaCustomerOnboarded, WabaFlows, flows_endpoint, signup_callback};
#[cfg(feature = "pk-payments")]
pub use routes::{WabaPayGateways, pay_page};
pub use webhook::{
    WabaMessageReceived, WabaOptOutChanged, WabaStatusUpdated, WabaTemplateUpdated, WabaWebhookReceived,
    handle_webhook, verify_webhook,
};
