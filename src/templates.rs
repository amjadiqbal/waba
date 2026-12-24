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

/// A template to submit for review. It also reads from Meta's JSON shape
/// (`{"name", "language", "category", "components"}`), for files and the CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

    /// A URL button; put `{{1}}` at the end of `url` for a variable suffix, with `example`.
    #[must_use]
    pub fn url_button(self, text: impl Into<String>, url: impl Into<String>, example: Option<&str>) -> Self {
        let mut button = json!({ "type": "URL", "text": text.into(), "url": url.into() });
        if let Some(example) = example {
            button["example"] = json!([example]);
        }
        self.push_button(button)
    }

    /// A call button.
    #[must_use]
    pub fn phone_button(self, text: impl Into<String>, phone_number: impl Into<String>) -> Self {
        self.push_button(json!({ "type": "PHONE_NUMBER", "text": text.into(), "phone_number": phone_number.into() }))
    }

    /// A copy-code (coupon) button with an example code.
    #[must_use]
    pub fn copy_code_button(self, example: impl Into<String>) -> Self {
        self.push_button(json!({ "type": "COPY_CODE", "example": example.into() }))
    }

    /// Make it a limited-time offer (marketing; no footer allowed) with a headline of up to 16
    /// characters.
    #[must_use]
    pub fn limited_time_offer(mut self, text: impl Into<String>, has_expiration: bool) -> Self {
        self.components.push(json!({
            "type": "limited_time_offer",
            "limited_time_offer": { "text": text.into(), "has_expiration": has_expiration },
        }));
        self
    }

    fn push_button(mut self, button: Value) -> Self {
        if let Some(buttons) = self
            .components
            .iter_mut()
            .find(|c| c["type"] == "BUTTONS")
            .and_then(|c| c.get_mut("buttons"))
            .and_then(Value::as_array_mut)
        {
            buttons.push(button);
        } else {
            self.components.push(json!({ "type": "BUTTONS", "buttons": [button] }));
        }
        self
    }

    /// Check the template against the rules Meta's review applies, before submitting it.
    /// Errors would be rejected; warnings often lead to rejection or a category change.
    pub fn lint(&self) -> Vec<Lint> {
        let mut out = Vec::new();
        let mut error = |message: String| out.push(Lint { error: true, message });
        let valid_name = !self.name.is_empty()
            && self.name.len() <= 512
            && self.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !valid_name {
            error("the name may only use lowercase letters, digits and underscores (max 512)".into());
        }
        let of = |kind: &'static str| of_type(&self.components, kind);
        let bodies: Vec<&Value> = of("BODY").collect();
        if bodies.len() != 1 {
            error("a template needs exactly one body".into());
        }
        let is_lto = of("limited_time_offer").next().is_some();
        if is_lto {
            if self.category != Category::Marketing {
                error("limited-time offers must be MARKETING".into());
            }
            if of("FOOTER").next().is_some() {
                error("limited-time offers can't have a footer".into());
            }
        }
        if of("carousel").next().is_some() && self.category != Category::Marketing {
            error("carousels must be MARKETING".into());
        }
        for header in of("HEADER") {
            if let Some(text) = header["text"].as_str() {
                if text.chars().count() > 60 {
                    error("the header is longer than 60 characters".into());
                }
                if variables(text).len() > 1 {
                    error("a text header can have at most one variable".into());
                }
            }
        }
        for footer in of("FOOTER") {
            let text = footer["text"].as_str().unwrap_or_default();
            if text.chars().count() > 60 {
                error("the footer is longer than 60 characters".into());
            }
            if !variables(text).is_empty() {
                error("the footer can't have variables".into());
            }
        }
        let mut warnings = Vec::new();
        if let Some(body) = bodies.first() {
            let text = body["text"].as_str().unwrap_or_default();
            let count = text.chars().count();
            if count > 1024 {
                error(format!("the body has {count} characters; Meta allows 1024"));
            }
            let vars = variables(text);
            let numbered: Vec<usize> = vars.iter().filter_map(|v| v.parse().ok()).collect();
            if !numbered.is_empty() {
                let mut sorted = numbered.clone();
                sorted.sort_unstable();
                sorted.dedup();
                if sorted.iter().enumerate().any(|(i, n)| *n != i + 1) {
                    error("numbered variables must run {{1}}, {{2}}, … with no gaps".into());
                }
                let examples = body.pointer("/example/body_text/0").and_then(Value::as_array).map_or(0, Vec::len);
                if examples != sorted.len() {
                    error(format!("{} variables but {examples} example values", sorted.len()));
                }
            }
            let trimmed = text.trim();
            if trimmed.starts_with("{{") || trimmed.ends_with("}}") {
                error("the body can't start or end with a variable".into());
            }
            if text.contains("}} {{") || text.contains("}}{{") {
                warnings.push("two variables side by side are often rejected".to_owned());
            }
            let words = trimmed.split_whitespace().count();
            if !vars.is_empty() && words < vars.len() * 3 + 2 {
                warnings.push("too many variables for the amount of text".to_owned());
            }
            if self.category == Category::Utility {
                let lower = text.to_lowercase();
                let promo = ["sale", "discount", "% off", "offer", "free", "limited time", "buy now", "deal", "coupon"];
                if let Some(word) = promo.iter().find(|w| lower.contains(*w)) {
                    warnings.push(format!("\"{word}\" sounds like marketing; Meta may move it to MARKETING"));
                }
            }
            if text.contains("\n\n\n") {
                warnings.push("more than two line breaks in a row".to_owned());
            }
        }
        let buttons: Vec<&Value> = of("BUTTONS").flat_map(|c| c["buttons"].as_array().into_iter().flatten()).collect();
        let count = |kind: &str| buttons.iter().filter(|b| b["type"] == kind).count();
        if buttons.len() > 10 {
            error("at most 10 buttons".into());
        }
        if count("URL") > 2 {
            error("at most 2 URL buttons".into());
        }
        if count("PHONE_NUMBER") > 1 {
            error("at most 1 phone button".into());
        }
        if count("COPY_CODE") > 1 {
            error("at most 1 copy-code button".into());
        }
        for button in &buttons {
            if button["text"].as_str().is_some_and(|t| t.chars().count() > 25) {
                error("button text is at most 25 characters".into());
            }
            if let Some(url) = button["url"].as_str() {
                if !url.starts_with("https://") && !url.starts_with("http://") {
                    error(format!("button URL `{url}` must start with http(s)://"));
                }
                if url.contains("{{") && !url.trim_end().ends_with("}}") {
                    error("a URL variable must be at the end of the URL".into());
                }
                if url.contains("{{") && button.get("example").is_none() {
                    error("a URL button with a variable needs an example".into());
                }
            }
        }
        out.extend(warnings.into_iter().map(|message| Lint { error: false, message }));
        out
    }

    fn validate(&self) -> Result<()> {
        match self.lint().into_iter().find(|lint| lint.error) {
            Some(lint) => Err(Error::Invalid(lint.message)),
            None => Ok(()),
        }
    }
}

/// One finding of [`NewTemplate::lint`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Lint {
    /// `true`: Meta would reject it; `false`: risky.
    pub error: bool,
    /// What and why.
    pub message: String,
}

fn of_type<'a>(components: &'a [Value], kind: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
    components.iter().filter(move |c| c["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(kind)))
}

fn variables(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        out.push(after[..end].trim().to_owned());
        rest = &after[end + 2..];
    }
    out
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

    /// Templates with this name (every language).
    pub async fn get(&self, name: &str) -> Result<Vec<TemplateInfo>> {
        let name: String = form_urlencoded::byte_serialize(name.as_bytes()).collect();
        let page = self.client.get(&self.client.waba_path(&format!("message_templates?name={name}"))?).await?;
        serde_json::from_value(page.get("data").cloned().unwrap_or(json!([]))).map_err(|e| Error::Decode(e.to_string()))
    }

    /// Change an approved or rejected template's components (and category, while it is not
    /// approved). Meta reviews it again.
    pub async fn edit(&self, template_id: &str, components: &[Value], category: Option<Category>) -> Result<()> {
        let mut body = json!({ "components": components });
        if let Some(category) = category {
            body["category"] = json!(category);
        }
        self.client.post(template_id, body).await.map(drop)
    }

    /// Search Meta's template library (pre-approved utility templates), e.g. `search = "order"`.
    pub async fn library(&self, search: &str, language: Option<&str>) -> Result<Vec<Value>> {
        let mut q = form_urlencoded::Serializer::new(String::new());
        q.append_pair("search", search);
        if let Some(language) = language {
            q.append_pair("language", language);
        }
        let page = self.client.get(&format!("message_template_library?{}", q.finish())).await?;
        Ok(page.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// Create a template from the library; `button_inputs` fills its URL or phone buttons
    /// (Meta's `library_template_button_inputs`).
    pub async fn create_from_library(
        &self,
        name: &str,
        language: &str,
        library_template_name: &str,
        button_inputs: Option<&Value>,
    ) -> Result<Created> {
        let mut body = json!({
            "name": name, "language": language, "category": "UTILITY",
            "library_template_name": library_template_name,
        });
        if let Some(inputs) = button_inputs {
            // Meta takes this as a string holding the JSON array.
            body["library_template_button_inputs"] = json!(inputs.to_string());
        }
        let value = self.client.post(&self.client.waba_path("message_templates")?, body).await?;
        serde_json::from_value(value).map_err(|error| Error::Decode(error.to_string()))
    }

    /// Copy every approved template to another business account (`target` must have its
    /// business account id). Media headers need new examples there, so those are skipped.
    /// Returns `(name, result)` per template.
    pub async fn copy_to(&self, target: &Client) -> Result<Vec<(String, Result<Created>)>> {
        let mut out = Vec::new();
        for template in self.list().await? {
            if template.status != "APPROVED" {
                continue;
            }
            let has_media = template
                .components
                .iter()
                .any(|c| c["type"] == "HEADER" && c["format"].as_str().is_some_and(|f| f != "TEXT"));
            if has_media {
                out.push((
                    template.name,
                    Err(Error::Invalid("media header: upload a new example in the target".into())),
                ));
                continue;
            }
            let body = json!({
                "name": template.name, "language": template.language,
                "category": template.category, "components": template.components,
            });
            let result = match target.waba_path("message_templates") {
                Ok(path) => target
                    .post(&path, body)
                    .await
                    .and_then(|v| serde_json::from_value(v).map_err(|e| Error::Decode(e.to_string()))),
                Err(error) => Err(error),
            };
            out.push((template.name, result));
        }
        Ok(out)
    }

    /// Delete every language of a template by name.
    pub async fn delete(&self, name: &str) -> Result<()> {
        self.client.delete(&self.client.waba_path(&format!("message_templates?name={name}"))?).await.map(drop)
    }
}
