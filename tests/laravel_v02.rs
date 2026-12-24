//! v0.2 Laravel features in a real Laravel Rust app: opt-outs and template events from the
//! webhook, the router, the flow endpoint, embedded signup and pay links.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use serde_json::json;
use waba::fake::Fake;
use waba::laravel::{WabaCustomerOnboarded, WabaFlows, WabaOptOutChanged, WabaServiceProvider, WabaTemplateUpdated};
use waba::optout::OptOuts;
use waba::router::{Ctx, Filter, Router};
use waba::store::Store;
use waba::webhook::sign;
use waba::{Message, Numbers};

const SECRET: &str = "fake-app-secret";

static OPTOUTS: AtomicUsize = AtomicUsize::new(0);
static TEMPLATES: AtomicUsize = AtomicUsize::new(0);
static ONBOARDED: AtomicUsize = AtomicUsize::new(0);

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/fixtures/webhooks/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn configure(fake: &Fake, extra: Vec<(&'static str, String)>) -> ApplicationBuilder {
    let mut envs: Vec<(&'static str, String)> = vec![
        ("WABA_ACCESS_TOKEN", "fake-test-token-not-real".into()),
        ("WABA_PHONE_NUMBER_ID", "100000000000001".into()),
        ("WABA_VERIFY_TOKEN", "fake-verify-token".into()),
        ("WABA_APP_SECRET", SECRET.into()),
        ("WABA_APP_ID", "000000000000000".into()),
        ("WABA_PAY_URL", "https://shop.example.com/whatsapp/pay".into()),
        ("WABA_PAY_KEY", "fake-test-signing-key-not-real".into()),
    ];
    envs.extend(extra);
    let numbers = Numbers::new().add("default", fake.client());
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(envs)
        .with_providers(|providers| {
            providers.add(WabaServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.post("/whatsapp/webhook", waba::laravel::handle_webhook);
                route.post("/whatsapp/flows", waba::laravel::flows_endpoint);
                route.post("/whatsapp/signup", waba::laravel::signup_callback);
            });
            #[cfg(feature = "pk-payments")]
            routing.web(|route| {
                route.get("/whatsapp/pay/{order}", waba::laravel::pay_page);
            });
        })
        .with_events(|events, _| {
            events.listen(async |_event: Event<WabaOptOutChanged>| {
                OPTOUTS.fetch_add(1, Ordering::SeqCst);
                laravel::Result::<()>::Ok(())
            });
            events.listen(async |event: Event<WabaTemplateUpdated>| {
                assert!(event.update.is_approved());
                TEMPLATES.fetch_add(1, Ordering::SeqCst);
                laravel::Result::<()>::Ok(())
            });
            events.listen(async |event: Event<WabaCustomerOnboarded>| {
                assert_eq!(event.phone_number_id, "100000000000009");
                ONBOARDED.fetch_add(1, Ordering::SeqCst);
                laravel::Result::<()>::Ok(())
            });
        })
        .with_services(move |app| {
            app.instance(numbers.clone());
        })
}

async fn post_signed(app: &Application, path: &str, body: &str) -> u16 {
    app.post(path)
        .header("content-type", "application/json")
        .header("x-hub-signature-256", sign(body.as_bytes(), SECRET).as_str())
        .body(body.to_owned())
        .await
        .status()
        .as_u16()
}

#[laravel::test]
async fn webhook_records_opt_outs_and_template_updates() {
    let fake = Fake::new();
    let app = configure(&fake, vec![]).create();
    let (optouts, templates) = (OPTOUTS.load(Ordering::SeqCst), TEMPLATES.load(Ordering::SeqCst));
    assert_eq!(post_signed(&app, "/api/whatsapp/webhook", &fixture("user_preferences")).await, 200);
    assert_eq!(post_signed(&app, "/api/whatsapp/webhook", &fixture("template_status")).await, 200);
    // Redelivered: deduplicated, no second event.
    assert_eq!(post_signed(&app, "/api/whatsapp/webhook", &fixture("user_preferences")).await, 200);
    assert_eq!(OPTOUTS.load(Ordering::SeqCst) - optouts, 1);
    assert_eq!(TEMPLATES.load(Ordering::SeqCst) - templates, 1);
    let optouts = app.scope(async || laravel::resolve::<OptOuts<Arc<dyn Store>>>().await).await.unwrap();
    assert!(optouts.is_opted_out("15550001111").await.unwrap());
}

#[laravel::test]
async fn webhook_routes_messages_to_a_registered_router() {
    let fake = Fake::new();
    let client = fake.client();
    let app = configure(&fake, vec![])
        .with_services(move |app| {
            let router = Router::new(client.clone(), Arc::new(waba::store::MemoryStore::new())).on(
                Filter::contains("hello"),
                |ctx: Ctx| async move {
                    ctx.reply(Message::text("Hi! How can we help?")).await?;
                    Ok(())
                },
            );
            app.instance(router);
        })
        .create();
    let body = fixture("text_message").replace("\"body\":\"", "\"body\":\"hello ");
    assert_eq!(post_signed(&app, "/api/whatsapp/webhook", &body).await, 200);
    for _ in 0..200 {
        if !fake.sent().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(fake.sent()[0].text(), Some("Hi! How can we help?"));
}

#[laravel::test]
async fn flow_endpoint_answers_encrypted() {
    let fake = Fake::new();
    let (private, public) = waba::flows::generate_keypair().unwrap();
    let endpoint = waba::flows::FlowEndpoint::from_pem(&private).unwrap();
    let app = configure(&fake, vec![])
        .with_services(move |app| {
            app.instance(WabaFlows::new(waba::flows::FlowEndpoint::from_pem(&private).unwrap(), |request| async move {
                Ok(waba::flows::Reply::screen("SLOTS", json!({ "token": request.flow_token })))
            }));
        })
        .create();
    let _ = endpoint;
    let body = waba_test_support::encrypt_request(
        &public,
        &json!({ "version": "3.0", "action": "INIT", "flow_token": "ft-1" }),
    );
    let response = app
        .post("/api/whatsapp/flows")
        .header("content-type", "application/json")
        .header("x-hub-signature-256", sign(body.as_bytes(), SECRET).as_str())
        .body(body.clone())
        .await;
    assert_eq!(response.status().as_u16(), 200);
    let answer = waba_test_support::decrypt_answer(&response.text());
    assert_eq!(answer["data"]["token"], "ft-1");
    // Unsigned: refused before decrypting.
    let unsigned = app.post("/api/whatsapp/flows").header("content-type", "application/json").body(body).await;
    assert_eq!(unsigned.status().as_u16(), 432);
}

#[laravel::test]
async fn signup_onboards_and_dispatches() {
    let fake = Fake::new();
    fake.respond_with(json!({ "access_token": "fake-business-token-not-real", "token_type": "bearer" }));
    let app = configure(&fake, vec![]).create();
    let before = ONBOARDED.load(Ordering::SeqCst);
    let body =
        json!({ "code": "CODE", "waba_id": "200000000000009", "phone_number_id": "100000000000009", "pin": "123456" });
    app.post("/api/whatsapp/signup")
        .header("content-type", "application/json")
        .body(body.to_string())
        .await
        .assert_ok();
    assert_eq!(ONBOARDED.load(Ordering::SeqCst) - before, 1);
    app.post("/api/whatsapp/signup").header("content-type", "application/json").body("{}").await.assert_status(422);
}

#[cfg(feature = "pk-payments")]
#[laravel::test]
async fn pay_page_serves_the_checkout_form() {
    use pk_payments::{Environment, jazzcash};
    let fake = Fake::new();
    let jazz = jazzcash::Client::new(jazzcash::Config::new(
        Environment::Sandbox,
        "MC00000",
        "fake-password-not-real",
        "fake-salt-not-real",
        "https://shop.example.com/jazzcash/return",
    ))
    .unwrap();
    let app = configure(&fake, vec![])
        .with_services(move |app| {
            app.instance(waba::laravel::WabaPayGateways { jazzcash: Some(jazz.clone()), easypaisa: None });
        })
        .create();
    let links = waba::paylink::PayLinks::new("https://shop.example.com/whatsapp/pay", "fake-test-signing-key-not-real");
    let url = links.link("1042", 245_000, waba::paylink::Gateway::JazzCash, Duration::from_secs(600));
    let path = url.trim_start_matches("https://shop.example.com");
    let page = app.get(path).await;
    page.assert_ok().assert_see("pp_Amount").assert_see("245000");
    app.get(path.replace("amount=245000", "amount=1")).await.assert_status(403);
}

/// Plays Meta's side of the flow endpoint encryption.
mod waba_test_support {
    use std::sync::Mutex;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as B64;
    use serde_json::{Value, json};

    static LAST: Mutex<Option<([u8; 16], [u8; 16])>> = Mutex::new(None);

    pub fn encrypt_request(public_pem: &str, payload: &Value) -> String {
        use aes_gcm::aead::consts::U16;
        use aes_gcm::aead::{Aead, KeyInit};
        use aws_lc_rs::rsa::{OAEP_SHA256_MGF1SHA256, OaepPublicEncryptingKey, PublicEncryptingKey};
        let (key, iv) = ([3u8; 16], [5u8; 16]);
        *LAST.lock().unwrap() = Some((key, iv));
        let text: String = public_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let public =
            OaepPublicEncryptingKey::new(PublicEncryptingKey::from_der(&B64.decode(text).unwrap()).unwrap()).unwrap();
        let mut out = vec![0u8; public.ciphertext_size()];
        let wrapped = public.encrypt(&OAEP_SHA256_MGF1SHA256, &key, &mut out, None).unwrap().to_vec();
        let data = aes_gcm::AesGcm::<aes_gcm::aes::Aes128, U16>::new(&key.into())
            .encrypt(&iv.into(), payload.to_string().as_bytes())
            .unwrap();
        json!({ "encrypted_aes_key": B64.encode(wrapped), "encrypted_flow_data": B64.encode(data), "initial_vector": B64.encode(iv) })
            .to_string()
    }

    pub fn decrypt_answer(body: &str) -> Value {
        use aes_gcm::aead::consts::U16;
        use aes_gcm::aead::{Aead, KeyInit};
        let (key, iv) = LAST.lock().unwrap().unwrap();
        let flipped = iv.map(|b| !b);
        let plain = aes_gcm::AesGcm::<aes_gcm::aes::Aes128, U16>::new(&key.into())
            .decrypt(&flipped.into(), B64.decode(body).unwrap().as_slice())
            .unwrap();
        serde_json::from_slice(&plain).unwrap()
    }
}
