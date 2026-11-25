//! Request-id rules (the Python `RequestIDMiddleware`) and axum rendering.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bliss_error::{ApiError, request_id};

#[test]
fn inbound_ids_are_accepted_when_non_empty_and_at_most_128_chars() {
    assert_eq!(request_id::resolve(Some("abc-123")), "abc-123");
    let max = "x".repeat(128);
    assert_eq!(request_id::resolve(Some(&max)), max);
    for bad in [None, Some(""), Some("y".repeat(129).as_str())] {
        let id = request_id::resolve(bad);
        assert_eq!(id.len(), 32, "a minted id is uuid4().hex: {id}");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(&id[12..13], "4", "version 4: {id}");
        assert!(
            matches!(&id[16..17], "8" | "9" | "a" | "b"),
            "RFC 4122 variant: {id}"
        );
    }
    assert_ne!(request_id::new_id(), request_id::new_id());
    // length is counted in characters, like Python's len(str)
    assert_eq!(request_id::resolve(Some(&"é".repeat(128))), "é".repeat(128));
}

#[tokio::test]
async fn the_id_is_visible_inside_the_scope_and_gone_outside_it() {
    assert_eq!(request_id::current(), "");
    request_id::scope("rid-1".into(), async {
        assert_eq!(request_id::current(), "rid-1");
        tokio::task::yield_now().await;
        assert_eq!(request_id::current(), "rid-1");
    })
    .await;
    assert_eq!(request_id::current(), "");
}

#[cfg(feature = "axum")]
mod axum_rendering {
    use axum_core::response::IntoResponse;
    use http_body_util::BodyExt;

    use super::*;

    async fn render(e: ApiError) -> (u16, http::HeaderMap, String) {
        let r = e.into_response();
        let (parts, body) = r.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        (
            parts.status.as_u16(),
            parts.headers,
            String::from_utf8(bytes.to_vec()).unwrap(),
        )
    }

    #[tokio::test]
    async fn status_body_content_type_and_request_id_header() {
        let (status, h, body) =
            request_id::scope("rid-77".into(), render(ApiError::new(404, "no such pin"))).await;
        assert_eq!(status, 404);
        assert_eq!(h["content-type"], "application/json");
        assert_eq!(h["x-request-id"], "rid-77");
        assert_eq!(
            body,
            r#"{"error":{"code":"not_found","message":"no such pin","requestId":"rid-77"}}"#
        );
    }

    #[tokio::test]
    async fn the_request_id_header_is_present_even_when_empty_and_extra_headers_can_override_it() {
        let (_, h, _) =
            render(ApiError::new(429, "slow down").with_header("Retry-After", "7")).await;
        assert_eq!(
            h["x-request-id"], "",
            "set unconditionally, as the Python handlers do"
        );
        assert_eq!(h["retry-after"], "7");
        let (_, h, _) = request_id::scope(
            "a".into(),
            render(ApiError::new(400, "x").with_header("X-Request-Id", "override")),
        )
        .await;
        assert_eq!(
            h["x-request-id"], "override",
            "exc.headers are applied after the id"
        );
    }

    #[tokio::test]
    async fn a_panic_response_is_the_generic_500() {
        let r = bliss_error::panic_response();
        assert_eq!(r.status().as_u16(), 500);
        let body = r.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], br#"{"error":{"code":"internal_error","message":"internal server error","requestId":""}}"#);
    }
}
