//! Pure contract tests (no database, no Kafka): the wire shapes other services depend on. Unexecuted.
//!
//! STATUS: written without a compiler; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use messaging_svc::apierror::{ApiError, StoreError, map_store_error};
use messaging_svc::events::{ChannelMessageCreated, TOPIC_MESSAGING, TYPE_CHANNEL_MESSAGE_CREATED};
use messaging_svc::gojson::marshal;
use messaging_svc::middleware::{SECURITY_HEADERS, origin_allowed};

#[test]
fn channel_message_created_carries_the_roster_and_ids_ws_gateway_routes_on() {
    let event = ChannelMessageCreated {
        kind_type: TYPE_CHANNEL_MESSAGE_CREATED.into(),
        event_id: "e".into(),
        org_id: "o".into(),
        occurred_at: "2026-11-23T00:00:00.000Z".into(),
        channel_id: "c".into(),
        message_id: "m".into(),
        seq: 4,
        sender_id: "s".into(),
        sender_username: "u".into(),
        body: "hi".into(),
        members: vec!["a".into(), "b".into()],
        sender_display_name: String::new(),
        channel_name: "general".into(),
        kind: String::new(),
        is_forward: false,
        forward_platform: String::new(),
        reply_to_id: String::new(),
        task_id: None,
    };
    let text = String::from_utf8(marshal(&event)).unwrap();
    assert_eq!(
        text,
        r#"{"type":"channel.message.created","eventId":"e","orgId":"o","occurredAt":"2026-11-23T00:00:00.000Z","channelId":"c","messageId":"m","seq":4,"senderId":"s","senderUsername":"u","body":"hi","members":["a","b"],"channelName":"general"}"#
    );
    assert_eq!(TOPIC_MESSAGING, "messaging.events.v1");
}

#[test]
fn forbidden_is_403_and_the_envelope_is_the_go_one() {
    let error = map_store_error(&StoreError::Forbidden);
    assert_eq!((error.status, error.code), (403, "forbidden"));
    assert_eq!(
        String::from_utf8(ApiError::bad_request("invalid body").body_bytes("rid")).unwrap(),
        "{\"error\":{\"code\":\"bad_request\",\"message\":\"invalid body\",\"requestId\":\"rid\"}}\n"
    );
}

#[test]
fn security_headers_and_cors_rules() {
    assert_eq!(SECURITY_HEADERS.len(), 6);
    assert!(origin_allowed(
        "http://localhost:5173",
        "http://localhost:5173"
    ));
}
