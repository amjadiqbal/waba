//! The real HTTP client against a local mock server.

use std::time::Duration;

use serde_json::json;
use waba::message::{Button, Row, Section};
use waba::templates::{Category, NewTemplate};
use waba::{Client, Error, Message, RetryPolicy};
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "fake-test-token-not-real";
const PHONE: &str = "100000000000001";

fn client(server: &MockServer, retry: RetryPolicy) -> Client {
    Client::builder(TOKEN, PHONE)
        .business_account_id("200000000000001")
        .base_url(server.uri())
        .retry(retry)
        .build()
        .unwrap()
}

fn sent(id: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "messaging_product": "whatsapp",
        "contacts": [{ "input": "+15550001111", "wa_id": "15550001111" }],
        "messages": [{ "id": id, "message_status": "accepted" }],
    }))
}

#[tokio::test]
async fn sends_text_with_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/v27.0/{PHONE}/messages")))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(body_partial_json(json!({
            "messaging_product": "whatsapp", "to": "15550001111", "type": "text",
            "text": { "body": "Hello", "preview_url": false },
        })))
        .respond_with(sent("wamid.TEST-1"))
        .expect(1)
        .mount(&server)
        .await;

    let response = client(&server, RetryPolicy::NONE).send("+1 555 000 1111", "Hello").await.unwrap();
    assert_eq!(response.message_id, "wamid.TEST-1");
    assert_eq!(response.wa_id.as_deref(), Some("15550001111"));
    assert_eq!(response.message_status.as_deref(), Some("accepted"));
}

#[tokio::test]
async fn sends_interactive_and_reply_context() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({
            "type": "interactive",
            "context": { "message_id": "wamid.IN-1" },
            "interactive": { "type": "button", "action": { "buttons": [
                { "type": "reply", "reply": { "id": "yes", "title": "Yes" } },
                { "type": "reply", "reply": { "id": "no", "title": "No" } },
            ] } },
        })))
        .respond_with(sent("wamid.TEST-2"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(
            json!({ "type": "interactive", "interactive": { "type": "list", "action": { "button": "Menu" } } }),
        ))
        .respond_with(sent("wamid.TEST-3"))
        .expect(1)
        .mount(&server)
        .await;

    let client = client(&server, RetryPolicy::NONE);
    client
        .reply(
            "15550001111",
            "wamid.IN-1",
            Message::buttons("Confirm?", [Button::new("yes", "Yes"), Button::new("no", "No")]),
        )
        .await
        .unwrap();
    client
        .send("15550001111", Message::list("Pick one", "Menu", [Section::new("Pizza", [Row::new("p1", "Margherita")])]))
        .await
        .unwrap();
}

#[tokio::test]
async fn invalid_messages_never_leave() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).respond_with(sent("x")).expect(0).mount(&server).await;
    let error = client(&server, RetryPolicy::NONE).send("15550001111", Message::text("")).await.unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
}

#[tokio::test]
async fn decodes_meta_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "error": {
            "message": "(#131047) Re-engagement message", "type": "OAuthException", "code": 131_047,
            "error_data": { "messaging_product": "whatsapp", "details": "More than 24 hours have passed" },
            "fbtrace_id": "FAKETRACE",
        } })))
        .expect(1)
        .mount(&server)
        .await;
    let error = client(&server, RetryPolicy::default()).send("15550001111", "late").await.unwrap_err();
    let api = error.api().unwrap();
    assert!(api.is_outside_window());
    assert_eq!(api.http_status, 400);
    assert_eq!(api.details.as_deref(), Some("More than 24 hours have passed"));
    assert!(!error.to_string().contains(TOKEN));
}

#[tokio::test]
async fn retries_rate_limits_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(400).set_body_json(json!({ "error": { "message": "pair rate", "code": 131_056 } })),
        )
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST")).respond_with(sent("wamid.TEST-4")).expect(1).mount(&server).await;

    let policy =
        RetryPolicy { max_retries: 3, base_delay: Duration::from_millis(1), max_delay: Duration::from_millis(5) };
    let response = client(&server, policy).send("15550001111", "hi").await.unwrap();
    assert_eq!(response.message_id, "wamid.TEST-4");
}

#[tokio::test]
async fn gives_up_after_max_retries() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .expect(3)
        .mount(&server)
        .await;
    let policy =
        RetryPolicy { max_retries: 2, base_delay: Duration::from_millis(1), max_delay: Duration::from_millis(2) };
    let error = client(&server, policy).send("15550001111", "hi").await.unwrap_err();
    assert_eq!(error.api().unwrap().http_status, 503);
}

#[tokio::test]
async fn marks_read_with_typing_indicator() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(
            json!({ "status": "read", "message_id": "wamid.IN-2", "typing_indicator": { "type": "text" } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": true })))
        .expect(1)
        .mount(&server)
        .await;
    client(&server, RetryPolicy::NONE).typing("wamid.IN-2").await.unwrap();
}

#[tokio::test]
async fn media_upload_info_and_download() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/v27.0/{PHONE}/media")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "300000000000009" })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v27.0/300000000000009"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "messaging_product": "whatsapp", "url": format!("{}/download/300000000000009", server.uri()),
            "mime_type": "application/pdf", "sha256": "fake", "file_size": "4", "id": "300000000000009",
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/download/300000000000009"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"%PDF".to_vec()))
        .expect(1)
        .mount(&server)
        .await;

    let client = client(&server, RetryPolicy::NONE);
    let id = client.media().upload(b"%PDF".to_vec(), "application/pdf", "invoice.pdf").await.unwrap();
    assert_eq!(id, "300000000000009");
    let (info, bytes) = client.media().download(&id).await.unwrap();
    assert_eq!(info.file_size, 4);
    assert_eq!(&bytes[..], b"%PDF");
    assert!(client.media().upload(Vec::new(), "application/pdf", "x").await.is_err());
}

#[tokio::test]
async fn templates_list_follows_pages_and_create_validates() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v27.0/200000000000001/message_templates"))
        .and(query_param("limit", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "1", "name": "order_update", "language": "en", "status": "APPROVED", "category": "UTILITY" }],
            "paging": { "next": format!("{}/v27.0/200000000000001/message_templates?after=abc", server.uri()) },
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(query_param("after", "abc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "2", "name": "otp" }] })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v27.0/200000000000001/message_templates"))
        .and(body_partial_json(json!({ "name": "order_shipped", "category": "UTILITY" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "id": "3", "status": "PENDING", "category": "UTILITY" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = client(&server, RetryPolicy::NONE);
    let all = client.templates().list().await.unwrap();
    assert_eq!(all.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["1", "2"]);
    let created = client
        .templates()
        .create(&NewTemplate::new("order_shipped", "en_US", Category::Utility).body("Order {{1}} shipped.", ["#1"]))
        .await
        .unwrap();
    assert_eq!(created.status, "PENDING");
    assert!(client.templates().create(&NewTemplate::new("Bad Name", "en", Category::Utility)).await.is_err());
}

#[tokio::test]
async fn templates_need_a_business_account() {
    let client = Client::new(TOKEN, PHONE).unwrap();
    assert!(matches!(client.templates().list().await, Err(Error::NotConfigured(_))));
}
