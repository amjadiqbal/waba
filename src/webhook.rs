//! Receive webhooks: the subscription handshake, `X-Hub-Signature-256` checked over the **raw**
//! body before anything is parsed, and typed events.
//!
//! ```
//! use waba::webhook::{Event, Verifier};
//!
//! let verifier = Verifier::new("fake-verify-token", "fake-app-secret");
//! // GET: answer Meta's handshake.
//! let challenge = verifier.challenge("hub.mode=subscribe&hub.verify_token=fake-verify-token&hub.challenge=42").unwrap();
//! assert_eq!(challenge, "42");
//! // POST: pass the raw bytes and the signature header, never re-serialized JSON.
//! # let body = br#"{"object":"whatsapp_business_account","entry":[]}"#;
//! # let signature = waba::webhook::sign(body, "fake-app-secret");
//! let events = verifier.receive(body, Some(&signature)).unwrap();
//! for event in events {
//!     if let Event::Message(message) = event { println!("{} says {:?}", message.from, message.text()); }
//! }
//! ```

use hmac::{Hmac, KeyInit, Mac};
use serde_json::Value;
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::message::MediaKind;
use crate::secret::Secret;

/// The signature header Meta sends.
pub const SIGNATURE_HEADER: &str = "X-Hub-Signature-256";
/// The default body limit (Meta's notifications are far smaller).
pub const DEFAULT_MAX_BODY_BYTES: usize = 3 * 1024 * 1024;

/// Why a webhook request was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WebhookError {
    /// No app secret or verify token configured.
    #[error("webhook is not configured: {0}")]
    NotConfigured(&'static str),
    /// The handshake's verify token is wrong.
    #[error("verify token does not match")]
    VerifyTokenMismatch,
    /// Not a `subscribe` handshake with a challenge.
    #[error("not a subscription request")]
    NotSubscribe,
    /// No signature header.
    #[error("missing X-Hub-Signature-256")]
    MissingSignature,
    /// The signature does not match any configured app secret.
    #[error("signature does not match")]
    BadSignature,
    /// The body is over the limit.
    #[error("payload too large: {0} bytes")]
    PayloadTooLarge(usize),
    /// The body is not a WhatsApp notification.
    #[error("invalid payload: {0}")]
    InvalidPayload(String),
}

impl WebhookError {
    /// The HTTP status to answer with.
    pub fn status(&self) -> u16 {
        match self {
            Self::NotConfigured(_) => 500,
            Self::VerifyTokenMismatch => 403,
            Self::MissingSignature | Self::BadSignature => 401,
            Self::PayloadTooLarge(_) => 413,
            Self::NotSubscribe | Self::InvalidPayload(_) => 400,
        }
    }
}

/// Checks handshakes and signatures. Give it several app secrets while you rotate one.
#[derive(Debug, Clone)]
pub struct Verifier {
    verify_token: Secret,
    app_secrets: Vec<Secret>,
    max_body_bytes: usize,
}

impl Verifier {
    /// A verifier with one app secret.
    pub fn new(verify_token: impl Into<Secret>, app_secret: impl Into<Secret>) -> Self {
        Self {
            verify_token: verify_token.into(),
            app_secrets: vec![app_secret.into()],
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        }
    }

    /// Also accept signatures made with another secret (during rotation).
    #[must_use]
    pub fn also_accept(mut self, app_secret: impl Into<Secret>) -> Self {
        self.app_secrets.push(app_secret.into());
        self
    }

    /// The body limit.
    #[must_use]
    pub fn max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes;
        self
    }

    /// Answer the `GET` handshake: returns `hub.challenge` to echo back as plain text.
    pub fn challenge(&self, query: &str) -> Result<String, WebhookError> {
        if self.verify_token.is_empty() {
            return Err(WebhookError::NotConfigured("verify token"));
        }
        let (mut mode, mut token, mut challenge) = (None, None, None);
        for (key, value) in form_urlencoded::parse(query.trim_start_matches('?').as_bytes()) {
            match key.as_ref() {
                "hub.mode" => mode = Some(value.into_owned()),
                "hub.verify_token" => token = Some(value.into_owned()),
                "hub.challenge" => challenge = Some(value.into_owned()),
                _ => {}
            }
        }
        if mode.as_deref() != Some("subscribe") {
            return Err(WebhookError::NotSubscribe);
        }
        let token = token.unwrap_or_default();
        if !bool::from(token.as_bytes().ct_eq(self.verify_token.expose().as_bytes())) {
            return Err(WebhookError::VerifyTokenMismatch);
        }
        challenge.filter(|c| !c.is_empty()).ok_or(WebhookError::NotSubscribe)
    }

    /// Check the signature over the raw body.
    pub fn verify(&self, body: &[u8], signature: Option<&str>) -> Result<(), WebhookError> {
        let secrets: Vec<&Secret> = self.app_secrets.iter().filter(|secret| !secret.is_empty()).collect();
        if secrets.is_empty() {
            return Err(WebhookError::NotConfigured("app secret"));
        }
        if body.len() > self.max_body_bytes {
            return Err(WebhookError::PayloadTooLarge(body.len()));
        }
        let signature = signature.map(str::trim).filter(|s| !s.is_empty()).ok_or(WebhookError::MissingSignature)?;
        let hex = signature.strip_prefix("sha256=").ok_or(WebhookError::BadSignature)?;
        let expected = decode_hex(hex).ok_or(WebhookError::BadSignature)?;
        for secret in secrets {
            let mut mac =
                Hmac::<Sha256>::new_from_slice(secret.expose().as_bytes()).map_err(|_| WebhookError::BadSignature)?;
            mac.update(body);
            if mac.verify_slice(&expected).is_ok() {
                return Ok(());
            }
        }
        Err(WebhookError::BadSignature)
    }

    /// Verify, then parse into events.
    pub fn receive(&self, body: &[u8], signature: Option<&str>) -> Result<Vec<Event>, WebhookError> {
        self.verify(body, signature)?;
        parse(body)
    }
}

/// Sign a body as Meta does (`sha256=<hex>`); for tests and fakes.
pub fn sign(body: &[u8], app_secret: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(app_secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    let bytes = mac.finalize().into_bytes();
    let mut out = String::with_capacity(7 + bytes.len() * 2);
    out.push_str("sha256=");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() != 64 {
        return None;
    }
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect()
}

/// One thing that happened.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// A customer sent a message.
    Message(Inbound),
    /// A message you sent was sent, delivered, read or failed.
    Status(Status),
    /// Meta reported an error for the number.
    Error {
        /// The business number.
        phone_number_id: String,
        /// The error object.
        error: Value,
    },
    /// Any other field (template status, account updates, …), untouched.
    Other {
        /// The webhook field, such as `message_template_status_update`.
        field: String,
        /// The value.
        value: Value,
    },
}

impl Event {
    /// A key that identifies this event, for [`crate::dedupe`]. Meta re-delivers events.
    pub fn dedupe_key(&self) -> Option<String> {
        match self {
            Self::Message(message) => Some(format!("m:{}", message.id)),
            Self::Status(status) => Some(format!("s:{}:{}", status.id, status.status.as_str())),
            _ => None,
        }
    }

    /// The business phone number id the event belongs to.
    pub fn phone_number_id(&self) -> Option<&str> {
        match self {
            Self::Message(message) => Some(&message.phone_number_id),
            Self::Status(status) => Some(&status.phone_number_id),
            Self::Error { phone_number_id, .. } => Some(phone_number_id),
            Self::Other { .. } => None,
        }
    }
}

/// An inbound message.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Inbound {
    /// `wamid.…`
    pub id: String,
    /// The sender's WhatsApp id (their number without `+`).
    pub from: String,
    /// Unix seconds.
    pub timestamp: i64,
    /// The business number it was sent to.
    pub phone_number_id: String,
    /// That number as displayed.
    pub display_phone_number: String,
    /// The sender's profile name.
    pub profile_name: Option<String>,
    /// The message this one replies to.
    pub reply_to: Option<String>,
    /// What was sent.
    pub content: Content,
    /// The raw message object.
    pub raw: Value,
}

impl Inbound {
    /// The text of a text message, a button or list title, or a media caption.
    pub fn text(&self) -> Option<&str> {
        match &self.content {
            Content::Text { body } => Some(body),
            Content::ButtonReply { title, .. } | Content::ListReply { title, .. } => Some(title),
            Content::TemplateButton { text, .. } => Some(text),
            Content::Media { caption, .. } => caption.as_deref(),
            _ => None,
        }
    }

    /// The id of a tapped button or chosen row (or a template button's payload).
    pub fn reply_id(&self) -> Option<&str> {
        match &self.content {
            Content::ButtonReply { id, .. } | Content::ListReply { id, .. } => Some(id),
            Content::TemplateButton { payload, .. } => Some(payload),
            _ => None,
        }
    }
}

/// What an inbound message holds.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Content {
    /// Text.
    Text {
        /// The text.
        body: String,
    },
    /// Image, video, audio (including voice notes), document or sticker.
    Media {
        /// Which kind.
        kind: MediaKind,
        /// Download it with [`crate::media::Media::download`].
        id: String,
        /// The MIME type.
        mime_type: Option<String>,
        /// The caption.
        caption: Option<String>,
        /// The document's file name.
        filename: Option<String>,
    },
    /// A shared location.
    Location {
        /// Latitude.
        latitude: f64,
        /// Longitude.
        longitude: f64,
        /// Name.
        name: Option<String>,
        /// Address.
        address: Option<String>,
    },
    /// Shared contact cards (raw).
    Contacts(Value),
    /// A reaction; an empty emoji means it was removed.
    Reaction {
        /// The message reacted to.
        message_id: String,
        /// The emoji.
        emoji: String,
    },
    /// A reply button was tapped.
    ButtonReply {
        /// Your button id.
        id: String,
        /// Its title.
        title: String,
    },
    /// A list row was chosen.
    ListReply {
        /// Your row id.
        id: String,
        /// Its title.
        title: String,
        /// Its description.
        description: Option<String>,
    },
    /// A flow was completed.
    FlowReply {
        /// The flow's answer (decoded `response_json`).
        response: Value,
    },
    /// A template's quick-reply button was tapped.
    TemplateButton {
        /// The payload.
        payload: String,
        /// The label.
        text: String,
    },
    /// A cart sent from a catalog (raw).
    Order(Value),
    /// Anything else (`unsupported`, `system`, new types).
    Other {
        /// The type name.
        kind: String,
    },
}

/// A status of a message you sent.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Status {
    /// The message id from [`crate::SendResponse`].
    pub id: String,
    /// The customer.
    pub recipient_id: String,
    /// What happened.
    pub status: StatusKind,
    /// Unix seconds.
    pub timestamp: i64,
    /// The business number.
    pub phone_number_id: String,
    /// Errors, for `failed`.
    pub errors: Vec<Value>,
    /// The raw status object (pricing, conversation).
    pub raw: Value,
}

/// Message statuses.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StatusKind {
    /// Meta sent it.
    Sent,
    /// It reached the phone.
    Delivered,
    /// The customer read it.
    Read,
    /// It failed; see [`Status::errors`].
    Failed,
    /// Something new.
    Other(String),
}

impl StatusKind {
    fn from_str(value: &str) -> Self {
        match value {
            "sent" => Self::Sent,
            "delivered" => Self::Delivered,
            "read" => Self::Read,
            "failed" => Self::Failed,
            other => Self::Other(other.to_owned()),
        }
    }

    /// The API's name.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Sent => "sent",
            Self::Delivered => "delivered",
            Self::Read => "read",
            Self::Failed => "failed",
            Self::Other(other) => other,
        }
    }
}

fn s(value: &Value, pointer: &str) -> Option<String> {
    value.pointer(pointer).and_then(Value::as_str).map(str::to_owned)
}

fn ts(value: &Value) -> i64 {
    match value.get("timestamp") {
        Some(Value::String(text)) => text.parse().unwrap_or_default(),
        Some(Value::Number(number)) => number.as_i64().unwrap_or_default(),
        _ => 0,
    }
}

/// Parse a notification body without checking its signature. Prefer [`Verifier::receive`].
pub fn parse(body: &[u8]) -> Result<Vec<Event>, WebhookError> {
    let root: Value = serde_json::from_slice(body).map_err(|error| WebhookError::InvalidPayload(error.to_string()))?;
    if root.get("object").and_then(Value::as_str) != Some("whatsapp_business_account") {
        return Err(WebhookError::InvalidPayload("not a whatsapp_business_account notification".into()));
    }
    let mut events = Vec::new();
    for entry in root.get("entry").and_then(Value::as_array).into_iter().flatten() {
        for change in entry.get("changes").and_then(Value::as_array).into_iter().flatten() {
            let field = change.get("field").and_then(Value::as_str).unwrap_or_default();
            let value = change.get("value").cloned().unwrap_or(Value::Null);
            if field != "messages" {
                events.push(Event::Other { field: field.to_owned(), value });
                continue;
            }
            let phone_number_id = s(&value, "/metadata/phone_number_id").unwrap_or_default();
            let display = s(&value, "/metadata/display_phone_number").unwrap_or_default();
            let contacts = value.get("contacts").and_then(Value::as_array).cloned().unwrap_or_default();
            for message in value.get("messages").and_then(Value::as_array).into_iter().flatten() {
                let from = s(message, "/from").unwrap_or_default();
                let profile_name = contacts
                    .iter()
                    .find(|contact| contact.get("wa_id").and_then(Value::as_str) == Some(&from))
                    .or_else(|| contacts.first())
                    .and_then(|contact| s(contact, "/profile/name"));
                events.push(Event::Message(Inbound {
                    id: s(message, "/id").unwrap_or_default(),
                    timestamp: ts(message),
                    phone_number_id: phone_number_id.clone(),
                    display_phone_number: display.clone(),
                    profile_name,
                    reply_to: s(message, "/context/id"),
                    content: content(message),
                    from,
                    raw: message.clone(),
                }));
            }
            for status in value.get("statuses").and_then(Value::as_array).into_iter().flatten() {
                events.push(Event::Status(Status {
                    id: s(status, "/id").unwrap_or_default(),
                    recipient_id: s(status, "/recipient_id").unwrap_or_default(),
                    status: StatusKind::from_str(status.get("status").and_then(Value::as_str).unwrap_or_default()),
                    timestamp: ts(status),
                    phone_number_id: phone_number_id.clone(),
                    errors: status.get("errors").and_then(Value::as_array).cloned().unwrap_or_default(),
                    raw: status.clone(),
                }));
            }
            for error in value.get("errors").and_then(Value::as_array).into_iter().flatten() {
                events.push(Event::Error { phone_number_id: phone_number_id.clone(), error: error.clone() });
            }
        }
    }
    Ok(events)
}

fn content(message: &Value) -> Content {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or_default();
    let media = |media: MediaKind| {
        let object = &message[kind];
        Content::Media {
            kind: media,
            id: s(object, "/id").unwrap_or_default(),
            mime_type: s(object, "/mime_type"),
            caption: s(object, "/caption"),
            filename: s(object, "/filename"),
        }
    };
    match kind {
        "text" => Content::Text { body: s(message, "/text/body").unwrap_or_default() },
        "image" => media(MediaKind::Image),
        "video" => media(MediaKind::Video),
        "audio" => media(MediaKind::Audio),
        "document" => media(MediaKind::Document),
        "sticker" => media(MediaKind::Sticker),
        "location" => Content::Location {
            latitude: message.pointer("/location/latitude").and_then(Value::as_f64).unwrap_or_default(),
            longitude: message.pointer("/location/longitude").and_then(Value::as_f64).unwrap_or_default(),
            name: s(message, "/location/name"),
            address: s(message, "/location/address"),
        },
        "contacts" => Content::Contacts(message["contacts"].clone()),
        "reaction" => Content::Reaction {
            message_id: s(message, "/reaction/message_id").unwrap_or_default(),
            emoji: s(message, "/reaction/emoji").unwrap_or_default(),
        },
        "button" => Content::TemplateButton {
            payload: s(message, "/button/payload").unwrap_or_default(),
            text: s(message, "/button/text").unwrap_or_default(),
        },
        "order" => Content::Order(message["order"].clone()),
        "interactive" => match message.pointer("/interactive/type").and_then(Value::as_str) {
            Some("button_reply") => Content::ButtonReply {
                id: s(message, "/interactive/button_reply/id").unwrap_or_default(),
                title: s(message, "/interactive/button_reply/title").unwrap_or_default(),
            },
            Some("list_reply") => Content::ListReply {
                id: s(message, "/interactive/list_reply/id").unwrap_or_default(),
                title: s(message, "/interactive/list_reply/title").unwrap_or_default(),
                description: s(message, "/interactive/list_reply/description"),
            },
            Some("nfm_reply") => Content::FlowReply {
                response: s(message, "/interactive/nfm_reply/response_json")
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or(Value::Null),
            },
            other => Content::Other { kind: format!("interactive/{}", other.unwrap_or_default()) },
        },
        other => Content::Other { kind: other.to_owned() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "fake-app-secret";

    #[test]
    fn signature_checks() {
        let verifier = Verifier::new("t", SECRET);
        let body = br#"{"object":"whatsapp_business_account","entry":[]}"#;
        assert!(verifier.verify(body, Some(&sign(body, SECRET))).is_ok());
        assert_eq!(verifier.verify(body, None), Err(WebhookError::MissingSignature));
        assert_eq!(verifier.verify(body, Some(&sign(body, "other"))), Err(WebhookError::BadSignature));
        assert_eq!(verifier.verify(body, Some("sha256=zz")), Err(WebhookError::BadSignature));
        // A single changed byte (re-serialized JSON) fails.
        let changed = br#"{"object": "whatsapp_business_account","entry":[]}"#;
        assert_eq!(verifier.verify(changed, Some(&sign(body, SECRET))), Err(WebhookError::BadSignature));
    }

    #[test]
    fn rotation_accepts_both_secrets() {
        let verifier = Verifier::new("t", "new-fake-secret").also_accept(SECRET);
        let body = b"{}";
        assert!(verifier.verify(body, Some(&sign(body, SECRET))).is_ok());
        assert!(verifier.verify(body, Some(&sign(body, "new-fake-secret"))).is_ok());
    }

    #[test]
    fn handshake() {
        let verifier = Verifier::new("fake-verify", SECRET);
        assert_eq!(
            verifier.challenge("hub.mode=subscribe&hub.verify_token=fake-verify&hub.challenge=abc").unwrap(),
            "abc"
        );
        assert_eq!(
            verifier.challenge("hub.mode=subscribe&hub.verify_token=no&hub.challenge=abc"),
            Err(WebhookError::VerifyTokenMismatch)
        );
        assert_eq!(verifier.challenge("hub.mode=unsubscribe"), Err(WebhookError::NotSubscribe));
        assert_eq!(Verifier::new("", SECRET).challenge(""), Err(WebhookError::NotConfigured("verify token")));
    }

    #[test]
    fn size_limit() {
        let verifier = Verifier::new("t", SECRET).max_body_bytes(4);
        assert_eq!(verifier.verify(b"12345", Some("x")), Err(WebhookError::PayloadTooLarge(5)));
    }
}
