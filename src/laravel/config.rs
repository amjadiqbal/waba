use std::fmt;
use std::time::Duration;

use ::laravel::config::Section;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::numbers::Numbers;
use crate::retry::RetryPolicy;
use crate::secret::Secret;
use crate::webhook::Verifier;

/// The `waba` configuration section, read from the environment.
///
/// ```text
/// WABA_ACCESS_TOKEN=...            # system user token
/// WABA_PHONE_NUMBER_ID=...         # the default number's id (not the phone number)
/// WABA_BUSINESS_ACCOUNT_ID=...     # optional, for template management
/// WABA_NUMBERS=sales=1111,support=2222   # optional extra numbers on the same token
/// WABA_VERIFY_TOKEN=...            # the token you typed in the Meta dashboard
/// WABA_APP_SECRET=...              # App settings > Basic
/// WABA_APP_SECRET_PREVIOUS=...     # optional, while rotating the secret
/// WABA_STORE=memory                # memory | redis | sqlite | postgres (dedupe, opt-outs, state)
/// WABA_STORE_URL=redis://127.0.0.1/    # for redis, sqlite or postgres
/// WABA_PAY_URL=https://shop.example.com/whatsapp/pay   # optional, signed pay links
/// WABA_PAY_KEY=...                 # optional, the pay-link signing key
/// WABA_FLOWS_KEY_PATH=storage/flows-private.pem        # optional, flow endpoint key
/// WABA_APP_ID=...                  # optional, embedded signup
/// ```
#[derive(Clone, Section)]
pub struct WabaConfig {
    /// System user or temporary access token.
    #[env("WABA_ACCESS_TOKEN")]
    pub access_token: String,
    /// The default phone number id.
    #[env("WABA_PHONE_NUMBER_ID")]
    pub phone_number_id: String,
    /// The Business Account id.
    #[env("WABA_BUSINESS_ACCOUNT_ID")]
    pub business_account_id: Option<String>,
    /// Extra numbers as `name=phone_number_id`, comma separated. The default is named `default`.
    #[env("WABA_NUMBERS", separator = ",")]
    pub numbers: Vec<String>,
    /// Graph API version.
    #[env("WABA_GRAPH_VERSION", default = "v27.0")]
    pub graph_version: String,
    /// Graph API host, for proxies and tests.
    #[env("WABA_BASE_URL", default = "https://graph.facebook.com")]
    pub base_url: String,
    /// Retries for rate limits and Meta's temporary errors.
    #[env("WABA_RETRIES", default = 3)]
    pub retries: u32,
    /// Request timeout in seconds.
    #[env("WABA_TIMEOUT", default = 30)]
    pub timeout_seconds: u64,
    /// The webhook verify token.
    #[env("WABA_VERIFY_TOKEN")]
    pub verify_token: String,
    /// The app secret that signs webhooks.
    #[env("WABA_APP_SECRET")]
    pub app_secret: String,
    /// The previous app secret, accepted while you rotate.
    #[env("WABA_APP_SECRET_PREVIOUS")]
    pub app_secret_previous: Option<String>,
    /// Largest webhook body, in bytes.
    #[env("WABA_WEBHOOK_MAX_BYTES", default = 3_145_728)]
    pub webhook_max_bytes: usize,
    /// Which store backs dedupe, opt-outs and conversation state.
    #[env("WABA_STORE", default = "memory")]
    pub store: String,
    /// Its connection URL.
    #[env("WABA_STORE_URL")]
    pub store_url: Option<String>,
    /// Base URL of the pay route, for signed pay links.
    #[env("WABA_PAY_URL")]
    pub pay_url: Option<String>,
    /// The pay-link signing key.
    #[env("WABA_PAY_KEY")]
    pub pay_key: Option<String>,
    /// Path to the flow endpoint's PKCS#8 private key.
    #[env("WABA_FLOWS_KEY_PATH")]
    pub flows_key_path: Option<String>,
    /// Your Meta app id, for embedded signup.
    #[env("WABA_APP_ID")]
    pub app_id: Option<String>,
}

impl fmt::Debug for WabaConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WabaConfig")
            .field("phone_number_id", &self.phone_number_id)
            .field("business_account_id", &self.business_account_id)
            .field("numbers", &self.numbers)
            .field("access_token", &Secret::new(self.access_token.clone()))
            .field("app_secret", &Secret::new(self.app_secret.clone()))
            .field("verify_token", &Secret::new(self.verify_token.clone()))
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

impl WabaConfig {
    fn client(&self, phone_number_id: &str) -> Result<Client> {
        let mut builder = Client::builder(self.access_token.clone(), phone_number_id)
            .base_url(self.base_url.clone())
            .graph_version(self.graph_version.clone())
            .retry(RetryPolicy { max_retries: self.retries, ..RetryPolicy::default() })
            .timeouts(Duration::from_secs(self.timeout_seconds.max(1)), Duration::from_secs(10));
        if let Some(id) = &self.business_account_id {
            builder = builder.business_account_id(id.clone());
        }
        builder.build()
    }

    /// Every configured number: `default`, then `WABA_NUMBERS`.
    pub fn numbers(&self) -> Result<Numbers> {
        let mut numbers = Numbers::new().add("default", self.client(&self.phone_number_id)?);
        for entry in self.numbers.iter().map(|entry| entry.trim()).filter(|entry| !entry.is_empty()) {
            let (name, id) = entry
                .split_once('=')
                .ok_or_else(|| Error::Invalid(format!("WABA_NUMBERS entry {entry:?} is not name=phone_number_id")))?;
            numbers = numbers.add(name.trim(), self.client(id.trim())?);
        }
        Ok(numbers)
    }

    /// The configured store (connects to Redis or the database, and creates the SQL table).
    /// Without the `redis`, `sqlite` or `postgres` features only the memory store exists.
    pub async fn store(&self) -> Result<std::sync::Arc<dyn crate::store::Store>> {
        // Keeps the function async in every feature set (the backends connect asynchronously).
        std::future::ready(()).await;
        #[allow(unused_variables)]
        let url = || self.store_url.clone().ok_or(Error::NotConfigured("WABA_STORE_URL"));
        match self.store.trim().to_ascii_lowercase().as_str() {
            "" | "memory" => Ok(std::sync::Arc::new(crate::store::MemoryStore::new())),
            #[cfg(feature = "redis")]
            "redis" => Ok(std::sync::Arc::new(crate::store::RedisStore::connect(&url()?).await?)),
            #[cfg(feature = "sqlite")]
            "sqlite" => {
                let pool = sqlx::SqlitePool::connect(&url()?)
                    .await
                    .map_err(|_| Error::Store("cannot open the SQLite store".into()))?;
                let store = crate::store::SqlStore::new(pool);
                store.migrate().await?;
                Ok(std::sync::Arc::new(store))
            }
            #[cfg(feature = "postgres")]
            "postgres" => {
                let pool = sqlx::PgPool::connect(&url()?)
                    .await
                    .map_err(|_| Error::Store("cannot connect to PostgreSQL".into()))?;
                let store = crate::store::SqlStore::new(pool);
                store.migrate().await?;
                Ok(std::sync::Arc::new(store))
            }
            other => Err(Error::Invalid(format!(
                "WABA_STORE={other} is unknown, or needs the matching crate feature (redis, sqlite, postgres)"
            ))),
        }
    }

    /// Pay links, if `WABA_PAY_URL` and `WABA_PAY_KEY` are set.
    pub fn pay_links(&self) -> Option<crate::paylink::PayLinks> {
        match (&self.pay_url, &self.pay_key) {
            (Some(url), Some(key)) if !url.is_empty() && !key.is_empty() => {
                Some(crate::paylink::PayLinks::new(url.clone(), key.clone()))
            }
            _ => None,
        }
    }

    /// The webhook verifier.
    pub fn verifier(&self) -> Verifier {
        let mut verifier =
            Verifier::new(self.verify_token.clone(), self.app_secret.clone()).max_body_bytes(self.webhook_max_bytes);
        if let Some(previous) = self.app_secret_previous.as_ref().filter(|secret| !secret.trim().is_empty()) {
            verifier = verifier.also_accept(previous.clone());
        }
        verifier
    }
}
