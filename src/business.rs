//! Business management: profile, phone numbers, QR codes, blocking, webhook subscriptions and
//! commerce settings. Reach it with [`Client::business`].
//!
//! ```no_run
//! # async fn run(client: waba::Client) -> waba::Result<()> {
//! use waba::business::ProfileUpdate;
//!
//! let business = client.business();
//! business.update_profile(&ProfileUpdate::new().about("Open 9-9, Mon-Sat").websites(["https://shop.example.com"])).await?;
//! let qr = business.create_qr("I'd like to order", true).await?;
//! println!("{} {}", qr.deep_link_url, qr.qr_image_url.unwrap_or_default());
//! business.block(["15550001111"]).await?;
//! # Ok(()) }
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{Body, Client, Method};
use crate::error::{Error, Result};

/// The business profile shown in WhatsApp.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Profile {
    /// The "About" text.
    #[serde(default)]
    pub about: Option<String>,
    /// Address.
    #[serde(default)]
    pub address: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// Email.
    #[serde(default)]
    pub email: Option<String>,
    /// Profile picture URL.
    #[serde(default)]
    pub profile_picture_url: Option<String>,
    /// Up to two websites.
    #[serde(default)]
    pub websites: Vec<String>,
    /// Industry, such as `RETAIL`.
    #[serde(default)]
    pub vertical: Option<String>,
}

/// Changes to the business profile; unset fields are left as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProfileUpdate {
    #[serde(skip_serializing_if = "Option::is_none")]
    about: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_picture_handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vertical: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    websites: Option<Vec<String>>,
}

impl ProfileUpdate {
    /// No changes yet.
    pub fn new() -> Self {
        Self::default()
    }
    /// "About" (1-139 characters).
    pub fn about(mut self, text: impl Into<String>) -> Self {
        self.about = Some(text.into());
        self
    }
    /// Address (up to 256).
    pub fn address(mut self, text: impl Into<String>) -> Self {
        self.address = Some(text.into());
        self
    }
    /// Description (up to 512).
    pub fn description(mut self, text: impl Into<String>) -> Self {
        self.description = Some(text.into());
        self
    }
    /// Email (up to 128).
    pub fn email(mut self, text: impl Into<String>) -> Self {
        self.email = Some(text.into());
        self
    }
    /// A picture uploaded with Meta's Resumable Upload API.
    pub fn picture_handle(mut self, handle: impl Into<String>) -> Self {
        self.profile_picture_handle = Some(handle.into());
        self
    }
    /// Industry, such as `RETAIL`, `RESTAURANT`, `PROF_SERVICES`.
    pub fn vertical(mut self, vertical: impl Into<String>) -> Self {
        self.vertical = Some(vertical.into());
        self
    }
    /// Up to two websites.
    pub fn websites<I: IntoIterator<Item = S>, S: Into<String>>(mut self, urls: I) -> Self {
        self.websites = Some(urls.into_iter().map(Into::into).collect());
        self
    }

    /// Check Meta's documented limits.
    pub fn validate(&self) -> Result<()> {
        let check = |name: &str, value: &Option<String>, min: usize, max: usize| match value {
            Some(v) if v.chars().count() < min || v.chars().count() > max => {
                Err(Error::Invalid(format!("profile {name} must be {min}-{max} characters")))
            }
            _ => Ok(()),
        };
        check("about", &self.about, 1, 139)?;
        check("address", &self.address, 0, 256)?;
        check("description", &self.description, 0, 512)?;
        check("email", &self.email, 0, 128)?;
        if let Some(websites) = &self.websites
            && (websites.len() > 2 || websites.iter().any(|w| w.len() > 256 || !w.starts_with("http")))
        {
            return Err(Error::Invalid("at most two websites, each an http(s) URL of up to 256 characters".into()));
        }
        Ok(())
    }
}

/// A QR code that opens a chat with a prefilled message.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct QrCode {
    /// Its code (use it to update or delete).
    pub code: String,
    /// The prefilled message.
    pub prefilled_message: String,
    /// `https://wa.me/message/…`
    pub deep_link_url: String,
    /// The image, when one was asked for.
    #[serde(default)]
    pub qr_image_url: Option<String>,
}

/// The result of blocking or unblocking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlockResult {
    /// The users that changed (their WhatsApp ids).
    pub done: Vec<String>,
    /// Inputs that failed, with Meta's message.
    pub failed: Vec<(String, String)>,
}

/// Business management for one number. See the [module docs](self).
#[derive(Debug, Clone, Copy)]
pub struct Business<'a> {
    client: &'a Client,
}

fn data_list<T: for<'de> Deserialize<'de>>(value: &Value) -> Result<Vec<T>> {
    serde_json::from_value(value.get("data").cloned().unwrap_or(Value::Array(Vec::new())))
        .map_err(|e| Error::Decode(e.to_string()))
}

fn query(pairs: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
}

impl<'a> Business<'a> {
    pub(crate) fn new(client: &'a Client) -> Self {
        Self { client }
    }

    /// The business profile.
    pub async fn profile(&self) -> Result<Profile> {
        let fields = "about,address,description,email,profile_picture_url,websites,vertical";
        let value =
            self.client.get(&format!("{}?fields={fields}", self.client.node_path("whatsapp_business_profile"))).await?;
        Ok(data_list::<Profile>(&value)?.into_iter().next().unwrap_or_default())
    }

    /// Change the business profile.
    pub async fn update_profile(&self, update: &ProfileUpdate) -> Result<()> {
        update.validate()?;
        let mut body = serde_json::to_value(update).map_err(|e| Error::Invalid(e.to_string()))?;
        body["messaging_product"] = json!("whatsapp");
        self.client.post(&self.client.node_path("whatsapp_business_profile"), body).await.map(|_| ())
    }

    /// This number's details. `fields` such as
    /// `"display_phone_number,verified_name,quality_rating,code_verification_status,throughput"`.
    pub async fn phone_number(&self, fields: &str) -> Result<Value> {
        self.client.get(&format!("{}?{}", self.client.phone_number_id(), query(&[("fields", fields)]))).await
    }

    /// Every number on the business account (needs the business account id).
    pub async fn phone_numbers(&self) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = Some(self.client.waba_path("phone_numbers")?);
        while let Some(path) = next {
            let page = self.client.get(&path).await?;
            out.extend(page.get("data").and_then(Value::as_array).cloned().unwrap_or_default());
            next = page.pointer("/paging/next").and_then(Value::as_str).map(str::to_owned);
        }
        Ok(out)
    }

    /// Register the number for the Cloud API with its six-digit two-step PIN.
    pub async fn register(&self, pin: &str) -> Result<()> {
        check_pin(pin)?;
        let body = json!({ "messaging_product": "whatsapp", "pin": pin });
        self.client.post(&self.client.node_path("register"), body).await.map(|_| ())
    }

    /// Deregister the number (it stops working on the Cloud API).
    pub async fn deregister(&self) -> Result<()> {
        self.client.post(&self.client.node_path("deregister"), json!({})).await.map(|_| ())
    }

    /// Set the two-step verification PIN.
    pub async fn set_pin(&self, pin: &str) -> Result<()> {
        check_pin(pin)?;
        self.client.post(self.client.phone_number_id(), json!({ "pin": pin })).await.map(|_| ())
    }

    /// Ask Meta to send a verification code by `SMS` or `VOICE`.
    pub async fn request_code(&self, method: &str, language: &str) -> Result<()> {
        let body = json!({ "code_method": method.to_ascii_uppercase(), "language": language });
        self.client.post(&self.client.node_path("request_code"), body).await.map(|_| ())
    }

    /// Confirm the verification code.
    pub async fn verify_code(&self, code: &str) -> Result<()> {
        self.client.post(&self.client.node_path("verify_code"), json!({ "code": code })).await.map(|_| ())
    }

    /// Create a QR code; `image` asks Meta for a PNG.
    pub async fn create_qr(&self, prefilled_message: &str, image: bool) -> Result<QrCode> {
        if prefilled_message.chars().count() > 140 {
            return Err(Error::Invalid("QR prefilled message is at most 140 characters".into()));
        }
        let mut body = json!({ "prefilled_message": prefilled_message });
        if image {
            body["generate_qr_image"] = json!("PNG");
        }
        let value = self.client.post(&self.client.node_path("message_qrdls"), body).await?;
        serde_json::from_value(value).map_err(|e| Error::Decode(e.to_string()))
    }

    /// Change a QR code's message.
    pub async fn update_qr(&self, code: &str, prefilled_message: &str) -> Result<QrCode> {
        let body = json!({ "code": code, "prefilled_message": prefilled_message });
        let value = self.client.post(&self.client.node_path("message_qrdls"), body).await?;
        serde_json::from_value(value).map_err(|e| Error::Decode(e.to_string()))
    }

    /// Every QR code.
    pub async fn qr_codes(&self) -> Result<Vec<QrCode>> {
        data_list(&self.client.get(&self.client.node_path("message_qrdls")).await?)
    }

    /// Delete a QR code.
    pub async fn delete_qr(&self, code: &str) -> Result<()> {
        self.client.delete(&self.client.node_path(&format!("message_qrdls/{code}"))).await.map(|_| ())
    }

    /// Block users (only those who messaged you in the last 24 hours; 1,000 per call).
    pub async fn block<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, users: I) -> Result<BlockResult> {
        self.block_call(Method::Post, users, "added_users").await
    }

    /// Unblock users.
    pub async fn unblock<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, users: I) -> Result<BlockResult> {
        self.block_call(Method::Delete, users, "removed_users").await
    }

    async fn block_call<I: IntoIterator<Item = S>, S: AsRef<str>>(
        &self,
        method: Method,
        users: I,
        done_key: &str,
    ) -> Result<BlockResult> {
        let users: Vec<Value> = users
            .into_iter()
            .map(|u| {
                let u = u.as_ref().trim();
                // Digits (with an optional +) are phone numbers; anything else is a BSUID.
                if u.trim_start_matches('+').chars().all(|c| c.is_ascii_digit()) {
                    json!({ "user": u })
                } else {
                    json!({ "user_id": u })
                }
            })
            .collect();
        if users.is_empty() || users.len() > 1000 {
            return Err(Error::Invalid("block 1-1000 users per call".into()));
        }
        let body = json!({ "messaging_product": "whatsapp", "block_users": users });
        let value = self.client.json(method, &self.client.node_path("block_users"), Body::Json(body)).await?;
        let mut result = BlockResult::default();
        for user in value.pointer(&format!("/block_users/{done_key}")).and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = user.get("wa_id").or_else(|| user.get("user_id")).and_then(Value::as_str) {
                result.done.push(id.to_owned());
            }
        }
        for user in value.pointer("/block_users/failed_users").and_then(Value::as_array).into_iter().flatten() {
            let input = user.get("input").and_then(Value::as_str).unwrap_or_default().to_owned();
            let message = user.pointer("/errors/0/message").and_then(Value::as_str).unwrap_or("failed").to_owned();
            result.failed.push((input, message));
        }
        Ok(result)
    }

    /// Blocked users (WhatsApp ids or BSUIDs).
    pub async fn blocked(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut next = Some(self.client.node_path("block_users"));
        while let Some(path) = next {
            let page = self.client.get(&path).await?;
            for user in page.get("data").and_then(Value::as_array).into_iter().flatten() {
                if let Some(id) = user.get("wa_id").or_else(|| user.get("user_id")).and_then(Value::as_str) {
                    out.push(id.to_owned());
                }
            }
            next = page.pointer("/paging/next").and_then(Value::as_str).map(str::to_owned);
        }
        Ok(out)
    }

    /// Subscribe your app to the business account's webhooks (embedded signup step).
    pub async fn subscribe_app(&self) -> Result<()> {
        self.client.post(&self.client.waba_path("subscribed_apps")?, json!({})).await.map(|_| ())
    }

    /// Send this business account's webhooks to another URL (a per-customer endpoint).
    pub async fn override_waba_webhook(&self, callback_url: &str, verify_token: &str) -> Result<()> {
        check_url(callback_url)?;
        let body = json!({ "override_callback_uri": callback_url, "verify_token": verify_token });
        self.client.post(&self.client.waba_path("subscribed_apps")?, body).await.map(|_| ())
    }

    /// Apps subscribed to the business account.
    pub async fn subscribed_apps(&self) -> Result<Vec<Value>> {
        let value = self.client.get(&self.client.waba_path("subscribed_apps")?).await?;
        Ok(value.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// Unsubscribe your app.
    pub async fn unsubscribe_app(&self) -> Result<()> {
        self.client.delete(&self.client.waba_path("subscribed_apps")?).await.map(|_| ())
    }

    /// Send this number's webhooks to another URL; `None` removes the override.
    pub async fn override_number_webhook(&self, callback: Option<(&str, &str)>) -> Result<()> {
        let configuration = match callback {
            Some((url, token)) => {
                check_url(url)?;
                json!({ "override_callback_uri": url, "verify_token": token })
            }
            None => json!({ "override_callback_uri": "" }),
        };
        self.client
            .post(self.client.phone_number_id(), json!({ "webhook_configuration": configuration }))
            .await
            .map(|_| ())
    }

    /// Commerce settings: `(is_cart_enabled, is_catalog_visible)`.
    pub async fn commerce_settings(&self) -> Result<(bool, bool)> {
        let value = self.client.get(&self.client.node_path("whatsapp_commerce_settings")).await?;
        let first = value.pointer("/data/0").cloned().unwrap_or(Value::Null);
        let flag = |key: &str| first.get(key).and_then(Value::as_bool).unwrap_or(false);
        Ok((flag("is_cart_enabled"), flag("is_catalog_visible")))
    }

    /// Turn the cart on or off.
    pub async fn set_cart_enabled(&self, enabled: bool) -> Result<()> {
        let path = format!("{}?is_cart_enabled={enabled}", self.client.node_path("whatsapp_commerce_settings"));
        self.client.post(&path, json!({})).await.map(|_| ())
    }

    /// Show or hide the catalog.
    pub async fn set_catalog_visible(&self, visible: bool) -> Result<()> {
        let path = format!("{}?is_catalog_visible={visible}", self.client.node_path("whatsapp_commerce_settings"));
        self.client.post(&path, json!({})).await.map(|_| ())
    }
}

fn check_pin(pin: &str) -> Result<()> {
    if pin.len() == 6 && pin.chars().all(|c| c.is_ascii_digit()) {
        Ok(())
    } else {
        Err(Error::Invalid("the PIN is six digits".into()))
    }
}

fn check_url(url: &str) -> Result<()> {
    if url.starts_with("https://") && url.len() <= 200 {
        Ok(())
    } else {
        Err(Error::Invalid("the callback URL must be https:// and at most 200 characters".into()))
    }
}
