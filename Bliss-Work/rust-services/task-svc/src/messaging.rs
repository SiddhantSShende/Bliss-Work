//! Outbound calls to messaging-svc's internal API, ported from `services/task-svc/app/projects.py`
//! (`_create_project_channel`, `fetch_channel_members`, `sync_assignees_to_project_channel`).
//!
//! Same wire contract and error mapping as the legacy `httpx` calls: `X-Internal-Token` header,
//! no redirects, a 2 s connect timeout, and a 5 s / 10 s overall limit. There are NO retries in the
//! legacy service and none here: a transport failure is a 503, an unexpected status is a 502.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_error::ApiError;
use reqwest::{Client, redirect};
use serde_json::{Value, json};
use uuid::Uuid;

const SYNC_FAILED: &str = "project channel membership sync failed; retry task creation";

#[derive(Clone)]
pub struct MessagingClient {
    http: Client,
    base: String,
    token: String,
}

impl MessagingClient {
    pub fn new(base: &str, token: &str) -> Result<Self, String> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|error| format!("messaging client configuration failed: {error}"))?;
        Ok(Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
        })
    }

    /// `POST /internal/channels/{channel}/members` adding `member_ids` (each person once) to the
    /// project channel. 503 when messaging-svc cannot be reached, 502 for any answer but 204.
    pub async fn sync_channel_members(
        &self,
        org_id: Uuid,
        channel_id: Uuid,
        actor_id: Uuid,
        member_ids: &[Uuid],
    ) -> Result<(), ApiError> {
        let mut unique: Vec<Uuid> = Vec::new();
        for id in member_ids {
            if !unique.contains(id) {
                unique.push(*id);
            }
        }
        if unique.is_empty() {
            return Ok(());
        }
        let url = format!("{}/internal/channels/{channel_id}/members", self.base);
        let payload = json!({
            "orgId": org_id.to_string(),
            "memberIds": unique.iter().map(Uuid::to_string).collect::<Vec<_>>(),
            "actorId": actor_id.to_string(),
        });
        let response = self
            .http
            .post(&url)
            .header("X-Internal-Token", &self.token)
            .timeout(Duration::from_secs(10))
            .json(&payload)
            .send()
            .await;
        match response {
            Err(error) => {
                tracing::warn!(
                    org_id = %org_id, channel_id = %channel_id, error = %error,
                    "project_channel_member_sync_unreachable"
                );
                Err(ApiError::new(503, SYNC_FAILED))
            }
            Ok(response) if response.status().as_u16() == 204 => Ok(()),
            Ok(response) => {
                tracing::warn!(
                    org_id = %org_id, channel_id = %channel_id, status = response.status().as_u16(),
                    "project_channel_member_sync_failed"
                );
                Err(ApiError::new(502, SYNC_FAILED))
            }
        }
    }

    /// `POST /internal/channels`: a locked, creator-only channel for a new project.
    pub async fn create_project_channel(
        &self,
        org_id: Uuid,
        creator_id: Uuid,
        name: &str,
    ) -> Result<Uuid, ApiError> {
        let url = format!("{}/internal/channels", self.base);
        let payload = json!({
            "orgId": org_id.to_string(),
            "name": name,
            "isLocked": true,
            "creatorId": creator_id.to_string(),
            "memberIds": [],
        });
        let response = self
            .http
            .post(&url)
            .header("X-Internal-Token", &self.token)
            .timeout(Duration::from_secs(10))
            .json(&payload)
            .send()
            .await
            .map_err(|error| {
                tracing::warn!(org_id = %org_id, error = %error, "project_channel_create_unreachable");
                ApiError::new(503, "messaging service unavailable; retry project creation")
            })?;
        if response.status().as_u16() != 201 {
            let status = response.status().as_u16();
            // A 404 means messaging-svc has no such route (image version skew); the body tells.
            let body: String = response
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .take(500)
                .collect();
            tracing::warn!(org_id = %org_id, status, response_body = %body, "project_channel_create_failed");
            return Err(ApiError::new(
                502,
                "project channel could not be created; retry task creation",
            ));
        }
        let invalid = || {
            tracing::error!(org_id = %org_id, "project_channel_create_invalid_response");
            ApiError::new(
                502,
                "messaging service returned an invalid project channel",
            )
        };
        let body: Value = response.json().await.map_err(|_| invalid())?;
        body.get("channelId")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(invalid)
    }

    /// `GET /internal/channels/{channel}/members`: current member ids and the channel's display name,
    /// verified by messaging-svc (it checks the org AND that `caller_id` is a member; the answer is the
    /// same 404 whether the channel is missing, in another org, or the caller is not in it).
    pub async fn resolve_channel_members(
        &self,
        channel_id: Uuid,
        org_id: Uuid,
        caller_id: Uuid,
    ) -> Result<(Vec<String>, String), ApiError> {
        let url = format!("{}/internal/channels/{channel_id}/members", self.base);
        let response = self
            .http
            .get(&url)
            .header("X-Internal-Token", &self.token)
            .query(&[
                ("orgId", org_id.to_string()),
                ("callerId", caller_id.to_string()),
            ])
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|error| {
                tracing::warn!(channel_id = %channel_id, error = %error, "channel_members_fetch_failed");
                ApiError::new(503, "messaging service unreachable")
            })?;
        let status = response.status().as_u16();
        if status == 404 {
            return Err(ApiError::new(404, "channel not found"));
        }
        if status != 200 {
            tracing::warn!(channel_id = %channel_id, status, "channel_members_unexpected_status");
            return Err(ApiError::new(502, "messaging service error"));
        }
        // A non-JSON 200 raises in the legacy `resp.json()` and is an unhandled error (HTTP 500).
        let body: Value = response.json().await.map_err(|error| {
            tracing::error!(channel_id = %channel_id, error = %error, "channel_members_invalid_json");
            ApiError::internal()
        })?;
        // Defense in depth: messaging-svc already checked this server-side.
        if body.get("orgId").and_then(Value::as_str) != Some(org_id.to_string().as_str()) {
            return Err(ApiError::new(404, "channel not found"));
        }
        let members = body
            .get("memberIds")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok((members, name))
    }

    /// `projects.fetch_channel_members`: the member ids half of [`Self::resolve_channel_members`].
    pub async fn fetch_channel_members(
        &self,
        channel_id: Uuid,
        org_id: Uuid,
        caller_id: Uuid,
    ) -> Result<Vec<String>, ApiError> {
        self.resolve_channel_members(channel_id, org_id, caller_id)
            .await
            .map(|(members, _)| members)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode, Uri};
    use axum::routing::post;
    use axum::{Json, Router};
    use std::sync::{Arc, Mutex};

    type Seen = Arc<Mutex<Vec<(String, Option<String>, Value)>>>;

    async fn handler(
        State((status, seen)): State<(u16, Seen)>,
        uri: Uri,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> StatusCode {
        let token = headers
            .get("x-internal-token")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        seen.lock()
            .unwrap()
            .push((uri.path().to_owned(), token, body));
        StatusCode::from_u16(status).unwrap()
    }

    async fn serve(status: u16, seen: Seen) -> String {
        let app = Router::new()
            .route("/internal/channels/{id}/members", post(handler))
            .with_state((status, seen));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn sync_posts_the_legacy_payload_with_the_internal_token_once_per_person() {
        let seen: Seen = Arc::default();
        let base = serve(204, Arc::clone(&seen)).await;
        let client = MessagingClient::new(&base, "s3cret").unwrap();
        let (org, channel, actor) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        client
            .sync_channel_members(org, channel, actor, &[a, b, a])
            .await
            .unwrap();
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, format!("/internal/channels/{channel}/members"));
        assert_eq!(calls[0].1.as_deref(), Some("s3cret"));
        assert_eq!(
            calls[0].2,
            json!({
                "orgId": org.to_string(),
                "memberIds": [a.to_string(), b.to_string()],
                "actorId": actor.to_string(),
            })
        );
    }

    #[tokio::test]
    async fn sync_maps_unexpected_status_to_502_and_unreachable_to_503_and_skips_empty() {
        let seen: Seen = Arc::default();
        let base = serve(200, Arc::clone(&seen)).await;
        let client = MessagingClient::new(&base, "t").unwrap();
        let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let error = client
            .sync_channel_members(ids.0, ids.1, ids.2, &[ids.2])
            .await
            .unwrap_err();
        assert_eq!(error.status(), 502, "only 204 is success");
        assert_eq!(error.body("")["error"]["message"], SYNC_FAILED);

        client
            .sync_channel_members(ids.0, ids.1, ids.2, &[])
            .await
            .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1, "no member ids, no request");

        let dead = MessagingClient::new("http://127.0.0.1:1", "t").unwrap();
        let error = dead
            .sync_channel_members(ids.0, ids.1, ids.2, &[ids.2])
            .await
            .unwrap_err();
        assert_eq!(error.status(), 503);
    }
}
