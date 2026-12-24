use ::laravel::console::{Console, command};
use ::laravel::container::Inject;

use crate::message::Message;
use crate::numbers::Numbers;

/// Send a test message to check your WhatsApp settings.
#[command("waba:test")]
pub async fn waba_test(
    /// The recipient (E.164, e.g. +15550001111). With a test number it must be in the allowed list.
    #[arg(long)]
    to: String,
    /// The named number to send from.
    #[arg(long)]
    from: Option<String>,
    /// Send this text instead of the `hello_world` template.
    #[arg(long)]
    text: Option<String>,
    console: &mut Console,
    numbers: Inject<Numbers>,
) -> u8 {
    let client = match from.as_deref().map_or_else(|| numbers.default_client(), |name| numbers.get(name)) {
        Ok(client) => client,
        Err(error) => {
            console.error(format!("{error}"));
            return 1;
        }
    };
    console.line(format!("Phone number id: {}", client.phone_number_id()));
    // Outside a 24-hour window only templates arrive; Meta's test numbers ship with `hello_world`.
    let message = text.map_or_else(|| Message::template("hello_world", "en_US"), Message::text);
    match client.send(&to, message).await {
        Ok(response) => {
            console.success(format!("Sent to {to}: {}", response.message_id));
            0
        }
        Err(error) => {
            console.error(format!("Failed: {error}"));
            if error.api().is_some_and(crate::ApiError::is_recipient_not_allowed) {
                console.warn("Add this number to the test number's allowed list in the Meta dashboard (API Setup).");
            }
            1
        }
    }
}

/// List templates, or lint a template JSON file against Meta's review rules.
#[command("waba:templates")]
pub async fn waba_templates(
    /// Lint this file (`{"name","language","category","components"}`) instead of listing.
    #[arg(long)]
    lint: Option<String>,
    console: &mut Console,
    client: Inject<crate::Client>,
) -> u8 {
    if let Some(path) = lint {
        let template = match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| {
            serde_json::from_slice::<crate::templates::NewTemplate>(&bytes).map_err(|e| e.to_string())
        }) {
            Ok(template) => template,
            Err(error) => {
                console.error(format!("{path}: {error}"));
                return 1;
            }
        };
        let lints = template.lint();
        for lint in &lints {
            if lint.error {
                console.error(lint.message.clone());
            } else {
                console.warn(lint.message.clone());
            }
        }
        if lints.iter().any(|l| l.error) {
            return 1;
        }
        console.success("No problems found.");
        return 0;
    }
    match client.templates().list().await {
        Ok(templates) => {
            for t in templates {
                console.line(format!("{}  {}  {}  {}", t.name, t.language, t.status, t.category));
            }
            0
        }
        Err(error) => {
            console.error(format!("Failed: {error}"));
            1
        }
    }
}

/// Send a template to everyone in a CSV, skipping opt-outs; re-run with the same name to resume.
#[command("waba:campaign")]
pub async fn waba_campaign(
    /// Campaign name (letters, digits, - and _).
    #[arg(long)]
    name: String,
    /// CSV with a `to` or `phone` column; other columns become named body variables.
    #[arg(long)]
    csv: String,
    /// Template name.
    #[arg(long)]
    template: String,
    /// Template language.
    #[arg(long, default_value = "en_US")]
    lang: String,
    /// Report without sending.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
    outbox: Inject<crate::outbox::Outbox>,
    store: Inject<std::sync::Arc<dyn crate::store::Store>>,
) -> u8 {
    let recipients = match std::fs::read_to_string(&csv)
        .map_err(|e| e.to_string())
        .and_then(|text| crate::campaign::Recipient::from_csv(&text).map_err(|e| e.to_string()))
    {
        Ok(recipients) => recipients,
        Err(error) => {
            console.error(format!("{csv}: {error}"));
            return 1;
        }
    };
    let report = crate::campaign::Campaign::new(name, (*store).clone())
        .recipients(recipients)
        .message(move |r| {
            let message = Message::template(&template, &lang);
            if r.vars.is_empty() {
                message
            } else {
                message.body_named(r.vars.iter().map(|(k, v)| (k.clone(), v.clone())))
            }
        })
        .dry_run(dry_run)
        .run(&outbox)
        .await;
    match report {
        Ok(report) => {
            console.success(format!(
                "Sent {}, would send {}, opted out {}, already sent {}, capped {}, failed {}.",
                report.sent,
                report.would_send,
                report.skipped_opted_out,
                report.skipped_already_sent,
                report.frequency_capped,
                report.failed.len()
            ));
            for (to, code, message) in &report.failed {
                console.warn(format!("{to}: {code} {message}"));
            }
            u8::from(!report.failed.is_empty())
        }
        Err(error) => {
            console.error(format!("Failed: {error}"));
            1
        }
    }
}
