//! Public `/api/v1` handlers of the implemented slices (`internal/api/conversations*.go`, `channels*.go`). Every
//! handler runs behind the JWT middleware (`auth::middleware`), the per-IP and per-user limiters and the 1 MiB body cap.
//!
//! Validation ORDER and messages are the Go handlers' (`400 {"error":{"code":"bad_request",...}}`), the body is decoded
//! with Go `json.Decoder` semantics (`gojson::decode_struct`), and success bodies are Go `json.Encoder` output.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::Request;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::apierror::ApiError;
use crate::app::AppState;
use crate::auth::Claims;
use crate::gojson::{decode_struct, empty_response, json_response, null_as_default, null_as_empty};
use crate::http::{
    DEFAULT_MESSAGE_PAGE_SIZE, MAX_MESSAGE_PAGE_SIZE, page_params, split, valid_uuid,
};
use crate::store::dm::SendOptions;
use crate::store::forwards::{ForwardKind, ForwardTarget, forward_error_code};
use crate::store::{
    KIND_ATTACHMENT_DOWNLOADED, KIND_ATTACHMENT_OPENED, valid_message_kind, valid_thread_origin,
};

/// `MaxMessageBodyBytes`: 8 KiB, counted in BYTES (what Kafka, Postgres and Redis pay for).
pub const MAX_MESSAGE_BODY_BYTES: usize = 8 << 10;
pub const ERR_BODY_TOO_LONG: &str = "message body exceeds 8192 bytes";
pub const MAX_ADD_CHANNEL_MEMBERS_PER_REQUEST: usize = 500;
pub const MAX_CREATE_CHANNEL_MEMBERS: usize = 2000;

/// `validMessageBody`.
pub fn valid_message_body(body: &str) -> bool {
    !body.is_empty() && body.len() <= MAX_MESSAGE_BODY_BYTES
}

pub(crate) struct Ctx {
    pub(crate) org: Uuid,
    pub(crate) user: Uuid,
    pub(crate) roles: Vec<String>,
    pub(crate) username: String,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

/// The verified caller plus the capped body. Claims ids come from a verified JWT; a non-UUID `sub`/`org_id` would
/// make Postgres answer 22P02 in Go (a 500), reproduced as `internal`.
pub(crate) async fn context(request: Request<Body>) -> Result<Ctx, ApiError> {
    let claims = request
        .extensions()
        .get::<Claims>()
        .cloned()
        .ok_or_else(|| ApiError::unauthorized("missing auth context"))?;
    let (_, query, body) = split(request).await;
    let (Some(org), Some(user)) = (valid_uuid(&claims.org_id), valid_uuid(&claims.user_id)) else {
        return Err(ApiError::internal());
    };
    Ok(Ctx {
        org,
        user,
        roles: claims.roles,
        username: claims.username.clone(),
        query,
        body,
    })
}

fn path_uuid(text: &str, what: &str) -> Result<Uuid, ApiError> {
    valid_uuid(text).ok_or_else(|| ApiError::bad_request(format!("invalid {what} id")))
}

fn optional_uuid(text: &str, message: &str) -> Result<Option<Uuid>, ApiError> {
    if text.is_empty() {
        Ok(None)
    } else {
        valid_uuid(text)
            .map(Some)
            .ok_or_else(|| ApiError::bad_request(message))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SendRequest {
    #[serde(rename = "recipientId", deserialize_with = "null_as_default")]
    recipient_id: String,
    #[serde(deserialize_with = "null_as_default")]
    body: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
    #[serde(deserialize_with = "null_as_default")]
    kind: String,
    #[serde(deserialize_with = "null_as_default")]
    origin: String,
    #[serde(rename = "replyToId", deserialize_with = "null_as_default")]
    reply_to_id: String,
    #[serde(rename = "attachmentId", deserialize_with = "null_as_default")]
    attachment_id: String,
}
const SEND_FIELDS: [&str; 7] = [
    "recipientId",
    "body",
    "clientMsgId",
    "kind",
    "origin",
    "replyToId",
    "attachmentId",
];

fn is_attachment_activity(kind: &str) -> bool {
    kind == KIND_ATTACHMENT_OPENED || kind == KIND_ATTACHMENT_DOWNLOADED
}

/// `POST /conversations/messages` (`sendMessage`).
pub async fn send_message(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: SendRequest = decode_struct(&ctx.body, &SEND_FIELDS)
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let recipient = valid_uuid(&req.recipient_id);
        let client_msg_id = valid_uuid(&req.client_msg_id);
        let (Some(recipient), false, Some(client_msg_id)) =
            (recipient, req.body.is_empty(), client_msg_id)
        else {
            return Err(ApiError::bad_request(
                "recipientId, body, clientMsgId required",
            ));
        };
        if !valid_message_body(&req.body) {
            return Err(ApiError::bad_request(ERR_BODY_TOO_LONG));
        }
        if !req.kind.is_empty() && !valid_message_kind(&req.kind) {
            return Err(ApiError::bad_request("unknown message kind"));
        }
        if !req.origin.is_empty() && !valid_thread_origin(&req.origin) {
            return Err(ApiError::bad_request("unknown origin"));
        }
        let reply_to_id = optional_uuid(&req.reply_to_id, "invalid replyToId")?;
        let attachment_id = valid_uuid(&req.attachment_id);
        if is_attachment_activity(&req.kind) && attachment_id.is_none() {
            return Err(ApiError::bad_request("attachmentId required"));
        }
        let options = SendOptions {
            kind: req.kind,
            origin: req.origin,
            reply_to_id,
            attachment_id,
            task_id: None,
        };
        let result = state
            .store
            .send_message(
                ctx.org,
                ctx.user,
                recipient,
                &req.body,
                client_msg_id,
                &options,
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &result))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ReplyRequest {
    #[serde(deserialize_with = "null_as_default")]
    body: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
    #[serde(rename = "replyToId", deserialize_with = "null_as_default")]
    reply_to_id: String,
    #[serde(deserialize_with = "null_as_default")]
    kind: String,
    #[serde(rename = "attachmentId", deserialize_with = "null_as_default")]
    attachment_id: String,
}

/// `POST /conversations/{id}/reply` (`reply`). Only the attachment-activity kinds change the send; for every other
/// kind the Go handler calls `Reply` with an EMPTY kind (the client's `kind` is not honoured).
pub async fn reply(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = path_uuid(&id, "conversation")?;
        let req: ReplyRequest = decode_struct(
            &ctx.body,
            &["body", "clientMsgId", "replyToId", "kind", "attachmentId"],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        let client_msg_id = valid_uuid(&req.client_msg_id);
        let (false, Some(client_msg_id)) = (req.body.is_empty(), client_msg_id) else {
            return Err(ApiError::bad_request("body, clientMsgId required"));
        };
        if !valid_message_body(&req.body) {
            return Err(ApiError::bad_request(ERR_BODY_TOO_LONG));
        }
        if !req.kind.is_empty() && !valid_message_kind(&req.kind) {
            return Err(ApiError::bad_request("unknown message kind"));
        }
        let reply_to_id = optional_uuid(&req.reply_to_id, "invalid replyToId")?;
        let activity = is_attachment_activity(&req.kind);
        if activity && valid_uuid(&req.attachment_id).is_none() {
            return Err(ApiError::bad_request("attachmentId required"));
        }
        let kind = if activity { req.kind.as_str() } else { "" };
        let result = state
            .store
            .reply(
                ctx.org,
                ctx.user,
                conversation,
                &req.body,
                client_msg_id,
                reply_to_id,
                kind,
                valid_uuid(&req.attachment_id),
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &result))
    })
    .await
}

/// `POST /conversations/{id}/ignore`.
pub async fn ignore(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = path_uuid(&id, "conversation")?;
        state
            .store
            .ignore_conversation(ctx.org, ctx.user, conversation)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct OpenRequest {
    #[serde(rename = "peerId", deserialize_with = "null_as_default")]
    peer_id: String,
}

/// `POST /conversations` (`openConversation`): open-or-create with no message.
pub async fn open_conversation(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: OpenRequest = decode_struct(&ctx.body, &["peerId"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let Some(peer) = valid_uuid(&req.peer_id) else {
            return Err(ApiError::bad_request("peerId required"));
        };
        if peer == ctx.user {
            return Err(ApiError::bad_request(
                "cannot open a conversation with yourself",
            ));
        }
        let conversation = state
            .store
            .open_conversation(ctx.org, ctx.user, peer)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(
            200,
            &json!({ "conversationId": conversation.to_string() }),
        ))
    })
    .await
}

/// `POST /conversations/self` (`openSelfChat`).
pub async fn open_self_chat(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = state
            .store
            .open_self_chat(ctx.org, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(
            200,
            &json!({ "conversationId": conversation.to_string() }),
        ))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CreateChannelRequest {
    #[serde(deserialize_with = "null_as_default")]
    name: String,
    #[serde(rename = "isLocked", deserialize_with = "null_as_default")]
    is_locked: bool,
    #[serde(rename = "memberIds", deserialize_with = "null_as_empty")]
    member_ids: Vec<String>,
}

/// `POST /channels` (`createChannel`). The name is NOT trimmed here (only the internal route and rename trim).
pub async fn create_channel(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: CreateChannelRequest =
            decode_struct(&ctx.body, &["name", "isLocked", "memberIds"])
                .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.name.is_empty() {
            return Err(ApiError::bad_request("name required"));
        }
        if req.member_ids.len() > MAX_CREATE_CHANNEL_MEMBERS {
            return Err(ApiError::bad_request(format!(
                "memberIds: at most {MAX_CREATE_CHANNEL_MEMBERS} per request"
            )));
        }
        let members: Option<Vec<Uuid>> = req.member_ids.iter().map(|id| valid_uuid(id)).collect();
        let Some(members) = members else {
            return Err(ApiError::bad_request("memberIds must be uuids"));
        };
        let dto = state
            .store
            .create_channel(ctx.org, ctx.user, &req.name, req.is_locked, &members)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &dto))
    })
    .await
}

/// `GET /channels/{id}/members` (`listChannelMembers`).
pub async fn list_channel_members(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let ids = state
            .store
            .channel_member_ids_for(ctx.org, channel, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(
            200,
            &ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        ))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddMembersRequest {
    #[serde(rename = "memberIds", deserialize_with = "null_as_empty")]
    member_ids: Vec<String>,
}

/// `POST /channels/{id}/members` (`addChannelMembers`): owner/admin of the channel or an `org_admin` claim.
pub async fn add_channel_members(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let req: AddMembersRequest = decode_struct(&ctx.body, &["memberIds"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.member_ids.len() > MAX_ADD_CHANNEL_MEMBERS_PER_REQUEST {
            return Err(ApiError::bad_request(format!(
                "memberIds: at most {MAX_ADD_CHANNEL_MEMBERS_PER_REQUEST} per request"
            )));
        }
        let members: Option<Vec<Uuid>> = req.member_ids.iter().map(|id| valid_uuid(id)).collect();
        let Some(members) = members else {
            return Err(ApiError::bad_request("memberIds must be uuids"));
        };
        state
            .store
            .add_channel_members(ctx.org, channel, ctx.user, Some(&ctx.roles), &members)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /channels/{id}/join`.
pub async fn join_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        state
            .store
            .join_channel(ctx.org, channel, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /channels/{id}/leave`.
pub async fn leave_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        state
            .store
            .leave_channel(ctx.org, channel, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SendChannelRequest {
    #[serde(deserialize_with = "null_as_default")]
    body: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
    #[serde(deserialize_with = "null_as_default")]
    kind: String,
    #[serde(rename = "replyToId", deserialize_with = "null_as_default")]
    reply_to_id: String,
    #[serde(rename = "attachmentId", deserialize_with = "null_as_default")]
    attachment_id: String,
}

/// `POST /channels/{id}/messages` (`sendChannelMessage`).
pub async fn send_channel_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let req: SendChannelRequest = decode_struct(
            &ctx.body,
            &["body", "clientMsgId", "kind", "replyToId", "attachmentId"],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        let client_msg_id = valid_uuid(&req.client_msg_id);
        let (false, Some(client_msg_id)) = (req.body.is_empty(), client_msg_id) else {
            return Err(ApiError::bad_request("body, clientMsgId required"));
        };
        if !valid_message_body(&req.body) {
            return Err(ApiError::bad_request(ERR_BODY_TOO_LONG));
        }
        if !req.kind.is_empty() && !valid_message_kind(&req.kind) {
            return Err(ApiError::bad_request("unknown message kind"));
        }
        let reply_to_id = optional_uuid(&req.reply_to_id, "invalid replyToId")?;
        if is_attachment_activity(&req.kind) && valid_uuid(&req.attachment_id).is_none() {
            return Err(ApiError::bad_request("attachmentId required"));
        }
        let result = state
            .store
            .send_channel_message(
                ctx.org,
                channel,
                ctx.user,
                &req.body,
                client_msg_id,
                &req.kind,
                reply_to_id,
                valid_uuid(&req.attachment_id),
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &result))
    })
    .await
}

/// `GET /conversations` (`listConversations`).
pub async fn list_conversations(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversations = state
            .store
            .list_conversations(ctx.org, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &conversations))
    })
    .await
}

/// `GET /conversations/{id}/messages` (`listMessages`): `beforeSeq`, `limit` (default 50, max 100).
pub async fn list_messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = path_uuid(&id, "conversation")?;
        let (before, limit) =
            page_params(&ctx.query, DEFAULT_MESSAGE_PAGE_SIZE, MAX_MESSAGE_PAGE_SIZE);
        let messages = state
            .store
            .list_messages(ctx.org, ctx.user, conversation, before, limit)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &messages))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ReadRequest {
    #[serde(rename = "upToSeq", deserialize_with = "null_as_default")]
    up_to_seq: i64,
}

/// `POST /conversations/{id}/read` (`markRead`).
pub async fn mark_read(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = path_uuid(&id, "conversation")?;
        let req: ReadRequest = decode_struct(&ctx.body, &["upToSeq"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.up_to_seq < 0 {
            return Err(ApiError::bad_request("upToSeq must be >= 0"));
        }
        state
            .store
            .mark_read(ctx.org, ctx.user, conversation, req.up_to_seq)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /users/{id}/block` (`block`).
pub async fn block(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let peer = path_uuid(&id, "user")?;
        state
            .store
            .block(ctx.org, ctx.user, peer)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `DELETE /users/{id}/block` (`unblock`).
pub async fn unblock(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let peer = path_uuid(&id, "user")?;
        state
            .store
            .unblock(ctx.org, ctx.user, peer)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `GET /channels` (`listChannels`).
pub async fn list_channels(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channels = state
            .store
            .list_channels(ctx.org, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &channels))
    })
    .await
}

/// `GET /channels/{id}/messages` (`listChannelMessages`).
pub async fn list_channel_messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let (before, limit) =
            page_params(&ctx.query, DEFAULT_MESSAGE_PAGE_SIZE, MAX_MESSAGE_PAGE_SIZE);
        let messages = state
            .store
            .channel_messages(ctx.org, channel, ctx.user, before, limit)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &messages))
    })
    .await
}

/// `POST /messages/{id}/hide` (idempotency-gated): delete for me.
pub async fn hide_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        state
            .store
            .hide_message(ctx.org, ctx.user, message)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /messages/{id}/dismiss` (idempotency-gated): the sender-only inbox hide.
pub async fn dismiss_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        state
            .store
            .dismiss_message(ctx.org, ctx.user, message)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `DELETE /messages/{id}` (idempotency-gated): delete for everyone, author only.
pub async fn delete_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        state
            .store
            .delete_message_for_all(ctx.org, ctx.user, message)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /conversations/{id}/clear`.
pub async fn clear_conversation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = path_uuid(&id, "conversation")?;
        state
            .store
            .clear_conversation(ctx.org, ctx.user, conversation)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

pub const MAX_BULK_MESSAGE_IDS: usize = 100;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BulkDeleteRequest {
    #[serde(rename = "messageIds", deserialize_with = "null_as_empty")]
    message_ids: Vec<String>,
}

/// `POST /conversations/{id}/messages/delete` (NOT idempotency-gated: the store already reports per-id outcomes).
pub async fn delete_messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = path_uuid(&id, "conversation")?;
        let req: BulkDeleteRequest = decode_struct(&ctx.body, &["messageIds"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.message_ids.is_empty() {
            return Err(ApiError::bad_request("messageIds required"));
        }
        if req.message_ids.len() > MAX_BULK_MESSAGE_IDS {
            return Err(ApiError::bad_request("at most 100 messages per request"));
        }
        let ids: Option<Vec<Uuid>> = req.message_ids.iter().map(|id| valid_uuid(id)).collect();
        let Some(ids) = ids else {
            return Err(ApiError::bad_request("invalid messageId in batch"));
        };
        let result = state
            .store
            .delete_messages_for_all(ctx.org, ctx.user, conversation, &ids)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &result))
    })
    .await
}

async fn reaction(
    state: AppState,
    id: String,
    emoji: String,
    request: Request<Body>,
    on: bool,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        if !crate::store::message_actions::valid_emoji(&emoji) {
            return Err(ApiError::bad_request("invalid emoji"));
        }
        let tally = state
            .store
            .set_reaction(ctx.org, ctx.user, message, &emoji, on)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &tally))
    })
    .await
}

/// `PUT /messages/{id}/reactions/{emoji}`.
pub async fn put_reaction(
    State(state): State<AppState>,
    Path((id, emoji)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    reaction(state, id, emoji, request, true).await
}

/// `DELETE /messages/{id}/reactions/{emoji}`.
pub async fn delete_reaction(
    State(state): State<AppState>,
    Path((id, emoji)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    reaction(state, id, emoji, request, false).await
}

/// `GET /conversations/{id}/reactions`.
pub async fn list_conversation_reactions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let conversation = path_uuid(&id, "conversation")?;
        let (before, limit) =
            page_params(&ctx.query, DEFAULT_MESSAGE_PAGE_SIZE, MAX_MESSAGE_PAGE_SIZE);
        let tallies = state
            .store
            .reactions_for_conversation(ctx.org, ctx.user, conversation, before, limit)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &tallies))
    })
    .await
}

async fn star(
    state: AppState,
    id: String,
    request: Request<Body>,
    channel: bool,
    on: bool,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        state
            .store
            .set_message_star(ctx.org, ctx.user, message, channel, on)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `PUT /messages/{id}/star`.
pub async fn put_star(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    star(state, id, request, false, true).await
}

/// `DELETE /messages/{id}/star`.
pub async fn delete_star(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    star(state, id, request, false, false).await
}

/// `PUT /channel-messages/{id}/star`.
pub async fn put_channel_star(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    star(state, id, request, true, true).await
}

/// `DELETE /channel-messages/{id}/star`.
pub async fn delete_channel_star(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    star(state, id, request, true, false).await
}

async fn list_stars(
    state: AppState,
    id: String,
    request: Request<Body>,
    channel: bool,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let scope = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid id"))?;
        let ids = state
            .store
            .starred_message_ids(ctx.org, ctx.user, scope, channel)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(
            200,
            &ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        ))
    })
    .await
}

/// `GET /conversations/{id}/stars`.
pub async fn list_conversation_stars(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    list_stars(state, id, request, false).await
}

/// `GET /channels/{id}/stars`.
pub async fn list_channel_stars(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    list_stars(state, id, request, true).await
}

/// `GET /unread-counts`.
pub async fn unread_counts(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let counts = state
            .store
            .unread_counts(ctx.org, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &counts))
    })
    .await
}

/// `GET /channels/open` (`listOpenChannels`): `limit` (default 50, max 200) and `offset`.
pub async fn list_open_channels(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let limit = crate::http::limit_param(&ctx.query, 50, 200);
        let offset = match crate::http::query_get(&ctx.query, "offset").parse::<i64>() {
            Ok(n) if n > 0 => n,
            _ => 0,
        };
        let channels = state
            .store
            .list_open_channels(ctx.org, ctx.user, limit, offset)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &channels))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RenameRequest {
    #[serde(deserialize_with = "null_as_default")]
    name: String,
}

/// `PATCH /channels/{id}` (`renameChannel`): trimmed, 1..=120 runes.
pub async fn rename_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let req: RenameRequest = decode_struct(&ctx.body, &["name"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let name = req.name.trim();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(ApiError::bad_request(
                "name must be between 1 and 120 characters",
            ));
        }
        let dto = state
            .store
            .rename_channel(ctx.org, channel, ctx.user, &ctx.roles, name)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &dto))
    })
    .await
}

/// `DELETE /channels/{id}` (`deleteChannel`): after the commit, blobs no attachment references are unlinked; a failure to
/// unlink is logged and never fails the request.
pub async fn delete_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let deleted = state
            .store
            .delete_channel(ctx.org, channel, ctx.user, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        for sha in &deleted.unreferenced_shas {
            if let Err(error) =
                crate::store::purge::remove_blob(&state.media_root, ctx.org, sha).await
            {
                crate::slog::error(
                    "channel attachment blob unlink failed",
                    &[
                        ("channel_id", serde_json::json!(id)),
                        ("sha256", serde_json::json!(sha)),
                        ("err", serde_json::json!(error.to_string())),
                        ("request_id", serde_json::json!(crate::reqctx::current())),
                    ],
                );
            }
        }
        Ok(empty_response(204))
    })
    .await
}

/// `POST /channels/{id}/clear`.
pub async fn clear_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        state
            .store
            .clear_channel(ctx.org, channel, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /channels/{id}/read` (`markChannelRead`).
pub async fn mark_channel_read(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let req: ReadRequest = decode_struct(&ctx.body, &["upToSeq"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.up_to_seq < 0 {
            return Err(ApiError::bad_request("upToSeq must be >= 0"));
        }
        state
            .store
            .mark_channel_read(ctx.org, channel, ctx.user, req.up_to_seq)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /channel-messages/{id}/hide` (idempotency-gated).
pub async fn hide_channel_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        state
            .store
            .hide_channel_message(ctx.org, ctx.user, message)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `DELETE /channel-messages/{id}` (idempotency-gated): author, or a manager / `org_admin`.
pub async fn delete_channel_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        state
            .store
            .delete_channel_message_for_all(ctx.org, ctx.user, message, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

async fn pin(state: AppState, id: String, request: Request<Body>, on: bool) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        state
            .store
            .set_channel_message_pin(ctx.org, ctx.user, message, on, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `PUT /channel-messages/{id}/pin`.
pub async fn put_pin(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    pin(state, id, request, true).await
}

/// `DELETE /channel-messages/{id}/pin`.
pub async fn delete_pin(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    pin(state, id, request, false).await
}

async fn channel_reaction(
    state: AppState,
    id: String,
    emoji: String,
    request: Request<Body>,
    on: bool,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let message = path_uuid(&id, "message")?;
        if !crate::store::message_actions::valid_emoji(&emoji) {
            return Err(ApiError::bad_request("invalid emoji"));
        }
        let tally = state
            .store
            .set_channel_reaction(ctx.org, ctx.user, message, &emoji, on)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &tally))
    })
    .await
}

/// `PUT /channel-messages/{id}/reactions/{emoji}`.
pub async fn put_channel_reaction(
    State(state): State<AppState>,
    Path((id, emoji)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    channel_reaction(state, id, emoji, request, true).await
}

/// `DELETE /channel-messages/{id}/reactions/{emoji}`.
pub async fn delete_channel_reaction(
    State(state): State<AppState>,
    Path((id, emoji)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    channel_reaction(state, id, emoji, request, false).await
}

/// `GET /channels/{id}/reactions`.
pub async fn list_channel_reactions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let (before, limit) =
            page_params(&ctx.query, DEFAULT_MESSAGE_PAGE_SIZE, MAX_MESSAGE_PAGE_SIZE);
        let tallies = state
            .store
            .reactions_for_channel(ctx.org, ctx.user, channel, before, limit)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &tallies))
    })
    .await
}

/// `GET /threads/{id}` (`getThread`).
pub async fn get_thread(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let thread = path_uuid(&id, "thread")?;
        let dto = state
            .store
            .get_thread(ctx.org, ctx.user, thread)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &dto))
    })
    .await
}

/// `GET /threads/{id}/messages` (`listThreadMessages`): `beforeSeq`, `limit` (default 12, max 50).
pub async fn list_thread_messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let thread = path_uuid(&id, "thread")?;
        let (before, limit) = page_params(&ctx.query, 12, 50);
        let messages = state
            .store
            .list_thread_messages(ctx.org, ctx.user, thread, before, limit)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &messages))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ThreadReplyRequest {
    #[serde(deserialize_with = "null_as_default")]
    body: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
    #[serde(rename = "parentMessageId")]
    parent_message_id: Option<String>,
    #[serde(rename = "replyToId", deserialize_with = "null_as_default")]
    reply_to_id: String,
}

/// `POST /threads/{id}/reply` (`replyToThread`).
pub async fn reply_to_thread(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let thread = path_uuid(&id, "thread")?;
        let req: ThreadReplyRequest = decode_struct(
            &ctx.body,
            &["body", "clientMsgId", "parentMessageId", "replyToId"],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        let client_msg_id = valid_uuid(&req.client_msg_id);
        let (false, Some(client_msg_id)) = (req.body.is_empty(), client_msg_id) else {
            return Err(ApiError::bad_request("body, clientMsgId required"));
        };
        if !valid_message_body(&req.body) {
            return Err(ApiError::bad_request(ERR_BODY_TOO_LONG));
        }
        let parent = match &req.parent_message_id {
            None => None,
            Some(text) => Some(
                valid_uuid(text).ok_or_else(|| ApiError::bad_request("invalid parentMessageId"))?,
            ),
        };
        let reply_to_id = optional_uuid(&req.reply_to_id, "invalid replyToId")?;
        let result = state
            .store
            .reply_to_thread(
                ctx.org,
                ctx.user,
                thread,
                parent,
                &req.body,
                client_msg_id,
                reply_to_id,
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &result))
    })
    .await
}

/// `POST /threads/{id}/ignore` (idempotency-gated).
pub async fn ignore_thread(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let thread = path_uuid(&id, "thread")?;
        state
            .store
            .ignore_thread(ctx.org, ctx.user, thread)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /threads/{id}/read` (idempotency-gated, `readThread`).
pub async fn read_thread(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let thread = path_uuid(&id, "thread")?;
        let req: ReadRequest = decode_struct(&ctx.body, &["upToSeq"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.up_to_seq < 0 {
            return Err(ApiError::bad_request("upToSeq must be >= 0"));
        }
        state
            .store
            .mark_read_thread(ctx.org, ctx.user, thread, req.up_to_seq)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ShareTaskRequest {
    #[serde(rename = "taskId", deserialize_with = "null_as_default")]
    task_id: String,
    #[serde(deserialize_with = "null_as_default")]
    body: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
    #[serde(rename = "replyToId", deserialize_with = "null_as_default")]
    reply_to_id: String,
}

/// `POST /conversations/self/share-task` (`shareTaskToSelfChat`).
pub async fn share_task_to_self_chat(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: ShareTaskRequest =
            decode_struct(&ctx.body, &["taskId", "body", "clientMsgId", "replyToId"])
                .map_err(|_| ApiError::bad_request("invalid body"))?;
        let (task, client_msg_id) = (valid_uuid(&req.task_id), valid_uuid(&req.client_msg_id));
        let (Some(task), false, Some(client_msg_id)) = (task, req.body.is_empty(), client_msg_id)
        else {
            return Err(ApiError::bad_request("taskId, body, clientMsgId required"));
        };
        if !valid_message_body(&req.body) {
            return Err(ApiError::bad_request(ERR_BODY_TOO_LONG));
        }
        let reply_to_id = optional_uuid(&req.reply_to_id, "invalid replyToId")?;
        let result = state
            .store
            .share_task_to_self_chat(
                ctx.org,
                ctx.user,
                task,
                &req.body,
                client_msg_id,
                reply_to_id,
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &result))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct OpenDiscussionRequest {
    #[serde(rename = "peerId", deserialize_with = "null_as_default")]
    peer_id: String,
    #[serde(rename = "channelId", deserialize_with = "null_as_default")]
    channel_id: String,
}

/// `POST /tasks/{taskId}/discussion` (`openTaskDiscussion`).
pub async fn open_task_discussion(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let task = path_uuid(&task_id, "task")?;
        let req: OpenDiscussionRequest = decode_struct(&ctx.body, &["peerId", "channelId"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.peer_id.is_empty() == req.channel_id.is_empty() {
            return Err(ApiError::bad_request(
                "exactly one of peerId or channelId is required",
            ));
        }
        let (mut peer, mut channel) = (None, None);
        if !req.peer_id.is_empty() {
            let id =
                valid_uuid(&req.peer_id).ok_or_else(|| ApiError::bad_request("invalid peerId"))?;
            if id == ctx.user {
                return Err(ApiError::bad_request(
                    "cannot open a task discussion with yourself",
                ));
            }
            peer = Some(id);
        } else {
            channel = Some(
                valid_uuid(&req.channel_id)
                    .ok_or_else(|| ApiError::bad_request("invalid channelId"))?,
            );
        }
        let dto = state
            .store
            .open_task_discussion(ctx.org, ctx.user, task, peer, channel)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &dto))
    })
    .await
}

/// `GET /tasks/discussions?taskIds=a,b` (`bulkTaskDiscussions`).
pub async fn bulk_task_discussions(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let raw = crate::http::query_get(&ctx.query, "taskIds").to_owned();
        if raw.is_empty() {
            return Ok(json_response(200, &Vec::<serde_json::Value>::new()));
        }
        let mut tasks = Vec::new();
        for part in raw.split(',') {
            if tasks.len() >= 200 {
                return Err(ApiError::bad_request("too many taskIds; maximum is 200"));
            }
            tasks.push(
                valid_uuid(part.trim()).ok_or_else(|| ApiError::bad_request("invalid taskIds"))?,
            );
        }
        let out = state
            .store
            .bulk_task_discussions(ctx.org, ctx.user, &tasks)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &out))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TaskMessageRequest {
    #[serde(rename = "peerId", deserialize_with = "null_as_default")]
    peer_id: String,
    #[serde(rename = "channelId", deserialize_with = "null_as_default")]
    channel_id: String,
    #[serde(deserialize_with = "null_as_default")]
    body: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
    #[serde(rename = "replyToId", deserialize_with = "null_as_default")]
    reply_to_id: String,
}

/// `POST /tasks/{taskId}/discussion/messages` (`sendTaskDiscussionMessage`).
pub async fn send_task_discussion_message(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let task = path_uuid(&task_id, "task")?;
        let req: TaskMessageRequest = decode_struct(
            &ctx.body,
            &["peerId", "channelId", "body", "clientMsgId", "replyToId"],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        let client_msg_id = valid_uuid(&req.client_msg_id);
        let (false, Some(client_msg_id)) = (req.body.is_empty(), client_msg_id) else {
            return Err(ApiError::bad_request("body, clientMsgId required"));
        };
        if !valid_message_body(&req.body) {
            return Err(ApiError::bad_request(ERR_BODY_TOO_LONG));
        }
        if req.peer_id.is_empty() == req.channel_id.is_empty() {
            return Err(ApiError::bad_request(
                "exactly one of peerId or channelId is required",
            ));
        }
        let reply_to_id = optional_uuid(&req.reply_to_id, "invalid replyToId")?;
        if !req.peer_id.is_empty() {
            let peer =
                valid_uuid(&req.peer_id).ok_or_else(|| ApiError::bad_request("invalid peerId"))?;
            if peer == ctx.user {
                return Err(ApiError::bad_request("cannot message yourself"));
            }
            let result = state
                .store
                .send_task_discussion_message(
                    ctx.org,
                    ctx.user,
                    task,
                    peer,
                    &req.body,
                    client_msg_id,
                    reply_to_id,
                )
                .await
                .map_err(|e| crate::apierror::map_store_error(&e))?;
            return Ok(json_response(201, &result));
        }
        let channel = valid_uuid(&req.channel_id)
            .ok_or_else(|| ApiError::bad_request("invalid channelId"))?;
        let result = state
            .store
            .send_channel_task_message(
                ctx.org,
                ctx.user,
                task,
                channel,
                &req.body,
                client_msg_id,
                reply_to_id,
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &result))
    })
    .await
}

/// `GET /stars` (`listStarredMessages`): `limit` (default 30, max 100) and an opaque `cursor`.
pub async fn list_starred_messages(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let limit = crate::http::limit_param(&ctx.query, 30, 100);
        let cursor = crate::http::query_get(&ctx.query, "cursor").to_owned();
        let page = state
            .store
            .starred_messages(ctx.org, ctx.user, limit, &cursor)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &page))
    })
    .await
}

fn offset_params(query: &[(String, String)]) -> (i64, i64) {
    let limit = crate::http::limit_param(query, 50, 200);
    let offset = match crate::http::query_get(query, "offset").parse::<i64>() {
        Ok(n) if n > 0 => n,
        _ => 0,
    };
    (limit, offset)
}

/// `GET /channels/{id}/members/roster` (`channelRoster`).
pub async fn channel_roster(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let (limit, offset) = offset_params(&ctx.query);
        let roster = state
            .store
            .channel_roster(ctx.org, channel, ctx.user, &ctx.roles, limit, offset)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &roster))
    })
    .await
}

fn moderation_ids(channel: &str, target: &str) -> Result<(Uuid, Uuid), ApiError> {
    match (valid_uuid(channel), valid_uuid(target)) {
        (Some(channel), Some(target)) => Ok((channel, target)),
        _ => Err(ApiError::bad_request("invalid id")),
    }
}

/// `DELETE /channels/{id}/members/{userId}` (`kickChannelMember`).
pub async fn kick_channel_member(
    State(state): State<AppState>,
    Path((id, user_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (channel, target) = moderation_ids(&id, &user_id)?;
        state
            .store
            .kick_channel_member(ctx.org, channel, ctx.user, target, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RoleRequest {
    #[serde(deserialize_with = "null_as_default")]
    role: String,
}

/// `PATCH /channels/{id}/members/{userId}` (`setChannelRole`).
pub async fn set_channel_role(
    State(state): State<AppState>,
    Path((id, user_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (channel, target) = moderation_ids(&id, &user_id)?;
        let req: RoleRequest = decode_struct(&ctx.body, &["role"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        state
            .store
            .set_channel_member_role(ctx.org, channel, ctx.user, target, &req.role, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BlockRequest {
    #[serde(deserialize_with = "null_as_default")]
    reason: String,
}

/// `POST /channels/{id}/blocks/{userId}` (`blockChannelMember`): a body that does not decode means "no reason".
pub async fn block_channel_member(
    State(state): State<AppState>,
    Path((id, user_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (channel, target) = moderation_ids(&id, &user_id)?;
        let req: BlockRequest = decode_struct(&ctx.body, &["reason"]).unwrap_or_default();
        let reason = crate::store::channel_moderation::truncate_reason(&req.reason);
        state
            .store
            .block_from_channel(ctx.org, channel, ctx.user, target, &reason, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `DELETE /channels/{id}/blocks/{userId}` (`unblockChannelMember`).
pub async fn unblock_channel_member(
    State(state): State<AppState>,
    Path((id, user_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (channel, target) = moderation_ids(&id, &user_id)?;
        state
            .store
            .unblock_from_channel(ctx.org, channel, ctx.user, target, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `GET /channels/mine` (`listMyChannelsPage`): `q` trimmed and cut to 100 characters.
pub async fn list_my_channels_page(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (limit, offset) = offset_params(&ctx.query);
        let q: String = crate::http::query_get(&ctx.query, "q")
            .trim()
            .chars()
            .take(100)
            .collect();
        let channels = state
            .store
            .list_my_channels_page(ctx.org, ctx.user, &q, limit, offset)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &channels))
    })
    .await
}

/// The `messageIds` query list: comma separated, trimmed, only valid UUIDs, at most 100 (`MaxMessagePageSize`).
fn message_ids_query(query: &[(String, String)]) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for part in crate::http::query_get(query, "messageIds").split(',') {
        if let Some(id) = valid_uuid(part.trim()) {
            ids.push(id);
        }
        if ids.len() == MAX_MESSAGE_PAGE_SIZE as usize {
            break;
        }
    }
    ids
}

/// `GET /channels/{id}/receipts` (`listChannelReadReceipts`).
pub async fn list_channel_read_receipts(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let ids = message_ids_query(&ctx.query);
        let receipts = state
            .store
            .channel_read_receipts(ctx.org, ctx.user, channel, &ids)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &receipts))
    })
    .await
}

/// `GET /channels/{id}/receipts/summary` (`listChannelSeenCounts`).
pub async fn list_channel_seen_counts(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let ids = message_ids_query(&ctx.query);
        let counts = state
            .store
            .channel_seen_counts(ctx.org, ctx.user, channel, &ids)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &counts))
    })
    .await
}

/// `GET /channels/{id}/messages/{messageId}/seen-by` (`listChannelMessageSeenBy`).
pub async fn list_channel_message_seen_by(
    State(state): State<AppState>,
    Path((id, message_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (channel, message) = match (valid_uuid(&id), valid_uuid(&message_id)) {
            (Some(channel), Some(message)) => (channel, message),
            _ => return Err(ApiError::bad_request("invalid id")),
        };
        let status = crate::http::query_get(&ctx.query, "status").to_owned();
        if status != crate::store::channel_receipts::SEEN
            && status != crate::store::channel_receipts::UNSEEN
        {
            return Err(ApiError::bad_request("status must be seen or unseen"));
        }
        let (limit, offset) = offset_params(&ctx.query);
        let out = state
            .store
            .channel_message_seen_by(ctx.org, ctx.user, channel, message, &status, limit, offset)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &out))
    })
    .await
}

/// `POST /channels/{id}/messages/delete` (NOT idempotency-gated).
pub async fn delete_channel_messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let req: BulkDeleteRequest = decode_struct(&ctx.body, &["messageIds"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.message_ids.is_empty() {
            return Err(ApiError::bad_request("messageIds required"));
        }
        if req.message_ids.len() > MAX_BULK_MESSAGE_IDS {
            return Err(ApiError::bad_request("at most 100 messages per request"));
        }
        let ids: Option<Vec<Uuid>> = req.message_ids.iter().map(|id| valid_uuid(id)).collect();
        let Some(ids) = ids else {
            return Err(ApiError::bad_request("invalid messageId in batch"));
        };
        let result = state
            .store
            .delete_channel_messages_for_all(ctx.org, ctx.user, channel, &ids, &ctx.roles)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &result))
    })
    .await
}

/// `GET /channels/{id}/starred` (`listChannelStarred`).
pub async fn list_channel_starred(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = path_uuid(&id, "channel")?;
        let out = state
            .store
            .channel_starred_messages(ctx.org, channel, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &out))
    })
    .await
}

/// `inboxKinds`: empty -> no filter; otherwise the known kinds (upper-cased, unknown dropped); `None` when none survive.
fn inbox_kinds(raw: &str) -> Option<Option<Vec<String>>> {
    if raw.is_empty() {
        return Some(None);
    }
    let kinds: Vec<String> = raw
        .split(',')
        .map(|part| part.trim().to_uppercase())
        .filter(|kind| matches!(kind.as_str(), "THREAD" | "TASK" | "MAIL"))
        .collect();
    if kinds.is_empty() {
        None
    } else {
        Some(Some(kinds))
    }
}

/// `isTruthyParam`: present-but-empty is true; `1/true/yes/on` (case-insensitive, trimmed) are true.
fn truthy_param(query: &[(String, String)], key: &str) -> bool {
    match query.iter().find(|(k, _)| k == key) {
        None => false,
        Some((_, value)) if value.is_empty() => true,
        Some((_, value)) => matches!(
            value.trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
    }
}

const KINDS_MESSAGE: &str = "kinds must name at least one of THREAD, TASK, MAIL";

/// `GET /inbox` (`listInbox`).
pub async fn list_inbox(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let cursor = crate::http::query_get(&ctx.query, "cursor").to_owned();
        let limit = match crate::http::query_get(&ctx.query, "limit").parse::<i64>() {
            Ok(n) if n > 0 && n <= 100 => n,
            _ => 25,
        };
        let peer_text = crate::http::query_get(&ctx.query, "peerId");
        let peer = if peer_text.is_empty() {
            None
        } else {
            Some(valid_uuid(peer_text).ok_or_else(|| ApiError::bad_request("invalid peerId"))?)
        };
        let kinds = inbox_kinds(crate::http::query_get(&ctx.query, "kinds"))
            .ok_or_else(|| ApiError::bad_request(KINDS_MESSAGE))?;
        let hidden = truthy_param(&ctx.query, "deleted");
        let page = state
            .store
            .list_inbox(ctx.org, ctx.user, peer, &cursor, limit, kinds, hidden)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &page))
    })
    .await
}

/// `GET /inbox/peers` (`listInboxPeers`): the contract graph-gateway and the sidebar read.
pub async fn list_inbox_peers(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let kinds = inbox_kinds(crate::http::query_get(&ctx.query, "kinds"))
            .ok_or_else(|| ApiError::bad_request(KINDS_MESSAGE))?;
        let peers = state
            .store
            .list_inbox_peers(ctx.org, ctx.user, kinds)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &peers))
    })
    .await
}

fn inbox_ref(ref_id: &str) -> Result<Uuid, ApiError> {
    valid_uuid(ref_id).ok_or_else(|| ApiError::bad_request("invalid refId"))
}

const KIND_MESSAGE: &str = "kind must be THREAD, TASK or MAIL";

/// `POST /inbox/items/{kind}/{refId}/ignore` (idempotency-gated).
pub async fn ignore_inbox_item(
    State(state): State<AppState>,
    Path((kind, ref_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let reference = inbox_ref(&ref_id)?;
        let outcome = match kind.as_str() {
            "THREAD" => {
                state
                    .store
                    .ignore_thread(ctx.org, ctx.user, reference)
                    .await
            }
            "TASK" | "MAIL" => {
                state
                    .store
                    .set_inbox_item_hidden(ctx.org, ctx.user, &kind, reference, true)
                    .await
            }
            _ => return Err(ApiError::bad_request(KIND_MESSAGE)),
        };
        outcome.map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /inbox/items/{kind}/{refId}/restore` (idempotency-gated): MAIL only (the Deleted Items undo).
pub async fn restore_inbox_item(
    State(state): State<AppState>,
    Path((kind, ref_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let reference = inbox_ref(&ref_id)?;
        if kind != "MAIL" {
            return Err(ApiError::bad_request("only MAIL rows can be restored"));
        }
        state
            .store
            .set_inbox_item_hidden(ctx.org, ctx.user, "MAIL", reference, false)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /inbox/items/{kind}/{refId}/read` (idempotency-gated).
pub async fn mark_inbox_item_read(
    State(state): State<AppState>,
    Path((kind, ref_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let reference = inbox_ref(&ref_id)?;
        let outcome = match kind.as_str() {
            "THREAD" => {
                state
                    .store
                    .mark_read_thread(ctx.org, ctx.user, reference, i64::MAX)
                    .await
            }
            "TASK" => {
                state
                    .store
                    .mark_inbox_item_read(ctx.org, ctx.user, "TASK", reference)
                    .await
            }
            "MAIL" => {
                state
                    .store
                    .mark_mail_read(ctx.org, ctx.user, reference)
                    .await
            }
            _ => return Err(ApiError::bad_request(KIND_MESSAGE)),
        };
        outcome.map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /mail/drafts` (`createMailDraft`).
pub async fn create_mail_draft(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let mail = state
            .store
            .create_mail_draft(ctx.org, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &json!({ "mailId": mail.to_string() })))
    })
    .await
}

/// `GET /mail/drafts` (`listMailDrafts`).
pub async fn list_mail_drafts(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let drafts = state
            .store
            .list_mail_drafts(ctx.org, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &drafts))
    })
    .await
}

/// `DELETE /mail/drafts/{id}` (`discardMailDraft`).
pub async fn discard_mail_draft(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let mail = path_uuid(&id, "mail")?;
        state
            .store
            .discard_mail_draft(ctx.org, ctx.user, mail)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MailRequest {
    #[serde(deserialize_with = "null_as_empty")]
    to: Vec<String>,
    #[serde(deserialize_with = "null_as_empty")]
    cc: Vec<String>,
    #[serde(deserialize_with = "null_as_empty")]
    bcc: Vec<String>,
    #[serde(deserialize_with = "null_as_default")]
    subject: String,
    #[serde(rename = "bodyText", deserialize_with = "null_as_default")]
    body_text: String,
}
const MAIL_FIELDS: [&str; 5] = ["to", "cc", "bcc", "subject", "bodyText"];

fn mail_input(request: MailRequest) -> crate::store::mail_ops::MailInput {
    crate::store::mail_ops::MailInput {
        to: request.to,
        cc: request.cc,
        bcc: request.bcc,
        subject: request.subject,
        body_text: request.body_text,
    }
}

/// `PATCH /mail/drafts/{id}` (`saveMailDraft`).
pub async fn save_mail_draft(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let mail = path_uuid(&id, "mail")?;
        let req: MailRequest = decode_struct(&ctx.body, &MAIL_FIELDS)
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        state
            .store
            .save_mail_draft(
                ctx.org,
                ctx.user,
                mail,
                &mail_input(req),
                state.upload_ttl_seconds,
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /mail/drafts/{id}/send` (idempotency-gated, `sendMail`).
pub async fn send_mail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let mail = path_uuid(&id, "mail")?;
        let req: MailRequest = decode_struct(&ctx.body, &MAIL_FIELDS)
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let result = state
            .store
            .send_mail(ctx.org, ctx.user, mail, &mail_input(req))
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(201, &result))
    })
    .await
}

/// `GET /mail/{id}` (`getMail`).
pub async fn get_mail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let mail = path_uuid(&id, "mail")?;
        let dto = state
            .store
            .get_mail(ctx.org, ctx.user, mail)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &dto))
    })
    .await
}

/// `POST /mail/{id}/read` (idempotency-gated, `markMailRead`).
pub async fn mark_mail_read(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let mail = path_uuid(&id, "mail")?;
        state
            .store
            .mark_mail_read(ctx.org, ctx.user, mail)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// `POST /mail/{id}/attachments/{attachmentId}/downloaded` (NOT idempotency-gated: two downloads are two events).
pub async fn record_mail_attachment_download(
    State(state): State<AppState>,
    Path((id, attachment_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let mail = path_uuid(&id, "mail")?;
        let attachment = valid_uuid(&attachment_id)
            .ok_or_else(|| ApiError::bad_request("invalid attachment id"))?;
        state
            .store
            .record_mail_attachment_download(ctx.org, ctx.user, mail, attachment)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

/// Collapse `Result<Response, ApiError>` into a response.
// ───────────────────────────── forwards (`forward_internal.go`, `forward_batch.go`, `forward_link.go`) ─────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ForwardRequest {
    #[serde(rename = "targetKind", deserialize_with = "null_as_default")]
    target_kind: String,
    #[serde(rename = "targetId", deserialize_with = "null_as_default")]
    target_id: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
}

#[derive(serde::Serialize)]
struct ForwardResponse {
    #[serde(rename = "messageId")]
    message_id: String,
    #[serde(rename = "conversationId", skip_serializing_if = "String::is_empty")]
    conversation_id: String,
    #[serde(rename = "channelId", skip_serializing_if = "String::is_empty")]
    channel_id: String,
    delivery: &'static str,
}

/// `POST /messages/{id}/forward` (`forwardMessage`): idempotent on `clientMsgId`, so outside the Idempotency-Key group.
pub async fn forward_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        if valid_uuid(&id).is_none() {
            return Err(ApiError::bad_request("invalid message id"));
        }
        let req: ForwardRequest =
            decode_struct(&ctx.body, &["targetKind", "targetId", "clientMsgId"])
                .map_err(|_| ApiError::bad_request("invalid body"))?;
        let Some(kind) = ForwardKind::parse(&req.target_kind) else {
            return Err(ApiError::bad_request(
                "targetKind must be 'user' or 'channel'",
            ));
        };
        let Some(target) = ForwardTarget::new(kind, &req.target_id) else {
            return Err(ApiError::bad_request("invalid targetId"));
        };
        if valid_uuid(&req.client_msg_id).is_none() {
            return Err(ApiError::bad_request("clientMsgId required"));
        }
        let result = state
            .store
            .forward_message(ctx.org, ctx.user, &id, &target, &req.client_msg_id)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(
            201,
            &ForwardResponse {
                message_id: result.message_id,
                conversation_id: result.conversation_id,
                channel_id: result.channel_id,
                delivery: "confirmed",
            },
        ))
    })
    .await
}

pub const MAX_FORWARD_SOURCES: usize = 50;
pub const MAX_FORWARD_TARGETS: usize = 20;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ForwardBatchRequest {
    #[serde(rename = "messageIds", deserialize_with = "null_as_empty")]
    message_ids: Vec<String>,
    #[serde(deserialize_with = "null_as_empty")]
    targets: Vec<serde_json::Value>,
    #[serde(rename = "clientBatchId", deserialize_with = "null_as_default")]
    client_batch_id: String,
}

#[derive(serde::Serialize)]
struct ForwardDestinationResponse {
    #[serde(rename = "targetKind")]
    target_kind: &'static str,
    #[serde(rename = "targetId")]
    target_id: String,
    ok: bool,
    #[serde(skip_serializing_if = "empty_static")]
    error: &'static str,
    #[serde(rename = "conversationId", skip_serializing_if = "String::is_empty")]
    conversation_id: String,
    #[serde(rename = "channelId", skip_serializing_if = "String::is_empty")]
    channel_id: String,
    #[serde(rename = "messageIds")]
    message_ids: Vec<String>,
}

fn empty_static(text: &&str) -> bool {
    text.is_empty()
}

#[derive(serde::Serialize)]
struct ForwardBatchResponse {
    results: Vec<ForwardDestinationResponse>,
}

/// `POST /forwards` (`forwardMessages`): N sources x M destinations, each destination its own transaction.
pub async fn forward_messages(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: ForwardBatchRequest =
            decode_struct(&ctx.body, &["messageIds", "targets", "clientBatchId"])
                .map_err(|_| ApiError::bad_request("invalid body"))?;
        // Nested `{targetKind, targetId}` objects decode (case-insensitively, `null` = zero value) BEFORE any
        // validation, like Go's single `Decode` call.
        let mut raw_targets: Vec<(String, String)> = Vec::with_capacity(req.targets.len());
        for value in &req.targets {
            let bytes =
                serde_json::to_vec(value).map_err(|_| ApiError::bad_request("invalid body"))?;
            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct Target {
                #[serde(rename = "targetKind", deserialize_with = "null_as_default")]
                target_kind: String,
                #[serde(rename = "targetId", deserialize_with = "null_as_default")]
                target_id: String,
            }
            let target: Target = decode_struct(&bytes, &["targetKind", "targetId"])
                .map_err(|_| ApiError::bad_request("invalid body"))?;
            raw_targets.push((target.target_kind, target.target_id));
        }
        if req.message_ids.is_empty() {
            return Err(ApiError::bad_request("messageIds required"));
        }
        if req.message_ids.len() > MAX_FORWARD_SOURCES {
            return Err(ApiError::bad_request("at most 50 messages per request"));
        }
        if req.message_ids.iter().any(|id| valid_uuid(id).is_none()) {
            return Err(ApiError::bad_request("invalid messageId in batch"));
        }
        if raw_targets.is_empty() {
            return Err(ApiError::bad_request("targets required"));
        }
        if raw_targets.len() > MAX_FORWARD_TARGETS {
            return Err(ApiError::bad_request("at most 20 destinations per request"));
        }
        let mut targets = Vec::with_capacity(raw_targets.len());
        for (kind, id) in &raw_targets {
            let Some(kind) = ForwardKind::parse(kind) else {
                return Err(ApiError::bad_request(
                    "targetKind must be \"user\" or \"channel\"",
                ));
            };
            let Some(target) = ForwardTarget::new(kind, id) else {
                return Err(ApiError::bad_request("invalid targetId in batch"));
            };
            targets.push(target);
        }
        if valid_uuid(&req.client_batch_id).is_none() {
            return Err(ApiError::bad_request("clientBatchId required"));
        }
        let results = state
            .store
            .forward_messages(
                ctx.org,
                ctx.user,
                &req.message_ids,
                targets,
                &req.client_batch_id,
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        let response = ForwardBatchResponse {
            results: results
                .into_iter()
                .map(|result| ForwardDestinationResponse {
                    target_kind: result.target.kind.as_str(),
                    target_id: result.target.raw_id,
                    ok: result.error.is_none(),
                    error: result.error.as_ref().map(forward_error_code).unwrap_or(""),
                    conversation_id: result.conversation_id,
                    channel_id: result.channel_id,
                    message_ids: result.message_ids,
                })
                .collect(),
        };
        Ok(json_response(200, &response))
    })
    .await
}

const MIN_E164_DIGITS: usize = 8;
const MAX_E164_DIGITS: usize = 15;
const MAX_CONTACT_NAME_RUNES: usize = 64;

/// `normalizeE164`: digits only, leading zeros dropped, 8..=15 digits. No country is ever inferred.
pub fn normalize_e164(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
    (MIN_E164_DIGITS..=MAX_E164_DIGITS)
        .contains(&digits.len())
        .then(|| digits.to_owned())
}

fn is_bidi_override(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// `sanitizeContactName`: no control characters (U+001F, the envelope sentinel, is one), no bidi overrides, no
/// whitespace runs, at most 64 runes.
pub fn sanitize_contact_name(raw: &str) -> String {
    let mut out = String::new();
    let mut last_was_space = false;
    for c in raw.chars() {
        if c.is_control() || is_bidi_override(c) {
            continue;
        }
        if c.is_whitespace() {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(c);
            last_was_space = false;
        }
    }
    let name = out.trim();
    if name.chars().count() > MAX_CONTACT_NAME_RUNES {
        let cut: String = name.chars().take(MAX_CONTACT_NAME_RUNES).collect();
        return cut.trim().to_owned();
    }
    name.to_owned()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ForwardLinkRequest {
    #[serde(deserialize_with = "null_as_default")]
    channel: String,
    #[serde(rename = "targetPhone", deserialize_with = "null_as_default")]
    target_phone: String,
    #[serde(rename = "targetName", deserialize_with = "null_as_default")]
    target_name: String,
    #[serde(rename = "clientMsgId", deserialize_with = "null_as_default")]
    client_msg_id: String,
}

#[derive(serde::Serialize)]
struct ForwardLinkResponse {
    status: &'static str,
    platform: &'static str,
    delivery: &'static str,
    #[serde(rename = "targetPhone")]
    target_phone: String,
    #[serde(rename = "systemMessageId")]
    system_message_id: String,
}

/// `POST /messages/{id}/forward-link` (`forwardLink`): records a WhatsApp deep-link hand-off (sends nothing).
pub async fn forward_link(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let source = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid message id"))?;
        let req: ForwardLinkRequest = decode_struct(
            &ctx.body,
            &["channel", "targetPhone", "targetName", "clientMsgId"],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        if req.channel != "whatsapp" {
            return Err(ApiError::bad_request("unsupported channel"));
        }
        let Some(client_msg_id) = valid_uuid(&req.client_msg_id) else {
            return Err(ApiError::bad_request("clientMsgId required"));
        };
        let phone = if req.target_phone.is_empty() {
            String::new()
        } else {
            normalize_e164(&req.target_phone).ok_or_else(|| {
                ApiError::bad_request(
                    "enter the number in full international form, including the country code",
                )
            })?
        };
        let name = sanitize_contact_name(&req.target_name);
        let fc = state
            .store
            .forward_source_resolve(ctx.org, ctx.user, &id)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        let result = state
            .store
            .forward_link_record(ctx.org, ctx.user, &phone, &name, client_msg_id, &fc)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        crate::slog::info(
            "external forward provenance recorded",
            &crate::slog_fields![
                "platform" => "whatsapp",
                "source_message_id" => source.to_string(),
                "system_message_id" => result.system_message_id.clone(),
                "has_recipient" => !phone.is_empty() || !name.is_empty(),
                "delivery" => "unconfirmed",
            ],
        );
        Ok(json_response(
            201,
            &ForwardLinkResponse {
                status: "recorded",
                platform: "whatsapp",
                delivery: "unconfirmed",
                target_phone: result.target_phone,
                system_message_id: result.system_message_id,
            },
        ))
    })
    .await
}

// ───────────────────────────── calls: reads (`api/calls.go`, `api/calls_query.go`) ─────────────────────────────

/// `GET /calls/{id}` (`getCall`).
pub async fn get_call(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let dto = state
            .store
            .get_call(ctx.org, ctx.user, call)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &dto))
    })
    .await
}

/// `GET /calls` (`listMyCalls`): `limit` default 50, max 100.
pub async fn list_my_calls(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (_, limit) = page_params(&ctx.query, DEFAULT_MESSAGE_PAGE_SIZE, MAX_MESSAGE_PAGE_SIZE);
        let calls = state
            .store
            .list_my_calls(ctx.org, ctx.user, limit)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &calls))
    })
    .await
}

/// `GET /calls/ringing` (`listMyRingingCalls`).
pub async fn list_my_ringing_calls(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let calls = state
            .store
            .list_my_ringing_calls(ctx.org, ctx.user)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &calls))
    })
    .await
}

/// `GET /channels/{id}/calls` (`listChannelCalls`).
pub async fn list_channel_calls(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid channel id"))?;
        let (_, limit) = page_params(&ctx.query, DEFAULT_MESSAGE_PAGE_SIZE, MAX_MESSAGE_PAGE_SIZE);
        let calls = state
            .store
            .list_channel_calls(ctx.org, ctx.user, channel, limit)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &calls))
    })
    .await
}

/// `GET /calls/on-call` (`onCallUsers`): ids of the org's people inside a LIVE call.
pub async fn on_call_users(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let ids = state
            .store
            .on_call_user_ids(ctx.org)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(
            200,
            &ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        ))
    })
    .await
}

/// `GET /calls/range?from=&to=` (`listMyCallsInRange`).
pub async fn list_my_calls_in_range(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let from = crate::store::inbox::rfc3339_or_none(crate::http::query_get(&ctx.query, "from"))
            .ok_or_else(|| ApiError::bad_request("from must be an RFC3339 timestamp"))?;
        let to = crate::store::inbox::rfc3339_or_none(crate::http::query_get(&ctx.query, "to"))
            .ok_or_else(|| ApiError::bad_request("to must be an RFC3339 timestamp"))?;
        let (ordered, wide) = state
            .store
            .call_range_shape(&from, &to)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        if !ordered {
            return Err(ApiError::bad_request("to must be after from"));
        }
        if wide {
            return Err(ApiError::bad_request("range is too wide"));
        }
        let calls = state
            .store
            .list_my_calls_in_range(ctx.org, ctx.user, &from, &to)
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &calls))
    })
    .await
}

/// `GET /calls/history?cursor=&limit=` (`listMyCallHistory`).
pub async fn list_my_call_history(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let limit = crate::http::limit_param(&ctx.query, 25, 100);
        let page = state
            .store
            .list_my_call_history(
                ctx.org,
                ctx.user,
                crate::http::query_get(&ctx.query, "cursor"),
                limit,
            )
            .await
            .map_err(|e| crate::apierror::map_store_error(&e))?;
        Ok(json_response(200, &page))
    })
    .await
}

pub(crate) async fn run(
    future: impl std::future::Future<Output = Result<Response, ApiError>>,
) -> Response {
    match future.await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e164_matches_go() {
        assert_eq!(
            normalize_e164("+49 (151) 234-5678").as_deref(),
            Some("491512345678")
        );
        assert_eq!(
            normalize_e164("0049 151 2345678").as_deref(),
            Some("491512345678")
        );
        assert_eq!(normalize_e164("1234567"), None, "7 digits");
        assert_eq!(normalize_e164("1234567890123456"), None, "16 digits");
        assert_eq!(normalize_e164("abc"), None);
    }

    #[test]
    fn contact_names_are_sanitised_like_go() {
        assert_eq!(sanitize_contact_name("  Ann \u{1f}  Lee\t"), "Ann Lee");
        assert_eq!(sanitize_contact_name("a\u{202e}b"), "ab");
        assert_eq!(sanitize_contact_name(&"x".repeat(70)).chars().count(), 64);
        assert_eq!(sanitize_contact_name("\u{1f}"), "");
    }

    #[test]
    fn body_cap_is_in_bytes() {
        assert!(valid_message_body("hi"));
        assert!(!valid_message_body(""));
        assert!(valid_message_body(&"x".repeat(8192)));
        assert!(!valid_message_body(&"x".repeat(8193)));
        assert!(!valid_message_body(&"é".repeat(4097)), "8194 bytes");
    }

    #[test]
    fn send_request_decodes_like_go() {
        let req: SendRequest = decode_struct(
            br#"{"recipientid":"r","BODY":"b","clientMsgId":null,"extra":1}"#,
            &SEND_FIELDS,
        )
        .unwrap();
        assert_eq!(
            (
                req.recipient_id.as_str(),
                req.body.as_str(),
                req.client_msg_id.as_str()
            ),
            ("r", "b", "")
        );
    }

    #[test]
    fn attachment_activity_kinds() {
        assert!(
            is_attachment_activity("attachment_opened")
                && is_attachment_activity("attachment_downloaded")
        );
        assert!(!is_attachment_activity("text"));
    }
}
