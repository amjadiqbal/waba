use std::sync::Arc;

use ::laravel::event::Event;
use ::laravel::http::{Request, StatusCode};

use crate::client::{BoxFuture, Client};
use crate::secret::Secret;
use crate::webhook::{SIGNATURE_HEADER, Verifier, WebhookError};

/// A customer finished embedded signup: store `token` (encrypted) with their ids.
#[derive(Debug, Clone, Event)]
pub struct WabaCustomerOnboarded {
    /// Their business account.
    pub business_account_id: String,
    /// Their phone number id.
    pub phone_number_id: String,
    /// Their business token.
    pub token: Secret,
}

type FlowHandler =
    Arc<dyn Fn(crate::flows::FlowRequest) -> BoxFuture<'static, crate::Result<crate::flows::Reply>> + Send + Sync>;

/// Your flow data endpoint: the private key and your handler. Register it with
/// `app.instance(WabaFlows::from_path(...)?)` and route `POST /whatsapp/flows` to
/// [`flows_endpoint`].
#[derive(Clone)]
pub struct WabaFlows {
    endpoint: Arc<crate::flows::FlowEndpoint>,
    handler: FlowHandler,
}

impl std::fmt::Debug for WabaFlows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WabaFlows")
    }
}

impl WabaFlows {
    /// With a key you already loaded.
    pub fn new<F, Fut>(endpoint: crate::flows::FlowEndpoint, handler: F) -> Self
    where
        F: Fn(crate::flows::FlowRequest) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = crate::Result<crate::flows::Reply>> + Send + 'static,
    {
        Self { endpoint: Arc::new(endpoint), handler: Arc::new(move |request| Box::pin(handler(request))) }
    }

    /// Reading the PKCS#8 PEM at `path` (`WABA_FLOWS_KEY_PATH`).
    pub fn from_path<F, Fut>(path: &str, handler: F) -> crate::Result<Self>
    where
        F: Fn(crate::flows::FlowRequest) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = crate::Result<crate::flows::Reply>> + Send + 'static,
    {
        let pem = std::fs::read_to_string(path).map_err(|_| crate::Error::NotConfigured("WABA_FLOWS_KEY_PATH"))?;
        Ok(Self::new(crate::flows::FlowEndpoint::from_pem(&pem)?, handler))
    }
}

fn status(code: u16) -> StatusCode {
    StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

/// `POST` handler for a flow data endpoint: checks Meta's signature, decrypts, answers health
/// checks, calls your [`WabaFlows`] handler and encrypts its answer.
pub async fn flows_endpoint(request: Request) -> ::laravel::Result<(StatusCode, String)> {
    let verifier = ::laravel::resolve::<Verifier>().await?;
    let empty = bytes::Bytes::new();
    let body: &[u8] = request.content().unwrap_or(&empty);
    if let Err(error) = verifier.verify(body, request.header(SIGNATURE_HEADER)) {
        tracing::warn!(%error, "waba: flow request refused");
        let code = if matches!(error, WebhookError::PayloadTooLarge(_)) { 413 } else { 432 };
        return Ok((status(code), String::new()));
    }
    let flows = ::laravel::resolve::<WabaFlows>().await?;
    let handler = flows.handler.clone();
    let answer = flows.endpoint.handle(body, move |request| handler(request)).await;
    Ok((status(answer.status), answer.body))
}

/// `POST` handler for your embedded-signup page: takes JSON
/// `{"code", "waba_id", "phone_number_id", "pin"}`, onboards the number and dispatches
/// [`WabaCustomerOnboarded`]. Put it behind your own authentication middleware.
pub async fn signup_callback(request: Request) -> ::laravel::Result<(StatusCode, String)> {
    #[derive(serde::Deserialize)]
    struct Body {
        code: String,
        waba_id: String,
        phone_number_id: String,
        pin: String,
    }
    let Some(body) = request.content().and_then(|bytes| serde_json::from_slice::<Body>(bytes).ok()) else {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, "Expected code, waba_id, phone_number_id and pin.".into()));
    };
    let config = ::laravel::config();
    let config = config.section::<super::WabaConfig>();
    let Some(app_id) = config.app_id.clone().filter(|id| !id.is_empty()) else {
        return Ok((StatusCode::SERVICE_UNAVAILABLE, "WABA_APP_ID is not set.".into()));
    };
    let client = (*::laravel::resolve::<Client>().await?).clone();
    let signup = crate::signup::Signup::new(client, app_id, config.app_secret.clone());
    match signup.onboard(&body.code, &body.waba_id, &body.phone_number_id, &body.pin).await {
        Ok(done) => {
            WabaCustomerOnboarded {
                business_account_id: body.waba_id,
                phone_number_id: body.phone_number_id,
                token: done.token,
            }
            .dispatch()
            .await?;
            Ok((StatusCode::OK, "Connected.".into()))
        }
        Err(error) => {
            tracing::warn!(%error, "waba: embedded signup failed");
            Ok((StatusCode::BAD_GATEWAY, format!("WhatsApp signup failed: {error}")))
        }
    }
}

/// JazzCash and Easypaisa clients for [`pay_page`]; register with `app.instance(...)`.
#[cfg(feature = "pk-payments")]
#[derive(Debug, Clone, Default)]
pub struct WabaPayGateways {
    /// JazzCash.
    pub jazzcash: Option<pk_payments::jazzcash::Client>,
    /// Easypaisa, with the postback URL it redirects to.
    pub easypaisa: Option<(pk_payments::easypaisa::Client, String)>,
}

/// `GET /whatsapp/pay/{order}`: checks the signed link from [`crate::paylink`] and serves the
/// gateway's auto-submitting checkout page.
#[cfg(feature = "pk-payments")]
pub async fn pay_page(
    ::laravel::routing::Params(order): ::laravel::routing::Params<String>,
    request: Request,
) -> ::laravel::Result<(StatusCode, [(::laravel::http::header::HeaderName, &'static str); 1], String)> {
    let html = |code: StatusCode, body: String| {
        Ok((code, [(::laravel::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], body))
    };
    let config = ::laravel::config();
    let config = config.section::<super::WabaConfig>();
    let Some(links) = config.pay_links() else {
        return html(StatusCode::SERVICE_UNAVAILABLE, "Payments are not configured.".into());
    };
    let paid = match links.verify(&order, request.uri().query().unwrap_or_default()) {
        Ok(paid) => paid,
        Err(error) => return html(StatusCode::FORBIDDEN, format!("<p>{}</p>", escape(&error.to_string()))),
    };
    let gateways = ::laravel::resolve::<WabaPayGateways>().await?;
    let txn = format!(
        "{}{}",
        paid.order_id.chars().filter(char::is_ascii_alphanumeric).take(12).collect::<String>(),
        paid.expires_at % 100_000_000
    );
    let form = match (paid.gateway, &gateways.jazzcash, &gateways.easypaisa) {
        (crate::paylink::Gateway::JazzCash | crate::paylink::Gateway::Any, Some(jazz), _) => {
            paid.jazzcash_form(jazz, &txn, &format!("Order {}", paid.order_id))
        }
        (crate::paylink::Gateway::Easypaisa | crate::paylink::Gateway::Any, _, Some((easy, postback))) => {
            paid.easypaisa_form(easy, postback)
        }
        _ => return html(StatusCode::SERVICE_UNAVAILABLE, "This payment method is not available.".into()),
    };
    match form {
        Ok(form) => html(StatusCode::OK, form.to_auto_submit_html()),
        Err(error) => {
            tracing::warn!(%error, "waba: checkout form failed");
            html(StatusCode::BAD_GATEWAY, "The payment page could not be opened.".into())
        }
    }
}

#[cfg(feature = "pk-payments")]
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
