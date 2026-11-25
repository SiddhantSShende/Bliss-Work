//! The Rust envelope against golden output from the REAL sticky-svc FastAPI handlers
//! (`tests/gen_python_envelopes.py`, run in the legacy image): status, body bytes, headers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bliss_error::{ApiError, FieldError, Loc, code_for_status, reason_phrase};
use serde_json::{Value, json};

fn golden() -> Value {
    serde_json::from_str(include_str!("data/python_envelopes.json")).unwrap()
}

/// Rebuild, from the golden's recorded body, the ApiError a Rust handler would have returned.
fn rebuild(case: &Value) -> ApiError {
    let status = u16::try_from(case["status"].as_u64().unwrap()).unwrap();
    let name = case["name"].as_str().unwrap();
    let err = &case["body"]["error"];
    if name.starts_with("validation_") {
        let fields: Vec<FieldError> = err["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let loc = f["loc"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| {
                        l.as_u64()
                            .map_or_else(|| Loc::Key(l.as_str().unwrap().to_owned()), Loc::Index)
                    })
                    .collect();
                let mut e = FieldError::new(
                    f["type"].as_str().unwrap(),
                    loc,
                    f["msg"].as_str().unwrap(),
                    f["input"].clone(),
                );
                if let Some(c) = f.get("ctx") {
                    e = e.with_ctx(c.as_object().unwrap().clone());
                }
                e
            })
            .collect();
        return ApiError::validation(&fields);
    }
    if name.starts_with("unhandled_") {
        return ApiError::internal();
    }
    let mut e = if let Some(d) = err.get("details").and_then(|d| d.get("detail")) {
        ApiError::with_detail_value(status, d.clone())
    } else if name.ends_with("none_detail") {
        ApiError::status_only(status)
    } else {
        ApiError::new(status, err["message"].as_str().unwrap())
    };
    if let Some(ra) = case["retry_after"].as_str() {
        e = e.with_header("Retry-After", ra);
    }
    if let Some(x) = case["x_extra"].as_str() {
        e = e.with_header("X-Extra", x);
    }
    e
}

#[test]
fn every_golden_envelope_is_reproduced_byte_for_byte() {
    let g = golden();
    let cases = g["cases"].as_array().unwrap();
    assert!(cases.len() >= 28);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let e = rebuild(case);
        let rid = case["request_id_header"].as_str().unwrap_or("");
        assert_eq!(
            u64::from(e.status()),
            case["status"].as_u64().unwrap(),
            "{name}: status"
        );
        assert_eq!(
            String::from_utf8(e.body_bytes(rid)).unwrap(),
            case["raw_body"].as_str().unwrap(),
            "{name}: body bytes"
        );
        assert_eq!(case["content_type"], "application/json", "{name}");
        if let Some(ra) = case["retry_after"].as_str() {
            assert!(
                e.headers()
                    .iter()
                    .any(|(k, v)| k == "Retry-After" && v == ra),
                "{name}"
            );
        }
    }
}

#[test]
fn status_to_code_matches_the_legacy_mapping_for_every_status_in_the_golden() {
    let g = golden();
    for case in g["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if let Some(rest) = name.strip_prefix("http_") {
            let status: u16 = rest.split('_').next().unwrap().parse().unwrap();
            assert_eq!(
                code_for_status(status),
                case["body"]["error"]["code"].as_str().unwrap(),
                "{name}"
            );
        }
    }
    // the rule beyond the listed statuses
    assert_eq!(
        (
            code_for_status(599),
            code_for_status(507),
            code_for_status(418),
            code_for_status(204)
        ),
        (
            "internal_error",
            "internal_error",
            "bad_request",
            "bad_request"
        )
    );
}

#[test]
fn the_status_phrase_table_equals_pythons_http_status_for_every_status() {
    let g = golden();
    let phrases = g["phrases"].as_object().unwrap();
    assert!(phrases.len() >= 38);
    for (status, phrase) in phrases {
        assert_eq!(
            reason_phrase(status.parse().unwrap()),
            phrase.as_str(),
            "{status}"
        );
    }
    assert_eq!(
        reason_phrase(499),
        None,
        "statuses Python does not know have no phrase"
    );
    // body-less HTTPException(400): the message is the phrase
    assert_eq!(
        ApiError::status_only(400).body("")["error"]["message"],
        "Bad Request"
    );
    assert_eq!(
        ApiError::status_only(413).body("")["error"]["message"],
        "Content Too Large"
    );
}

#[test]
fn an_internal_error_never_carries_its_cause() {
    let body = String::from_utf8(ApiError::internal().body_bytes("r1")).unwrap();
    assert_eq!(
        body,
        r#"{"error":{"code":"internal_error","message":"internal server error","requestId":"r1"}}"#
    );
}

#[test]
fn non_ascii_messages_stay_utf8_like_starlette_jsonresponse() {
    let e = ApiError::new(400, "ünï 日本語 😀");
    assert_eq!(
        String::from_utf8(e.body_bytes("")).unwrap(),
        r#"{"error":{"code":"bad_request","message":"ünï 日本語 😀","requestId":""}}"#
    );
    // control characters are escaped, the output stays valid JSON
    let v: Value = serde_json::from_slice(&ApiError::new(400, "a\nb\u{1}").body_bytes("")).unwrap();
    assert_eq!(v["error"]["message"], json!("a\nb\u{1}"));
}
