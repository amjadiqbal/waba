//! Broadcast campaigns that respect opt-outs, Meta's limits, and can resume after a crash.
//!
//! ```no_run
//! # async fn run(outbox: waba::outbox::Outbox) -> waba::Result<()> {
//! use std::sync::Arc;
//! use waba::campaign::{Campaign, Recipient};
//! use waba::store::MemoryStore;
//! use waba::Message;
//!
//! let store = Arc::new(MemoryStore::new());
//! let report = Campaign::new("eid-sale-2026", store)
//!     .recipients([
//!         Recipient::new("+923001234567").var("name", "Ayesha"),
//!         Recipient::new("+923007654321").var("name", "Bilal"),
//!     ])
//!     .message(|r| Message::template("eid_sale", "en").body_named([("name", r.get("name").unwrap_or("there"))]))
//!     .run(&outbox)
//!     .await?;
//! println!("{} sent, {} opted out, {} failed", report.sent, report.skipped_opted_out, report.failed.len());
//! std::fs::write("report.csv", report.to_csv()).ok();
//! # Ok(()) }
//! ```
//!
//! Before each send the campaign checks the opt-out list ([`crate::optout`]) and its own
//! checkpoint, so running it again after a crash only sends to those not reached yet. Error
//! 131050 records an opt-out; 131049 (Meta's per-user marketing limit) is reported as
//! `frequency_capped` and not retried.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use crate::error::Result;
use crate::message::Message;
use crate::optout::OptOuts;
use crate::outbox::Outbox;
use crate::store::Store;

/// One customer and their template variables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Recipient {
    /// Their number or WhatsApp id.
    pub to: String,
    /// Variables for the message builder.
    pub vars: BTreeMap<String, String>,
}

impl Recipient {
    /// A recipient with no variables.
    pub fn new(to: impl Into<String>) -> Self {
        Self { to: to.into(), vars: BTreeMap::new() }
    }

    /// Add a variable.
    pub fn var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.vars.insert(key.into(), value.into());
        self
    }

    /// A variable.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }

    /// Read recipients from CSV text with a header row; the column named `to` (or `phone`) is
    /// the number and every other column becomes a variable. Quoted fields are supported.
    pub fn from_csv(text: &str) -> Result<Vec<Self>> {
        let mut rows = parse_csv(text).into_iter();
        let header = rows.next().unwrap_or_default();
        let to_column = header
            .iter()
            .position(|h| h.eq_ignore_ascii_case("to") || h.eq_ignore_ascii_case("phone"))
            .ok_or_else(|| crate::Error::Invalid("CSV needs a `to` or `phone` column".into()))?;
        Ok(rows
            .filter(|row| row.iter().any(|cell| !cell.is_empty()))
            .map(|row| {
                let mut recipient = Self::new(row.get(to_column).cloned().unwrap_or_default());
                for (index, name) in header.iter().enumerate() {
                    if index != to_column {
                        recipient.vars.insert(name.clone(), row.get(index).cloned().unwrap_or_default());
                    }
                }
                recipient
            })
            .collect())
    }
}

/// What happened to one recipient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Outcome {
    /// Accepted by Meta; holds the message id.
    Sent(String),
    /// Would be sent (dry run).
    WouldSend,
    /// On the opt-out list.
    OptedOut,
    /// Already sent by an earlier run.
    AlreadySent,
    /// Meta's per-user marketing limit (131049).
    FrequencyCapped,
    /// Failed; holds the error code (0 if not an API error) and message.
    Failed(i64, String),
}

/// One row of the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// The recipient.
    pub to: String,
    /// The outcome.
    pub outcome: Outcome,
}

/// The result of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Report {
    /// The campaign's name.
    pub name: String,
    /// Sent now.
    pub sent: usize,
    /// Would be sent (dry run).
    pub would_send: usize,
    /// Skipped: opted out.
    pub skipped_opted_out: usize,
    /// Skipped: sent by an earlier run.
    pub skipped_already_sent: usize,
    /// Held back by Meta's per-user marketing limit.
    pub frequency_capped: usize,
    /// Failed: (recipient, code, message).
    pub failed: Vec<(String, i64, String)>,
    /// Every recipient, in input order.
    pub rows: Vec<Row>,
}

impl Report {
    /// The report as CSV: `to,outcome,detail`.
    pub fn to_csv(&self) -> String {
        let mut out = String::from("to,outcome,detail\n");
        for row in &self.rows {
            let (outcome, detail) = match &row.outcome {
                Outcome::Sent(id) => ("sent", id.clone()),
                Outcome::WouldSend => ("would_send", String::new()),
                Outcome::OptedOut => ("opted_out", String::new()),
                Outcome::AlreadySent => ("already_sent", String::new()),
                Outcome::FrequencyCapped => ("frequency_capped", "131049".into()),
                Outcome::Failed(code, message) => ("failed", format!("{code}: {message}")),
            };
            out.push_str(&format!("{},{outcome},{}\n", csv_cell(&row.to), csv_cell(&detail)));
        }
        out
    }

    /// The report as JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

type Builder = Arc<dyn Fn(&Recipient) -> Message + Send + Sync>;

/// A campaign: a name (its checkpoint key), recipients and a message per recipient.
pub struct Campaign<S> {
    name: String,
    store: S,
    recipients: Vec<Recipient>,
    builder: Option<Builder>,
    dry_run: bool,
    checkpoint_ttl: Duration,
    respect_optouts: bool,
}

impl<S> std::fmt::Debug for Campaign<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Campaign")
            .field("name", &self.name)
            .field("recipients", &self.recipients.len())
            .finish_non_exhaustive()
    }
}

impl<S: Store + Clone + 'static> Campaign<S> {
    /// A campaign named `name` (letters, digits, `-`, `_`), keeping state in `store`.
    pub fn new(name: impl Into<String>, store: S) -> Self {
        Self {
            name: name.into(),
            store,
            recipients: Vec::new(),
            builder: None,
            dry_run: false,
            checkpoint_ttl: Duration::from_secs(30 * 24 * 3600),
            respect_optouts: true,
        }
    }

    /// Add recipients. Duplicates (after normalizing the number) are sent once.
    pub fn recipients(mut self, recipients: impl IntoIterator<Item = Recipient>) -> Self {
        self.recipients.extend(recipients);
        self
    }

    /// How to build each message.
    pub fn message(mut self, builder: impl Fn(&Recipient) -> Message + Send + Sync + 'static) -> Self {
        self.builder = Some(Arc::new(builder));
        self
    }

    /// Check everything and report, but send nothing.
    pub fn dry_run(mut self, enabled: bool) -> Self {
        self.dry_run = enabled;
        self
    }

    /// How long the "already sent" checkpoint is kept (30 days by default).
    pub fn checkpoint_ttl(mut self, ttl: Duration) -> Self {
        self.checkpoint_ttl = ttl;
        self
    }

    /// Send to opted-out customers too. Only for non-marketing messages, such as a recall notice.
    pub fn ignore_optouts(mut self) -> Self {
        self.respect_optouts = false;
        self
    }

    /// Run it.
    pub async fn run(self, outbox: &Outbox) -> Result<Report> {
        if self.name.is_empty() || !self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(crate::Error::Invalid(format!("campaign name must be letters, digits, - or _: {}", self.name)));
        }
        let builder = self.builder.clone().ok_or_else(|| crate::Error::Invalid("campaign has no message".into()))?;
        let optouts = OptOuts::new(self.store.clone());
        let mut report = Report { name: self.name.clone(), ..Report::default() };

        // Validate every message first: a bad template variable fails before anything is sent.
        let mut planned = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for recipient in &self.recipients {
            let to = crate::client::normalize_recipient(&recipient.to)?;
            if !seen.insert(to.clone()) {
                continue;
            }
            let message = builder(recipient);
            message.validate()?;
            planned.push((to, message));
        }

        let mut tasks = tokio::task::JoinSet::new();
        let mut outcomes: Vec<Option<Outcome>> = vec![None; planned.len()];
        for (index, (to, message)) in planned.iter().cloned().enumerate() {
            if self.respect_optouts && optouts.is_opted_out(&to).await? {
                outcomes[index] = Some(Outcome::OptedOut);
                continue;
            }
            let checkpoint = format!("waba:campaign:{}:{to}", self.name);
            if self.store.get(&checkpoint).await?.is_some() {
                outcomes[index] = Some(Outcome::AlreadySent);
                continue;
            }
            if self.dry_run {
                outcomes[index] = Some(Outcome::WouldSend);
                continue;
            }
            let outbox = outbox.clone();
            let store = self.store.clone();
            let ttl = self.checkpoint_ttl;
            let optouts = optouts.clone();
            tasks.spawn(async move {
                let outcome = match outbox.send(&to, message).await {
                    Ok(sent) => {
                        if let Err(error) = store.put(&checkpoint, &sent.message_id, Some(ttl)).await {
                            tracing::warn!(%error, "waba: campaign checkpoint not saved");
                        }
                        Outcome::Sent(sent.message_id)
                    }
                    Err(error) if error.api().is_some_and(crate::ApiError::is_frequency_capped) => {
                        Outcome::FrequencyCapped
                    }
                    Err(error) => {
                        let _ = optouts.observe_error(&to, &error).await;
                        if error.api().is_some_and(crate::ApiError::is_marketing_opt_out) {
                            Outcome::OptedOut
                        } else {
                            Outcome::Failed(error.code().unwrap_or(0), error.to_string())
                        }
                    }
                };
                (index, outcome)
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Ok((index, outcome)) = joined {
                outcomes[index] = Some(outcome);
            }
        }

        for ((to, _), outcome) in planned.into_iter().zip(outcomes) {
            let outcome = outcome.unwrap_or_else(|| Outcome::Failed(0, "task panicked".into()));
            match &outcome {
                Outcome::Sent(_) => report.sent += 1,
                Outcome::WouldSend => report.would_send += 1,
                Outcome::OptedOut => report.skipped_opted_out += 1,
                Outcome::AlreadySent => report.skipped_already_sent += 1,
                Outcome::FrequencyCapped => report.frequency_capped += 1,
                Outcome::Failed(code, message) => report.failed.push((to.clone(), *code, message.clone())),
            }
            report.rows.push(Row { to, outcome });
        }
        Ok(report)
    }
}

fn csv_cell(text: &str) -> String {
    // Quote when needed, and defuse spreadsheet formulas.
    let text = if text.starts_with(['=', '+', '-', '@']) && !text.starts_with('+') || text.starts_with('=') {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if text.contains([',', '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            ('"', true) => quoted = false,
            ('"', false) if cell.is_empty() => quoted = true,
            (',', false) => row.push(std::mem::take(&mut cell).trim().to_owned()),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut cell).trim().to_owned());
                rows.push(std::mem::take(&mut row));
            }
            (c, _) => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell.trim().to_owned());
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_csv() {
        let rows =
            Recipient::from_csv("\u{feff}name,phone\n\"Khan, A\",+923001112222\n\nBilal,923003334444\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].to, "+923001112222");
        assert_eq!(rows[0].get("name"), Some("Khan, A"));
        assert!(Recipient::from_csv("name\nx\n").is_err());
    }

    #[test]
    fn csv_cells_are_safe() {
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("=1+1"), "'=1+1");
        assert_eq!(csv_cell("+923001112222"), "+923001112222");
    }
}
