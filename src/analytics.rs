//! Spend and template analytics from Meta, and a live [`CostMeter`] from webhooks.
//!
//! ```no_run
//! # async fn run(client: waba::Client) -> waba::Result<()> {
//! use waba::analytics::{Granularity, PricingQuery};
//!
//! let points = client.analytics().pricing(&PricingQuery::new(1_766_000_000, 1_766_600_000, Granularity::Daily)).await?;
//! let total: f64 = points.iter().map(|p| p.cost).sum();
//! println!("spent {total:.2} on {} messages", points.iter().map(|p| p.volume).sum::<u64>());
//! # Ok(()) }
//! ```
//!
//! Meta reports cost in the account's currency. Turn insights on once with
//! [`Analytics::enable_insights`].

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::Client;
use crate::error::{Error, Result};
use crate::webhook::{Event, Status};

/// Bucket size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Granularity {
    /// Half hours.
    HalfHour,
    /// Days.
    Daily,
    /// Months.
    Monthly,
}

impl Granularity {
    fn as_str(self) -> &'static str {
        match self {
            Self::HalfHour => "HALF_HOUR",
            Self::Daily => "DAILY",
            Self::Monthly => "MONTHLY",
        }
    }
}

/// A `pricing_analytics` query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricingQuery {
    start: i64,
    end: i64,
    granularity: Granularity,
    phone_numbers: Vec<String>,
    country_codes: Vec<String>,
    categories: Vec<String>,
    dimensions: Vec<String>,
}

impl PricingQuery {
    /// From `start` to `end` (Unix seconds).
    pub fn new(start: i64, end: i64, granularity: Granularity) -> Self {
        Self {
            start,
            end,
            granularity,
            phone_numbers: Vec::new(),
            country_codes: Vec::new(),
            categories: Vec::new(),
            dimensions: vec!["PRICING_CATEGORY".into(), "COUNTRY".into()],
        }
    }
    /// Only these display numbers.
    pub fn phone_numbers<I: IntoIterator<Item = S>, S: Into<String>>(mut self, numbers: I) -> Self {
        self.phone_numbers = numbers.into_iter().map(Into::into).collect();
        self
    }
    /// Only these two-letter countries.
    pub fn countries<I: IntoIterator<Item = S>, S: Into<String>>(mut self, codes: I) -> Self {
        self.country_codes = codes.into_iter().map(Into::into).collect();
        self
    }
    /// Only these categories: `MARKETING`, `UTILITY`, `AUTHENTICATION`, `SERVICE`…
    pub fn categories<I: IntoIterator<Item = S>, S: Into<String>>(mut self, categories: I) -> Self {
        self.categories = categories.into_iter().map(Into::into).collect();
        self
    }
    /// Break down by these: `COUNTRY`, `PHONE`, `PRICING_CATEGORY`, `PRICING_TYPE`, `TIER`.
    pub fn dimensions<I: IntoIterator<Item = S>, S: Into<String>>(mut self, dimensions: I) -> Self {
        self.dimensions = dimensions.into_iter().map(Into::into).collect();
        self
    }

    fn field(&self) -> String {
        let list = |name: &str, values: &[String], quote: bool| {
            if values.is_empty() {
                return String::new();
            }
            let items: Vec<String> =
                values.iter().map(|v| if quote { format!("\"{v}\"") } else { v.clone() }).collect();
            format!(".{name}([{}])", items.join(","))
        };
        format!(
            "pricing_analytics.start({}).end({}).granularity({}){}{}{}{}",
            self.start,
            self.end,
            self.granularity.as_str(),
            list("phone_numbers", &self.phone_numbers, true),
            list("country_codes", &self.country_codes, true),
            list("pricing_categories", &self.categories, false),
            list("dimensions", &self.dimensions, false),
        )
    }
}

/// One bucket of spend.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct PricePoint {
    /// Bucket start (Unix seconds).
    #[serde(default)]
    pub start: i64,
    /// Bucket end.
    #[serde(default)]
    pub end: i64,
    /// Country, when broken down by it.
    #[serde(default)]
    pub country: Option<String>,
    /// Category, when broken down by it.
    #[serde(default)]
    pub pricing_category: Option<String>,
    /// `REGULAR` or `FREE_CUSTOMER_SERVICE`, `FREE_ENTRY_POINT`.
    #[serde(default)]
    pub pricing_type: Option<String>,
    /// Volume tier.
    #[serde(default)]
    pub tier: Option<String>,
    /// Display number, when broken down by it.
    #[serde(default)]
    pub phone_number: Option<String>,
    /// Messages.
    #[serde(default)]
    pub volume: u64,
    /// Cost in the account's currency.
    #[serde(default)]
    pub cost: f64,
}

/// Analytics for the business account. See the [module docs](self).
#[derive(Debug, Clone, Copy)]
pub struct Analytics<'a> {
    client: &'a Client,
}

impl<'a> Analytics<'a> {
    pub(crate) fn new(client: &'a Client) -> Self {
        Self { client }
    }

    fn waba(self) -> Result<String> {
        self.client.waba_path("").map(|p| p.trim_end_matches('/').to_owned())
    }

    /// Turn on template insights (needed once before template analytics).
    pub async fn enable_insights(&self) -> Result<()> {
        self.client.post(&format!("{}?is_enabled_for_insights=true", self.waba()?), json!({})).await.map(|_| ())
    }

    /// Spend and volume.
    pub async fn pricing(&self, query: &PricingQuery) -> Result<Vec<PricePoint>> {
        let field: String = form_urlencoded::byte_serialize(query.field().as_bytes()).collect();
        let value = self.client.get(&format!("{}?fields={field}", self.waba()?)).await?;
        let mut points = Vec::new();
        for block in value.pointer("/pricing_analytics/data").and_then(Value::as_array).into_iter().flatten() {
            let list = block.get("data_points").cloned().unwrap_or(Value::Array(Vec::new()));
            let mut more: Vec<PricePoint> = serde_json::from_value(list).map_err(|e| Error::Decode(e.to_string()))?;
            points.append(&mut more);
        }
        Ok(points)
    }

    /// Sent, delivered, read, clicked and cost for up to ten templates, daily (raw data points).
    pub async fn templates(&self, template_ids: &[&str], start: i64, end: i64) -> Result<Vec<Value>> {
        if template_ids.is_empty() || template_ids.len() > 10 {
            return Err(Error::Invalid("1-10 template ids per query".into()));
        }
        let ids = serde_json::to_string(template_ids).unwrap_or_default();
        let metrics = r#"["SENT","DELIVERED","READ","CLICKED","COST"]"#;
        let q = form_urlencoded::Serializer::new(String::new())
            .append_pair("start", &start.to_string())
            .append_pair("end", &end.to_string())
            .append_pair("granularity", "DAILY")
            .append_pair("template_ids", &ids)
            .append_pair("metric_types", metrics)
            .finish();
        let mut out = Vec::new();
        let mut next = Some(format!("{}/template_analytics?{q}", self.waba()?));
        while let Some(path) = next {
            let page = self.client.get(&path).await?;
            for block in page.get("data").and_then(Value::as_array).into_iter().flatten() {
                out.extend(block.get("data_points").and_then(Value::as_array).cloned().unwrap_or_default());
            }
            next = page.pointer("/paging/next").and_then(Value::as_str).map(str::to_owned);
        }
        Ok(out)
    }

    /// Compare a template with others over the last 7, 30, 60 or 90 days (raw `data`).
    pub async fn compare_templates(&self, template_id: &str, others: &[&str], start: i64, end: i64) -> Result<Value> {
        let ids = serde_json::to_string(others).unwrap_or_default();
        let q = form_urlencoded::Serializer::new(String::new())
            .append_pair("template_ids", &ids)
            .append_pair("start", &start.to_string())
            .append_pair("end", &end.to_string())
            .finish();
        self.client.get(&format!("{template_id}/compare?{q}")).await
    }
}

/// Counts billable messages live from status webhooks, by pricing category and day.
///
/// Meta puts a `pricing` object on `sent`/`delivered` statuses; the meter counts each message
/// once (by id), so you see spend building up before Meta's analytics catch up. Multiply by
/// your rate card for money.
#[derive(Debug, Default)]
pub struct CostMeter {
    inner: Mutex<Meter>,
}

type Meter = (std::collections::HashSet<String>, BTreeMap<(String, String), Usage>);

/// Messages in one (day, category).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Usage {
    /// Billable messages.
    pub billable: u64,
    /// Ones Meta marked as not billable (free tiers, free entry points).
    pub free: u64,
}

impl CostMeter {
    /// An empty meter.
    pub fn new() -> Self {
        Self::default()
    }

    /// Count a status (anything else is ignored).
    pub fn record(&self, event: &Event) {
        if let Event::Status(status) = event {
            self.record_status(status);
        }
    }

    /// Count a status.
    pub fn record_status(&self, status: &Status) {
        let Some(pricing) = status.raw.get("pricing") else { return };
        let category = pricing.get("category").and_then(Value::as_str).unwrap_or("unknown").to_owned();
        let billable = pricing.get("billable").and_then(Value::as_bool).unwrap_or(true)
            && pricing.get("type").and_then(Value::as_str).is_none_or(|t| t.eq_ignore_ascii_case("regular"));
        let day = day_of(status.timestamp);
        let mut guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.0.insert(status.id.clone()) {
            return;
        }
        let usage = guard.1.entry((day, category)).or_default();
        if billable {
            usage.billable += 1;
        } else {
            usage.free += 1;
        }
    }

    /// Usage by `(YYYY-MM-DD, category)`.
    pub fn usage(&self) -> BTreeMap<(String, String), Usage> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1.clone()
    }

    /// Total billable messages in `category` (`marketing`, `utility`, `authentication`…).
    pub fn billable(&self, category: &str) -> u64 {
        self.usage().iter().filter(|((_, c), _)| c.eq_ignore_ascii_case(category)).map(|(_, u)| u.billable).sum()
    }

    /// Estimate spend with a rate per category (in your currency).
    pub fn estimate(&self, rate: impl Fn(&str) -> f64) -> f64 {
        self.usage().iter().map(|((_, category), usage)| rate(category) * usage.billable as f64).sum()
    }
}

fn day_of(unix: i64) -> String {
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm), UTC.
    let days = unix.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_field_and_dates() {
        let q = PricingQuery::new(1, 2, Granularity::Daily).countries(["PK"]);
        assert_eq!(
            q.field(),
            "pricing_analytics.start(1).end(2).granularity(DAILY).country_codes([\"PK\"]).dimensions([PRICING_CATEGORY,COUNTRY])"
        );
        assert_eq!(day_of(1_766_563_200), "2025-12-24");
        assert_eq!(day_of(0), "1970-01-01");
    }
}
