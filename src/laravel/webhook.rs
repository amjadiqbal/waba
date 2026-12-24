use std::sync::Arc;

use ::laravel::event::Event;
use ::laravel::http::Request;

use crate::analytics::CostMeter;
use crate::dedupe::{Dedupe, forget_all, only_new};
use crate::inbox::Inbox;
use crate::optout::{Change, OptOuts};
use crate::router::Router;
use crate::store::Store;
use crate::webhook::{self, Inbound, SIGNATURE_HEADER, Status, TemplateUpdate, Verifier, WebhookError};

/// A verified notification arrived, after duplicates were dropped. Dispatched before the
/// per-message and per-status events.
#[derive(Debug, Clone, Event)]
pub struct WabaWebhookReceived {
    /// The new events in the notification.
    pub events: Vec<webhook::Event>,
}

/// A customer sent a message (once per message id, duplicates dropped).
#[derive(Debug, Clone, Event)]
pub struct WabaMessageReceived {
    /// The message.
    pub message: Inbound,
}

/// A message you sent changed status (once per id and status).
#[derive(Debug, Clone, Event)]
pub struct WabaStatusUpdated {
    /// The status.
    pub status: Status,
}

/// A template was approved, rejected, paused, or changed quality or category.
#[derive(Debug, Clone, Event)]
pub struct WabaTemplateUpdated {
    /// The update.
    pub update: TemplateUpdate,
}

/// A customer opted out of (or back into) marketing, by keyword, by "Stop promotions" or by a
/// 131050 failure. The opt-out is already recorded in [`OptOuts`].
#[derive(Debug, Clone, Event)]
pub struct WabaOptOutChanged {
    /// The change.
    pub change: Change,
}

fn refuse(error: &WebhookError) -> ::laravel::Error {
    tracing::warn!(%error, "waba: webhook refused");
    let text = match error {
        WebhookError::NotConfigured(_) => "WhatsApp webhook is not configured.",
        WebhookError::VerifyTokenMismatch => "Forbidden.",
        WebhookError::MissingSignature | WebhookError::BadSignature => "Invalid signature.",
        WebhookError::PayloadTooLarge(_) => "Payload too large.",
        _ => "Bad request.",
    };
    ::laravel::abort_with(error.status(), text)
}

/// `GET` handler: answer Meta's subscription handshake with `hub.challenge`.
pub async fn verify_webhook(request: Request) -> ::laravel::Result<String> {
    let verifier = ::laravel::resolve::<Verifier>().await?;
    verifier.challenge(request.uri().query().unwrap_or_default()).map_err(|error| refuse(&error))
}

/// `POST` handler: check the signature over the raw body, drop duplicates, record the inbox,
/// opt-outs and costs, and dispatch [`WabaWebhookReceived`], then [`WabaMessageReceived`],
/// [`WabaStatusUpdated`], [`WabaTemplateUpdated`] and [`WabaOptOutChanged`]. When a
/// [`Router`] is registered, messages are routed to it in the background.
///
/// Answers `200` once every listener succeeded. When one fails it answers `500` and forgets the
/// notification's events, so Meta's redelivery runs the listeners again: make listeners
/// idempotent, keep them quick and move slow work to queued listeners.
pub async fn handle_webhook(request: Request) -> ::laravel::Result<&'static str> {
    let verifier = ::laravel::resolve::<Verifier>().await?;
    let body = request.content().ok_or_else(|| refuse(&WebhookError::InvalidPayload("no raw body".into())))?;
    let events = verifier.receive(body, request.header(SIGNATURE_HEADER)).map_err(|error| refuse(&error))?;

    let dedupe = (*::laravel::resolve::<Arc<dyn Dedupe>>().await?).clone();
    let events = only_new(dedupe.as_ref(), events).await;
    if let Ok(inbox) = ::laravel::resolve::<Arc<Inbox>>().await {
        for event in &events {
            inbox.record(event);
        }
    }
    if let Ok(meter) = ::laravel::resolve::<Arc<CostMeter>>().await {
        for event in &events {
            meter.record(event);
        }
    }
    let mut changes = Vec::new();
    if let Ok(optouts) = ::laravel::resolve::<OptOuts<Arc<dyn Store>>>().await {
        for event in &events {
            match optouts.observe_event(event).await {
                Ok(Some(change)) => changes.push(change),
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "waba: could not record an opt-out"),
            }
        }
    }

    if let Err(error) = dispatch(events.clone(), changes).await {
        forget_all(dedupe.as_ref(), &events).await;
        return Err(listener_failed(error));
    }
    if let Ok(router) = ::laravel::resolve::<Router>().await {
        router.spawn(events);
    }
    Ok("")
}

async fn dispatch(events: Vec<webhook::Event>, changes: Vec<Change>) -> ::laravel::Result<()> {
    WabaWebhookReceived { events: events.clone() }.dispatch().await?;
    for event in events {
        match event {
            webhook::Event::Message(message) => WabaMessageReceived { message }.dispatch().await?,
            webhook::Event::Status(status) => WabaStatusUpdated { status }.dispatch().await?,
            webhook::Event::Template(update) => WabaTemplateUpdated { update }.dispatch().await?,
            _ => {}
        }
    }
    for change in changes {
        WabaOptOutChanged { change }.dispatch().await?;
    }
    Ok(())
}

fn listener_failed(error: ::laravel::Error) -> ::laravel::Error {
    tracing::warn!(%error, "waba: webhook listener failed; Meta will retry");
    ::laravel::abort_with(500, "WhatsApp webhook listener failed.")
}
