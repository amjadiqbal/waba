use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{ApiError, Error, Result};
use crate::message::Message;
use crate::retry::RetryPolicy;
use crate::secret::Secret;

/// Meta's Graph API host.
pub const DEFAULT_BASE_URL: &str = "https://graph.facebook.com";
/// The Graph API version this release is tested against.
pub const DEFAULT_GRAPH_VERSION: &str = "v27.0";

/// An HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
    Delete,
}

/// A request body.
#[derive(Debug, Clone)]
pub(crate) enum Body {
    None,
    Json(Value),
    Upload {
        file: Bytes,
        mime: String,
        filename: String,
    },
    /// A multipart form: text fields and, optionally, one file part (field, bytes, mime, name).
    Form {
        fields: Vec<(String, String)>,
        file: Option<(String, Bytes, String, String)>,
    },
}

/// One request, already resolved to an absolute URL.
#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub method: Method,
    pub url: String,
    pub body: Body,
}

/// One answer.
#[derive(Debug, Clone)]
pub(crate) struct Response {
    pub status: u16,
    pub retry_after: Option<Duration>,
    pub body: Bytes,
}

/// A boxed, sendable future (what the store and dedupe traits return).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Sends requests. The real one is reqwest over rustls; tests use [`crate::fake`].
pub(crate) trait Transport: Send + Sync {
    fn execute<'a>(&'a self, request: Request, token: &'a Secret) -> BoxFuture<'a, Result<Response>>;
}

struct Http(reqwest::Client);

impl Transport for Http {
    fn execute<'a>(&'a self, request: Request, token: &'a Secret) -> BoxFuture<'a, Result<Response>> {
        Box::pin(async move {
            let builder = match request.method {
                Method::Get => self.0.get(&request.url),
                Method::Post => self.0.post(&request.url),
                Method::Delete => self.0.delete(&request.url),
            }
            .bearer_auth(token.expose());
            let builder = match request.body {
                Body::None => builder,
                Body::Json(value) => builder.json(&value),
                Body::Upload { file, mime, filename } => {
                    let part = reqwest::multipart::Part::stream(file)
                        .file_name(filename)
                        .mime_str(&mime)
                        .map_err(|_| Error::Invalid(format!("not a MIME type: {mime}")))?;
                    let form = reqwest::multipart::Form::new()
                        .text("messaging_product", "whatsapp")
                        .text("type", mime)
                        .part("file", part);
                    builder.multipart(form)
                }
                Body::Form { fields, file } => {
                    let mut form = reqwest::multipart::Form::new();
                    for (name, value) in fields {
                        form = form.text(name, value);
                    }
                    if let Some((field, bytes, mime, filename)) = file {
                        let part = reqwest::multipart::Part::stream(bytes)
                            .file_name(filename)
                            .mime_str(&mime)
                            .map_err(|_| Error::Invalid(format!("not a MIME type: {mime}")))?;
                        form = form.part(field, part);
                    }
                    builder.multipart(form)
                }
            };
            let response = builder.send().await.map_err(|error| Error::transport(&error))?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            let body = response.bytes().await.map_err(|error| Error::transport(&error))?;
            Ok(Response { status, retry_after, body })
        })
    }
}

/// Builds a [`Client`].
#[derive(Debug, Clone)]
pub struct ClientBuilder {
    token: Secret,
    phone_number_id: String,
    business_account_id: Option<String>,
    base_url: String,
    version: String,
    retry: RetryPolicy,
    timeout: Duration,
    connect_timeout: Duration,
    proxy: Option<String>,
}

impl ClientBuilder {
    /// The Business Account (WABA) id, needed for template management.
    #[must_use]
    pub fn business_account_id(mut self, id: impl Into<String>) -> Self {
        self.business_account_id = Some(id.into()).filter(|id: &String| !id.trim().is_empty());
        self
    }

    /// Another host, for a proxy or tests.
    #[must_use]
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = url.into().trim_end_matches('/').to_owned();
        self
    }

    /// Another Graph API version, such as `v25.0`.
    #[must_use]
    pub fn graph_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// The retry policy.
    #[must_use]
    pub fn retry(mut self, policy: RetryPolicy) -> Self {
        self.retry = policy;
        self
    }

    /// Request and connect timeouts.
    #[must_use]
    pub fn timeouts(mut self, request: Duration, connect: Duration) -> Self {
        self.timeout = request;
        self.connect_timeout = connect;
        self
    }

    /// An HTTP(S) proxy.
    #[must_use]
    pub fn proxy(mut self, url: impl Into<String>) -> Self {
        self.proxy = Some(url.into()).filter(|url: &String| !url.is_empty());
        self
    }

    /// Build the client.
    pub fn build(self) -> Result<Client> {
        let mut http = reqwest::Client::builder()
            .timeout(self.timeout)
            .connect_timeout(self.connect_timeout)
            .user_agent(concat!("waba-rust/", env!("CARGO_PKG_VERSION")));
        if let Some(proxy) = &self.proxy {
            http = http.proxy(reqwest::Proxy::all(proxy).map_err(|_| Error::Invalid("proxy URL".into()))?);
        }
        let http = http.build().map_err(|error| Error::transport(&error))?;
        self.build_with(Arc::new(Http(http)))
    }

    pub(crate) fn build_with(self, transport: Arc<dyn Transport>) -> Result<Client> {
        if self.token.is_empty() {
            return Err(Error::NotConfigured("access token"));
        }
        if self.phone_number_id.trim().is_empty() {
            return Err(Error::NotConfigured("phone number id"));
        }
        Ok(Client {
            inner: Arc::new(Inner {
                transport,
                token: self.token,
                phone_number_id: self.phone_number_id,
                business_account_id: self.business_account_id,
                base_url: self.base_url,
                version: self.version,
                retry: self.retry,
            }),
        })
    }
}

struct Inner {
    transport: Arc<dyn Transport>,
    token: Secret,
    phone_number_id: String,
    business_account_id: Option<String>,
    base_url: String,
    version: String,
    retry: RetryPolicy,
}

/// A client for one business phone number. Cheap to clone.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("phone_number_id", &self.inner.phone_number_id)
            .field("business_account_id", &self.inner.business_account_id)
            .field("token", &self.inner.token)
            .field("version", &self.inner.version)
            .finish_non_exhaustive()
    }
}

/// Meta's answer to a send.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct SendResponse {
    /// The message id (`wamid.…`). Statuses in webhooks refer to it.
    pub message_id: String,
    /// The recipient's WhatsApp id, when Meta returned it.
    pub wa_id: Option<String>,
    /// `accepted`, `held_for_quality_assessment` or `paused`, when Meta returned it.
    pub message_status: Option<String>,
}

impl Client {
    /// A client with default settings.
    pub fn new(token: impl Into<Secret>, phone_number_id: impl Into<String>) -> Result<Self> {
        Self::builder(token, phone_number_id).build()
    }

    /// A builder.
    pub fn builder(token: impl Into<Secret>, phone_number_id: impl Into<String>) -> ClientBuilder {
        ClientBuilder {
            token: token.into(),
            phone_number_id: phone_number_id.into(),
            business_account_id: None,
            base_url: DEFAULT_BASE_URL.to_owned(),
            version: DEFAULT_GRAPH_VERSION.to_owned(),
            retry: RetryPolicy::default(),
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            proxy: None,
        }
    }

    /// The same connection and settings with other credentials: one HTTP pool for many
    /// tenants (embedded-signup customers, rotated tokens).
    pub fn with_credentials(
        &self,
        token: impl Into<Secret>,
        phone_number_id: impl Into<String>,
        business_account_id: Option<&str>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                transport: self.inner.transport.clone(),
                token: token.into(),
                phone_number_id: phone_number_id.into(),
                business_account_id: business_account_id.map(str::to_owned),
                base_url: self.inner.base_url.clone(),
                version: self.inner.version.clone(),
                retry: self.inner.retry,
            }),
        }
    }

    /// The same client sending from another number of the same business account.
    pub fn for_number(&self, phone_number_id: impl Into<String>) -> Self {
        self.with_credentials(self.inner.token.clone(), phone_number_id, self.inner.business_account_id.as_deref())
    }

    /// The phone number id this client sends from.
    pub fn phone_number_id(&self) -> &str {
        &self.inner.phone_number_id
    }

    /// The Business Account id, if set.
    pub fn business_account_id(&self) -> Option<&str> {
        self.inner.business_account_id.as_deref()
    }

    /// Send a message to a phone number (E.164, `+` optional) or WhatsApp id.
    pub async fn send(&self, to: &str, message: impl Into<Message>) -> Result<SendResponse> {
        self.send_with_context(to, message.into(), None).await
    }

    /// Send a message as a reply to (quoting) an earlier message.
    pub async fn reply(&self, to: &str, reply_to: &str, message: impl Into<Message>) -> Result<SendResponse> {
        self.send_with_context(to, message.into(), Some(reply_to)).await
    }

    async fn send_with_context(&self, to: &str, message: Message, reply_to: Option<&str>) -> Result<SendResponse> {
        let payload = build_payload(to, &message, reply_to)?;
        let value = self.post(&self.node_path("messages"), payload).await?;
        parse_send(&value)
    }

    /// Mark an inbound message as read (blue ticks).
    pub async fn mark_read(&self, message_id: &str) -> Result<()> {
        let body = json!({ "messaging_product": "whatsapp", "status": "read", "message_id": message_id });
        self.post(&self.node_path("messages"), body).await.map(drop)
    }

    /// Mark an inbound message as read and show a typing indicator for up to 25 seconds, or until
    /// you reply.
    pub async fn typing(&self, message_id: &str) -> Result<()> {
        let body = json!({
            "messaging_product": "whatsapp",
            "status": "read",
            "message_id": message_id,
            "typing_indicator": { "type": "text" },
        });
        self.post(&self.node_path("messages"), body).await.map(drop)
    }

    /// Media upload, download and deletion.
    pub fn media(&self) -> crate::media::Media<'_> {
        crate::media::Media::new(self)
    }

    /// Template management (needs [`ClientBuilder::business_account_id`]).
    pub fn templates(&self) -> crate::templates::Templates<'_> {
        crate::templates::Templates::new(self)
    }

    /// `GET` any Graph path, such as `"{phone-number-id}"` or `"{waba-id}/phone_numbers"`.
    pub async fn get(&self, path: &str) -> Result<Value> {
        self.json(Method::Get, path, Body::None).await
    }

    /// `POST` JSON to any Graph path.
    pub async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.json(Method::Post, path, Body::Json(body)).await
    }

    /// `DELETE` any Graph path.
    pub async fn delete(&self, path: &str) -> Result<Value> {
        self.json(Method::Delete, path, Body::None).await
    }

    /// `DELETE` with a JSON body (Meta uses it for unblocking users and removing participants).
    pub async fn delete_with(&self, path: &str, body: Value) -> Result<Value> {
        self.json(Method::Delete, path, Body::Json(body)).await
    }

    /// This number's account and settings: profile, phone numbers, QR codes, blocking,
    /// webhooks, commerce settings.
    pub fn business(&self) -> crate::business::Business<'_> {
        crate::business::Business::new(self)
    }

    /// Analytics for the business account.
    pub fn analytics(&self) -> crate::analytics::Analytics<'_> {
        crate::analytics::Analytics::new(self)
    }

    /// Flows management and endpoint keys.
    pub fn flows(&self) -> crate::flows::Flows<'_> {
        crate::flows::Flows::new(self)
    }

    /// The Calling API.
    #[cfg(feature = "calling")]
    pub fn calls(&self) -> crate::calling::Calls<'_> {
        crate::calling::Calls::new(self)
    }

    /// The Groups API (limited availability).
    #[cfg(feature = "groups")]
    pub fn groups(&self) -> crate::groups::Groups<'_> {
        crate::groups::Groups::new(self)
    }

    /// Send a marketing template through the Marketing Messages API
    /// (`/{phone-number-id}/marketing_messages`). With `strict`, Meta does not fall back to the
    /// regular Cloud API when the number is not onboarded (`product_policy: STRICT`).
    pub async fn send_marketing(&self, to: &str, message: impl Into<Message>, strict: bool) -> Result<SendResponse> {
        let message = message.into();
        if !message.is_template() {
            return Err(Error::Invalid("the Marketing Messages API sends templates only".into()));
        }
        message.validate()?;
        let mut payload = build_payload(to, &message, None)?;
        payload["product_policy"] = json!(if strict { "STRICT" } else { "CLOUD_API_FALLBACK" });
        let value = self.json(Method::Post, &self.node_path("marketing_messages"), Body::Json(payload)).await?;
        parse_send(&value)
    }

    pub(crate) fn node_path(&self, edge: &str) -> String {
        format!("{}/{edge}", self.inner.phone_number_id)
    }

    pub(crate) fn waba_path(&self, edge: &str) -> Result<String> {
        let id = self.inner.business_account_id.as_deref().ok_or(Error::NotConfigured("business account id"))?;
        Ok(format!("{id}/{edge}"))
    }

    pub(crate) fn url(&self, path: &str) -> String {
        if path.starts_with("https://") || path.starts_with("http://") {
            return path.to_owned();
        }
        format!("{}/{}/{}", self.inner.base_url, self.inner.version, path.trim_start_matches('/'))
    }

    pub(crate) async fn json(&self, method: Method, path: &str, body: Body) -> Result<Value> {
        let response = self.raw(method, &self.url(path), body).await?;
        if response.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&response.body).map_err(|error| Error::Decode(error.to_string()))
    }

    /// Run a request with retries; `Ok` only for 2xx.
    pub(crate) async fn raw(&self, method: Method, url: &str, body: Body) -> Result<Response> {
        let policy = self.inner.retry;
        let mut attempt = 0;
        loop {
            let request = Request { method, url: url.to_owned(), body: body.clone() };
            let result = self.inner.transport.execute(request, &self.inner.token).await.and_then(check_status);
            match result {
                Err(error) if error.is_retryable() && attempt < policy.max_retries => {
                    attempt += 1;
                    let retry_after = error.api().and_then(|api| api.retry_after);
                    let wait = policy.delay(attempt, retry_after);
                    tracing::debug!(attempt, code = ?error.code(), ?wait, "waba: retrying");
                    tokio::time::sleep(wait).await;
                }
                other => return other,
            }
        }
    }
}

fn check_status(response: Response) -> Result<Response> {
    if (200..300).contains(&response.status) {
        return Ok(response);
    }
    #[derive(Deserialize)]
    struct Envelope {
        error: ApiErrorRaw,
    }
    #[derive(Deserialize)]
    struct ApiErrorRaw {
        #[serde(flatten)]
        error: ApiError,
        #[serde(default)]
        error_data: Option<ErrorData>,
    }
    #[derive(Deserialize)]
    struct ErrorData {
        #[serde(default)]
        details: Option<String>,
    }
    let mut error = serde_json::from_slice::<Envelope>(&response.body).map_or_else(
        |_| ApiError::new(0, format!("HTTP {}", response.status)),
        |envelope| {
            let mut error = envelope.error.error;
            if error.details.is_none() {
                error.details = envelope.error.error_data.and_then(|data| data.details);
            }
            error
        },
    );
    error.http_status = response.status;
    error.retry_after = response.retry_after;
    Err(Error::Api(Box::new(error)))
}

pub(crate) fn normalize_recipient(to: &str) -> Result<String> {
    let trimmed = to.trim();
    let digits: String = trimmed.chars().filter(|c| !matches!(c, ' ' | '-' | '(' | ')')).collect();
    let digits = digits.strip_prefix('+').unwrap_or(&digits);
    if digits.is_empty() {
        return Err(Error::Invalid("the recipient is empty".into()));
    }
    // Business-scoped user ids are not digits; pass them through unchanged.
    if digits.chars().all(|c| c.is_ascii_digit()) {
        if !(7..=15).contains(&digits.len()) {
            return Err(Error::Invalid(format!("not an E.164 phone number: {trimmed}")));
        }
        return Ok(digits.to_owned());
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn build_payload(to: &str, message: &Message, reply_to: Option<&str>) -> Result<Value> {
    message.validate()?;
    let mut payload = json!({
        "messaging_product": "whatsapp",
        "recipient_type": "individual",
        "to": normalize_recipient(to)?,
    });
    let object = payload.as_object_mut().expect("payload is an object");
    for (key, value) in message.to_payload() {
        object.insert(key, value);
    }
    if let Some(id) = reply_to.or(message.reply_to.as_deref()) {
        object.insert("context".into(), json!({ "message_id": id }));
    }
    Ok(payload)
}

fn parse_send(value: &Value) -> Result<SendResponse> {
    let message = value
        .get("messages")
        .and_then(|messages| messages.get(0))
        .ok_or_else(|| Error::Decode("no message id in the answer".into()))?;
    Ok(SendResponse {
        message_id: message
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Decode("no message id in the answer".into()))?
            .to_owned(),
        message_status: message.get("message_status").and_then(Value::as_str).map(str::to_owned),
        wa_id: value.pointer("/contacts/0/wa_id").and_then(Value::as_str).map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_recipients() {
        assert_eq!(normalize_recipient("+1 (555) 000-1111").unwrap(), "15550001111");
        assert!(normalize_recipient("12").is_err());
        assert!(normalize_recipient("").is_err());
        assert_eq!(normalize_recipient("US.13491208655302741918").unwrap(), "US.13491208655302741918");
    }

    #[test]
    fn debug_hides_token() {
        let client = Client::new("fake-test-token-not-real", "100000000000001").unwrap();
        let text = format!("{client:?}");
        assert!(!text.contains("fake-test-token"));
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn missing_settings_fail_early() {
        assert!(matches!(Client::new("", "1"), Err(Error::NotConfigured(_))));
        assert!(matches!(Client::new("t", " "), Err(Error::NotConfigured(_))));
    }
}
