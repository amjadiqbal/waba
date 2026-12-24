//! The WhatsApp Calling API (feature `calling`): business-initiated and user-initiated voice
//! calls over WebRTC. You bring the media side (SDP offer and answer); this module makes the
//! signalling calls and settings changes. Call events arrive in the `calls` webhook field
//! ([`crate::webhook::Event::Other`] with `field == "calls"`).
//!
//! ```no_run
//! # async fn run(client: waba::Client, sdp_offer: String) -> waba::Result<()> {
//! let calls = client.calls();
//! let call_id = calls.connect("15550001111", &sdp_offer).await?;
//! calls.terminate(&call_id).await?;
//! # Ok(()) }
//! ```
//!
//! Business-initiated calls need the customer's call permission first; check Meta's Calling
//! API availability for your number's country.

use serde_json::{Value, json};

use crate::client::Client;
use crate::error::{Error, Result};

/// Calling API calls. See the [module docs](self).
#[derive(Debug, Clone, Copy)]
pub struct Calls<'a> {
    client: &'a Client,
}

impl<'a> Calls<'a> {
    pub(crate) fn new(client: &'a Client) -> Self {
        Self { client }
    }

    async fn action(&self, body: Value) -> Result<Value> {
        let mut body = body;
        body["messaging_product"] = json!("whatsapp");
        self.client.post(&self.client.node_path("calls"), body).await
    }

    /// Call a customer with your SDP offer; returns the call id.
    pub async fn connect(&self, to: &str, sdp_offer: &str) -> Result<String> {
        let to = crate::client::normalize_recipient(to)?;
        let value = self
            .action(json!({ "to": to, "action": "connect", "session": { "sdp_type": "offer", "sdp": sdp_offer } }))
            .await?;
        value
            .pointer("/calls/0/id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Decode("no call id in the answer".into()))
    }

    /// Pre-accept an incoming call with your SDP answer (starts media setup early).
    pub async fn pre_accept(&self, call_id: &str, sdp_answer: &str) -> Result<()> {
        let session = json!({ "sdp_type": "answer", "sdp": sdp_answer });
        self.action(json!({ "call_id": call_id, "action": "pre_accept", "session": session })).await.map(drop)
    }

    /// Accept an incoming call with your SDP answer.
    pub async fn accept(&self, call_id: &str, sdp_answer: &str) -> Result<()> {
        let session = json!({ "sdp_type": "answer", "sdp": sdp_answer });
        self.action(json!({ "call_id": call_id, "action": "accept", "session": session })).await.map(drop)
    }

    /// Reject an incoming call.
    pub async fn reject(&self, call_id: &str) -> Result<()> {
        self.action(json!({ "call_id": call_id, "action": "reject" })).await.map(drop)
    }

    /// Hang up.
    pub async fn terminate(&self, call_id: &str) -> Result<()> {
        self.action(json!({ "call_id": call_id, "action": "terminate" })).await.map(drop)
    }

    /// The number's settings, calling included.
    pub async fn settings(&self) -> Result<Value> {
        self.client.get(&self.client.node_path("settings")).await
    }

    /// Change calling settings: `{"status": "ENABLED", "call_icon_visibility": "DEFAULT", ...}`.
    pub async fn set_settings(&self, calling: Value) -> Result<()> {
        self.client.post(&self.client.node_path("settings"), json!({ "calling": calling })).await.map(drop)
    }

    /// Turn calling on or off.
    pub async fn enable(&self, enabled: bool) -> Result<()> {
        self.set_settings(json!({ "status": if enabled { "ENABLED" } else { "DISABLED" } })).await
    }
}
