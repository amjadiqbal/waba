//! v0.2 features against the fake client: campaigns, opt-outs, router, business management,
//! analytics, flows, signup, commerce, marketing messages and the template linter.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use waba::campaign::{Campaign, Outcome, Recipient};
use waba::fake::Fake;
use waba::message::Button;
use waba::optout::OptOuts;
use waba::outbox::{Limits, Outbox};
use waba::router::{Ctx, Filter, Router};
use waba::store::{MemoryStore, Store};
use waba::templates::{Category, NewTemplate};
use waba::webhook::{Event, Verifier, sign};
use waba::{ApiError, Message};

const SECRET: &str = "fake-app-secret";

fn receive(name: &str) -> Vec<Event> {
    let body = std::fs::read(format!("{}/fixtures/webhooks/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
    Verifier::new("fake-verify-token", SECRET).receive(&body, Some(&sign(&body, SECRET))).unwrap()
}

fn inbound_text(text: &str, id: &str) -> Event {
    let body = json!({"object":"whatsapp_business_account","entry":[{"id":"1","changes":[{"field":"messages","value":{
        "messaging_product":"whatsapp","metadata":{"display_phone_number":"15550009999","phone_number_id":"100000000000001"},
        "contacts":[{"wa_id":"15550001111","profile":{"name":"T"}}],
        "messages":[{"from":"15550001111","id":id,"timestamp":"1766563200","type":"text","text":{"body":text}}]}}]}]});
    waba::webhook::parse(body.to_string().as_bytes()).unwrap().remove(0)
}

fn inbound_button(button_id: &str, id: &str) -> Event {
    let body = json!({"object":"whatsapp_business_account","entry":[{"id":"1","changes":[{"field":"messages","value":{
        "messaging_product":"whatsapp","metadata":{"display_phone_number":"15550009999","phone_number_id":"100000000000001"},
        "messages":[{"from":"15550001111","id":id,"timestamp":"1766563200","type":"interactive",
            "interactive":{"type":"button_reply","button_reply":{"id":button_id,"title":"Track"}}}]}}]}]});
    waba::webhook::parse(body.to_string().as_bytes()).unwrap().remove(0)
}

fn outbox(fake: &Fake) -> Outbox {
    Outbox::new(fake.client(), Limits { concurrency: 1, ..Limits::default() })
}

#[tokio::test]
async fn campaign_skips_opt_outs_and_resumes() {
    let fake = Fake::new();
    let store = Arc::new(MemoryStore::new());
    OptOuts::new(store.clone()).opt_out("+923000000002").await.unwrap();
    let recipients =
        Recipient::from_csv("phone,name\n+923000000001,Ayesha\n+923000000002,Bilal\n923000000001,Dup\n").unwrap();
    let build =
        |r: &Recipient| Message::template("eid_sale", "en").body_named([("name", r.get("name").unwrap_or("there"))]);

    let dry = Campaign::new("eid", store.clone())
        .recipients(recipients.clone())
        .message(build)
        .dry_run(true)
        .run(&outbox(&fake))
        .await
        .unwrap();
    assert_eq!((dry.would_send, dry.skipped_opted_out), (1, 1));
    fake.assert_nothing_sent();

    let first = Campaign::new("eid", store.clone())
        .recipients(recipients.clone())
        .message(build)
        .run(&outbox(&fake))
        .await
        .unwrap();
    assert_eq!((first.sent, first.skipped_opted_out, first.rows.len()), (1, 1, 2));
    fake.assert_sent_count(1);
    assert!(first.to_csv().contains("923000000001,sent,wamid.FAKE"));

    let again = Campaign::new("eid", store).recipients(recipients).message(build).run(&outbox(&fake)).await.unwrap();
    assert_eq!((again.sent, again.skipped_already_sent), (0, 1));
    fake.assert_sent_count(1);
}

#[tokio::test]
async fn campaign_handles_131050_and_131049() {
    let fake = Fake::new();
    let store = Arc::new(MemoryStore::new());
    let build = |_: &Recipient| Message::template("promo", "en");

    fake.fail_next(ApiError::new(131_050, "User stopped marketing messages"));
    let report = Campaign::new("p1", store.clone())
        .recipients([Recipient::new("15550001111")])
        .message(build)
        .run(&outbox(&fake))
        .await
        .unwrap();
    assert_eq!(report.rows[0].outcome, Outcome::OptedOut);
    assert!(OptOuts::new(store.clone()).is_opted_out("15550001111").await.unwrap());

    fake.fail_next(ApiError::new(131_049, "healthy ecosystem"));
    let report = Campaign::new("p2", store.clone())
        .recipients([Recipient::new("15550002222")])
        .message(build)
        .run(&outbox(&fake))
        .await
        .unwrap();
    assert_eq!(report.frequency_capped, 1);
    assert!(!OptOuts::new(store).is_opted_out("15550002222").await.unwrap());
}

#[tokio::test]
async fn campaign_validates_before_sending() {
    let fake = Fake::new();
    let result = Campaign::new("bad", Arc::new(MemoryStore::new()))
        .recipients([Recipient::new("15550001111"), Recipient::new("15550002222")])
        .message(|r| if r.to.ends_with('2') { Message::text("") } else { Message::text("hi") })
        .run(&outbox(&fake))
        .await;
    assert!(result.is_err());
    fake.assert_nothing_sent();
}

#[tokio::test]
async fn optouts_from_keywords_and_webhook() {
    let optouts = OptOuts::new(MemoryStore::new());
    let change = optouts.observe_event(&inbound_text(" STOP! ", "wamid.A")).await.unwrap().unwrap();
    assert!(change.opted_out);
    assert!(optouts.is_opted_out("15550001111").await.unwrap());
    optouts.observe_event(&inbound_text("start", "wamid.B")).await.unwrap();
    assert!(!optouts.is_opted_out("15550001111").await.unwrap());
    assert_eq!(optouts.observe_event(&inbound_text("stop by tomorrow", "wamid.C")).await.unwrap(), None);
    let events = receive("user_preferences");
    assert_eq!(optouts.observe_event(&events[0]).await.unwrap().unwrap().source, "user_preferences");
    assert!(optouts.is_opted_out("15550001111").await.unwrap());
}

#[tokio::test]
async fn router_routes_with_state() {
    let fake = Fake::new();
    let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let router = Router::new(fake.client(), store.clone())
        .on(Filter::command("menu"), |ctx: Ctx| async move {
            ctx.reply(Message::buttons("Pick", [Button::new("track", "Track")])).await?;
            Ok(())
        })
        .on(Filter::button("track"), |ctx: Ctx| async move {
            ctx.set_state("ask_order").await?;
            ctx.send("Order number?").await?;
            Ok(())
        })
        .on(Filter::in_state("ask_order"), |ctx: Ctx| async move {
            let order = ctx.message.text().unwrap_or_default().to_owned();
            ctx.remember("order", &order).await?;
            ctx.clear_state().await?;
            ctx.send(format!("Order {order} is on its way")).await?;
            Ok(())
        })
        .fallback(|ctx: Ctx| async move {
            ctx.send("Type menu").await?;
            Ok(())
        });

    assert!(router.dispatch(vec![inbound_text("/menu", "wamid.1")]).await.is_empty());
    assert_eq!(fake.sent()[0].kind(), Some("interactive"));
    router.dispatch(vec![inbound_button("track", "wamid.2")]).await;
    router.dispatch(vec![inbound_text("1042", "wamid.3")]).await;
    assert_eq!(fake.sent()[2].text(), Some("Order 1042 is on its way"));
    router.dispatch(vec![inbound_text("hello", "wamid.4")]).await;
    assert_eq!(fake.sent()[3].text(), Some("Type menu"));
    assert_eq!(store.get("waba:state:100000000000001:15550001111:order").await.unwrap().as_deref(), Some("1042"));
}

#[tokio::test]
async fn router_waits_for_the_next_reply() {
    let fake = Fake::new();
    let router =
        Router::new(fake.client(), Arc::new(MemoryStore::new())).on(Filter::command("survey"), |ctx: Ctx| async move {
            let answer = ctx.ask("Rate us 1-5", Duration::from_secs(5)).await?;
            ctx.send(format!("Got {}", answer.and_then(|a| a.text().map(str::to_owned)).unwrap_or_default())).await?;
            Ok(())
        });
    router.spawn(vec![inbound_text("survey", "wamid.1")]);
    for _ in 0..100 {
        if fake.sent().len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        router
            .handle(match inbound_text("5", "wamid.2") {
                Event::Message(m) => m,
                _ => unreachable!(),
            })
            .await
            .unwrap()
    );
    for _ in 0..100 {
        if fake.sent().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(fake.sent()[1].text(), Some("Got 5"));
}

#[tokio::test]
async fn business_management_calls() {
    let fake = Fake::new();
    let client = fake.client();
    let business = client.business();
    business
        .update_profile(&waba::business::ProfileUpdate::new().about("Open 9-9").websites(["https://shop.example.com"]))
        .await
        .unwrap();
    fake.respond_with(json!({ "code": "ABC", "prefilled_message": "Hi", "deep_link_url": "https://wa.me/message/ABC", "qr_image_url": "https://x/qr.png" }));
    assert_eq!(business.create_qr("Hi", true).await.unwrap().code, "ABC");
    fake.respond_with(json!({ "messaging_product": "whatsapp", "block_users": { "added_users": [{ "input": "15550001111", "wa_id": "15550001111" }] } }));
    assert_eq!(business.block(["+15550001111"]).await.unwrap().done, ["15550001111"]);
    business.unblock(["15550001111"]).await.unwrap();
    business.register("123456").await.unwrap();
    assert!(business.register("12").await.is_err());
    business.override_waba_webhook("https://hooks.example.com/w", "fake-verify").await.unwrap();
    business.set_cart_enabled(true).await.unwrap();
    business.delete_qr("ABC").await.unwrap();

    let requests = fake.requests();
    let seen: Vec<(String, String)> = requests.iter().map(|r| (r.method.to_owned(), r.path.clone())).collect();
    assert_eq!(
        seen,
        [
            ("POST".into(), "100000000000001/whatsapp_business_profile".into()),
            ("POST".into(), "100000000000001/message_qrdls".into()),
            ("POST".into(), "100000000000001/block_users".into()),
            ("DELETE".into(), "100000000000001/block_users".into()),
            ("POST".into(), "100000000000001/register".into()),
            ("POST".into(), "200000000000001/subscribed_apps".into()),
            ("POST".into(), "100000000000001/whatsapp_commerce_settings?is_cart_enabled=true".into()),
            ("DELETE".into(), "100000000000001/message_qrdls/ABC".into()),
        ]
    );
    assert_eq!(requests[0].body["messaging_product"], "whatsapp");
    assert_eq!(requests[2].body["block_users"][0]["user"], "+15550001111");
    assert_eq!(requests[5].body["override_callback_uri"], "https://hooks.example.com/w");
}

#[tokio::test]
async fn analytics_flows_and_marketing() {
    let fake = Fake::new();
    let client = fake.client();
    fake.respond_with(json!({ "pricing_analytics": { "data": [{ "data_points": [
        { "start": 1, "end": 2, "pricing_category": "MARKETING", "volume": 10, "cost": 1.5 },
        { "start": 1, "end": 2, "pricing_category": "UTILITY", "volume": 4, "cost": 0.2 } ] }] } }));
    let points = client
        .analytics()
        .pricing(&waba::analytics::PricingQuery::new(1, 2, waba::analytics::Granularity::Daily))
        .await
        .unwrap();
    assert_eq!(points.iter().map(|p| p.volume).sum::<u64>(), 14);
    assert!(fake.requests()[0].path.starts_with("200000000000001?fields=pricing_analytics.start%281%29"));

    use waba::flows::{Action, Component, FlowJson, Screen};
    let flow = FlowJson::new("7.2")
        .screen(Screen::new("JOIN", "Join", [Component::footer("Done", &Action::Complete(json!({})))]).terminal());
    fake.respond_with(json!({ "id": "FLOW1", "success": true, "validation_errors": [] }));
    assert_eq!(client.flows().create("signup", &["SIGN_UP"], Some(&flow), false).await.unwrap().id, "FLOW1");
    client.flows().upload_json("FLOW1", &flow).await.unwrap();
    client.flows().set_public_key("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n").await.unwrap();
    let requests = fake.requests();
    assert_eq!(requests[2].path, "FLOW1/assets");
    assert_eq!(requests[2].body["asset_type"], "FLOW_JSON");
    assert_eq!(requests[2].body["file"]["filename"], "flow.json");
    assert_eq!(requests[3].path, "100000000000001/whatsapp_business_encryption");
    assert!(requests[3].body["business_public_key"].as_str().unwrap().contains("BEGIN PUBLIC KEY"));

    client.send_marketing("15550001111", Message::template("promo", "en"), true).await.unwrap();
    let sent = fake.requests().pop().unwrap();
    assert_eq!(sent.path, "100000000000001/marketing_messages");
    assert_eq!(sent.body["product_policy"], "STRICT");
    assert!(client.send_marketing("15550001111", Message::text("no"), false).await.is_err());
}

#[tokio::test]
async fn embedded_signup_onboards() {
    let fake = Fake::new();
    fake.respond_with(json!({ "access_token": "fake-business-token-not-real", "token_type": "bearer" }));
    let signup = waba::signup::Signup::new(fake.client(), "000000000000000", "fake-test-app-secret-not-real");
    let done = signup.onboard("CODE", "200000000000009", "100000000000009", "123456").await.unwrap();
    assert_eq!(done.client.phone_number_id(), "100000000000009");
    assert_eq!(format!("{:?}", done.token), "<redacted>");
    let paths: Vec<String> = fake.requests().iter().map(|r| r.path.clone()).collect();
    assert!(paths[0].starts_with("oauth/access_token?client_id=000000000000000&client_secret="));
    assert_eq!(&paths[1..], ["200000000000009/subscribed_apps", "100000000000009/register"]);
}

#[tokio::test]
async fn commerce_messages_and_orders() {
    let fake = Fake::new();
    let client = fake.client();
    client.send("15550001111", Message::catalog("Browse our menu", Some("SKU-1"))).await.unwrap();
    client.send("15550001111", Message::product("300000000000001", "SKU-1", "")).await.unwrap();
    client
        .send(
            "15550001111",
            Message::product_list("Eid picks", "Two favourites", "300000000000001", [("Sweets", ["SKU-1", "SKU-2"])]),
        )
        .await
        .unwrap();
    let sent = fake.sent();
    assert_eq!(sent[0].body["interactive"]["action"]["parameters"]["thumbnail_product_retailer_id"], "SKU-1");
    assert!(sent[1].body["interactive"].get("body").is_none());
    assert_eq!(
        sent[2].body["interactive"]["action"]["sections"][0]["product_items"][1]["product_retailer_id"],
        "SKU-2"
    );
    assert!(Message::product_list("", "x", "1", [("S", ["a"])]).validate().is_err());

    let events = receive("order");
    let Event::Message(message) = &events[0] else { panic!() };
    let order = waba::shop::Order::from_inbound(message).unwrap();
    assert_eq!(order.items[0].quantity, 2);
    assert_eq!(order.total_minor_units(), 250_100);
}

#[test]
fn carousel_and_offer_templates() {
    use waba::message::{CarouselCard, MediaKind, MediaSource};
    let message = Message::template("eid_cards", "en")
        .body_text(["Ayesha"])
        .carousel([
            CarouselCard::new(MediaKind::Image, &MediaSource::Id("1".into())).quick_reply(0, "buy:1"),
            CarouselCard::new(MediaKind::Image, &MediaSource::Id("2".into())).url(1, "sku-2"),
        ])
        .offer_expires_at(1_766_600_000_000)
        .copy_code_button(0, "EID25");
    let payload = message.to_payload();
    let components = payload["template"]["components"].as_array().unwrap();
    assert_eq!(components[1]["cards"][1]["card_index"], 1);
    assert_eq!(components[1]["cards"][0]["components"][0]["parameters"][0]["image"]["id"], "1");
    assert_eq!(components[2]["type"], "limited_time_offer");
    assert_eq!(components[3]["parameters"][0]["coupon_code"], "EID25");
}

#[test]
fn template_lint_catches_review_problems() {
    let good = NewTemplate::new("order_shipped", "en_US", Category::Utility)
        .body("Hi {{1}}, your order {{2}} has shipped and will arrive soon.", ["Ayesha", "1042"])
        .url_button("Track", "https://shop.example.com/t/{{1}}", Some("1042"));
    assert!(good.lint().iter().all(|lint| !lint.error), "{:?}", good.lint());

    let bad = NewTemplate::new("Order-Shipped", "en_US", Category::Utility)
        .body("{{1}} your order {{3}} with a big discount", ["a"])
        .footer("Thanks {{1}}")
        .url_button("Track", "https://x/{{1}}/end", None);
    let errors: Vec<String> = bad.lint().into_iter().filter(|l| l.error).map(|l| l.message).collect();
    assert!(errors.iter().any(|e| e.contains("lowercase")));
    assert!(errors.iter().any(|e| e.contains("no gaps")));
    assert!(errors.iter().any(|e| e.contains("example values")));
    assert!(errors.iter().any(|e| e.contains("start or end")));
    assert!(errors.iter().any(|e| e.contains("footer can't")));
    assert!(errors.iter().any(|e| e.contains("end of the URL")));
    assert!(bad.lint().iter().any(|l| !l.error && l.message.contains("discount")));
}

#[test]
fn cost_meter_counts_each_message_once() {
    let meter = waba::analytics::CostMeter::new();
    let body = json!({"object":"whatsapp_business_account","entry":[{"id":"1","changes":[{"field":"messages","value":{
        "metadata":{"phone_number_id":"100000000000001"},
        "statuses":[
          {"id":"wamid.X","status":"sent","timestamp":"1766563200","recipient_id":"1","pricing":{"billable":true,"category":"marketing","type":"regular"}},
          {"id":"wamid.X","status":"delivered","timestamp":"1766563201","recipient_id":"1","pricing":{"billable":true,"category":"marketing","type":"regular"}},
          {"id":"wamid.Y","status":"sent","timestamp":"1766563200","recipient_id":"2","pricing":{"billable":false,"category":"service","type":"free_customer_service"}}]}}]}]});
    for event in waba::webhook::parse(body.to_string().as_bytes()).unwrap() {
        meter.record(&event);
    }
    assert_eq!(meter.billable("marketing"), 1);
    assert!((meter.estimate(|c| if c == "marketing" { 0.0475 } else { 0.0 }) - 0.0475).abs() < 1e-9);
}
