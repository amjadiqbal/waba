# Setting up Meta's WhatsApp Cloud API (test number)

About 15 minutes. Meta gives every developer app a free **test number** that can message up to
five verified phone numbers. You don't need a business verification to start.

Screens and labels change; if one has moved, follow Meta's own guide:
<https://developers.facebook.com/docs/whatsapp/cloud-api/get-started>.

## 1. Create the app

1. Sign in at <https://developers.facebook.com> with a Facebook account and accept the
   developer terms.
2. **My Apps → Create app.** Choose the **Connect with customers through WhatsApp** use case
   (older screens: type **Business**), name it, and pick or create a Business portfolio.
3. In the app, open **WhatsApp → API Setup**. Meta creates a test business account and a
   **test number**.

## 2. Copy the ids and a token

On **API Setup**:

- **Phone number ID** → `WABA_PHONE_NUMBER_ID` (the id, not the phone number).
- **WhatsApp Business Account ID** → `WABA_BUSINESS_ACCOUNT_ID`.
- **Temporary access token** (valid 24 hours) → `WABA_ACCESS_TOKEN`.

For anything longer-lived, create a **System user** in Business Settings → Users → System
users, give it the app and the WhatsApp account with *full control*, and generate a token with
`whatsapp_business_messaging` and `whatsapp_business_management`.

## 3. Allow your own phone

Under **To**, add your phone number and confirm the code WhatsApp sends. The test number can
message only numbers on this list (otherwise error 131030).

## 4. Send the first message

Outside a conversation only templates arrive, and every test account has `hello_world`:

```rust,no_run
# async fn run() -> waba::Result<()> {
let client = waba::Client::new(std::env::var("WABA_ACCESS_TOKEN").unwrap_or_default(), std::env::var("WABA_PHONE_NUMBER_ID").unwrap_or_default())?;
client.send("+15550001111", waba::Message::template("hello_world", "en_US")).await?;
# Ok(()) }
```

Reply to it from your phone. For the next 24 hours you can send any message type.

## 5. Webhooks

1. Your endpoint needs public HTTPS. For local work use a tunnel (Cloudflare Tunnel, ngrok).
2. **WhatsApp → Configuration → Webhook → Edit**: callback URL
   `https://<your-host>/whatsapp/webhook`, and a verify token you make up →
   `WABA_VERIFY_TOKEN`. Meta calls your `GET` route; `Verifier::challenge` answers it.
3. **Webhook fields → messages → Subscribe.**
4. **App settings → Basic → App secret → Show** → `WABA_APP_SECRET`. Every `POST` is signed
   with it, and `Verifier::receive` checks the signature over the raw body.

Rotating the secret: set the new one as `WABA_APP_SECRET` and the old one as
`WABA_APP_SECRET_PREVIOUS` until Meta signs with the new one, then remove the old one.

## 6. Going live

Add a real number (it must not be in use on the WhatsApp apps), verify your business, set a
display name, and add a payment method in WhatsApp Manager. Meta charges per delivered
message by category (marketing, utility, authentication, service) and by the recipient's
country. Since 1 October 2026 each number gets 1,000 free service messages a month, and replies
after Click-to-WhatsApp ads stay free in their entry-point window. `waba::analytics::CostMeter`
reads Meta's own `billable` flag from each status, so its totals follow whatever the current
rules are. Meta also plans to move marketing messages to the Marketing Messages API
(`client.send_marketing`) by October 2027. Check Meta's current pricing page before you launch:
<https://developers.facebook.com/documentation/business-messaging/whatsapp/pricing>.

## Common errors

| Code | Meaning | What to do |
|---|---|---|
| 190 | Token invalid or expired | New token; use a system user token in production |
| 131030 | Recipient not allowed | Add the number under API Setup → To |
| 131047 | More than 24 hours since the customer wrote | Send a template (`Inbox::choose` does this) |
| 131026 | Message undeliverable | The number isn't on WhatsApp, or the customer must accept new terms |
| 131056 | Too many messages to one customer | `Outbox` spaces them for you |
| 130429 | Throughput limit | `Outbox` and the retry policy handle it |
| 132001 | Template doesn't exist in that language | Check the name and language code |
