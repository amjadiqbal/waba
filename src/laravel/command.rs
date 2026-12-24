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
