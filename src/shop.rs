//! Order updates and cash-on-delivery confirmation for shops.
//!
//! ```
//! use waba::shop::{CodDecision, OrderUpdate, Stage, cod_confirmation};
//!
//! let shipped = OrderUpdate::new("1042", Stage::Shipped { courier: "TCS".into(), tracking_url: Some("https://example.com/t/1042".into()) })
//!     .customer("Ayesha");
//! let in_window = shipped.text();                          // free-form, inside 24 hours
//! let any_time = shipped.template("order_update", "en");   // template, any time
//! let ask = cod_confirmation("1042", "Rs 2,450");          // buttons: Confirm / Cancel
//! # let _ = (in_window, any_time, ask);
//! ```
//!
//! Your template `order_update` must have the named body variables `customer`, `order_id` and
//! `status`. For JazzCash and Easypaisa payment links behind [`payment_link`], see
//! [`crate::paylink`]; carts from your catalog parse with [`Order::from_inbound`].

use crate::message::{Button, Message};
use crate::webhook::Inbound;

/// Where an order is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stage {
    /// Accepted.
    Confirmed,
    /// Packed and waiting for the courier.
    Packed,
    /// With a courier.
    Shipped {
        /// The courier's name.
        courier: String,
        /// A tracking link.
        tracking_url: Option<String>,
    },
    /// Out for delivery today.
    OutForDelivery,
    /// Delivered.
    Delivered,
    /// Cancelled.
    Cancelled {
        /// Why.
        reason: Option<String>,
    },
}

impl Stage {
    fn sentence(&self) -> String {
        match self {
            Self::Confirmed => "is confirmed".into(),
            Self::Packed => "is packed and ready to ship".into(),
            Self::Shipped { courier, .. } => format!("has shipped with {courier}"),
            Self::OutForDelivery => "is out for delivery today".into(),
            Self::Delivered => "has been delivered".into(),
            Self::Cancelled { reason: Some(reason) } => format!("was cancelled: {reason}"),
            Self::Cancelled { reason: None } => "was cancelled".into(),
        }
    }
}

/// An order update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderUpdate {
    /// The order number.
    pub order_id: String,
    /// The stage.
    pub stage: Stage,
    /// The customer's first name.
    pub customer: Option<String>,
}

impl OrderUpdate {
    /// An update.
    pub fn new(order_id: impl Into<String>, stage: Stage) -> Self {
        Self { order_id: order_id.into(), stage, customer: None }
    }

    /// The customer's name.
    #[must_use]
    pub fn customer(mut self, name: impl Into<String>) -> Self {
        self.customer = Some(name.into());
        self
    }

    /// A free-form message (inside the 24-hour window). Shipped updates with a tracking link get a
    /// "Track order" button.
    pub fn text(&self) -> Message {
        let greeting = self.customer.as_ref().map_or_else(String::new, |name| format!("Hi {name}, "));
        let body = format!("{greeting}your order #{} {}.", self.order_id, self.stage.sentence());
        match &self.stage {
            Stage::Shipped { tracking_url: Some(url), .. } => Message::cta_url(body, "Track order", url.clone()),
            _ => Message::text(body),
        }
    }

    /// A template message with named variables `customer`, `order_id` and `status`.
    pub fn template(&self, name: &str, language: &str) -> Message {
        Message::template(name, language).body_named([
            ("customer", self.customer.clone().unwrap_or_else(|| "there".into())),
            ("order_id", self.order_id.clone()),
            ("status", self.stage.sentence()),
        ])
    }
}

const COD_CONFIRM: &str = "waba_cod_confirm:";
const COD_CANCEL: &str = "waba_cod_cancel:";

/// Ask a customer to confirm a cash-on-delivery order before you ship it.
pub fn cod_confirmation(order_id: &str, amount: &str) -> Message {
    Message::buttons(
        format!("Please confirm your cash-on-delivery order #{order_id} for {amount}."),
        [
            Button::new(format!("{COD_CONFIRM}{order_id}"), "Confirm"),
            Button::new(format!("{COD_CANCEL}{order_id}"), "Cancel"),
        ],
    )
    .footer("Reply here if anything is wrong.")
}

/// The customer's answer to [`cod_confirmation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodDecision {
    /// Ship it.
    Confirmed(String),
    /// Don't.
    Cancelled(String),
}

/// Read a button tap from [`cod_confirmation`]; `None` for anything else.
pub fn cod_reply(message: &Inbound) -> Option<CodDecision> {
    let id = message.reply_id()?;
    if let Some(order) = id.strip_prefix(COD_CONFIRM) {
        return Some(CodDecision::Confirmed(order.to_owned()));
    }
    id.strip_prefix(COD_CANCEL).map(|order| CodDecision::Cancelled(order.to_owned()))
}

/// A "Pay now" button for any payment link.
pub fn payment_link(order_id: &str, amount: &str, url: &str) -> Message {
    Message::cta_url(format!("Order #{order_id}: {amount} to pay."), "Pay now", url)
}

/// A cart a customer sent from your catalog.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[non_exhaustive]
pub struct Order {
    /// The catalog.
    pub catalog_id: String,
    /// The customer's note.
    #[serde(default)]
    pub text: Option<String>,
    /// The items.
    #[serde(rename = "product_items", default)]
    pub items: Vec<OrderItem>,
}

/// One line of an [`Order`].
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[non_exhaustive]
pub struct OrderItem {
    /// Your SKU.
    pub product_retailer_id: String,
    /// How many.
    pub quantity: u32,
    /// Price of one, in `currency` (Meta sends a decimal).
    pub item_price: f64,
    /// ISO currency, such as `PKR`.
    pub currency: String,
}

impl Order {
    /// The order in an inbound message, if it is one.
    pub fn from_inbound(message: &Inbound) -> Option<Self> {
        match &message.content {
            crate::webhook::Content::Order(value) => serde_json::from_value(value.clone()).ok(),
            _ => None,
        }
    }

    /// Sum of price × quantity (in the items' currency).
    pub fn total(&self) -> f64 {
        self.items.iter().map(|item| item.item_price * f64::from(item.quantity)).sum()
    }

    /// The total in paisa (or cents), rounded, for payment links.
    pub fn total_minor_units(&self) -> u64 {
        let minor = (self.total() * 100.0).round();
        // Clamped to 0..=u64::MAX first, so the cast cannot wrap.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let minor = minor.clamp(0.0, u64::MAX as f64) as u64;
        minor
    }
}
