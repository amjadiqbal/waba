//! A fake client for your tests: nothing reaches Meta, every request is recorded.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")] async fn main() -> waba::Result<()> {
//! use waba::fake::Fake;
//!
//! let fake = Fake::new();
//! let client = fake.client();
//! client.send("+15550001111", "Hello").await?;
//!
//! fake.assert_sent_to("15550001111");
//! assert_eq!(fake.sent()[0].text(), Some("Hello"));
//!
//! // Make the next call fail like Meta would:
//! fake.fail_next(waba::ApiError::new(131_047, "Re-engagement message"));
//! assert!(client.send("+15550001111", "late").await.unwrap_err().api().unwrap().is_outside_window());
//! # Ok(()) }
//! ```

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use serde_json::{Value, json};

use crate::client::{Body, BoxFuture, Client, Method, Request, Response, Transport};
use crate::error::{ApiError, Result};
use crate::retry::RetryPolicy;
use crate::secret::Secret;

/// A recorded request.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Recorded {
    /// `GET`, `POST` or `DELETE`.
    pub method: &'static str,
    /// The path after the version (or the full URL for media downloads).
    pub path: String,
    /// The JSON body, or `Null`.
    pub body: Value,
}

impl Recorded {
    /// The recipient, for sends.
    pub fn to(&self) -> Option<&str> {
        self.body.get("to").and_then(Value::as_str)
    }

    /// The message type, for sends.
    pub fn kind(&self) -> Option<&str> {
        self.body.get("type").and_then(Value::as_str)
    }

    /// The text body, for text sends.
    pub fn text(&self) -> Option<&str> {
        self.body.pointer("/text/body").and_then(Value::as_str)
    }

    /// The template name, for template sends.
    pub fn template(&self) -> Option<&str> {
        self.body.pointer("/template/name").and_then(Value::as_str)
    }

    fn is_send(&self) -> bool {
        self.method == "POST"
            && (self.path.ends_with("/messages") || self.path.ends_with("/marketing_messages"))
            && self.body.get("to").is_some()
    }
}

#[derive(Default)]
struct State {
    recorded: Vec<Recorded>,
    queued: VecDeque<Response>,
    counter: u64,
}

struct FakeTransport {
    state: Arc<Mutex<State>>,
    prefix: String,
}

impl Transport for FakeTransport {
    fn execute<'a>(&'a self, request: Request, _token: &'a Secret) -> BoxFuture<'a, Result<Response>> {
        Box::pin(async move {
            let path = request.url.strip_prefix(&self.prefix).unwrap_or(&request.url).to_owned();
            let body = match &request.body {
                Body::Json(value) => value.clone(),
                Body::Upload { mime, filename, file } => {
                    json!({ "upload": { "mime": mime, "filename": filename, "bytes": file.len() } })
                }
                Body::Form { fields, file } => {
                    let mut map: serde_json::Map<String, Value> =
                        fields.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
                    if let Some((field, bytes, mime, filename)) = file {
                        map.insert(field.clone(), json!({ "mime": mime, "filename": filename, "bytes": bytes.len() }));
                    }
                    Value::Object(map)
                }
                Body::None => Value::Null,
            };
            let method = match request.method {
                Method::Get => "GET",
                Method::Post => "POST",
                Method::Delete => "DELETE",
            };
            let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let recorded = Recorded { method, path, body };
            let is_send = recorded.is_send();
            let to = recorded.to().map(str::to_owned);
            state.recorded.push(recorded);
            if let Some(response) = state.queued.pop_front() {
                return Ok(response);
            }
            state.counter += 1;
            let answer = if is_send {
                json!({
                    "messaging_product": "whatsapp",
                    "contacts": [{ "input": to, "wa_id": to }],
                    "messages": [{ "id": format!("wamid.FAKE{:06}", state.counter), "message_status": "accepted" }],
                })
            } else {
                json!({ "success": true, "id": format!("FAKE{:06}", state.counter) })
            };
            Ok(Response { status: 200, retry_after: None, body: Bytes::from(answer.to_string()) })
        })
    }
}

/// A fake. Clones share the same record.
#[derive(Clone)]
pub struct Fake {
    state: Arc<Mutex<State>>,
    phone_number_id: String,
}

impl Default for Fake {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fake").field("phone_number_id", &self.phone_number_id).finish_non_exhaustive()
    }
}

const PREFIX: &str = "https://fake.invalid/v0";

impl Fake {
    /// A fake for phone number id `100000000000001`.
    pub fn new() -> Self {
        Self::for_number("100000000000001")
    }

    /// A fake for another phone number id.
    pub fn for_number(phone_number_id: impl Into<String>) -> Self {
        Self { state: Arc::default(), phone_number_id: phone_number_id.into() }
    }

    /// A client that talks to this fake (no retries, business account `200000000000001`).
    pub fn client(&self) -> Client {
        Client::builder("fake-test-token-not-real", self.phone_number_id.clone())
            .business_account_id("200000000000001")
            .base_url("https://fake.invalid")
            .graph_version("v0")
            .retry(RetryPolicy::NONE)
            .build_with(Arc::new(FakeTransport { state: self.state.clone(), prefix: format!("{PREFIX}/") }))
            .expect("fake settings are complete")
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Answer the next request with this JSON (HTTP 200).
    pub fn respond_with(&self, json: Value) {
        self.lock().queued.push_back(Response { status: 200, retry_after: None, body: Bytes::from(json.to_string()) });
    }

    /// Answer the next request with raw bytes (for media downloads).
    pub fn respond_with_bytes(&self, bytes: impl Into<Bytes>) {
        self.lock().queued.push_back(Response { status: 200, retry_after: None, body: bytes.into() });
    }

    /// Fail the next request with this API error.
    pub fn fail_next(&self, error: ApiError) {
        let status = if error.http_status == 0 { 400 } else { error.http_status };
        let body = json!({ "error": { "message": error.message, "code": error.code, "error_subcode": error.error_subcode, "type": "OAuthException" } });
        self.lock().queued.push_back(Response {
            status,
            retry_after: error.retry_after,
            body: Bytes::from(body.to_string()),
        });
    }

    /// Every request, in order.
    pub fn requests(&self) -> Vec<Recorded> {
        self.lock().recorded.clone()
    }

    /// Only the message sends.
    pub fn sent(&self) -> Vec<Recorded> {
        self.lock().recorded.iter().filter(|recorded| recorded.is_send()).cloned().collect()
    }

    /// Forget everything recorded and queued.
    pub fn reset(&self) {
        let mut state = self.lock();
        state.recorded.clear();
        state.queued.clear();
    }

    /// Panic unless a message went to `to` (digits, `+` optional).
    #[track_caller]
    pub fn assert_sent_to(&self, to: &str) {
        let to = to.trim_start_matches('+');
        let sent = self.sent();
        assert!(
            sent.iter().any(|recorded| recorded.to() == Some(to)),
            "expected a WhatsApp message to {to}; sent to: {:?}",
            sent.iter().filter_map(Recorded::to).collect::<Vec<_>>()
        );
    }

    /// Panic unless exactly `count` messages were sent.
    #[track_caller]
    pub fn assert_sent_count(&self, count: usize) {
        let sent = self.sent().len();
        assert_eq!(sent, count, "expected {count} WhatsApp messages, {sent} were sent");
    }

    /// Panic if anything was sent.
    #[track_caller]
    pub fn assert_nothing_sent(&self) {
        self.assert_sent_count(0);
    }
}
