//! Webhook parsing against fixtures shaped like Meta's documented examples.

use waba::dedupe::{MemoryDedupe, only_new};
use waba::inbox::Inbox;
use waba::message::MediaKind;
use waba::shop::{CodDecision, cod_reply};
use waba::webhook::{Content, Event, StatusKind, Verifier, WebhookError, sign};

const SECRET: &str = "fake-app-secret";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/fixtures/webhooks/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn receive(name: &str) -> Vec<Event> {
    let body = fixture(name);
    Verifier::new("fake-verify-token", SECRET).receive(&body, Some(&sign(&body, SECRET))).unwrap()
}

fn message(name: &str) -> waba::webhook::Inbound {
    match receive(name).remove(0) {
        Event::Message(message) => message,
        other => panic!("expected a message, got {other:?}"),
    }
}

#[test]
fn text_message() {
    let message = message("text_message");
    assert_eq!(message.from, "15550001111");
    assert_eq!(message.id, "wamid.TEST-text-0001");
    assert_eq!(message.timestamp, 1_766_563_200);
    assert_eq!(message.phone_number_id, "100000000000001");
    assert_eq!(message.profile_name.as_deref(), Some("Test Customer"));
    assert_eq!(message.text(), Some("Hi, is my order ready?"));
}

#[test]
fn button_reply_and_cod() {
    let message = message("button_reply");
    assert_eq!(message.reply_to.as_deref(), Some("wamid.TEST-out-0001"));
    assert_eq!(message.reply_id(), Some("waba_cod_confirm:1042"));
    assert_eq!(cod_reply(&message), Some(CodDecision::Confirmed("1042".into())));
}

#[test]
fn list_reply() {
    let message = message("list_reply");
    assert!(matches!(&message.content, Content::ListReply { id, description: Some(_), .. } if id == "p1"));
}

#[test]
fn image_message() {
    let message = message("image_message");
    match &message.content {
        Content::Media { kind, id, caption, mime_type, .. } => {
            assert_eq!(*kind, MediaKind::Image);
            assert_eq!(id, "300000000000001");
            assert_eq!(caption.as_deref(), Some("Receipt"));
            assert_eq!(mime_type.as_deref(), Some("image/jpeg"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn flow_reply_is_decoded() {
    let message = message("flow_reply");
    match &message.content {
        Content::FlowReply { response } => assert_eq!(response["size"], "M"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn statuses() {
    let events = receive("statuses");
    assert_eq!(events.len(), 2);
    let Event::Status(delivered) = &events[0] else { panic!() };
    assert_eq!(delivered.status, StatusKind::Delivered);
    let Event::Status(failed) = &events[1] else { panic!() };
    assert_eq!(failed.status, StatusKind::Failed);
    assert_eq!(failed.errors[0]["code"], 131_047);
}

#[test]
fn template_updates_are_typed() {
    let events = receive("template_status");
    let Event::Template(update) = &events[0] else { panic!("{events:?}") };
    assert!(update.is_approved());
    assert_eq!(update.id, "400000000000001");
    assert_eq!(update.name, "order_update");
    assert_eq!(events[0].dedupe_key().as_deref(), Some("t:400000000000001:message_template_status_update:APPROVED"));
}

#[test]
fn user_preferences_are_typed() {
    let events = receive("user_preferences");
    let Event::UserPreference(preference) = &events[0] else { panic!("{events:?}") };
    assert_eq!(preference.wa_id, "15550001111");
    assert_eq!(preference.category, "marketing_messages");
    assert_eq!(preference.value, "stop");
    assert_eq!(preference.phone_number_id, "100000000000001");
}

#[test]
fn other_fields_pass_through() {
    let body = br#"{"object":"whatsapp_business_account","entry":[{"id":"1","changes":[{"field":"account_update","value":{"event":"VERIFIED_ACCOUNT"}}]}]}"#;
    let events = waba::webhook::parse(body).unwrap();
    assert!(
        matches!(&events[0], Event::Other { field, value } if field == "account_update" && value["event"] == "VERIFIED_ACCOUNT")
    );
}

#[test]
fn bad_signature_is_refused_before_parsing() {
    let body = fixture("text_message");
    let verifier = Verifier::new("fake-verify-token", SECRET);
    let error = verifier.receive(&body, Some(&sign(&body, "wrong-secret"))).unwrap_err();
    assert_eq!(error, WebhookError::BadSignature);
    assert_eq!(error.status(), 401);
    assert_eq!(verifier.receive(b"not json", Some(&sign(b"not json", SECRET))).unwrap_err().status(), 400);
}

#[tokio::test]
async fn duplicates_are_dropped() {
    let store = MemoryDedupe::default();
    let first = only_new(&store, receive("text_message")).await;
    let again = only_new(&store, receive("text_message")).await;
    assert_eq!(first.len(), 1);
    assert_eq!(again, Vec::new());
    // A new status of the same message is not a duplicate.
    assert_eq!(only_new(&store, receive("statuses")).await.len(), 2);
    // After a failed handling, forgetting lets the redelivery through.
    waba::dedupe::forget_all(&store, &first).await;
    assert_eq!(only_new(&store, receive("text_message")).await.len(), 1);
}

#[test]
fn inbox_tracks_window_and_statuses() {
    let inbox = Inbox::new();
    for event in receive("text_message") {
        inbox.record(&event);
    }
    let conversation = inbox.conversation("+15550001111").unwrap();
    assert_eq!(conversation.name.as_deref(), Some("Test Customer"));
    assert_eq!(conversation.unread, 1);
    assert!(conversation.window_open_at(1_766_563_200 + 3600));
    assert!(!conversation.window_open_at(1_766_563_200 + 25 * 3600));
    inbox.mark_read("15550001111");
    assert_eq!(inbox.conversation("15550001111").unwrap().unread, 0);
}
