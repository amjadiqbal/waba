//! List, create and delete message templates on the Business Account.
//!
//! ```no_run
//! # async fn run(client: waba::Client) -> waba::Result<()> {
//! use waba::templates::{Category, NewTemplate};
//!
//! let created = client
//!     .templates()
//!     .create(&NewTemplate::new("order_shipped", "en_US", Category::Utility)
//!         .body("Your order {{1}} is on its way with {{2}}.", ["#1042", "TCS"]))
//!     .await?;
//! println!("{} is {}", created.id, created.status);
//! # Ok(()) }
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::Client;
use crate::error::{Error, Result};

/// Template calls for one client.
#[derive(Debug, Clone, Copy)]
pub struct Templates<'a> {
    client: &'a Client,
}

/// A template's category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Category {
    /// Order updates, receipts, account alerts.
    Utility,
    /// Offers and announcements.
    Marketing,
    /// One-time passwords.
    Authentication,
}

/// A template as Meta lists it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[non_exhaustive]
pub struct TemplateInfo {
    /// The id.
    pub id: String,
    /// The name.
    #[serde(default)]
    pub name: String,
    /// The language.
    #[serde(default)]
    pub language: String,
    /// `APPROVED`, `PENDING`, `REJECTED`, `PAUSED`, …
    #[serde(default)]
    pub status: String,
    /// The category.
    #[serde(default)]
    pub category: String,
    /// The components.
    #[serde(default)]
    pub components: Vec<Value>,
}

/// The answer to a create.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Created {
    /// The id.
    pub id: String,
    /// Usually `PENDING` (under review) or `APPROVED`.
    #[serde(default)]
    pub status: String,
    /// The category Meta assigned.
    #[serde(default)]
    pub category: String,
}

/// A template to submit for review.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewTemplate {
    name: String,
    language: String,
    category: Category,
    components: Vec<Value>,
}

impl NewTemplate {
    /// A template with no components yet.
    pub fn new(name: impl Into<String>, language: impl Into<String>, category: Category) -> Self {
        Self { name: name.into(), language: language.into(), category, components: Vec::new() }
    }

    /// The body with positional variables and their example values (Meta requires examples).
    #[must_use]
    pub fn body<I, S>(mut self, text: impl Into<String>, examples: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let examples: Vec<String> = examples.into_iter().map(Into::into).collect();
        let mut component = json!({ "type": "BODY", "text": text.into() });
        if !examples.is_empty() {
            component["example"] = json!({ "body_text": [examples] });
        }
        self.components.push(component);
        self
    }

    /// A text header.
    #[must_use]
    pub fn header_text(mut self, text: impl Into<String>) -> Self {
        self.components.push(json!({ "type": "HEADER", "format": "TEXT", "text": text.into() }));
        self
    }

    /// A footer.
    #[must_use]
    pub fn footer(mut self, text: impl Into<String>) -> Self {
        self.components.push(json!({ "type": "FOOTER", "text": text.into() }));
        self
    }

    /// Quick-reply buttons.
    #[must_use]
    pub fn quick_replies<I, S>(mut self, labels: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let buttons: Vec<Value> =
            labels.into_iter().map(|label| json!({ "type": "QUICK_REPLY", "text": label.into() })).collect();
        self.components.push(json!({ "type": "BUTTONS", "buttons": buttons }));
        self
    }

    /// Any raw component.
    #[must_use]
    pub fn component(mut self, component: Value) -> Self {
        self.components.push(component);
        self
    }

    fn validate(&self) -> Result<()> {
        let valid_name = !self.name.is_empty()
            && self.name.len() <= 512
            && self.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !valid_name {
            return Err(Error::Invalid("template names use lowercase letters, digits and underscores".into()));
        }
        let bodies = self.components.iter().filter(|c| c["type"] == "BODY").count();
        if bodies != 1 {
            return Err(Error::Invalid("a template needs exactly one body".into()));
        }
        Ok(())
    }
}

impl<'a> Templates<'a> {
    pub(crate) fn new(client: &'a Client) -> Self {
        Self { client }
    }

    /// Every template, following pagination.
    pub async fn list(&self) -> Result<Vec<TemplateInfo>> {
        let mut path = self.client.waba_path("message_templates?limit=100")?;
        let mut all = Vec::new();
        loop {
            let page = self.client.get(&path).await?;
            if let Some(data) = page.get("data").and_then(Value::as_array) {
                for item in data {
                    all.push(serde_json::from_value(item.clone()).map_err(|error| Error::Decode(error.to_string()))?);
                }
            }
            match page.pointer("/paging/next").and_then(Value::as_str) {
                Some(next) => path = next.to_owned(),
                None => return Ok(all),
            }
        }
    }

    /// Submit a template for review.
    pub async fn create(&self, template: &NewTemplate) -> Result<Created> {
        template.validate()?;
        let body = serde_json::to_value(template).map_err(|error| Error::Invalid(error.to_string()))?;
        let value = self.client.post(&self.client.waba_path("message_templates")?, body).await?;
        serde_json::from_value(value).map_err(|error| Error::Decode(error.to_string()))
    }

    /// Delete every language of a template by name.
    pub async fn delete(&self, name: &str) -> Result<()> {
        self.client.delete(&self.client.waba_path(&format!("message_templates?name={name}"))?).await.map(drop)
    }
}
