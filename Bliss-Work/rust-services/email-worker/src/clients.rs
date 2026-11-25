//! HTTP clients for the other services' internal APIs, each authenticated with ITS OWN shared secret
//! (`X-Internal-Token`), as in the legacy worker:
//!
//! * auth-svc: `GET /internal/users/{id}` (recipient / sender identity, breaker + 3 attempts) and
//!   `GET /internal/outbox-events/{id}` (the single-use secret URL, never carried on Kafka).
//! * integrations-svc: `POST /internal/mail/send` (a member's mail through their own mailbox; NON-idempotent
//!   retry, shared breaker, 409 is never relayed over SMTP).
//! * messaging-svc: `GET /internal/mail/{mailId}/attachments/{attachmentId}?orgId=` (streamed with a ceiling).
//!
//! Event-derived ids are validated as canonical UUIDs BEFORE a credentialed request is built
//! (`uuid_path_segment`), so an attacker-shaped id never reaches a URL with a token attached.
//!
//! Timeouts: httpx applied its numbers per phase; reqwest's per-request `timeout` is TOTAL. Lookup (3 s) and
//! outbox fetch (5 s) are small JSON bodies; the provider send uses a 30 s total; attachment streaming uses
//! per-read timeouts (no total cap), like httpx.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::attachments::{Attachment, FETCH_TIMEOUT_SECS, fetch_ceiling};
use crate::logsafe::redact_email_addresses;
use crate::ports::{
    AttachmentSource, BoxFuture, Identity, IdentityError, ProviderMail, ProviderMailUnavailable,
    ProviderSendRequest,
};
use crate::resilience::{AttemptError, CircuitBreaker, RetryError, RetryOptions, retry_async};

pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);
pub const LOOKUP_ATTEMPTS: u32 = 3;
pub const OUTBOX_TIMEOUT: Duration = Duration::from_secs(5);
/// Generous: this request can carry megabytes of base64 to the provider.
pub const PROVIDER_SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// `uuid_path_segment`: the canonical UUID text, or an error that does not echo the input.
pub fn uuid_path_segment(value: &str, field: &str) -> Result<String, String> {
    uuid::Uuid::parse_str(value)
        .map(|u| u.hyphenated().to_string())
        .map_err(|_| format!("{field} must be a UUID"))
}

fn attempt_err(e: reqwest::Error) -> AttemptError {
    if e.is_builder() {
        return AttemptError::other(e.without_url().to_string());
    }
    let pre_send = e.is_connect();
    AttemptError::transport(e.without_url().to_string(), pre_send)
}

fn build_client(connect: Duration, read: Option<Duration>) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder().connect_timeout(connect);
    if let Some(r) = read {
        b = b.read_timeout(r);
    }
    b.build().map_err(|e| format!("http client: {e}"))
}

// ---- auth-svc -------------------------------------------------------------------------------------------------

pub struct HttpIdentity {
    client: reqwest::Client,
    base: String,
    token: String,
    breaker: CircuitBreaker,
}

impl HttpIdentity {
    pub fn new(base: &str, token: &str) -> Result<Self, String> {
        Ok(Self {
            client: build_client(Duration::from_secs(5), None)?,
            base: base.to_owned(),
            token: token.to_owned(),
            breaker: CircuitBreaker::new("auth-svc", 5, Duration::from_secs(30)),
        })
    }
}

impl Identity for HttpIdentity {
    fn lookup_user(
        &self,
        user_id: String,
        request_id: Option<String>,
        retry_transient: bool,
    ) -> BoxFuture<'_, Result<Option<Value>, IdentityError>> {
        Box::pin(async move {
            let safe = uuid_path_segment(&user_id, "user_id").map_err(IdentityError::Failed)?;
            let url = format!("{}/internal/users/{safe}", self.base);
            let (client, token, url_ref, rid) = (&self.client, &self.token, &url, &request_id);
            let result = retry_async(
                || async move {
                    let mut rb = client.get(url_ref).header("X-Internal-Token", token).timeout(LOOKUP_TIMEOUT);
                    if let Some(r) = rid {
                        rb = rb.header("X-Request-Id", r);
                    }
                    let resp = rb.send().await.map_err(attempt_err)?;
                    let status = resp.status().as_u16();
                    // 5xx is transient (retryable, trips the breaker); 4xx (incl. 404) is a definitive answer.
                    if status >= 500 {
                        return Err(AttemptError::status(status));
                    }
                    let body = resp.bytes().await.map_err(attempt_err)?;
                    Ok((status, body))
                },
                RetryOptions { attempts: LOOKUP_ATTEMPTS, ..RetryOptions::default() },
                &self.breaker,
                |attempt, e, delay| {
                    tracing::warn!(user = %user_id, attempt, delay_s = delay, error = %e, "relay_user_lookup_retry");
                },
            )
            .await;
            match result {
                Err(RetryError::CircuitOpen(m)) => Err(IdentityError::CircuitOpen(m)),
                Err(RetryError::Failed(e)) => {
                    // httpx.HTTPError (transport or status) vs anything else (propagates).
                    if e.transient || e.status.is_some() {
                        if retry_transient {
                            return Err(IdentityError::Failed(e.message));
                        }
                        // Other relay notices are best-effort: the in-app copy stays authoritative.
                        tracing::warn!(user = %user_id, error = %e, "relay_user_lookup_failed");
                        return Ok(None);
                    }
                    Err(IdentityError::Failed(e.message))
                }
                Ok((200, body)) => serde_json::from_slice::<Value>(&body)
                    .map(Some)
                    .map_err(|_| {
                        IdentityError::Failed("auth-svc returned invalid JSON".to_owned())
                    }),
                Ok((404, _)) => Ok(None),
                Ok((status, _)) => {
                    tracing::warn!(user = %user_id, status, "relay_user_lookup_status");
                    Ok(None)
                }
            }
        })
    }

    fn fetch_outbox_event(
        &self,
        outbox_id: String,
    ) -> BoxFuture<'_, Result<Option<Value>, String>> {
        Box::pin(async move {
            let safe = uuid_path_segment(&outbox_id, "outbox_id")?;
            let url = format!("{}/internal/outbox-events/{safe}", self.base);
            let resp = self
                .client
                .get(&url)
                .header("X-Internal-Token", &self.token)
                .timeout(OUTBOX_TIMEOUT)
                .send()
                .await
                .map_err(|e| e.without_url().to_string())?;
            let status = resp.status().as_u16();
            if status == 404 {
                return Ok(None);
            }
            if !(200..300).contains(&status) {
                // raise_for_status(): 5xx is transient, anything else is an unexpected failure; both retried.
                return Err(format!("HTTP status {status} from auth-svc outbox-events"));
            }
            let body = resp
                .bytes()
                .await
                .map_err(|e| e.without_url().to_string())?;
            serde_json::from_slice::<Value>(&body)
                .map(Some)
                .map_err(|_| "auth-svc outbox-events returned invalid JSON".to_owned())
        })
    }
}

// ---- integrations-svc -----------------------------------------------------------------------------------------

pub struct HttpProviderMail {
    client: reqwest::Client,
    base: String,
    token: String,
    breaker: CircuitBreaker,
}

impl HttpProviderMail {
    pub fn new(base: &str, token: &str) -> Result<Self, String> {
        Ok(Self {
            client: build_client(PROVIDER_SEND_TIMEOUT, None)?,
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            breaker: CircuitBreaker::new("integrations-svc-mail", 5, Duration::from_secs(30)),
        })
    }
}

/// The `/internal/mail/send` JSON body.
pub fn provider_payload(req: &ProviderSendRequest) -> Value {
    json!({
        "orgId": req.org_id,
        "userId": req.author_id,
        "mailId": req.mail_id,
        "subject": req.subject,
        "bodyText": req.text_body,
        "bodyHtml": req.html_body,
        "to": req.to,
        "cc": req.cc,
        "bcc": req.bcc,
        "attachments": req.attachments.iter().map(|(name, mime, data)| json!({
            "filename": name,
            "mime": mime,
            "contentBase64": base64::engine::general_purpose::STANDARD.encode(data),
        })).collect::<Vec<_>>(),
    })
}

impl ProviderMail for HttpProviderMail {
    fn send(
        &self,
        request: ProviderSendRequest,
    ) -> BoxFuture<'_, Result<bool, ProviderMailUnavailable>> {
        Box::pin(async move {
            if request.author_id.is_empty()
                || (request.to.is_empty() && request.cc.is_empty() && request.bcc.is_empty())
            {
                return Ok(false);
            }
            let payload = provider_payload(&request);
            let url = format!("{}/internal/mail/send", self.base);
            let (client, token, url_ref, payload_ref) = (&self.client, &self.token, &url, &payload);
            let (org, author) = (request.org_id.clone(), request.author_id.clone());
            let result = retry_async(
                || async move {
                    let resp = client
                        .post(url_ref)
                        .header("X-Internal-Token", token)
                        .json(payload_ref)
                        .timeout(PROVIDER_SEND_TIMEOUT)
                        .send()
                        .await
                        .map_err(attempt_err)?;
                    match resp.status().as_u16() {
                        200 => Ok(true),
                        // The ordinary case, not a fault: no connected mailbox.
                        404 => Ok(false),
                        // The claim is ambiguous / owned by another in-flight attempt. NEVER `false`: the
                        // provider may already have delivered it. Status 409 is non-transient, so it is neither
                        // retried nor counted against the breaker; it always surfaces as Unavailable below.
                        409 => Err(AttemptError::status(409)),
                        s if s >= 500 => Err(AttemptError::status(s)),
                        s => {
                            // The provider refused this specific message (usually attachments too large).
                            tracing::warn!(status = s, "provider_mail_rejected");
                            Ok(false)
                        }
                    }
                },
                // idempotent=false: a read timeout / 5xx may already have caused a real send.
                RetryOptions {
                    attempts: 3,
                    idempotent: false,
                    ..RetryOptions::default()
                },
                &self.breaker,
                |_, _, _| {},
            )
            .await;
            match result {
                Ok(sent) => Ok(sent),
                Err(RetryError::CircuitOpen(_)) => {
                    // integrations-svc is known-bad: mail goes out over the relay rather than waiting for a
                    // service it does not depend on.
                    tracing::warn!(org = %org, author = %author, "provider_mail_breaker_open");
                    Ok(false)
                }
                Err(RetryError::Failed(e)) => Err(ProviderMailUnavailable {
                    conflict: e.status == Some(409),
                    message: e.message,
                }),
            }
        })
    }
}

// ---- messaging-svc attachments --------------------------------------------------------------------------------

pub struct HttpAttachments {
    client: reqwest::Client,
    base: String,
    token: String,
}

impl HttpAttachments {
    pub fn new(base: &str, token: &str) -> Result<Self, String> {
        let t = Duration::from_secs(FETCH_TIMEOUT_SECS);
        Ok(Self {
            client: build_client(t, Some(t))?,
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
        })
    }
}

impl AttachmentSource for HttpAttachments {
    fn fetch(
        &self,
        org_id: String,
        mail_id: String,
        attachment: Attachment,
        budget_bytes: i64,
    ) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            let (Ok(org), Ok(mail), Ok(att)) = (
                uuid_path_segment(&org_id, "org_id"),
                uuid_path_segment(&mail_id, "mail_id"),
                uuid_path_segment(&attachment.id, "attachment_id"),
            ) else {
                tracing::warn!("attachment_fetch_invalid_id");
                return None;
            };
            // Reject before a byte moves when the declared size no longer fits what is left of the budget.
            let Some(ceiling) = fetch_ceiling(&attachment, budget_bytes) else {
                tracing::warn!(mail_id = %mail_id, attachment_id = %attachment.id, declared = ?attachment.size_bytes, remaining = budget_bytes, "attachment_exceeds_remaining_budget");
                return None;
            };
            let url = format!("{}/internal/mail/{mail}/attachments/{att}", self.base);
            let mut resp = match self
                .client
                .get(&url)
                .query(&[("orgId", org.as_str())])
                .header("X-Internal-Token", &self.token)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(mail_id = %mail_id, attachment_id = %attachment.id, error = %redact_email_addresses(&e.without_url().to_string()), "attachment_fetch_failed");
                    return None;
                }
            };
            if resp.status().as_u16() != 200 {
                tracing::warn!(mail_id = %mail_id, attachment_id = %attachment.id, status = resp.status().as_u16(), "attachment_fetch_rejected");
                return None;
            }
            // Streamed with a ceiling: a response longer than declared is abandoned mid-transfer.
            let mut data: Vec<u8> = Vec::new();
            loop {
                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        if (data.len() + chunk.len()) as i64 > ceiling {
                            tracing::warn!(mail_id = %mail_id, attachment_id = %attachment.id, declared = ?attachment.size_bytes, "attachment_larger_than_declared");
                            return None;
                        }
                        data.extend_from_slice(&chunk);
                    }
                    Ok(None) => return Some(data),
                    Err(e) => {
                        tracing::warn!(mail_id = %mail_id, attachment_id = %attachment.id, error = %e.without_url(), "attachment_fetch_failed");
                        return None;
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_segments_are_canonicalised_and_garbage_is_rejected() {
        assert_eq!(
            uuid_path_segment("018F0000-0000-7000-8000-000000000002", "user_id").as_deref(),
            Ok("018f0000-0000-7000-8000-000000000002")
        );
        for bad in [
            "../admin",
            "",
            "123",
            "018f0000-0000-7000-8000-00000000000g",
            "a/b",
        ] {
            assert_eq!(
                uuid_path_segment(bad, "user_id"),
                Err("user_id must be a UUID".to_owned()),
                "{bad}"
            );
        }
    }

    #[test]
    fn provider_payload_shape_and_base64() {
        let req = ProviderSendRequest {
            org_id: "o".into(),
            author_id: "a".into(),
            mail_id: "m".into(),
            subject: "s".into(),
            text_body: "t".into(),
            html_body: "h".into(),
            to: vec!["x@y.z".into()],
            cc: vec![],
            bcc: vec!["b@y.z".into()],
            attachments: vec![("f.txt".into(), "text/plain".into(), b"hi".to_vec())],
        };
        let p = provider_payload(&req);
        assert_eq!(p["userId"], "a");
        assert_eq!(p["bcc"][0], "b@y.z");
        assert_eq!(p["attachments"][0]["contentBase64"], "aGk=");
        assert_eq!(p["attachments"][0]["filename"], "f.txt");
    }
}
