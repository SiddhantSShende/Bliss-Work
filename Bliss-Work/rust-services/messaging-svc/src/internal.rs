//! Service-to-service routes (`internal/api/internal_*.go`), authenticated by `X-Internal-Token` (this service's OWN
//! secret `MESSAGING_INTERNAL_TOKEN`, constant time, fail closed), NOT under `/api/v1` (no JWT), per-IP budget
//! 6000/min, 1 MiB body cap. Errors use the canonical envelope.
//!
//! * `POST /internal/messages/delivered`      ws-gateway delivery acks (batch cap 256)
//! * `POST /internal/messages/hydrate`        ws-gateway replay (`{eventId,messageId}` reference -> full content)
//! * `GET  /internal/calls/blocked`           ws-gateway `call.invite` gate
//! * `GET  /internal/channels/{id}/members`   task-svc channel roster (caller must be a member)
//! * `POST /internal/channels`                task-svc project channel
//! * `POST /internal/channels/{id}/members`   task-svc project channel sync
//! * `POST /internal/keys/rotate/{orgId}`     ops DEK rotation (BW2-03 boundary)
//!
//! NOT ported: `GET /internal/calls/stints` (telemetry-svc) and the `/internal/mail/*` family (mail feature).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::Request;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::apierror::{ApiError, StoreError};
use crate::app::AppState;
use crate::gojson::{decode_struct, empty_response, json_response, null_as_default, null_as_empty};
use crate::http::{internal_ok, query_get, split, valid_uuid};

pub const MAX_BATCH: usize = 256;
pub const MAX_ADD_CHANNEL_MEMBERS: usize = 500;
pub const MAX_CREATE_CHANNEL_MEMBERS: usize = 2000;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DeliveredRequest {
    #[serde(rename = "recipientId", deserialize_with = "null_as_default")]
    recipient_id: String,
    #[serde(rename = "messageIds", deserialize_with = "null_as_empty")]
    message_ids: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct HydrateRequest {
    #[serde(rename = "messageIds", deserialize_with = "null_as_empty")]
    message_ids: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CreateChannelRequest {
    #[serde(rename = "orgId", deserialize_with = "null_as_default")]
    org_id: String,
    #[serde(deserialize_with = "null_as_default")]
    name: String,
    #[serde(rename = "isLocked", deserialize_with = "null_as_default")]
    is_locked: bool,
    #[serde(rename = "creatorId", deserialize_with = "null_as_default")]
    creator_id: String,
    #[serde(rename = "memberIds", deserialize_with = "null_as_empty")]
    member_ids: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddMembersRequest {
    #[serde(rename = "orgId", deserialize_with = "null_as_default")]
    org_id: String,
    #[serde(rename = "memberIds", deserialize_with = "null_as_empty")]
    member_ids: Vec<String>,
    #[serde(rename = "actorId", deserialize_with = "null_as_default")]
    actor_id: String,
}

fn parse_uuids(ids: &[String]) -> Option<Vec<Uuid>> {
    ids.iter().map(|id| valid_uuid(id)).collect()
}

/// `markDelivered`.
pub async fn mark_delivered(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (headers, _, body) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Ok(mut req) = decode_struct::<DeliveredRequest>(&body, &["recipientId", "messageIds"])
    else {
        return ApiError::bad_request("invalid body").into_response();
    };
    let recipient = valid_uuid(&req.recipient_id);
    let (Some(recipient), false) = (recipient, req.message_ids.is_empty()) else {
        return ApiError::bad_request("recipientId + messageIds required").into_response();
    };
    // Defence in depth: the same cap ws-gateway uses for outbound flushes.
    req.message_ids.truncate(MAX_BATCH);
    let Some(ids) = parse_uuids(&req.message_ids) else {
        return ApiError::bad_request("invalid messageId in batch").into_response();
    };
    match state.store.mark_delivered(recipient, &ids).await {
        Ok(()) => empty_response(204),
        Err(error) => error.into_response(),
    }
}

/// `hydrateMessages`.
pub async fn hydrate_messages(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (headers, _, body) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Ok(mut req) = decode_struct::<HydrateRequest>(&body, &["messageIds"]) else {
        return ApiError::bad_request("invalid body").into_response();
    };
    if req.message_ids.is_empty() {
        return json_response(200, &json!({}));
    }
    req.message_ids.truncate(MAX_BATCH);
    let Some(ids) = parse_uuids(&req.message_ids) else {
        return ApiError::bad_request("invalid messageId in batch").into_response();
    };
    match state.store.hydrate_messages(&ids).await {
        Ok(hydrated) => json_response(200, &hydrated),
        Err(error) => error.into_response(),
    }
}

/// `internalCallBlocked`.
pub async fn call_blocked(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (headers, query, _) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let (org, a, b) = (
        valid_uuid(query_get(&query, "orgId")),
        valid_uuid(query_get(&query, "userA")),
        valid_uuid(query_get(&query, "userB")),
    );
    let (Some(org), Some(a), Some(b)) = (org, a, b) else {
        return ApiError::bad_request("orgId, userA, userB required").into_response();
    };
    match state.store.is_blocked_pair(org, a, b).await {
        Ok(blocked) => json_response(200, &json!({ "blocked": blocked })),
        Err(error) => error.into_response(),
    }
}

#[derive(serde::Serialize)]
struct StintsResponse {
    stints: Vec<crate::store::call_stints::CallStint>,
    #[serde(rename = "hasMore")]
    has_more: bool,
    #[serde(rename = "nextUpdatedAt")]
    next_updated_at: String,
    #[serde(rename = "nextId")]
    next_id: String,
    #[serde(rename = "serverNow")]
    server_now: String,
}

/// `internalCallStints` (`GET /internal/calls/stints?afterUpdatedAt=&afterId=&limit=`): a keyset page over
/// `(updated_at, id)`; the caller feeds `nextUpdatedAt`/`nextId` back until `hasMore` is false.
pub async fn call_stints(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (headers, query, _) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let raw_after = query_get(&query, "afterUpdatedAt");
    let after = if raw_after.is_empty() {
        None
    } else {
        match crate::store::inbox::rfc3339_or_none(raw_after) {
            Some(text) => Some(text),
            None => return ApiError::bad_request("afterUpdatedAt must be RFC3339").into_response(),
        }
    };
    let after_id = match query_get(&query, "afterId") {
        "" => "00000000-0000-0000-0000-000000000000".to_owned(),
        text => match valid_uuid(text) {
            Some(id) => id.to_string(),
            None => return ApiError::bad_request("afterId must be a uuid").into_response(),
        },
    };
    let mut limit: i64 = 500;
    let raw_limit = query_get(&query, "limit");
    if !raw_limit.is_empty() {
        match raw_limit.parse::<i64>() {
            Ok(n) if (1..=1000).contains(&n) => limit = n,
            _ => return ApiError::bad_request("limit must be 1..1000").into_response(),
        }
    }
    match state
        .store
        .list_call_stints(after.as_deref(), &after_id, limit)
        .await
    {
        Ok(page) => {
            let (next_updated_at, next_id) = match page.stints.last() {
                Some(last) => (last.updated_at.clone(), last.id.clone()),
                None => (page.after_updated_at.clone(), after_id.clone()),
            };
            json_response(
                200,
                &StintsResponse {
                    has_more: page.stints.len() as i64 == limit,
                    stints: page.stints,
                    next_updated_at,
                    next_id,
                    server_now: page.server_now,
                },
            )
        }
        Err(error) => crate::apierror::map_store_error(&error).into_response(),
    }
}

/// `internalChannelMembers`: the same 404 whether the channel is unknown, in another org, or the caller is not a member.
pub async fn channel_members(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
    request: Request<Body>,
) -> Response {
    let (headers, query, _) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let (channel, org, caller) = (
        valid_uuid(&channel_id),
        valid_uuid(query_get(&query, "orgId")),
        valid_uuid(query_get(&query, "callerId")),
    );
    let (Some(channel), Some(org), Some(caller)) = (channel, org, caller) else {
        return ApiError::bad_request("channel id, orgId and callerId are required")
            .into_response();
    };
    match state
        .store
        .internal_channel_membership(org, channel, caller)
        .await
    {
        Ok(snapshot) => json_response(
            200,
            &json!({
                "orgId": snapshot.org_id.to_string(),
                "channelId": channel_id,
                "name": snapshot.name,
                "isLocked": snapshot.is_locked,
                "memberIds": snapshot.member_ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
            }),
        ),
        Err(StoreError::Forbidden) => ApiError::new(404, "channel not found").into_response(),
        Err(error) => error.into_response(),
    }
}

/// `internalCreateChannel`.
pub async fn create_channel(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (headers, _, body) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Ok(req) = decode_struct::<CreateChannelRequest>(
        &body,
        &["orgId", "name", "isLocked", "creatorId", "memberIds"],
    ) else {
        return ApiError::bad_request("invalid body").into_response();
    };
    let name = req.name.trim().to_owned();
    let (Some(org), Some(creator)) = (valid_uuid(&req.org_id), valid_uuid(&req.creator_id)) else {
        return ApiError::bad_request("orgId and creatorId must be uuids").into_response();
    };
    if name.is_empty() || name.chars().count() > 200 {
        return ApiError::bad_request("name must be between 1 and 200 characters").into_response();
    }
    if req.member_ids.len() > MAX_CREATE_CHANNEL_MEMBERS {
        return ApiError::bad_request("too many initial channel members").into_response();
    }
    let Some(members) = parse_uuids(&req.member_ids) else {
        return ApiError::bad_request("memberIds must be uuids").into_response();
    };
    match state
        .store
        .create_channel(org, creator, &name, req.is_locked, &members)
        .await
    {
        Ok(channel) => json_response(201, &json!({ "channelId": channel.id })),
        Err(error) => error.into_response(),
    }
}

/// `internalAddChannelMembers`: task-svc only ever passes a project channel it resolved itself; its task permissions
/// are the authorization boundary, so no manager role is required here.
pub async fn add_channel_members(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
    request: Request<Body>,
) -> Response {
    let (headers, _, body) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Some(channel) = valid_uuid(&channel_id) else {
        return ApiError::bad_request("invalid channel id").into_response();
    };
    let Ok(req) = decode_struct::<AddMembersRequest>(&body, &["orgId", "memberIds", "actorId"])
    else {
        return ApiError::bad_request("invalid body").into_response();
    };
    let (Some(org), Some(actor)) = (valid_uuid(&req.org_id), valid_uuid(&req.actor_id)) else {
        return ApiError::bad_request("orgId and actorId must be uuids").into_response();
    };
    if req.member_ids.len() > MAX_ADD_CHANNEL_MEMBERS {
        return ApiError::bad_request("too many channel members").into_response();
    }
    let Some(members) = parse_uuids(&req.member_ids) else {
        return ApiError::bad_request("memberIds must be uuids").into_response();
    };
    match state
        .store
        .add_channel_members(org, channel, actor, None, &members)
        .await
    {
        Ok(()) => empty_response(204),
        Err(StoreError::Forbidden) => ApiError::new(404, "channel not found").into_response(),
        Err(error) => error.into_response(),
    }
}

/// `rotateOrgDEK`: `{orgId, oldVersion, newVersion}`; `orgId` echoes the path segment.
pub async fn rotate_org_dek(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    request: Request<Body>,
) -> Response {
    let (headers, _, _) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Some(org) = valid_uuid(&org_id) else {
        return ApiError::bad_request("invalid org id").into_response();
    };
    match state.store.rotate_org_dek(org).await {
        Ok((old_version, new_version)) => json_response(
            200,
            &json!({ "orgId": org_id, "oldVersion": old_version, "newVersion": new_version }),
        ),
        Err(error) => error.into_response(),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct InboundMailRequest {
    #[serde(rename = "orgId", deserialize_with = "null_as_default")]
    org_id: String,
    #[serde(rename = "externalMessageId", deserialize_with = "null_as_default")]
    external_message_id: String,
    #[serde(rename = "fromAddress", deserialize_with = "null_as_default")]
    from_address: String,
    #[serde(rename = "fromName", deserialize_with = "null_as_default")]
    from_name: String,
    #[serde(deserialize_with = "null_as_default")]
    subject: String,
    #[serde(rename = "bodyText", deserialize_with = "null_as_default")]
    body_text: String,
    #[serde(rename = "bodyHtml", deserialize_with = "null_as_default")]
    body_html: String,
    #[serde(deserialize_with = "null_as_empty")]
    to: Vec<String>,
    #[serde(deserialize_with = "null_as_empty")]
    cc: Vec<String>,
    #[serde(rename = "sentAt", deserialize_with = "null_as_default")]
    sent_at: String,
}

/// `POST /internal/mail/inbound` (`receiveInboundMail`): `201 {mailId, delivered}`, or `200 {duplicate:true, mailId}`.
pub async fn receive_inbound_mail(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    let (headers, _, body) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Ok(req) = decode_struct::<InboundMailRequest>(
        &body,
        &[
            "orgId",
            "externalMessageId",
            "fromAddress",
            "fromName",
            "subject",
            "bodyText",
            "bodyHtml",
            "to",
            "cc",
            "sentAt",
        ],
    ) else {
        return ApiError::bad_request("invalid body").into_response();
    };
    let Some(org) = valid_uuid(&req.org_id) else {
        return ApiError::bad_request("invalid orgId").into_response();
    };
    let sent_at = if req.sent_at.is_empty() {
        None
    } else {
        match crate::store::inbox::rfc3339_or_none(&req.sent_at) {
            Some(valid) => Some(valid),
            None => return ApiError::bad_request("sentAt must be RFC3339").into_response(),
        }
    };
    let input = crate::store::mail_ops::InboundMail {
        org,
        external_message_id: req.external_message_id,
        from_address: req.from_address,
        from_name: req.from_name,
        subject: req.subject,
        body_text: req.body_text,
        body_html: req.body_html,
        to: req.to,
        cc: req.cc,
        sent_at,
    };
    match state.store.deliver_inbound_mail(&input).await {
        Ok((mail, delivered)) => json_response(
            201,
            &json!({ "mailId": mail.to_string(), "delivered": delivered }),
        ),
        Err(StoreError::MailDuplicate(existing)) => {
            json_response(200, &json!({ "duplicate": true, "mailId": existing }))
        }
        Err(error) => error.into_response(),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ExternalRefRequest {
    #[serde(rename = "orgId", deserialize_with = "null_as_default")]
    org_id: String,
    #[serde(rename = "externalMessageId", deserialize_with = "null_as_default")]
    external_message_id: String,
}

/// `PATCH /internal/mail/{mailId}/external-ref` (`internalSetMailExternalRef`).
pub async fn set_mail_external_ref(
    State(state): State<AppState>,
    Path(mail_id): Path<String>,
    request: Request<Body>,
) -> Response {
    let (headers, _, body) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Some(mail) = valid_uuid(&mail_id) else {
        return ApiError::bad_request("invalid mailId").into_response();
    };
    let Ok(req) = decode_struct::<ExternalRefRequest>(&body, &["orgId", "externalMessageId"])
    else {
        return ApiError::bad_request("invalid body").into_response();
    };
    let Some(org) = valid_uuid(&req.org_id) else {
        return ApiError::bad_request("invalid orgId").into_response();
    };
    match state
        .store
        .set_mail_external_ref(org, mail, &req.external_message_id)
        .await
    {
        Ok(()) => empty_response(204),
        Err(error) => error.into_response(),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct OwnerMailRequest {
    #[serde(rename = "orgId", deserialize_with = "null_as_default")]
    org_id: String,
    #[serde(rename = "ownerUserId", deserialize_with = "null_as_default")]
    owner_user_id: String,
    #[serde(rename = "isRead", deserialize_with = "null_as_default")]
    is_read: bool,
}

async fn owner_mail(
    state: AppState,
    mail_id: String,
    request: Request<Body>,
    hide: bool,
) -> Response {
    let (headers, _, body) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Some(mail) = valid_uuid(&mail_id) else {
        return ApiError::bad_request("invalid mailId").into_response();
    };
    let Ok(req) = decode_struct::<OwnerMailRequest>(&body, &["orgId", "ownerUserId", "isRead"])
    else {
        return ApiError::bad_request("invalid body").into_response();
    };
    let (Some(org), Some(owner)) = (valid_uuid(&req.org_id), valid_uuid(&req.owner_user_id)) else {
        return ApiError::bad_request("invalid orgId/ownerUserId").into_response();
    };
    let outcome = if hide {
        state.store.hide_mail_for_owner(org, owner, mail).await
    } else {
        state
            .store
            .set_mail_read_for_owner(org, owner, mail, req.is_read)
            .await
    };
    match outcome {
        // A mail the owner does not have is not an error for the mirror (the provider may know mail we never delivered).
        Ok(()) | Err(StoreError::NotFound) => empty_response(204),
        Err(error) => error.into_response(),
    }
}

/// `POST /internal/mail/{mailId}/read-for-owner` (`internalMarkMailReadForOwner`).
pub async fn mark_mail_read_for_owner(
    State(state): State<AppState>,
    Path(mail_id): Path<String>,
    request: Request<Body>,
) -> Response {
    owner_mail(state, mail_id, request, false).await
}

/// `POST /internal/mail/{mailId}/hide-for-owner` (`internalHideMailForOwner`).
pub async fn hide_mail_for_owner(
    State(state): State<AppState>,
    Path(mail_id): Path<String>,
    request: Request<Body>,
) -> Response {
    owner_mail(state, mail_id, request, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivered_body_decodes_with_go_semantics() {
        let req: DeliveredRequest = decode_struct(
            br#"{"RecipientID":"r","messageIds":null}"#,
            &["recipientId", "messageIds"],
        )
        .unwrap();
        assert_eq!(req.recipient_id, "r");
        assert!(req.message_ids.is_empty());
    }

    #[test]
    fn batch_caps_match_the_go_constants() {
        assert_eq!(
            (
                MAX_BATCH,
                MAX_ADD_CHANNEL_MEMBERS,
                MAX_CREATE_CHANNEL_MEMBERS
            ),
            (256, 500, 2000)
        );
    }

    #[test]
    fn parse_uuids_rejects_any_bad_id() {
        let good = Uuid::nil().to_string();
        assert!(parse_uuids(&[good.clone(), good.clone()]).is_some());
        assert!(parse_uuids(&[good, "x".to_owned()]).is_none());
    }
}
