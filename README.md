# waba

**One crate for the WhatsApp Business Cloud API in Rust**: messages of every type, media,
templates with a review linter, signed webhooks with a duplicate guard, a rate-limited outbox,
an inbox that knows the 24-hour window, **broadcast campaigns that respect opt-outs and resume
after a crash**, a **keyword chatbot router with conversation state**, **Flows** (builder,
management and the encrypted data endpoint), the business management API, analytics and a
cost meter, Embedded Signup, catalog and orders, JazzCash/Easypaisa pay links, shared Redis /
SQLite / PostgreSQL stores, a `waba` command-line tool, a fake client for tests, and a
[Laravel Rust](https://laravel.com/rust) integration.

```rust
# async fn run() -> Result<(), Box<dyn std::error::Error>> {
let client = waba::Client::new(std::env::var("WABA_TOKEN")?, "123456789012345")?;
client.send("+15550001111", waba::Message::text("Your order #1042 has shipped.")).await?;
# Ok(()) }
```

> **Unofficial.** Not affiliated with, endorsed by or sponsored by Meta or WhatsApp. `waba`
> uses only Meta's official, documented Cloud API. It never uses WhatsApp Web, so it doesn't
> risk getting your number banned.

[![crates.io](https://img.shields.io/crates/v/waba.svg)](https://crates.io/crates/waba)
[![docs.rs](https://docs.rs/waba/badge.svg)](https://docs.rs/waba)

## Install

```bash
cargo add waba                      # any Rust app
cargo add waba --features laravel   # Laravel Rust app
cargo add waba --features full      # every optional part (Redis, SQLite, Flows crypto, pay links, calling, groups, regex)
cargo install waba --features cli   # the `waba` command
```

| Feature | Adds |
|---|---|
| `laravel` | Laravel Rust provider, channel, routes, events, commands |
| `redis` / `sqlite` / `postgres` | Shared `Store` for dedupe, opt-outs, chatbot state and campaign checkpoints |
| `flows` | Flow endpoint encryption (RSA-OAEP + AES-128-GCM) and key generation |
| `pk-payments` | JazzCash and Easypaisa checkout forms for signed pay links |
| `calling`, `groups` | Calling API and Groups API wrappers |
| `regex` | Regex filters in the router |
| `cli` | The `waba` binary |
| `full` | All of the above except `laravel`, `postgres` and `cli` |

Rust 1.99 or newer, on Tokio. TLS is rustls; nothing links OpenSSL.

## What's inside

| Area | What you get |
|---|---|
| **Messages** | Text (with link preview), image, video, audio, document, sticker (by link or uploaded id), location, contacts, reactions, replies that quote a message, reply buttons, lists, call-to-action links, flows, location requests, templates with positional or named variables, media headers, URL and quick-reply buttons, one-time-password codes. Meta's documented limits are checked **before** sending. |
| **Read receipts** | `mark_read`, and `typing` (read receipt plus typing indicator). |
| **Media** | Upload (multipart), look up, download with the token, delete. |
| **Templates** | List, get, create, edit, delete, copy to another account, the template library, compare. Carousels, limited-time offers, copy-code, URL, phone and push buttons. **`lint()` checks Meta's review rules before you submit** (variable gaps, leading/trailing variables, example counts, button limits, promo words in a UTILITY template…). Typed status, quality and category webhooks. |
| **Campaigns** | `Campaign` sends a template to a CSV or list: validates every message first, drops duplicate numbers, skips opted-out customers, checkpoints each send so a re-run resumes, stops retrying on 131049/131066 (frequency cap) and records 131050 opt-outs. Dry run, CSV/JSON reports. Marketing Messages API (`send_marketing`). |
| **Opt-outs** | `OptOuts` learns from STOP/START keywords, Meta's "Stop promotions" `user_preferences` webhook and error 131050. |
| **Chatbot router** | `Router` with filters (text, keywords, contains, `/command`, regex, button id, media, location, order, flow reply, state, number) combined with `and`/`or`/`not`; per-customer state, `ask()` / `wait_for_reply()`, remembered values, a fallback. |
| **Flows** | A typed Flow JSON builder with validation; create, upload, publish, deprecate, delete; and the encrypted data endpoint (`FlowEndpoint::handle`), health checks, key generation and public-key upload. |
| **Business management** | Business profile, phone numbers (register, PIN, verification codes), QR codes, block/unblock users, app subscriptions and webhook overrides, commerce settings. |
| **Analytics and costs** | Pricing analytics and template analytics, and `CostMeter`, which totals billable messages from status webhooks. |
| **Embedded Signup** | Code exchange, token check and `onboard()` (subscribe app + register number) for Tech Providers. |
| **Shared stores** | `Store` trait with memory, Redis (`SET NX PX`) and SQLite / PostgreSQL backends. |
| **Calling, groups** | Thin, typed wrappers for the official Calling and Groups APIs (feature flags; Meta limits who can use them). |
| **CLI** | `waba send`, `templates list/lint/create`, `media`, `numbers`, `profile`, `qr`, `campaign --csv`, `webhook sign/send/parse`, `flows keygen/upload-key/decrypt`. |
| **Webhooks** | The `hub.challenge` handshake, `X-Hub-Signature-256` checked in constant time over the **raw** body before parsing, several app secrets for rotation, a body size limit, typed events: text, media, location, contacts, reactions, button and list replies, flow answers, template buttons, orders, statuses, errors. Other fields pass through untouched. |
| **Duplicate guard** | Meta delivers some events more than once. `dedupe::only_new` drops repeats (in memory with a TTL, or your own shared store). |
| **Outbox** | Waits for a slot instead of failing: per-number throughput (80/s by default) and Meta's per-customer pair limit (burst 45, then 1 per 6 s). Includes `broadcast` for sending to many customers. |
| **Retries** | Exponential backoff with jitter for rate limits (4, 80007, 130429, 131048, 131056), Meta's temporary errors and 5xx; honours `Retry-After`. |
| **Typed errors** | `is_outside_window`, `is_rate_limit`, `is_invalid_token`, `is_template`, `is_recipient_not_allowed`… |
| **Inbox** | Conversations with unread counts and statuses, and the 24-hour window. `choose(free_form, template)` sends the right one. |
| **Several numbers** | `Numbers` holds named clients; look one up by name or by the phone number id a webhook names. |
| **Shop toolkit** | Catalog, single- and multi-product messages, typed incoming orders with totals, order updates (confirmed → delivered, with a "Track order" button), cash-on-delivery confirmation, and **signed, expiring pay links** that open a JazzCash or Easypaisa checkout (`pk-payments`). |
| **Fake client** | `fake::Fake` records every request and returns realistic answers or the error you choose. Your tests never call Meta. |
| **Laravel Rust** | Config from `.env` (store picked by `WABA_STORE`), a service provider, the `WhatsApp` notification channel (route `"support:+1555…"` picks a number; falls back to a template outside the window or on error 131047), webhook routes that check signatures, drop duplicates, fill the inbox, record opt-outs and costs, route to your chatbot and dispatch events (messages, statuses, template updates, opt-outs), flow endpoint, signup and pay routes, and `waba:test`, `waba:templates`, `waba:campaign`. |
| **Security** | `#![forbid(unsafe_code)]`. Tokens and secrets are redacted in `Debug`, and errors never carry URLs or headers. |

## How it compares

Each row was checked against the crate or package itself in December 2026. ✅ = built in,
➖ = partly, ❌ = not built in.

| | **waba** | [whatsapp-cloud] + [laravel-whatsapp-cloud] (Rust) | [laravel-whatsapp] (Rust) | [netflie/whatsapp-cloud-api] (PHP) | [whatsapp-api-js] (Node) | [pywa] (Python) |
|---|---|---|---|---|---|---|
| Official Cloud API only | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| All message types incl. buttons, lists, flows | ✅ | ✅ | ❌ text, media, template | ✅ | ✅ | ✅ |
| Limits checked before sending | ✅ | ✅ | ➖ text length | ❌ | ➖ | ➖ |
| Typed send results and errors | ✅ | ✅ | ❌ JSON values | ❌ | ✅ | ✅ |
| Media upload / download | ✅ | ✅ | ❌ | ✅ | ✅ | ✅ |
| Template management | ✅ incl. library, edit, copy, compare | ✅ | ❌ | ❌ | ❌ | ✅ |
| **Template review linter** | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| Webhook signature over raw body | ✅ | ✅ | ✅ | ❌ | ✅ | ✅ |
| Secret rotation | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ |
| **Duplicate-event guard** | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| **Rate-limited outbox (throughput + pair limit)** | ✅ | ❌ retries only | ➖ retries | ❌ | ❌ | ❌ |
| Retries with backoff and `Retry-After` | ✅ | ✅ | ➖ fixed sleep | ❌ | ❌ | ❌ |
| **Inbox with 24-hour window** | ✅ | ➖ conversations | ❌ | ❌ | ❌ | ❌ |
| **Shop toolkit (orders, COD, pay links)** | ✅ | ➖ India/Brazil payments | ❌ | ❌ | ❌ | ❌ |
| Several numbers | ✅ | ✅ | ❌ | ❌ | ✅ | ✅ |
| Fake client for tests | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ |
| Laravel Rust channel + webhook events | ✅ | ✅ | ✅ | n/a | n/a | n/a |
| Template fallback outside 24 h window | ✅ also on error 131047 | ✅ | ❌ | n/a | n/a | n/a |
| **Campaigns with opt-outs, resume, frequency caps** | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |
| Chatbot router with state | ✅ | ❌ | ❌ | ❌ | ➖ | ✅ filters + listeners |
| Flows builder + encrypted endpoint | ✅ | ➖ | ❌ | ❌ | ✅ | ✅ |
| Shared Redis / SQL stores | ✅ | ➖ | ❌ | ❌ | ❌ | ❌ |
| Business profile, numbers, QR, blocking | ✅ | ✅ | ❌ | ✅ some | ✅ some | ✅ |
| Analytics + cost meter | ✅ | ➖ analytics | ❌ | ❌ | ❌ | ❌ |
| Embedded Signup | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ |
| Calling, groups | ✅ (features) | ✅ | ❌ | ❌ | ➖ | ✅ calling |
| Command-line tool | ✅ | ❌ | ❌ | ❌ | ❌ | ❌ |

Every other endpoint is still one call away through `client.get` / `post` / `delete`. The full
matrix across 20+ packages, with sources, is in the repository's research notes.

[whatsapp-cloud]: https://crates.io/crates/whatsapp-cloud
[laravel-whatsapp-cloud]: https://crates.io/crates/laravel-whatsapp-cloud
[laravel-whatsapp]: https://crates.io/crates/laravel-whatsapp
[netflie/whatsapp-cloud-api]: https://github.com/netflie/whatsapp-cloud-api
[whatsapp-api-js]: https://github.com/Secreto31126/whatsapp-api-js
[pywa]: https://github.com/david-lev/pywa

## Examples

### Every kind of message

```rust,no_run
use waba::{Client, Message};
use waba::message::{Button, Row, Section};

# async fn run(client: Client) -> waba::Result<()> {
let to = "+15550001111";
client.send(to, Message::image_url("https://example.com/menu.jpg").caption("Today's menu")).await?;
client.send(to, Message::buttons("Table for 4 at 7:30?", [Button::new("yes", "Book it"), Button::new("no", "Not now")])).await?;
client.send(to, Message::list("What would you like?", "Menu", [
    Section::new("Pizza", [Row::new("p1", "Margherita").description("Tomato, mozzarella")]),
])).await?;
client.send(to, Message::cta_url("Your receipt is ready.", "Open receipt", "https://example.com/r/1042")).await?;
client.send(to, Message::template("order_update", "en").body_text(["Ayesha", "#1042"])).await?;
client.reply(to, "wamid.ABC", Message::reaction("wamid.ABC", "👍")).await?;
# Ok(()) }
```

### Receive webhooks (any framework)

```rust,no_run
use waba::dedupe::{MemoryDedupe, only_new};
use waba::webhook::{Event, Verifier};

# async fn run(raw_body: &[u8], signature: Option<&str>, query: &str) -> Result<(), waba::webhook::WebhookError> {
let verifier = Verifier::new(std::env::var("WABA_VERIFY_TOKEN").unwrap_or_default(), std::env::var("WABA_APP_SECRET").unwrap_or_default());
let seen = MemoryDedupe::default();

// GET /webhook  -> reply with the challenge as plain text
let challenge = verifier.challenge(query)?;

// POST /webhook -> raw bytes plus the X-Hub-Signature-256 header
for event in only_new(&seen, verifier.receive(raw_body, signature)?).await {
    match event {
        Event::Message(message) => println!("{} wrote {:?}", message.from, message.text()),
        Event::Status(status) => println!("{} is {}", status.id, status.status.as_str()),
        _ => {}
    }
}
# let _ = challenge; Ok(()) }
```

Answer `200` quickly and do slow work in the background; Meta retries slow or failed
deliveries, and the duplicate guard drops the repeats.

### Stay inside the limits

```rust,no_run
use waba::outbox::{Limits, Outbox};

# async fn run(client: waba::Client, customers: Vec<String>) {
let outbox = Outbox::new(client, Limits::default());
for (to, result) in outbox.broadcast(customers, waba::Message::template("weekly_offer", "en")).await {
    if let Err(error) = result { eprintln!("{to}: {error}"); }
}
# }
```

### A shop

```rust,no_run
use waba::shop::{cod_confirmation, cod_reply, CodDecision, OrderUpdate, Stage};

# async fn run(client: waba::Client, inbox: waba::inbox::Inbox, message: waba::webhook::Inbound) -> waba::Result<()> {
client.send("+923001234567", cod_confirmation("1042", "Rs 2,450")).await?;

// later, in the webhook:
if let Some(CodDecision::Confirmed(order)) = cod_reply(&message) {
    let update = OrderUpdate::new(order, Stage::Packed);
    let reply = inbox.choose(&message.from, update.text(), update.template("order_update", "en"));
    client.send(&message.from, reply).await?;
}
# Ok(()) }
```

### A campaign that respects opt-outs

```rust
use std::sync::Arc;
use waba::campaign::{Campaign, Recipient};
use waba::store::MemoryStore;
# async fn run(outbox: waba::outbox::Outbox, csv: &str) -> waba::Result<()> {
let report = Campaign::new("december-sale", Arc::new(MemoryStore::new()))
    .recipients(Recipient::from_csv(csv)?)          // columns: phone,name
    .message(|r| waba::Message::template("december_sale", "en_US")
        .body_named([("name", r.vars["name"].clone())]))
    .run(&outbox)
    .await?;
println!("sent {}, skipped {} opted out", report.sent, report.skipped_opted_out);
# Ok(()) }
```

Run it again with the same name after a crash and it carries on where it stopped. Use a Redis
or database store to share opt-outs and checkpoints between servers.

### A chatbot

```rust
use std::sync::Arc;
use waba::router::{Ctx, Filter, Router};
# fn build(client: waba::Client) -> Router {
Router::new(client, Arc::new(waba::store::MemoryStore::new()))
    .on(Filter::keywords(["hi", "hello", "menu"]), |ctx: Ctx| async move {
        ctx.reply(waba::Message::text("Reply 1 for orders, 2 for support.")).await?;
        Ok(())
    })
    .on(Filter::text_eq("1"), |ctx: Ctx| async move {
        let answer = ctx.ask(waba::Message::text("Your order number?"), std::time::Duration::from_secs(300)).await?;
        if let Some(order) = answer.as_ref().and_then(|m| m.text()) {
            ctx.reply(waba::Message::text(format!("Looking up {order}…"))).await?;
        }
        Ok(())
    })
# }
```

### The command line

```bash
export WABA_ACCESS_TOKEN=... WABA_PHONE_NUMBER_ID=... WABA_BUSINESS_ACCOUNT_ID=...
waba send --to +15550001111 --template hello_world
waba templates lint order_update.json
waba campaign --name dec-sale --csv customers.csv --template december_sale --named --dry-run
waba webhook send http://127.0.0.1:8000/api/whatsapp/webhook sample.json --secret "$WABA_APP_SECRET"
waba flows keygen && waba flows upload-key flows-public.pem
```

### Test without Meta

```rust
# #[tokio::main(flavor = "current_thread")] async fn main() -> waba::Result<()> {
let fake = waba::fake::Fake::new();
fake.client().send("+15550001111", "Hello").await?;
fake.assert_sent_to("15550001111");
# Ok(()) }
```

### Laravel Rust

```rust,ignore
// src/app.rs
Application::configure()
    .with_providers(|providers| { providers.add(waba::laravel::WabaServiceProvider); })
    .with_routing(|routing| {
        routing.api(|route| {
            route.get("/whatsapp/webhook", waba::laravel::verify_webhook);
            route.post("/whatsapp/webhook", waba::laravel::handle_webhook);
        });
    })

// a notification
#[notification]
impl OrderShipped {
    #[via(WhatsApp)]
    fn whatsapp(&self) -> WabaMessage {
        WabaMessage::new(Message::text(format!("Order #{} has shipped.", self.id)))
            .or_template(Message::template("order_update", "en").body_text([self.id.to_string()]))
    }
}

impl Receives<WhatsApp> for User {
    fn route(&self) -> Option<String> { self.phone.clone() }
}

// a listener
async fn on_message(event: Event<WabaMessageReceived>, client: Inject<waba::Client>) -> laravel::Result<()> {
    client.typing(&event.message.id).await?;
    Ok(())
}
```

```bash
cargo run -- waba:test --to=+15550001111
```

`.env`:

```dotenv
WABA_ACCESS_TOKEN=
WABA_PHONE_NUMBER_ID=
WABA_BUSINESS_ACCOUNT_ID=
WABA_NUMBERS=            # optional: support=1234567890,sales=2345678901
WABA_VERIFY_TOKEN=
WABA_APP_SECRET=
WABA_APP_SECRET_PREVIOUS=
```

## Setting up Meta

See [docs/meta-setup.md](docs/meta-setup.md): a developer app, the free test number, a
token, the webhook and your first message, in about 15 minutes.

## Roadmap

- 0.3: Laravel Rust admin screens (campaigns, conversations, templates), a webhook replay
  queue, and Payments API flows where Meta opens them to more countries.

## Custom Development

[Hire me on Upwork](https://www.upwork.com/freelancers/amjadkhatri) for:
- Package integration
- Custom feature development
- Technical consultation
- Project implementation

## Community Support

- [Discord Community](https://discord.com/channels/1352854772859932702/1352854916690874388)
- [Documentation](https://docs.rs/waba)
- [GitHub Issues](https://github.com/amjadiqbal/waba/issues)

For priority support and enterprise solutions, please reach out via Upwork for direct assistance.

## License

MIT. WhatsApp is a trademark of Meta Platforms, Inc. This project is independent and
unofficial.
