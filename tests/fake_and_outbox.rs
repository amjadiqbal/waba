//! The fake client, the outbox, several numbers and the shop helpers.

use std::time::Duration;

use waba::fake::Fake;
use waba::outbox::{Limits, Outbox};
use waba::shop::{OrderUpdate, Stage, cod_confirmation, payment_link};
use waba::{ApiError, Message, Numbers};

#[tokio::test]
async fn fake_records_sends() {
    let fake = Fake::new();
    let client = fake.client();
    client.send("+15550001111", "Hello").await.unwrap();
    client.send("15550002222", Message::template("order_update", "en").body_text(["x"])).await.unwrap();
    fake.assert_sent_count(2);
    fake.assert_sent_to("+15550002222");
    assert_eq!(fake.sent()[1].template(), Some("order_update"));
    fake.reset();
    fake.assert_nothing_sent();
}

#[tokio::test]
async fn fake_fails_on_request() {
    let fake = Fake::new();
    fake.fail_next(ApiError::new(131_026, "Message undeliverable"));
    let error = fake.client().send("15550001111", "x").await.unwrap_err();
    assert!(error.api().unwrap().is_undeliverable());
}

#[tokio::test(start_paused = true)]
async fn outbox_spaces_messages_to_one_customer() {
    let fake = Fake::new();
    let limits = Limits { per_second: 1000.0, pair_burst: 2, pair_interval: Duration::from_secs(6), concurrency: 4 };
    let outbox = Outbox::new(fake.client(), limits);
    let start = tokio::time::Instant::now();
    for _ in 0..3 {
        outbox.send("15550001111", "hi").await.unwrap();
    }
    // Two in the burst, the third waits for one refill.
    assert!(start.elapsed() >= Duration::from_secs(5));
    fake.assert_sent_count(3);
}

#[tokio::test(start_paused = true)]
async fn outbox_broadcast_keeps_order_and_throughput() {
    let fake = Fake::new();
    let limits = Limits { per_second: 2.0, pair_burst: 45, pair_interval: Duration::from_secs(6), concurrency: 8 };
    let outbox = Outbox::new(fake.client(), limits);
    let recipients: Vec<String> = (0..6).map(|i| format!("155500000{i:02}")).collect();
    let start = tokio::time::Instant::now();
    let results = outbox.broadcast(recipients.clone(), Message::template("weekly_offer", "en")).await;
    assert_eq!(results.iter().map(|(to, _)| to.clone()).collect::<Vec<_>>(), recipients);
    assert!(results.iter().all(|(_, result)| result.is_ok()));
    // 2 per second with a burst of 2: six sends need about two seconds.
    assert!(start.elapsed() >= Duration::from_millis(1900));
}

#[tokio::test]
async fn numbers_route_by_name() {
    let sales = Fake::for_number("100000000000001");
    let support = Fake::for_number("100000000000002");
    let numbers = Numbers::new().add("sales", sales.client()).add("support", support.client());
    numbers.get("support").unwrap().send("15550001111", "hi").await.unwrap();
    support.assert_sent_count(1);
    sales.assert_nothing_sent();
    assert!(numbers.get("nope").is_err());
    assert_eq!(numbers.by_phone_number_id("100000000000001").unwrap().phone_number_id(), "100000000000001");
}

#[tokio::test]
async fn shop_messages_are_valid() {
    let fake = Fake::new();
    let client = fake.client();
    let shipped = OrderUpdate::new(
        "1042",
        Stage::Shipped { courier: "TCS".into(), tracking_url: Some("https://example.com/t".into()) },
    )
    .customer("Ayesha");
    client.send("15550001111", shipped.text()).await.unwrap();
    client.send("15550001111", shipped.template("order_update", "en")).await.unwrap();
    client.send("15550001111", cod_confirmation("1042", "Rs 2,450")).await.unwrap();
    client.send("15550001111", payment_link("1042", "Rs 2,450", "https://example.com/pay/1042")).await.unwrap();
    let sent = fake.sent();
    assert_eq!(sent[0].kind(), Some("interactive"));
    assert_eq!(sent[1].body["template"]["components"][0]["parameters"][1]["parameter_name"], "order_id");
    assert_eq!(sent[2].body["interactive"]["action"]["buttons"][0]["reply"]["id"], "waba_cod_confirm:1042");
}
