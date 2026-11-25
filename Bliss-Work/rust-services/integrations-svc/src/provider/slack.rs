//! Slack adapter (`app/providers/slack.py`): token validation, revocation, `chat.postMessage`.

use reqwest::Method;
use serde_json::{Value, json};

use super::http::{
    HttpFailure, ProviderError, ProviderHttp, Timeout, json_body, retry_after_seconds,
};

/// Slack's `_raise_for_status`: 429 is throttling, any other non-2xx is an HTTP-status error.
fn raise_for_status(
    status: u16,
    headers: &reqwest::header::HeaderMap,
) -> Result<(), ProviderError> {
    if status == 429 {
        return Err(ProviderError::RateLimited {
            message: format!("{status}: rate limited"),
            retry_after: retry_after_seconds(headers),
        });
    }
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(ProviderError::Http(HttpFailure::Status(status)))
    }
}

fn ok_or_error(data: &Value, default_error: &str) -> Result<(), ProviderError> {
    let Value::Object(map) = data else {
        return Err(ProviderError::Decode(
            "Slack returned a non-object body".into(),
        ));
    };
    let ok = map.get("ok").is_some_and(|v| match v {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    });
    if ok {
        return Ok(());
    }
    let message = map
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or(default_error);
    Err(ProviderError::Definitive(message.to_owned()))
}

/// Validate a bot token and return the workspace identity (`team`, `team_id`, ...).
pub async fn auth_test(http: &ProviderHttp, bot_token: &str) -> Result<Value, ProviderError> {
    let url = format!("{}/auth.test", http.endpoints.slack_api);
    let data = http
        .retry(&http.breakers.slack, true, || async {
            let builder = http
                .request(Timeout::Short, Method::POST, &url)
                .header("Authorization", format!("Bearer {bot_token}"));
            let (status, headers, body) = http.send(builder).await?;
            raise_for_status(status, &headers)?;
            json_body(&body)
        })
        .await?;
    ok_or_error(&data, "auth.test failed")?;
    Ok(data)
}

/// Revoke a Slack token without treating an API-level refusal as success.
pub async fn revoke_token(http: &ProviderHttp, token: &str) -> Result<(), ProviderError> {
    let url = format!("{}/auth.revoke", http.endpoints.slack_api);
    let builder = http
        .request(Timeout::Short, Method::POST, &url)
        .header("Authorization", format!("Bearer {token}"));
    let (status, headers, body) = http.send(builder).await?;
    raise_for_status(status, &headers)?;
    ok_or_error(&json_body(&body)?, "auth.revoke failed")
}

/// Send a message via `chat.postMessage`. Not idempotent: it creates a message on every call.
pub async fn post_message(
    http: &ProviderHttp,
    bot_token: &str,
    channel: &str,
    text: &str,
) -> Result<Value, ProviderError> {
    let url = format!("{}/chat.postMessage", http.endpoints.slack_api);
    let data = http
        .retry(&http.breakers.slack, false, || async {
            let builder = http
                .request(Timeout::Short, Method::POST, &url)
                .header("Authorization", format!("Bearer {bot_token}"))
                .header("Content-Type", "application/json; charset=utf-8")
                .body(json!({"channel": channel, "text": text}).to_string());
            let (status, headers, body) = http.send(builder).await?;
            raise_for_status(status, &headers)?;
            json_body(&body)
        })
        .await?;
    ok_or_error(&data, "chat.postMessage failed")?;
    Ok(data)
}
