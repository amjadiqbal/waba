use std::sync::Arc;

use ::laravel::notification;
use serde::{Deserialize, Serialize};

use crate::inbox::Inbox;
use crate::message::Message;
use crate::numbers::Numbers;

/// The `waba` notification channel.
///
/// A notification returns a [`WabaMessage`] (or a [`Message`], converted) from a method marked
/// `#[via(WhatsApp)]`; the notifiable implements `Receives<WhatsApp>` and returns the customer's
/// number. Prefix the route with a number name to send from it: `"support:+15550001111"`.
///
/// ```ignore
/// #[notification]
/// impl OrderShipped {
///     #[via(WhatsApp)]
///     fn whatsapp(&self) -> WabaMessage {
///         WabaMessage::new(Message::text(format!("Order #{} has shipped.", self.id)))
///             .or_template(Message::template("order_update", "en").body_text([self.id.to_string()]))
///     }
/// }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct WhatsApp;

/// A message for the channel, with an optional template for when the 24-hour window is closed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WabaMessage {
    /// What to send.
    pub message: Message,
    /// Sent instead when the customer hasn't written in 24 hours.
    pub fallback: Option<Message>,
    /// Send from this named number instead of the route's or the default.
    pub from: Option<String>,
}

impl WabaMessage {
    /// A message.
    pub fn new(message: impl Into<Message>) -> Self {
        Self { message: message.into(), fallback: None, from: None }
    }

    /// The template to send when the window is closed (or Meta says so, error 131047).
    #[must_use]
    pub fn or_template(mut self, template: Message) -> Self {
        self.fallback = Some(template);
        self
    }

    /// Send from a named number.
    #[must_use]
    pub fn from_number(mut self, name: impl Into<String>) -> Self {
        self.from = Some(name.into());
        self
    }
}

impl From<Message> for WabaMessage {
    fn from(message: Message) -> Self {
        Self::new(message)
    }
}

fn split_route(route: &str) -> (Option<&str>, &str) {
    match route.split_once(':') {
        Some((name, to)) if !name.is_empty() && !name.starts_with('+') && !name.chars().all(|c| c.is_ascii_digit()) => {
            (Some(name), to)
        }
        _ => (None, route),
    }
}

#[notification::channel(name = "waba")]
impl WhatsApp {
    async fn send(route: String, message: WabaMessage) -> ::laravel::Result<()> {
        let numbers = ::laravel::resolve::<Numbers>().await?;
        let (route_number, to) = split_route(&route);
        let client = match message.from.as_deref().or(route_number) {
            Some(name) => numbers.get(name)?,
            None => numbers.default_client()?,
        };
        let inbox = ::laravel::resolve::<Arc<Inbox>>().await.ok();

        let window_closed = inbox.as_ref().is_some_and(|inbox| !inbox.window_open(to));
        let mut chosen = match (&message.fallback, window_closed && !message.message.is_template()) {
            (Some(fallback), true) => fallback.clone(),
            _ => message.message.clone(),
        };
        let result = match client.send(to, chosen.clone()).await {
            Err(error)
                if error.api().is_some_and(crate::ApiError::is_outside_window)
                    && message.fallback.is_some()
                    && !chosen.is_template() =>
            {
                chosen = message.fallback.clone().expect("checked above");
                client.send(to, chosen.clone()).await
            }
            other => other,
        };
        let response = result?;
        if let Some(inbox) = inbox {
            inbox.record_outbound(to, &response, &chosen);
        }
        Ok(())
    }

    fn check(message: &WabaMessage) -> ::laravel::Result<()> {
        for message in std::iter::once(&message.message).chain(message.fallback.iter()) {
            message.validate().map_err(|error| ::laravel::abort_with(500, error.to_string()))?;
        }
        if message.fallback.as_ref().is_some_and(|fallback| !fallback.is_template()) {
            return Err(::laravel::abort_with(500, "the WhatsApp fallback must be a template"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(split_route("+15550001111"), (None, "+15550001111"));
        assert_eq!(split_route("support:+15550001111"), (Some("support"), "+15550001111"));
        assert_eq!(split_route("15550001111"), (None, "15550001111"));
    }
}
