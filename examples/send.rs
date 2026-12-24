//! Send `hello_world` (or a text with `WABA_TEXT`) from a Meta test number.
//!
//! ```bash
//! WABA_ACCESS_TOKEN=... WABA_PHONE_NUMBER_ID=... WABA_TO=+15550001111 cargo run --example send
//! ```

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let env = |name: &str| std::env::var(name).map_err(|_| format!("set {name}"));
    let client = waba::Client::new(env("WABA_ACCESS_TOKEN")?, env("WABA_PHONE_NUMBER_ID")?)?;
    let message = match std::env::var("WABA_TEXT") {
        Ok(text) => waba::Message::text(text),
        Err(_) => waba::Message::template("hello_world", "en_US"),
    };
    let sent = client.send(&env("WABA_TO")?, message).await?;
    println!("sent {}", sent.message_id);
    Ok(())
}
