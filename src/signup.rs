//! Embedded signup for tech providers: turn the code from Meta's signup popup into a working,
//! subscribed, registered number.
//!
//! ```no_run
//! # async fn run(client: waba::Client) -> waba::Result<()> {
//! use waba::signup::Signup;
//!
//! let signup = Signup::new(client, "000000000000000", "fake-test-app-secret-not-real");
//! // `code`, `waba_id` and `phone_number_id` come from the popup's message event.
//! let onboarded = signup.onboard("CODE-FROM-POPUP", "200000000000001", "100000000000001", "123456").await?;
//! let customer = onboarded.client; // sends as the customer's number
//! # let _ = customer;
//! # Ok(()) }
//! ```
//!
//! Store `onboarded.token` encrypted; it is the customer's business token. The code from the
//! popup is valid for five minutes.

use serde_json::Value;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::secret::Secret;

/// Embedded signup helper for one Meta app.
#[derive(Debug, Clone)]
pub struct Signup {
    client: Client,
    app_id: String,
    app_secret: Secret,
}

/// A finished onboarding.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Onboarded {
    /// The customer's business token.
    pub token: Secret,
    /// A client for the customer's number, with their business account set.
    pub client: Client,
}

fn q(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

impl Signup {
    /// `client` sets the Graph host and version; `app_id`/`app_secret` are your Meta app's.
    pub fn new(client: Client, app_id: impl Into<String>, app_secret: impl Into<Secret>) -> Self {
        Self { client, app_id: app_id.into(), app_secret: app_secret.into() }
    }

    /// Exchange the popup's code for the customer's business token.
    pub async fn exchange_code(&self, code: &str) -> Result<Secret> {
        let path = format!(
            "oauth/access_token?client_id={}&client_secret={}&code={}",
            q(&self.app_id),
            q(self.app_secret.expose()),
            q(code)
        );
        let value = self.client.get(&path).await?;
        value
            .get("access_token")
            .and_then(Value::as_str)
            .map(Secret::from)
            .ok_or_else(|| Error::Decode("no access_token in the answer".into()))
    }

    /// Inspect a token (`debug_token`): its scopes and the business accounts it can reach.
    pub async fn debug_token(&self, token: &Secret) -> Result<Value> {
        let app_token = format!("{}|{}", self.app_id, self.app_secret.expose());
        self.client.get(&format!("debug_token?input_token={}&access_token={}", q(token.expose()), q(&app_token))).await
    }

    /// Exchange the code, subscribe your app to the customer's business account, and register
    /// their number with `pin` (six digits; the customer's two-step PIN if they set one).
    pub async fn onboard(&self, code: &str, waba_id: &str, phone_number_id: &str, pin: &str) -> Result<Onboarded> {
        let token = self.exchange_code(code).await?;
        let client = self.client.with_credentials(token.clone(), phone_number_id, Some(waba_id));
        client.business().subscribe_app().await?;
        client.business().register(pin).await?;
        Ok(Onboarded { token, client })
    }
}
