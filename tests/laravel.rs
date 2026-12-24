//! The `laravel` feature inside a real Laravel Rust application.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::notification;
use laravel::notification::Receives;
use laravel::testing::prelude::*;
use waba::fake::Fake;
use waba::inbox::Inbox;
use waba::laravel::{WabaMessage, WabaMessageReceived, WabaServiceProvider, WhatsApp};
use waba::webhook::sign;
use waba::{Message, Numbers};

const SECRET: &str = "fake-app-secret";
const VERIFY: &str = "fake-verify-token";

static RECEIVED: AtomicUsize = AtomicUsize::new(0);

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("WABA_ACCESS_TOKEN", "fake-test-token-not-real"),
            ("WABA_PHONE_NUMBER_ID", "100000000000001"),
            ("WABA_NUMBERS", "support=100000000000002"),
            ("WABA_VERIFY_TOKEN", VERIFY),
            ("WABA_APP_SECRET", SECRET),
        ])
        .with_providers(|providers| {
            providers.add(WabaServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.get("/whatsapp/webhook", waba::laravel::verify_webhook);
                route.post("/whatsapp/webhook", waba::laravel::handle_webhook);
            });
        })
        .with_events(|events, _| {
            events.listen(async |event: Event<WabaMessageReceived>| {
                assert_eq!(event.message.from, "15550001111");
                RECEIVED.fetch_add(1, Ordering::SeqCst);
                laravel::Result::<()>::Ok(())
            });
        })
}

fn create() -> Application {
    configure().create()
}

fn fixture() -> String {
    std::fs::read_to_string(format!("{}/fixtures/webhooks/text_message.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[laravel::test(app = create)]
async fn answers_the_handshake(app: Application) {
    app.get(format!("/api/whatsapp/webhook?hub.mode=subscribe&hub.verify_token={VERIFY}&hub.challenge=1158201444"))
        .await
        .assert_ok()
        .assert_see("1158201444");
    app.get("/api/whatsapp/webhook?hub.mode=subscribe&hub.verify_token=wrong&hub.challenge=1").await.assert_status(403);
}

#[laravel::test(app = create)]
async fn verifies_dedupes_and_dispatches(app: Application) {
    let body = fixture();
    let signature = sign(body.as_bytes(), SECRET);
    let before = RECEIVED.load(Ordering::SeqCst);

    app.post("/api/whatsapp/webhook")
        .header("content-type", "application/json")
        .header("x-hub-signature-256", signature.as_str())
        .body(body.clone())
        .await
        .assert_ok();
    // Meta delivers the same notification again: accepted, not handled twice.
    app.post("/api/whatsapp/webhook")
        .header("content-type", "application/json")
        .header("x-hub-signature-256", signature.as_str())
        .body(body.clone())
        .await
        .assert_ok();
    assert_eq!(RECEIVED.load(Ordering::SeqCst) - before, 1);

    let inbox = app.scope(async || laravel::resolve::<Arc<Inbox>>().await).await.unwrap();
    assert_eq!(inbox.conversation("15550001111").unwrap().unread, 1);
}

#[laravel::test(app = create)]
async fn refuses_bad_signatures(app: Application) {
    app.post("/api/whatsapp/webhook")
        .header("content-type", "application/json")
        .header("x-hub-signature-256", sign(b"other", SECRET).as_str())
        .body(fixture())
        .await
        .assert_status(401);
    app.post("/api/whatsapp/webhook")
        .header("content-type", "application/json")
        .body(fixture())
        .await
        .assert_status(401);
}

#[laravel::test(app = create)]
async fn reads_numbers_from_the_environment(app: Application) {
    let numbers = app.scope(async || laravel::resolve::<Numbers>().await).await.unwrap();
    assert_eq!(numbers.default_client().unwrap().phone_number_id(), "100000000000001");
    assert_eq!(numbers.get("support").unwrap().phone_number_id(), "100000000000002");
}

// ---- the notification channel ------------------------------------------------------------

struct Customer {
    phone: Option<String>,
}

impl Receives<WhatsApp> for Customer {
    fn route(&self) -> Option<String> {
        self.phone.clone()
    }
}

struct OrderShipped {
    id: u32,
}

#[notification]
impl OrderShipped {
    #[via(WhatsApp)]
    fn whatsapp(&self, _customer: &Customer) -> WabaMessage {
        WabaMessage::new(Message::text(format!("Order #{} has shipped.", self.id)))
            .or_template(Message::template("order_update", "en").body_text([self.id.to_string()]))
    }
}

fn with_fake(fake: &Fake) -> Application {
    let numbers =
        Numbers::new().add("default", fake.client()).add("support", Fake::for_number("100000000000002").client());
    configure()
        .with_services(move |app| {
            app.instance(numbers.clone());
        })
        .create()
}

#[laravel::test]
async fn channel_sends_a_template_outside_the_window() {
    let fake = Fake::new();
    let app = with_fake(&fake);
    app.scope(async || {
        notification::to(&Customer { phone: Some("+15550001111".into()) }).send(OrderShipped { id: 1042 }).await
    })
    .await
    .unwrap();
    // No message from this customer yet, so the inbox says the window is closed.
    fake.assert_sent_count(1);
    assert_eq!(fake.sent()[0].template(), Some("order_update"));
}

#[laravel::test]
async fn channel_falls_back_when_meta_says_the_window_closed() {
    let fake = Fake::new();
    let app = with_fake(&fake);
    // Pretend the customer wrote recently, so free-form is tried first.
    app.scope(async || {
        let inbox = laravel::resolve::<Arc<Inbox>>().await?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let body = fixture().replace("1766563200", &now.to_string());
        for event in waba::webhook::parse(body.as_bytes()).unwrap() {
            inbox.record(&event);
        }
        laravel::Result::<()>::Ok(())
    })
    .await
    .unwrap();
    fake.fail_next(waba::ApiError::new(131_047, "Re-engagement message"));
    app.scope(async || {
        notification::to(&Customer { phone: Some("15550001111".into()) }).send(OrderShipped { id: 7 }).await
    })
    .await
    .unwrap();
    let sent = fake.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].template(), Some("order_update"));
}
