//! Signed, expiring payment links to put behind a "Pay now" button.
//!
//! A link carries the order, amount, gateway and expiry, signed with HMAC-SHA256, so your pay
//! page can trust it without a database lookup. With the `pk-payments` feature,
//! [`PayRequest::jazzcash_form`] and [`PayRequest::easypaisa_form`] turn a verified link into the
//! auto-submitting checkout page of JazzCash or Easypaisa through the
//! [`pk-payments`](https://crates.io/crates/pk-payments) crate.
//!
//! ```
//! use std::time::Duration;
//! use waba::paylink::{Gateway, PayLinks};
//!
//! let links = PayLinks::new("https://shop.example.com/pay", "fake-test-signing-key-not-real");
//! let url = links.link("1042", 245_000, Gateway::JazzCash, Duration::from_secs(3600));
//! let button = waba::shop::payment_link("1042", "Rs 2,450", &url);
//!
//! // On your pay page (`/pay/1042?…`):
//! let query = url.split_once('?').map(|(_, q)| q).unwrap_or_default();
//! let request = links.verify("1042", query).expect("valid link");
//! assert_eq!(request.amount_paisa, 245_000);
//! # let _ = button;
//! ```

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::error::{Error, Result};
use crate::secret::Secret;

/// Which payment gateway the link opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Gateway {
    /// JazzCash hosted checkout.
    JazzCash,
    /// Easypaisa (Easypay) hosted checkout.
    Easypaisa,
    /// Let the customer choose on your page.
    Any,
}

impl Gateway {
    /// The short name used in links.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::JazzCash => "jazzcash",
            Self::Easypaisa => "easypaisa",
            Self::Any => "any",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "jazzcash" => Some(Self::JazzCash),
            "easypaisa" => Some(Self::Easypaisa),
            "any" => Some(Self::Any),
            _ => None,
        }
    }
}

/// Makes and checks links.
#[derive(Debug, Clone)]
pub struct PayLinks {
    base_url: String,
    key: Secret,
}

/// A verified link.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PayRequest {
    /// Your order id.
    pub order_id: String,
    /// The amount in paisa (1 rupee = 100 paisa).
    pub amount_paisa: u64,
    /// The gateway.
    pub gateway: Gateway,
    /// Unix seconds after which the link is refused.
    pub expires_at: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
        out
    })
}

impl PayLinks {
    /// Links under `base_url` (`/pay`, say; the order id is appended) signed with `key`.
    /// Use a long random key that is not your app secret.
    pub fn new(base_url: impl Into<String>, key: impl Into<Secret>) -> Self {
        Self { base_url: base_url.into().trim_end_matches('/').to_owned(), key: key.into() }
    }

    fn signature(&self, order_id: &str, amount: u64, gateway: Gateway, expires_at: u64) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.key.expose().as_bytes()).expect("HMAC takes any key length");
        mac.update(format!("waba-pay-v1\n{order_id}\n{amount}\n{}\n{expires_at}", gateway.as_str()).as_bytes());
        mac.finalize().into_bytes().to_vec()
    }

    /// A link valid for `valid_for`.
    pub fn link(&self, order_id: &str, amount_paisa: u64, gateway: Gateway, valid_for: Duration) -> String {
        let expires_at = now() + valid_for.as_secs();
        let sig = hex(&self.signature(order_id, amount_paisa, gateway, expires_at));
        let order: String = form_urlencoded::byte_serialize(order_id.as_bytes()).collect();
        format!("{}/{order}?amount={amount_paisa}&gw={}&exp={expires_at}&sig={sig}", self.base_url, gateway.as_str())
    }

    /// Check the order id from the path and the query string; refuses bad signatures and
    /// expired links.
    pub fn verify(&self, order_id: &str, query: &str) -> Result<PayRequest> {
        let mut amount = None;
        let mut gateway = None;
        let mut expires_at = None;
        let mut sig = None;
        for (key, value) in form_urlencoded::parse(query.trim_start_matches('?').as_bytes()) {
            match key.as_ref() {
                "amount" => amount = value.parse::<u64>().ok(),
                "gw" => gateway = Gateway::parse(&value),
                "exp" => expires_at = value.parse::<u64>().ok(),
                "sig" => sig = Some(value.into_owned()),
                _ => {}
            }
        }
        let (Some(amount), Some(gateway), Some(expires_at), Some(sig)) = (amount, gateway, expires_at, sig) else {
            return Err(Error::Invalid("pay link is incomplete".into()));
        };
        let expected = hex(&self.signature(order_id, amount, gateway, expires_at));
        if !bool::from(subtle::ConstantTimeEq::ct_eq(expected.as_bytes(), sig.to_ascii_lowercase().as_bytes())) {
            return Err(Error::Invalid("pay link signature does not match".into()));
        }
        if now() > expires_at {
            return Err(Error::Invalid("pay link has expired".into()));
        }
        Ok(PayRequest { order_id: order_id.to_owned(), amount_paisa: amount, gateway, expires_at })
    }
}

#[cfg(feature = "pk-payments")]
impl PayRequest {
    /// The JazzCash checkout form for this order; serve
    /// [`HostedForm::to_auto_submit_html`](pk_payments::HostedForm::to_auto_submit_html).
    /// `txn_ref` must be unique per attempt (JazzCash refuses repeats), for example the order id
    /// plus a counter.
    pub fn jazzcash_form(
        &self,
        client: &pk_payments::jazzcash::Client,
        txn_ref: &str,
        description: &str,
    ) -> Result<pk_payments::HostedForm> {
        let request = pk_payments::jazzcash::CheckoutRequest::new(
            txn_ref,
            pk_payments::Paisa::new(self.amount_paisa),
            &self.order_id,
            description,
        );
        client.checkout_form(&request).map_err(|error| Error::Invalid(format!("jazzcash: {error}")))
    }

    /// The Easypaisa checkout form for this order; Easypaisa redirects to `postback_url`.
    pub fn easypaisa_form(
        &self,
        client: &pk_payments::easypaisa::Client,
        postback_url: &str,
    ) -> Result<pk_payments::HostedForm> {
        let request = pk_payments::easypaisa::CheckoutRequest::new(
            &self.order_id,
            pk_payments::Paisa::new(self.amount_paisa),
            postback_url,
        );
        client.checkout_form(&request).map_err(|error| Error::Invalid(format!("easypaisa: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_and_refuses_tampering() {
        let links = PayLinks::new("https://shop.example.com/pay/", "fake-test-signing-key-not-real");
        let url = links.link("A 1/2", 1000, Gateway::Easypaisa, Duration::from_secs(60));
        assert!(url.starts_with("https://shop.example.com/pay/A+1%2F2?amount=1000&gw=easypaisa"));
        let query = url.split_once('?').unwrap().1;
        assert_eq!(links.verify("A 1/2", query).unwrap().gateway, Gateway::Easypaisa);
        assert!(links.verify("A 1/3", query).is_err());
        assert!(links.verify("A 1/2", &query.replace("amount=1000", "amount=1")).is_err());
        assert!(PayLinks::new("x", "other-fake-key").verify("A 1/2", query).is_err());
        let expired = links.link("1", 1, Gateway::Any, Duration::ZERO);
        let q = expired.split_once('?').unwrap().1.replace(&format!("exp={}", now()), "exp=1");
        assert!(links.verify("1", &q).is_err());
    }
}
