//! Microsoft Graph adapter - Teams chat (`app/providers/microsoft.py`).

use reqwest::Method;
use serde_json::{Value, json};

use super::http::{HttpFailure, ProviderError, ProviderHttp, Timeout, json_body};
use super::oauth::quote;

pub fn classify_error(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
    ambiguous_delivery: bool,
) -> Option<ProviderError> {
    if status < 400 {
        return None;
    }
    let text = String::from_utf8_lossy(body).to_string();
    if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(body)
        && matches!(map.get("error"), Some(v) if !v.is_object())
    {
        // Same legacy AttributeError as Gmail: unclassified, outcome unknown.
        return Some(ProviderError::Decode(
            "provider error body has a non-object `error`".to_owned(),
        ));
    }
    let message = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => map
            .get("error")
            .and_then(Value::as_object)
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .unwrap_or(text),
        _ => text,
    };
    if status == 401 {
        return Some(ProviderError::Auth(message));
    }
    let retry_after = headers.get("retry-after");
    let has_retry_after = retry_after.is_some();
    // `float(retry_after)`: any float literal Python accepts (HTTP-date => None).
    let delay = retry_after
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<f64>().ok());
    if ambiguous_delivery && (status == 504 || (status == 503 && !has_retry_after)) {
        return Some(ProviderError::AmbiguousDelivery(format!(
            "{status}: {message}"
        )));
    }
    if matches!(status, 429 | 503 | 504) {
        return Some(ProviderError::RateLimited {
            message,
            retry_after: delay,
        });
    }
    if status >= 500 {
        return Some(ProviderError::Http(HttpFailure::Status(status)));
    }
    Some(ProviderError::Definitive(format!("{status}: {message}")))
}

/// Post to a Teams chat. Returns the created message (with its id). Not idempotent.
pub async fn send_chat_message(
    http: &ProviderHttp,
    token: &str,
    chat_id: &str,
    text: &str,
) -> Result<Value, ProviderError> {
    if chat_id.is_empty() || chat_id == "." || chat_id == ".." {
        return Err(ProviderError::Definitive("invalid Teams chat id".into()));
    }
    let url = format!(
        "{}/chats/{}/messages",
        http.endpoints.graph_api,
        quote(chat_id)
    );
    let payload = json!({"body": {"contentType": "text", "content": text}}).to_string();
    http.retry(&http.breakers.microsoft, false, || async {
        let builder = http
            .request(Timeout::Long, Method::POST, &url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(payload.clone());
        let (status, headers, body) = http.send(builder).await?;
        if let Some(error) = classify_error(status, &headers, &body, true) {
            return Err(error);
        }
        if body.is_empty() {
            Ok(json!({}))
        } else {
            json_body(&body)
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(retry_after: Option<&str>) -> reqwest::header::HeaderMap {
        let mut h = reqwest::header::HeaderMap::new();
        if let Some(v) = retry_after {
            h.insert("retry-after", v.parse().unwrap());
        }
        h
    }

    #[test]
    fn throttling_ambiguity_and_auth_are_distinguished() {
        let h = headers(None);
        assert!(matches!(
            classify_error(401, &h, b"{}", true),
            Some(ProviderError::Auth(_))
        ));
        assert!(matches!(
            classify_error(504, &h, b"{}", true),
            Some(ProviderError::AmbiguousDelivery(_))
        ));
        assert!(matches!(
            classify_error(503, &h, b"{}", true),
            Some(ProviderError::AmbiguousDelivery(_))
        ));
        // 503 WITH Retry-After is explicit throttling, never ambiguous.
        let throttled = classify_error(503, &headers(Some("7")), b"{}", true);
        assert!(matches!(
            throttled,
            Some(ProviderError::RateLimited { retry_after: Some(d), .. }) if (d - 7.0).abs() < f64::EPSILON
        ));
        assert!(matches!(
            classify_error(429, &h, b"{}", false),
            Some(ProviderError::RateLimited {
                retry_after: None,
                ..
            })
        ));
        assert!(matches!(
            classify_error(500, &h, b"{}", true),
            Some(ProviderError::Http(HttpFailure::Status(500)))
        ));
        assert!(matches!(
            classify_error(404, &h, br#"{"error":{"message":"gone"}}"#, true),
            Some(ProviderError::Definitive(m)) if m == "404: gone"
        ));
    }

    #[test]
    fn a_non_object_error_field_is_unclassified_like_the_legacy_attribute_error() {
        let h = headers(None);
        for status in [401u16, 429, 503] {
            assert!(matches!(
                classify_error(status, &h, br#"{"error":"injected"}"#, true),
                Some(ProviderError::Decode(_))
            ));
        }
    }
}
