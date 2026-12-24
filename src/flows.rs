//! WhatsApp Flows: manage flows, build Flow JSON, and run a flow data endpoint.
//!
//! **Management** ([`Client::flows`]): create, upload JSON, publish, deprecate, delete, and
//! upload the endpoint's public key.
//!
//! **Flow JSON** ([`FlowJson`]): a typed builder for screens and components.
//!
//! **Endpoint** (feature `flows`): Meta encrypts each request to your data endpoint with your
//! RSA key (RSA-OAEP, SHA-256) and AES-128-GCM. [`FlowEndpoint`] decrypts it, answers `ping`
//! health checks and error notifications for you, and encrypts your answer with the inverted IV.
//!
//! ```ignore
//! use waba::flows::{FlowEndpoint, FlowRequest, Reply};
//!
//! let endpoint = FlowEndpoint::from_pem(&std::fs::read_to_string("flows-private.pem")?)?;
//! // POST body from Meta, after checking X-Hub-Signature-256 with your app secret:
//! let answer = endpoint.handle(body, |request: FlowRequest| async move {
//!     match request.action.as_str() {
//!         "INIT" => Ok(Reply::screen("DELIVERY", serde_json::json!({ "slots": ["10-12", "2-4"] }))),
//!         _ => Ok(Reply::close(&request.flow_token, serde_json::json!({ "ok": true }))),
//!     }
//! }).await;
//! // respond with answer.status and answer.body (text/plain)
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{Body, Client, Method};
use crate::error::{Error, Result};

/// A flow as Meta reports it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct FlowInfo {
    /// Its id.
    pub id: String,
    /// Its name.
    #[serde(default)]
    pub name: String,
    /// `DRAFT`, `PUBLISHED`, `DEPRECATED`, `BLOCKED`, `THROTTLED`.
    #[serde(default)]
    pub status: String,
    /// Categories such as `SIGN_UP`, `APPOINTMENT_BOOKING`, `LEAD_GENERATION`, `OTHER`.
    #[serde(default)]
    pub categories: Vec<String>,
    /// Problems with its JSON.
    #[serde(default)]
    pub validation_errors: Vec<Value>,
}

/// Flows management. See the [module docs](self).
#[derive(Debug, Clone, Copy)]
pub struct Flows<'a> {
    client: &'a Client,
}

impl<'a> Flows<'a> {
    pub(crate) fn new(client: &'a Client) -> Self {
        Self { client }
    }

    /// Create a flow; with `json`, its Flow JSON too. Returns the id and any validation errors.
    pub async fn create(
        &self,
        name: &str,
        categories: &[&str],
        json: Option<&FlowJson>,
        publish: bool,
    ) -> Result<FlowInfo> {
        if categories.is_empty() {
            return Err(Error::Invalid("a flow needs at least one category".into()));
        }
        let mut body = json!({ "name": name, "categories": categories });
        if let Some(flow) = json {
            flow.validate()?;
            body["flow_json"] = json!(flow.to_string());
            body["publish"] = json!(publish);
        }
        let value = self.client.post(&self.client.waba_path("flows")?, body).await?;
        let mut info: FlowInfo = serde_json::from_value(value).map_err(|e| Error::Decode(e.to_string()))?;
        info.name = name.to_owned();
        Ok(info)
    }

    /// A flow's details.
    pub async fn get(&self, flow_id: &str) -> Result<FlowInfo> {
        let value = self.client.get(&format!("{flow_id}?fields=id,name,status,categories,validation_errors")).await?;
        serde_json::from_value(value).map_err(|e| Error::Decode(e.to_string()))
    }

    /// Every flow on the business account.
    pub async fn list(&self) -> Result<Vec<FlowInfo>> {
        let mut out = Vec::new();
        let mut next = Some(self.client.waba_path("flows")?);
        while let Some(path) = next {
            let page = self.client.get(&path).await?;
            let mut items: Vec<FlowInfo> = serde_json::from_value(page.get("data").cloned().unwrap_or(json!([])))
                .map_err(|e| Error::Decode(e.to_string()))?;
            out.append(&mut items);
            next = page.pointer("/paging/next").and_then(Value::as_str).map(str::to_owned);
        }
        Ok(out)
    }

    /// Replace a draft flow's JSON; returns Meta's validation errors (empty when valid).
    pub async fn upload_json(&self, flow_id: &str, flow: &FlowJson) -> Result<Vec<Value>> {
        flow.validate()?;
        let body = Body::Form {
            fields: vec![("name".into(), "flow.json".into()), ("asset_type".into(), "FLOW_JSON".into())],
            file: Some((
                "file".into(),
                flow.to_string().into_bytes().into(),
                "application/json".into(),
                "flow.json".into(),
            )),
        };
        let value = self.client.json(Method::Post, &format!("{flow_id}/assets"), body).await?;
        Ok(value.get("validation_errors").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// Set the data endpoint URL of a flow.
    pub async fn set_endpoint(&self, flow_id: &str, endpoint_uri: &str) -> Result<()> {
        self.client.post(flow_id, json!({ "endpoint_uri": endpoint_uri })).await.map(|_| ())
    }

    /// Publish (cannot be edited afterwards).
    pub async fn publish(&self, flow_id: &str) -> Result<()> {
        self.client.post(&format!("{flow_id}/publish"), json!({})).await.map(|_| ())
    }

    /// Deprecate a published flow.
    pub async fn deprecate(&self, flow_id: &str) -> Result<()> {
        self.client.post(&format!("{flow_id}/deprecate"), json!({})).await.map(|_| ())
    }

    /// Delete a draft.
    pub async fn delete(&self, flow_id: &str) -> Result<()> {
        self.client.delete(flow_id).await.map(|_| ())
    }

    /// Upload the data endpoint's public key (PEM, RSA 2048) for this number. Upload it again
    /// after re-registering the number.
    pub async fn set_public_key(&self, public_key_pem: &str) -> Result<()> {
        let body = Body::Form { fields: vec![("business_public_key".into(), public_key_pem.to_owned())], file: None };
        self.client.json(Method::Post, &self.client.node_path("whatsapp_business_encryption"), body).await.map(|_| ())
    }

    /// The uploaded public key and its signature status (`VALID` or `MISMATCH`).
    pub async fn public_key(&self) -> Result<Value> {
        let value = self.client.get(&self.client.node_path("whatsapp_business_encryption")).await?;
        Ok(value.pointer("/data/0").cloned().unwrap_or(Value::Null))
    }
}

/// Flow JSON: screens of components. Serialize with `to_string()`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlowJson {
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_api_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    routing_model: Option<Value>,
    screens: Vec<Screen>,
}

impl std::fmt::Display for FlowJson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&serde_json::to_string(self).unwrap_or_default())
    }
}

impl FlowJson {
    /// Flow JSON version `version`, such as `"7.2"`.
    pub fn new(version: &str) -> Self {
        Self { version: version.into(), data_api_version: None, routing_model: None, screens: Vec::new() }
    }

    /// The flow uses a data endpoint (`data_api_version` "3.0") with this routing model
    /// (`{"SCREEN_A": ["SCREEN_B"], "SCREEN_B": []}`).
    pub fn with_endpoint(mut self, routing_model: Value) -> Self {
        self.data_api_version = Some("3.0".into());
        self.routing_model = Some(routing_model);
        self
    }

    /// Add a screen.
    pub fn screen(mut self, screen: Screen) -> Self {
        self.screens.push(screen);
        self
    }

    /// Check what Meta would refuse: no screens, duplicate or badly formed ids, no terminal screen.
    pub fn validate(&self) -> Result<()> {
        if self.screens.is_empty() {
            return Err(Error::Invalid("a flow needs at least one screen".into()));
        }
        let mut seen = std::collections::HashSet::new();
        for screen in &self.screens {
            if screen.id.is_empty()
                || !screen.id.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())
            {
                return Err(Error::Invalid(format!("screen id `{}` must be UPPER_SNAKE_CASE", screen.id)));
            }
            if screen.id == "SUCCESS" {
                return Err(Error::Invalid("`SUCCESS` is reserved".into()));
            }
            if !seen.insert(&screen.id) {
                return Err(Error::Invalid(format!("screen id `{}` is used twice", screen.id)));
            }
        }
        if !self.screens.iter().any(|s| s.terminal) {
            return Err(Error::Invalid("one screen must be terminal".into()));
        }
        Ok(())
    }
}

/// One screen.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Screen {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    terminal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    layout: Value,
}

impl Screen {
    /// A screen with this id (UPPER_SNAKE_CASE) and title, laid out top to bottom.
    pub fn new(id: &str, title: &str, children: impl IntoIterator<Item = Component>) -> Self {
        let children: Vec<Value> = children.into_iter().map(|c| c.0).collect();
        Self {
            id: id.into(),
            title: title.into(),
            terminal: false,
            data: None,
            layout: json!({ "type": "SingleColumnLayout", "children": children }),
        }
    }

    /// The last screen of the flow.
    #[must_use]
    pub fn terminal(mut self) -> Self {
        self.terminal = true;
        self
    }

    /// Data the screen expects (from the endpoint or the previous screen), as a JSON-schema-like
    /// map: `{"slots": {"type": "array", "items": {"type": "string"}, "__example__": []}}`.
    #[must_use]
    pub fn data(mut self, schema: Value) -> Self {
        self.data = Some(schema);
        self
    }
}

/// A component (raw JSON inside, so new components need no crate update).
#[derive(Debug, Clone, PartialEq)]
pub struct Component(pub Value);

/// What a footer button or other action does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Go to another screen with this payload.
    Navigate(String, Value),
    /// Finish the flow and send this payload to the chat.
    Complete(Value),
    /// Call your data endpoint with this payload.
    DataExchange(Value),
}

impl Action {
    fn to_json(&self) -> Value {
        match self {
            Self::Navigate(screen, payload) => {
                json!({ "name": "navigate", "next": { "type": "screen", "name": screen }, "payload": payload })
            }
            Self::Complete(payload) => json!({ "name": "complete", "payload": payload }),
            Self::DataExchange(payload) => json!({ "name": "data_exchange", "payload": payload }),
        }
    }
}

impl Component {
    /// A large heading.
    pub fn heading(text: &str) -> Self {
        Self(json!({ "type": "TextHeading", "text": text }))
    }
    /// A sub-heading.
    pub fn subheading(text: &str) -> Self {
        Self(json!({ "type": "TextSubheading", "text": text }))
    }
    /// Body text.
    pub fn body(text: &str) -> Self {
        Self(json!({ "type": "TextBody", "text": text }))
    }
    /// Small text.
    pub fn caption(text: &str) -> Self {
        Self(json!({ "type": "TextCaption", "text": text }))
    }
    /// A one-line input; `input_type` such as `text`, `number`, `email`, `phone`.
    pub fn input(name: &str, label: &str, input_type: &str, required: bool) -> Self {
        Self(
            json!({ "type": "TextInput", "name": name, "label": label, "input-type": input_type, "required": required }),
        )
    }
    /// A multi-line input.
    pub fn text_area(name: &str, label: &str, required: bool) -> Self {
        Self(json!({ "type": "TextArea", "name": name, "label": label, "required": required }))
    }
    /// A dropdown of `(id, title)`; `options` may be a `${data.x}` reference with `from_data`.
    pub fn dropdown(name: &str, label: &str, options: &[(&str, &str)], required: bool) -> Self {
        Self(
            json!({ "type": "Dropdown", "name": name, "label": label, "required": required, "data-source": choices(options) }),
        )
    }
    /// Radio buttons of `(id, title)`.
    pub fn radio(name: &str, label: &str, options: &[(&str, &str)], required: bool) -> Self {
        Self(
            json!({ "type": "RadioButtonsGroup", "name": name, "label": label, "required": required, "data-source": choices(options) }),
        )
    }
    /// Checkboxes of `(id, title)`.
    pub fn checkboxes(name: &str, label: &str, options: &[(&str, &str)], required: bool) -> Self {
        Self(
            json!({ "type": "CheckboxGroup", "name": name, "label": label, "required": required, "data-source": choices(options) }),
        )
    }
    /// A date picker.
    pub fn date(name: &str, label: &str, required: bool) -> Self {
        Self(json!({ "type": "DatePicker", "name": name, "label": label, "required": required }))
    }
    /// An opt-in checkbox.
    pub fn opt_in(name: &str, label: &str, required: bool) -> Self {
        Self(json!({ "type": "OptIn", "name": name, "label": label, "required": required }))
    }
    /// The footer button.
    pub fn footer(label: &str, action: &Action) -> Self {
        Self(json!({ "type": "Footer", "label": label, "on-click-action": action.to_json() }))
    }
    /// A form wrapping inputs (older Flow JSON versions need it).
    pub fn form(name: &str, children: impl IntoIterator<Item = Component>) -> Self {
        let children: Vec<Value> = children.into_iter().map(|c| c.0).collect();
        Self(json!({ "type": "Form", "name": name, "children": children }))
    }
}

fn choices(options: &[(&str, &str)]) -> Value {
    Value::Array(options.iter().map(|(id, title)| json!({ "id": id, "title": title })).collect())
}

#[cfg(feature = "flows")]
pub use self::endpoint::{Answer, FlowEndpoint, FlowRequest, Reply, generate_keypair};

#[cfg(feature = "flows")]
mod endpoint {
    use std::future::Future;

    use aes_gcm::aead::consts::U16;
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::aes::Aes128;
    use aws_lc_rs::encoding::AsDer;
    use aws_lc_rs::rsa::{KeySize, OAEP_SHA256_MGF1SHA256, OaepPrivateDecryptingKey, PrivateDecryptingKey};
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as B64;
    use serde::Deserialize;
    use serde_json::{Value, json};

    use crate::error::{Error, Result};

    type Cipher = aes_gcm::AesGcm<Aes128, U16>;

    /// A decrypted request to your data endpoint.
    #[derive(Debug, Clone, PartialEq, Deserialize)]
    #[non_exhaustive]
    pub struct FlowRequest {
        /// `"3.0"`.
        #[serde(default)]
        pub version: String,
        /// `INIT`, `BACK` or `data_exchange` (`ping` is answered for you).
        pub action: String,
        /// The screen that called.
        #[serde(default)]
        pub screen: Option<String>,
        /// The screen's payload.
        #[serde(default)]
        pub data: Value,
        /// The token you set when sending the flow.
        #[serde(default)]
        pub flow_token: String,
    }

    /// Your answer.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Reply(Value);

    impl Reply {
        /// Show `screen` with `data`.
        pub fn screen(screen: &str, data: Value) -> Self {
            Self(json!({ "screen": screen, "data": data }))
        }

        /// Close the flow; `params` reach your webhook in the flow reply.
        pub fn close(flow_token: &str, mut params: Value) -> Self {
            if let Some(map) = params.as_object_mut() {
                map.insert("flow_token".into(), json!(flow_token));
            }
            Self(json!({ "screen": "SUCCESS", "data": { "extension_message_response": { "params": params } } }))
        }

        /// Show an error message on the current screen.
        pub fn error(screen: &str, message: &str) -> Self {
            Self(json!({ "screen": screen, "data": { "error_message": message } }))
        }

        /// Any answer.
        pub fn raw(value: Value) -> Self {
            Self(value)
        }
    }

    /// What to send back to Meta: the status and the body (text/plain).
    #[derive(Debug, Clone, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct Answer {
        /// 200; 421 when the request could not be decrypted (Meta then refreshes the key); 400
        /// for a malformed request; 500 when your handler failed.
        pub status: u16,
        /// Base64 of the encrypted answer (empty on errors).
        pub body: String,
    }

    #[derive(Deserialize)]
    struct Envelope {
        encrypted_flow_data: String,
        encrypted_aes_key: String,
        initial_vector: String,
    }

    /// Decrypts and answers data endpoint requests with your private key.
    pub struct FlowEndpoint {
        key: OaepPrivateDecryptingKey,
    }

    impl std::fmt::Debug for FlowEndpoint {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("FlowEndpoint { key: <redacted> }")
        }
    }

    fn pem_body(pem: &str, label: &str) -> Option<Vec<u8>> {
        let begin = format!("-----BEGIN {label}-----");
        let end = format!("-----END {label}-----");
        let start = pem.find(&begin)? + begin.len();
        let stop = pem[start..].find(&end)? + start;
        let text: String = pem[start..stop].chars().filter(|c| !c.is_whitespace()).collect();
        B64.decode(text).ok()
    }

    fn pem(label: &str, der: &[u8]) -> String {
        let text = B64.encode(der);
        let lines: Vec<&str> = text.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
        format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
    }

    /// A new RSA-2048 key pair as `(private PKCS#8 PEM, public PEM)`. Keep the private one
    /// secret; upload the public one with [`super::Flows::set_public_key`].
    pub fn generate_keypair() -> Result<(String, String)> {
        let key = PrivateDecryptingKey::generate(KeySize::Rsa2048)
            .map_err(|_| Error::Invalid("RSA key generation failed".into()))?;
        let private = key.as_der().map_err(|_| Error::Invalid("could not encode the key".into()))?;
        let public = key.public_key().as_der().map_err(|_| Error::Invalid("could not encode the key".into()))?;
        Ok((pem("PRIVATE KEY", private.as_ref()), pem("PUBLIC KEY", public.as_ref())))
    }

    impl FlowEndpoint {
        /// From a PKCS#8 private key (`-----BEGIN PRIVATE KEY-----`). Encrypted PEMs are not
        /// read: decrypt it first (`openssl pkcs8 -topk8 -nocrypt`).
        pub fn from_pem(pem: &str) -> Result<Self> {
            let der = pem_body(pem, "PRIVATE KEY")
                .ok_or_else(|| Error::Invalid("expected an unencrypted PKCS#8 `BEGIN PRIVATE KEY` PEM".into()))?;
            Self::from_pkcs8_der(&der)
        }

        /// From PKCS#8 DER bytes.
        pub fn from_pkcs8_der(der: &[u8]) -> Result<Self> {
            let key =
                PrivateDecryptingKey::from_pkcs8(der).map_err(|_| Error::Invalid("not an RSA PKCS#8 key".into()))?;
            let key = OaepPrivateDecryptingKey::new(key).map_err(|_| Error::Invalid("unusable RSA key".into()))?;
            Ok(Self { key })
        }

        /// Decrypt a request body; also returns the AES key and IV to encrypt the answer.
        pub fn decrypt(&self, body: &[u8]) -> Result<(Value, [u8; 16], [u8; 16])> {
            let envelope: Envelope =
                serde_json::from_slice(body).map_err(|e| Error::Invalid(format!("flow request: {e}")))?;
            let decode =
                |s: &str| B64.decode(s.trim()).map_err(|_| Error::Invalid("flow request is not base64".into()));
            let wrapped = decode(&envelope.encrypted_aes_key)?;
            let mut out = vec![0u8; self.key.key_size_bytes()];
            let aes = self
                .key
                .decrypt(&OAEP_SHA256_MGF1SHA256, &wrapped, &mut out, None)
                .map_err(|_| Error::Invalid("could not decrypt the AES key".into()))?;
            let key: [u8; 16] = aes.try_into().map_err(|_| Error::Invalid("the AES key is not 128 bits".into()))?;
            let iv: [u8; 16] = decode(&envelope.initial_vector)?
                .try_into()
                .map_err(|_| Error::Invalid("the IV is not 16 bytes".into()))?;
            let cipher = Cipher::new(&key.into());
            let plain = cipher
                .decrypt(&iv.into(), decode(&envelope.encrypted_flow_data)?.as_slice())
                .map_err(|_| Error::Invalid("could not decrypt the flow data".into()))?;
            let value = serde_json::from_slice(&plain).map_err(|e| Error::Invalid(format!("flow data: {e}")))?;
            Ok((value, key, iv))
        }

        /// Encrypt an answer with the request's key and the inverted IV; base64.
        pub fn encrypt(answer: &Value, key: &[u8; 16], iv: &[u8; 16]) -> String {
            let flipped: [u8; 16] = iv.map(|b| !b);
            let cipher = Cipher::new(&(*key).into());
            let sealed = cipher.encrypt(&flipped.into(), answer.to_string().as_bytes()).unwrap_or_default();
            B64.encode(sealed)
        }

        /// Handle one request: decrypt, answer `ping` and error notifications, call `handler`
        /// for the rest, and encrypt its answer.
        pub async fn handle<F, Fut>(&self, body: &[u8], handler: F) -> Answer
        where
            F: FnOnce(FlowRequest) -> Fut,
            Fut: Future<Output = Result<Reply>>,
        {
            let Ok((value, key, iv)) = self.decrypt(body) else {
                return Answer {
                    status: if serde_json::from_slice::<Envelope>(body).is_ok() { 421 } else { 400 },
                    body: String::new(),
                };
            };
            let action = value.get("action").and_then(Value::as_str).unwrap_or_default();
            let reply = if action == "ping" {
                json!({ "data": { "status": "active" } })
            } else if value.pointer("/data/error").is_some() {
                tracing::warn!(error = ?value.pointer("/data/error"), "waba: flow reported an error");
                json!({ "data": { "acknowledged": true } })
            } else {
                let Ok(request) = serde_json::from_value::<FlowRequest>(value) else {
                    return Answer { status: 400, body: String::new() };
                };
                match handler(request).await {
                    Ok(Reply(reply)) => reply,
                    Err(error) => {
                        tracing::warn!(%error, "waba: flow handler failed");
                        return Answer { status: 500, body: String::new() };
                    }
                }
            };
            Answer { status: 200, body: Self::encrypt(&reply, &key, &iv) }
        }
    }

    #[cfg(test)]
    mod tests {
        use aws_lc_rs::rsa::{OaepPublicEncryptingKey, PublicEncryptingKey};

        use super::*;

        /// Plays Meta: encrypt a request to our public key.
        fn meta_request(public_pem: &str, payload: &Value, key: [u8; 16], iv: [u8; 16]) -> Vec<u8> {
            let der = pem_body(public_pem, "PUBLIC KEY").unwrap();
            let public = OaepPublicEncryptingKey::new(PublicEncryptingKey::from_der(&der).unwrap()).unwrap();
            let mut wrapped = vec![0u8; public.ciphertext_size()];
            let wrapped = public.encrypt(&OAEP_SHA256_MGF1SHA256, &key, &mut wrapped, None).unwrap().to_vec();
            let data = Cipher::new(&key.into()).encrypt(&iv.into(), payload.to_string().as_bytes()).unwrap();
            json!({
                "encrypted_aes_key": B64.encode(wrapped),
                "encrypted_flow_data": B64.encode(data),
                "initial_vector": B64.encode(iv),
            })
            .to_string()
            .into_bytes()
        }

        fn open(body: &str, key: [u8; 16], iv: [u8; 16]) -> Value {
            let flipped = iv.map(|b| !b);
            let plain =
                Cipher::new(&key.into()).decrypt(&flipped.into(), B64.decode(body).unwrap().as_slice()).unwrap();
            serde_json::from_slice(&plain).unwrap()
        }

        #[tokio::test]
        async fn round_trip_ping_and_data_exchange() {
            let (private, public) = generate_keypair().unwrap();
            let endpoint = FlowEndpoint::from_pem(&private).unwrap();
            let (key, iv) = ([7u8; 16], [9u8; 16]);

            let ping = meta_request(&public, &json!({ "version": "3.0", "action": "ping" }), key, iv);
            let answer = endpoint.handle(&ping, |_| async { unreachable!() }).await;
            assert_eq!(answer.status, 200);
            assert_eq!(open(&answer.body, key, iv), json!({ "data": { "status": "active" } }));

            let init =
                meta_request(&public, &json!({ "version": "3.0", "action": "INIT", "flow_token": "t1" }), key, iv);
            let answer = endpoint
                .handle(&init, |request| async move {
                    assert_eq!(request.flow_token, "t1");
                    Ok(Reply::screen("SLOTS", json!({ "slots": ["10-12"] })))
                })
                .await;
            assert_eq!(open(&answer.body, key, iv)["screen"], "SLOTS");

            // A request for another key: 421 so Meta refreshes the public key.
            let (_, other_public) = generate_keypair().unwrap();
            let wrong = meta_request(&other_public, &json!({ "action": "ping" }), key, iv);
            assert_eq!(endpoint.handle(&wrong, |_| async { unreachable!() }).await.status, 421);
            assert_eq!(endpoint.handle(b"nope", |_| async { unreachable!() }).await.status, 400);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_validates_flow_json() {
        let flow = FlowJson::new("7.2").screen(
            Screen::new(
                "SIGN_UP",
                "Join",
                [
                    Component::input("name", "Your name", "text", true),
                    Component::radio("size", "Size", &[("s", "Small"), ("m", "Medium")], true),
                    Component::footer("Done", &Action::Complete(json!({ "name": "${form.name}" }))),
                ],
            )
            .terminal(),
        );
        flow.validate().unwrap();
        let text = flow.to_string();
        assert!(text.contains("\"on-click-action\":{\"name\":\"complete\""));
        assert!(FlowJson::new("7.2").screen(Screen::new("bad id", "x", [])).validate().is_err());
        assert!(FlowJson::new("7.2").screen(Screen::new("A", "x", [])).validate().is_err());
    }
}
