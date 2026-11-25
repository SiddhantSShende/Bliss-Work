//! Public call routes (`api/calls.go`, `api/calls_actions.go`): channel/direct call creation, adding a participant, start (lobby),
//! screen share, leave, decline and end. Reads are in `api.rs`. Meetings, series, invites, join-by-link, token, telemetry,
//! transcript, chat/notes and recordings are NOT here (see the migration doc).
//!
//! `POST /calls/direct` with `peerIds` starts an ad-hoc CONFERENCE call (`startConferenceCall`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::Request;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::api::{context, run};
use crate::apierror::{ApiError, StoreError, map_store_error};
use crate::app::AppState;
use crate::events::{
    TYPE_CALL_DECLINED, TYPE_CALL_PARTICIPANT_ADDED, TYPE_CALL_RING, TYPE_CALL_SCHEDULED,
    TYPE_CALL_SHARE_STARTED, TYPE_CALL_SHARE_STOPPED, TYPE_CALL_STARTED,
};
use crate::gojson::{decode_struct, empty_response, json_response, null_as_default};
use crate::http::valid_uuid;
use crate::meeting_limits::apply_meeting_limit;
use crate::slog;
use crate::store::calls::CallDto;

pub const MAX_CALL_TITLE_BYTES: usize = 200;
pub const DEFAULT_CALL_MINUTES: i64 = 60;
pub const MAX_CALL_MINUTES: i64 = 12 * 60;
const BAD_SCHEDULE_MSG: &str = "media must be audio or video, scheduledAt must be RFC3339 and not in the past, durationMinutes must be between 0 and 720";

/// `truncateTitle`: at most 200 bytes, cut on a rune boundary.
pub fn truncate_title(title: &str) -> String {
    if title.len() <= MAX_CALL_TITLE_BYTES {
        return title.to_owned();
    }
    let mut cut = MAX_CALL_TITLE_BYTES;
    while cut > 0 && !title.is_char_boundary(cut) {
        cut -= 1;
    }
    title[..cut].to_owned()
}

/// The validated output of `parseSchedule`; `scheduled_at` is RFC 3339 text for PostgreSQL to cast.
#[derive(Debug, Clone)]
pub struct Schedule {
    pub scheduled_at: Option<String>,
    pub minutes: i32,
    pub title: String,
    pub media: String,
}

/// `parseSchedule`: `None` is the shared `badScheduleMsg` 400.
pub async fn parse_schedule(
    state: &AppState,
    title: &str,
    media: &str,
    scheduled_at: &str,
    duration_minutes: Option<i64>,
) -> Result<Option<Schedule>, StoreError> {
    let media = media.trim().to_lowercase();
    let media = if media.is_empty() {
        "video".to_owned()
    } else {
        media
    };
    if media != "audio" && media != "video" {
        return Ok(None);
    }
    if duration_minutes.is_some_and(|m| !(0..=MAX_CALL_MINUTES).contains(&m)) {
        return Ok(None);
    }
    let title = truncate_title(title.trim());
    let trimmed = scheduled_at.trim();
    let at = if trimmed.is_empty() {
        None
    } else {
        let Some(text) = crate::store::inbox::rfc3339_or_none(trimmed) else {
            return Ok(None);
        };
        if !state.store.schedule_is_current(&text).await? {
            return Ok(None);
        }
        Some(text)
    };
    let minutes = match duration_minutes {
        Some(m) => m,
        None if at.is_none() => 0,
        None => DEFAULT_CALL_MINUTES,
    };
    Ok(Some(Schedule {
        scheduled_at: at,
        minutes: minutes as i32,
        title,
        media,
    }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ScheduleCallRequest {
    #[serde(deserialize_with = "null_as_default")]
    title: String,
    #[serde(deserialize_with = "null_as_default")]
    media: String,
    #[serde(rename = "scheduledAt", deserialize_with = "null_as_default")]
    scheduled_at: String,
    #[serde(rename = "durationMinutes")]
    duration_minutes: Option<i64>,
}
const SCHEDULE_FIELDS: [&str; 5] = [
    "title",
    "media",
    "scheduledAt",
    "durationMinutes",
    "inviteeIds",
];

/// `POST /channels/{id}/calls` (`scheduleChannelCall`).
pub async fn schedule_channel_call(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let channel = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid channel id"))?;
        let req: ScheduleCallRequest = decode_struct(&ctx.body, &SCHEDULE_FIELDS)
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let schedule = parse_schedule(
            &state,
            &req.title,
            &req.media,
            &req.scheduled_at,
            req.duration_minutes,
        )
        .await
        .map_err(|e| map_store_error(&e))?
        .ok_or_else(|| ApiError::bad_request(BAD_SCHEDULE_MSG))?;
        let schedule =
            apply_meeting_limit(&state, &ctx.org, req.duration_minutes, schedule).await?;
        let call = state
            .store
            .schedule_channel_call(
                ctx.org,
                ctx.user,
                channel,
                &schedule.title,
                &schedule.media,
                schedule.scheduled_at.as_deref(),
                schedule.minutes,
            )
            .await
            .map_err(|e| map_store_error(&e))?;
        state
            .store
            .notify_call(&call, TYPE_CALL_SCHEDULED, &ctx.user.to_string())
            .await;
        Ok(json_response(201, &call))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DirectCallRequest {
    #[serde(rename = "peerId", deserialize_with = "null_as_default")]
    peer_id: String,
    #[serde(rename = "peerIds", deserialize_with = "crate::gojson::null_as_empty")]
    peer_ids: Vec<String>,
    #[serde(deserialize_with = "null_as_default")]
    media: String,
    #[serde(deserialize_with = "null_as_default")]
    title: String,
    #[serde(rename = "scheduledAt", deserialize_with = "null_as_default")]
    scheduled_at: String,
    #[serde(rename = "durationMinutes")]
    duration_minutes: Option<i64>,
}

/// `POST /calls/direct` (`startDirectCall`): a 1:1 call (immediate = rings the peer for 30 s; scheduled = `call.scheduled`).
pub async fn start_direct_call(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: DirectCallRequest = decode_struct(
            &ctx.body,
            &[
                "peerId",
                "peerIds",
                "media",
                "title",
                "scheduledAt",
                "durationMinutes",
            ],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        if !req.peer_ids.is_empty() {
            return start_conference_call(&state, &ctx, &req).await;
        }
        let peer =
            valid_uuid(&req.peer_id).ok_or_else(|| ApiError::bad_request("invalid peerId"))?;
        let schedule = parse_schedule(
            &state,
            &req.title,
            &req.media,
            &req.scheduled_at,
            req.duration_minutes,
        )
        .await
        .map_err(|e| map_store_error(&e))?
        .ok_or_else(|| ApiError::bad_request(BAD_SCHEDULE_MSG))?;
        // A plain ring (no schedule, no duration) is a one-to-one chat call, not a meeting, and is left uncapped; a scheduled or
        // explicitly timed one is.
        let schedule = if schedule.scheduled_at.is_some() || req.duration_minutes.is_some() {
            apply_meeting_limit(&state, &ctx.org, req.duration_minutes, schedule).await?
        } else {
            schedule
        };
        let call = state
            .store
            .create_direct_call(
                ctx.org,
                ctx.user,
                peer,
                &schedule.title,
                &schedule.media,
                schedule.scheduled_at.as_deref(),
                schedule.minutes,
            )
            .await
            .map_err(|e| map_store_error(&e))?;
        if schedule.scheduled_at.is_some() {
            state
                .store
                .notify_call(&call, TYPE_CALL_SCHEDULED, &ctx.user.to_string())
                .await;
        } else {
            state
                .store
                .ring_users(&call, &[peer], TYPE_CALL_RING, &ctx.user.to_string())
                .await;
        }
        Ok(json_response(201, &call))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddParticipantRequest {
    #[serde(rename = "userId", deserialize_with = "null_as_default")]
    user_id: String,
}

/// `POST /calls/{id}/participants` (`addCallParticipant`).
pub async fn add_call_participant(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let req: AddParticipantRequest = decode_struct(&ctx.body, &["userId"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let invitee =
            valid_uuid(&req.user_id).ok_or_else(|| ApiError::bad_request("invalid userId"))?;
        state
            .store
            .add_participant(ctx.org, ctx.user, call, invitee)
            .await
            .map_err(|e| map_store_error(&e))?;
        let dto = state
            .store
            .get_call(ctx.org, ctx.user, call)
            .await
            .map_err(|e| map_store_error(&e))?;
        let actor = ctx.user.to_string();
        state
            .store
            .ring_users(&dto, &[invitee], TYPE_CALL_RING, &actor)
            .await;
        state
            .store
            .notify_call(&dto, TYPE_CALL_PARTICIPANT_ADDED, &actor)
            .await;
        Ok(json_response(200, &dto))
    })
    .await
}

/// `POST /calls/{id}/start` (`startCall`).
pub async fn start_call(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let (dto, admitted, rung) = state
            .store
            .start_call(ctx.org, ctx.user, call, &ctx.roles)
            .await
            .map_err(|e| map_store_error(&e))?;
        let actor = ctx.user.to_string();
        state
            .store
            .notify_call(&dto, TYPE_CALL_STARTED, &actor)
            .await;
        state
            .store
            .ring_users(&dto, &rung, TYPE_CALL_RING, &actor)
            .await;
        slog::info(
            "call started",
            &[
                ("call", serde_json::json!(id)),
                ("by", serde_json::json!(actor)),
                ("admitted", serde_json::json!(admitted.len())),
            ],
        );
        Ok(json_response(200, &dto))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ShareRequest {
    #[serde(deserialize_with = "null_as_default")]
    source: String,
}

/// `POST /calls/{id}/share` (`startScreenShare`).
pub async fn start_screen_share(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let req: ShareRequest = decode_struct(&ctx.body, &["source"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let share = state
            .store
            .start_screen_share(ctx.org, ctx.user, call, &req.source)
            .await
            .map_err(|e| map_store_error(&e))?;
        state
            .store
            .notify_share(
                call,
                TYPE_CALL_SHARE_STARTED,
                &ctx.user.to_string(),
                &share.source,
            )
            .await;
        Ok(json_response(201, &share))
    })
    .await
}

/// `POST /calls/{id}/share/stop` (`stopScreenShare`).
pub async fn stop_screen_share(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        if state
            .store
            .stop_screen_share(ctx.org, ctx.user, call)
            .await
            .map_err(|e| map_store_error(&e))?
        {
            state
                .store
                .notify_share(call, TYPE_CALL_SHARE_STOPPED, &ctx.user.to_string(), "")
                .await;
        }
        Ok(empty_response(204))
    })
    .await
}

/// `endedCallSideEffects` (shared with the sweepers).
pub async fn ended_call_side_effects(state: &AppState, call: &CallDto, actor: &str) {
    crate::calls_sweeper::ended_effects(&state.store, state.livekit.as_ref(), call, actor).await;
}

/// `POST /calls/{id}/leave` (`leaveCall`).
pub async fn leave_call(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let (recorded, was_sharing, ended) = state
            .store
            .leave_call(ctx.org, ctx.user, call)
            .await
            .map_err(|e| map_store_error(&e))?;
        let actor = ctx.user.to_string();
        if let Some(ended) = ended {
            ended_call_side_effects(&state, &ended, &actor).await;
            slog::info(
                "call ended by host leaving",
                &[
                    ("call", serde_json::json!(id)),
                    ("by", serde_json::json!(actor)),
                ],
            );
            return Ok(empty_response(204));
        }
        if was_sharing {
            state
                .store
                .notify_share(call, TYPE_CALL_SHARE_STOPPED, &actor, "")
                .await;
        }
        if recorded {
            state.store.notify_participant_left(call, ctx.user).await;
        }
        Ok(empty_response(204))
    })
    .await
}

/// `POST /calls/{id}/decline` (`declineCall`).
pub async fn decline_call(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let (inviter, ended) = state
            .store
            .decline_call(ctx.org, ctx.user, call)
            .await
            .map_err(|e| map_store_error(&e))?;
        let actor = ctx.user.to_string();
        if let Some(inviter) = inviter {
            let notify = match &ended {
                Some(dto) => Some(dto.clone()),
                None => match state.store.call_for_notify(call).await {
                    Ok(dto) => Some(dto),
                    Err(error) => {
                        slog::warn(
                            "decline notify failed",
                            &[
                                ("call", serde_json::json!(id)),
                                ("err", serde_json::json!(error.to_string())),
                            ],
                        );
                        None
                    }
                },
            };
            if let Some(dto) = notify {
                state
                    .store
                    .ring_users(&dto, &[inviter], TYPE_CALL_DECLINED, &actor)
                    .await;
            }
        }
        if let Some(ended) = ended {
            ended_call_side_effects(&state, &ended, &actor).await;
            slog::info(
                "call ended by a decline",
                &[
                    ("call", serde_json::json!(id)),
                    ("by", serde_json::json!(actor)),
                ],
            );
        }
        Ok(empty_response(204))
    })
    .await
}

/// `POST /calls/{id}/end` (`endCall`).
pub async fn end_call(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        if let Some(ended) = state
            .store
            .end_call(ctx.org, ctx.user, call)
            .await
            .map_err(|e| map_store_error(&e))?
        {
            ended_call_side_effects(&state, &ended, &ctx.user.to_string()).await;
        }
        Ok(empty_response(204))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_cut_on_a_rune_boundary() {
        assert_eq!(truncate_title("short"), "short");
        let long = "é".repeat(150); // 300 bytes
        let cut = truncate_title(&long);
        assert!(cut.len() <= 200 && cut.chars().all(|c| c == 'é'));
        assert_eq!(cut.len(), 200);
    }
}

// ───────────────────────────── slice (d): room token, telemetry, SFU webhook ─────────────────────────────

/// `2006-01-02T15:04:05.000Z` of a Unix second (UTC, no date-time crate: civil-from-days).
pub fn format_unix_z(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[derive(serde::Serialize)]
struct CallTokenResponse {
    state: &'static str,
    url: String,
    token: String,
    room: String,
    identity: String,
    #[serde(rename = "expiresAt")]
    expires_at: String,
    role: String,
}

#[derive(serde::Serialize)]
struct CallWaitingResponse {
    state: &'static str,
    #[serde(rename = "callId")]
    call_id: String,
    status: String,
    #[serde(rename = "canStart")]
    can_start: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CallTokenRequest {
    #[serde(deserialize_with = "null_as_default")]
    mode: String,
}

/// `callFailReason`.
fn call_fail_reason(error: &StoreError) -> &'static str {
    match error {
        StoreError::Forbidden => "permission_denied",
        StoreError::Call(
            crate::apierror::CallFailure::Ended
            | crate::apierror::CallFailure::NotStarted
            | crate::apierror::CallFailure::SessionActive,
        ) => "call_unavailable",
        _ => "server_error",
    }
}

fn not_configured() -> ApiError {
    ApiError::with_code(
        503,
        "service_unavailable",
        "calling is not configured on this deployment",
    )
}

/// `POST /calls/{id}/token` (`callToken`): `mode` JOIN (default) | SWITCH (take over from another device) | REFRESH | CHECK (authorise only).
/// A SCHEDULED call answers `202 {"state":"WAITING",...}` (lobby); otherwise `200` with the SFU endpoint and an HS256 room token.
pub async fn call_token(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: CallTokenRequest = if ctx.body.iter().all(u8::is_ascii_whitespace) {
            CallTokenRequest::default()
        } else {
            decode_struct(&ctx.body, &["mode"]).map_err(|_| ApiError::bad_request("invalid body"))?
        };
        if !["", "JOIN", "SWITCH", "REFRESH", "CHECK"].contains(&req.mode.as_str()) {
            return Err(ApiError::bad_request("invalid join mode"));
        }
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let Some(livekit) = state.livekit.as_ref() else { return Err(not_configured()) };
        let access = match state.store.authorize_call_access(ctx.org, ctx.user, call, &ctx.roles).await {
            Ok(access) => access,
            Err(error) => {
                metrics::counter!("messaging_call_attempt_total", "call_type" => "unknown").increment(1);
                metrics::counter!("messaging_call_failed_total", "call_type" => "unknown", "reason" => call_fail_reason(&error)).increment(1);
                return Err(map_store_error(&error));
            }
        };
        if req.mode == "CHECK" {
            return Ok(empty_response(204));
        }
        let user_text = ctx.user.to_string();
        if access.waiting {
            if access.newly_waiting {
                state.store.notify_starters(call, ctx.user).await;
            }
            slog::info("call token request", &[("call", json!(id)), ("user", json!(user_text)), ("state", json!("WAITING"))]);
            return Ok(json_response(
                202,
                &CallWaitingResponse { state: "WAITING", call_id: id.clone(), status: access.status.clone(), can_start: access.can_start },
            ));
        }
        let call_type = crate::store::calls::call_type_for(&access.kind);
        let name = if access.display_name.is_empty() { ctx.username.clone() } else { access.display_name.clone() };
        let grant = crate::livekit::Grant {
            room: access.call_id.to_string(),
            identity: user_text.clone(),
            name,
            can_publish: true,
            can_share_screen: true,
            room_admin: access.role == crate::store::calls::ROLE_HOST,
        };
        let (token, exp) = match livekit.mint(&grant, crate::media_api::now_unix()) {
            Ok(minted) => minted,
            Err(error) => {
                metrics::counter!("messaging_call_attempt_total", "call_type" => call_type).increment(1);
                metrics::counter!("messaging_call_failed_total", "call_type" => call_type, "reason" => "livekit_connection_failure").increment(1);
                slog::error("livekit mint failed", &[("err", json!(error))]);
                return Err(ApiError::internal());
            }
        };
        let marked = if req.mode == "REFRESH" {
            state.store.mark_joined(ctx.org, ctx.user, call).await
        } else {
            state.store.claim_call_session(ctx.org, ctx.user, call, req.mode == "SWITCH").await
        };
        metrics::counter!("messaging_call_attempt_total", "call_type" => call_type).increment(1);
        if let Err(error) = marked {
            metrics::counter!("messaging_call_failed_total", "call_type" => call_type, "reason" => call_fail_reason(&error)).increment(1);
            return Err(map_store_error(&error));
        }
        slog::info("call token request", &[("call", json!(id)), ("user", json!(user_text)), ("state", json!("JOINED"))]);
        Ok(json_response(
            200,
            &CallTokenResponse {
                state: "JOINED",
                url: livekit.url().to_owned(),
                token,
                room: access.call_id.to_string(),
                identity: user_text,
                expires_at: format_unix_z(exp),
                role: access.role,
            },
        ))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TelemetryRequest {
    #[serde(deserialize_with = "null_as_default")]
    event: String,
    #[serde(deserialize_with = "null_as_default")]
    reason: String,
    #[serde(rename = "setupMs")]
    setup_ms: Option<i64>,
}

const MAX_CALL_SETUP_MS: i64 = 5 * 60 * 1000;

/// `POST /calls/{id}/telemetry` (`callTelemetry`): client-reported reconnects and setup time, as metrics only.
pub async fn call_telemetry(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let req: TelemetryRequest = decode_struct(&ctx.body, &["event", "reason", "setupMs"]).map_err(|_| ApiError::bad_request("invalid body"))?;
        let dto = state.store.get_call(ctx.org, ctx.user, call).await.map_err(|e| map_store_error(&e))?;
        let call_type = crate::store::calls::call_type_for(&dto.kind);
        match req.event.as_str() {
            "reconnected" => {
                let reason = if req.reason.is_empty() { "media" } else { req.reason.as_str() };
                let reason: &'static str = match reason {
                    "media" => "media",
                    "token_refresh" => "token_refresh",
                    _ => return Err(ApiError::bad_request("unknown reconnect reason")),
                };
                metrics::counter!("messaging_call_reconnect_total", "call_type" => call_type, "reason" => reason).increment(1);
            }
            "setup_complete" => {
                let Some(ms) = req.setup_ms.filter(|ms| (0..=MAX_CALL_SETUP_MS).contains(ms)) else {
                    return Err(ApiError::bad_request("setupMs out of range"));
                };
                metrics::histogram!("messaging_call_setup_duration_seconds", "call_type" => call_type).record(ms as f64 / 1000.0);
            }
            _ => return Err(ApiError::bad_request("unknown event")),
        }
        Ok(empty_response(204))
    })
    .await
}

const ROOM_EVENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// `handleRoomEvent`: an SFU participant/room event becomes presence state, `call.participant_left` / `call.screenshare_stopped` /
/// `call.ended`. Failures are logged; the webhook still answers 200 (the SFU would otherwise retry a poisoned event).
async fn handle_room_event(state: &AppState, event: crate::livekit::RoomEvent) {
    let work = async {
        let Ok(call) = Uuid::parse_str(&event.room) else {
            slog::warn(
                "SFU event for a room that is not a call id",
                &[("room", json!(event.room))],
            );
            return;
        };
        match event.event.as_str() {
            crate::livekit::EVENT_PARTICIPANT_JOINED => {
                let Ok(user) = Uuid::parse_str(&event.identity) else {
                    return;
                };
                if let Err(error) = state
                    .store
                    .mark_joined_from_sfu(call, user, &event.sid)
                    .await
                {
                    slog::warn(
                        "could not record an SFU connection",
                        &[
                            ("call_id", json!(event.room)),
                            ("user_id", json!(event.identity)),
                            ("err", json!(error.to_string())),
                        ],
                    );
                }
            }
            crate::livekit::EVENT_PARTICIPANT_LEFT => {
                let Ok(user) = Uuid::parse_str(&event.identity) else {
                    return;
                };
                match state.store.mark_left_from_sfu(call, user, &event.sid).await {
                    Err(error) => slog::warn(
                        "could not record an SFU departure",
                        &[
                            ("call_id", json!(event.room)),
                            ("user_id", json!(event.identity)),
                            ("err", json!(error.to_string())),
                        ],
                    ),
                    Ok((false, _)) => {}
                    Ok((true, was_sharing)) => {
                        if was_sharing {
                            state
                                .store
                                .notify_share(call, TYPE_CALL_SHARE_STOPPED, &event.identity, "")
                                .await;
                        }
                        state.store.notify_participant_left(call, user).await;
                    }
                }
            }
            crate::livekit::EVENT_ROOM_FINISHED => {
                match state.store.end_call_from_sfu(call).await {
                    Err(error) => slog::warn(
                        "could not end a call whose room finished",
                        &[
                            ("call_id", json!(event.room)),
                            ("err", json!(error.to_string())),
                        ],
                    ),
                    Ok(None) => {} // already over: usually the room WE deleted on End
                    Ok(Some(ended)) => {
                        state
                            .store
                            .notify_call(&ended, crate::events::TYPE_CALL_ENDED, "")
                            .await;
                        slog::info(
                            "call ended: its room is empty",
                            &[("call_id", json!(event.room))],
                        );
                    }
                }
            }
            _ => {}
        }
    };
    let _ = tokio::time::timeout(ROOM_EVENT_TIMEOUT, work).await;
}

/// `POST /livekit/webhook` (`livekitWebhook`): authenticated by the SFU's signed JWT, never a user JWT. Without LiveKit configured the
/// recorder cannot verify anything either, so the answer is the same `401`; recording events are not handled (recordings are refused).
pub async fn livekit_webhook(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (headers, _, body) = crate::http::split(request).await;
    let auth = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let rejected =
        || ApiError::with_code(401, "forbidden", "invalid webhook signature").into_response();
    let Some(livekit) = state.livekit.as_ref() else {
        slog::warn(
            "livekit webhook rejected",
            &[
                ("err", json!("livekit: recording is not configured")),
                ("request_id", json!(crate::reqctx::current())),
            ],
        );
        return rejected();
    };
    match livekit.parse_room_webhook(auth, &body, crate::media_api::now_unix()) {
        Err(error) => {
            slog::warn(
                "livekit webhook rejected",
                &[
                    ("err", json!(error)),
                    ("request_id", json!(crate::reqctx::current())),
                ],
            );
            rejected()
        }
        Ok(event) => {
            if !event.event.is_empty() {
                handle_room_event(&state, event).await;
            }
            // Verified but nothing for the calls domain; egress/recording events are not enabled (RECORDINGS_ENABLED is refused).
            empty_response(200)
        }
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;

    #[test]
    fn unix_seconds_format_like_go() {
        assert_eq!(format_unix_z(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_unix_z(1_700_000_000), "2023-11-14T22:13:20.000Z");
        assert_eq!(format_unix_z(951_782_400), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn failure_reasons() {
        assert_eq!(
            call_fail_reason(&StoreError::Forbidden),
            "permission_denied"
        );
        assert_eq!(
            call_fail_reason(&StoreError::Call(crate::apierror::CallFailure::Ended)),
            "call_unavailable"
        );
        assert_eq!(
            call_fail_reason(&StoreError::Internal("x".into())),
            "server_error"
        );
    }
}

// ───────────────────────────── slice (e) part 1: chat and notes ─────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TranscriptEntryRequest {
    #[serde(deserialize_with = "null_as_default")]
    id: String,
    #[serde(deserialize_with = "null_as_default")]
    text: String,
    #[serde(deserialize_with = "null_as_default")]
    at: i64,
}

/// `POST /calls/{id}/chat` (`postCallChat`).
pub async fn post_call_chat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let req: TranscriptEntryRequest = decode_struct(&ctx.body, &["id", "text", "at"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let entry = state
            .store
            .append_call_chat(ctx.org, ctx.user, call, &req.id, &req.text, req.at)
            .await
            .map_err(|e| map_store_error(&e))?;
        Ok(json_response(201, &entry))
    })
    .await
}

/// `GET /calls/{id}/chat?cursor=&limit=` (`listCallChat`).
pub async fn list_call_chat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let limit = crate::http::limit_param(&ctx.query, 100, 200);
        let page = state
            .store
            .list_call_chat(
                ctx.org,
                ctx.user,
                call,
                crate::http::query_get(&ctx.query, "cursor"),
                limit,
            )
            .await
            .map_err(|e| map_store_error(&e))?;
        Ok(json_response(200, &page))
    })
    .await
}

/// `POST /calls/{id}/notes` (`postCallNote`).
pub async fn post_call_note(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let req: TranscriptEntryRequest = decode_struct(&ctx.body, &["id", "text", "at"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let entry = state
            .store
            .append_call_note(ctx.org, ctx.user, call, &req.id, &req.text, req.at)
            .await
            .map_err(|e| map_store_error(&e))?;
        Ok(json_response(201, &entry))
    })
    .await
}

/// `GET /calls/{id}/notes?cursor=&limit=` (`listCallNotes`).
pub async fn list_call_notes(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let limit = crate::http::limit_param(&ctx.query, 100, 200);
        let page = state
            .store
            .list_call_notes(
                ctx.org,
                ctx.user,
                call,
                crate::http::query_get(&ctx.query, "cursor"),
                limit,
            )
            .await
            .map_err(|e| map_store_error(&e))?;
        Ok(json_response(200, &page))
    })
    .await
}

// ───────────────────────────── conference, invites, meetings, series ─────────────────────────────

/// `startConferenceCall`: `peerIds` (two or more people) and nothing else.
async fn start_conference_call(
    state: &AppState,
    ctx: &crate::api::Ctx,
    req: &DirectCallRequest,
) -> Result<Response, ApiError> {
    if req.peer_ids.len() < 2
        || !req.peer_id.is_empty()
        || !req.scheduled_at.is_empty()
        || !req.title.is_empty()
        || req.duration_minutes.is_some()
    {
        return Err(ApiError::bad_request(
            "peerIds starts a conference of two or more people, and nothing else",
        ));
    }
    if req.peer_ids.len() as i64 + 1 > crate::store::calls_write::MAX_ADHOC_CALL_PARTICIPANTS {
        return Err(ApiError::with_code(
            409,
            "conflict",
            "too many people for one call",
        ));
    }
    let mut peers = Vec::with_capacity(req.peer_ids.len());
    let mut seen = std::collections::HashSet::new();
    for raw in &req.peer_ids {
        let id = valid_uuid(raw).ok_or_else(|| ApiError::bad_request("invalid peerIds"))?;
        if !seen.insert(id) {
            return Err(ApiError::bad_request("duplicate peerIds"));
        }
        peers.push(id);
    }
    let media = req.media.trim().to_lowercase();
    let media = if media.is_empty() {
        "video".to_owned()
    } else {
        media
    };
    if media != "audio" && media != "video" {
        return Err(ApiError::bad_request(BAD_SCHEDULE_MSG));
    }
    let call = state
        .store
        .create_conference_call(ctx.org, ctx.user, &peers, "", &media)
        .await
        .map_err(|e| map_store_error(&e))?;
    state
        .store
        .ring_users(&call, &peers, TYPE_CALL_RING, &ctx.user.to_string())
        .await;
    Ok(json_response(201, &call))
}

pub const MAX_INVITE_TTL_SECONDS: i64 = 7 * 24 * 3600;
pub const DEFAULT_INVITE_TTL_SECONDS: i64 = 24 * 3600;
pub const MAX_MEETING_INVITEES: usize = 200;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CreateInviteRequest {
    #[serde(rename = "ttlSeconds", deserialize_with = "null_as_default")]
    ttl_seconds: i64,
    #[serde(rename = "maxUses")]
    max_uses: Option<i64>,
}

/// `POST /calls/{id}/invites` (`createCallInvite`).
pub async fn create_call_invite(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let call = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid call id"))?;
        let req: CreateInviteRequest = decode_struct(&ctx.body, &["ttlSeconds", "maxUses"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let ttl = if req.ttl_seconds > 0 {
            req.ttl_seconds.min(MAX_INVITE_TTL_SECONDS)
        } else {
            DEFAULT_INVITE_TTL_SECONDS
        };
        if req.max_uses.is_some_and(|max| max <= 0) {
            return Err(ApiError::bad_request("maxUses must be positive when set"));
        }
        let max_uses = req.max_uses.map(|max| max.min(i64::from(i32::MAX)) as i32);
        let invite = state
            .store
            .create_invite(ctx.org, ctx.user, call, ttl, max_uses)
            .await
            .map_err(|e| map_store_error(&e))?;
        Ok(json_response(201, &invite))
    })
    .await
}

/// `DELETE /calls/{id}/invites/{inviteId}` (`revokeCallInvite`).
pub async fn revoke_call_invite(
    State(state): State<AppState>,
    Path((id, invite_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let (Some(call), Some(invite)) = (valid_uuid(&id), valid_uuid(&invite_id)) else {
            return Err(ApiError::bad_request("invalid id"));
        };
        state
            .store
            .revoke_invite(ctx.org, ctx.user, call, invite)
            .await
            .map_err(|e| map_store_error(&e))?;
        Ok(empty_response(204))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct JoinByTokenRequest {
    #[serde(deserialize_with = "null_as_default")]
    token: String,
}

/// `POST /calls/join` (`joinCallByToken`): redeem an invite link; the joiner may belong to another organization.
pub async fn join_call_by_token(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: JoinByTokenRequest = decode_struct(&ctx.body, &["token"])
            .map_err(|_| ApiError::bad_request("invalid body"))?;
        let token = req.token.trim();
        if token.is_empty() || token.len() > 128 {
            return Err(map_store_error(&StoreError::Call(
                crate::apierror::CallFailure::InviteInvalid,
            )));
        }
        let call = state
            .store
            .redeem_invite(ctx.org, ctx.user, token)
            .await
            .map_err(|e| map_store_error(&e))?;
        state
            .store
            .notify_call(&call, TYPE_CALL_PARTICIPANT_ADDED, &ctx.user.to_string())
            .await;
        Ok(json_response(200, &call))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RecurrenceRequest {
    #[serde(deserialize_with = "null_as_default")]
    frequency: String,
    #[serde(deserialize_with = "null_as_default")]
    interval: i64,
    #[serde(deserialize_with = "crate::gojson::null_as_empty")]
    weekdays: Vec<i64>,
    #[serde(rename = "endCondition", deserialize_with = "null_as_default")]
    end_condition: String,
    #[serde(rename = "endDate", deserialize_with = "null_as_default")]
    end_date: String,
    #[serde(rename = "occurrenceCount", deserialize_with = "null_as_default")]
    occurrence_count: i64,
    #[serde(rename = "timeZone", deserialize_with = "null_as_default")]
    time_zone: String,
}

impl RecurrenceRequest {
    fn input(self) -> crate::store::calls_meetings::RecurrenceInput {
        crate::store::calls_meetings::RecurrenceInput {
            rule: crate::recurrence::Rule {
                frequency: self.frequency,
                interval: self.interval,
                weekdays: self.weekdays,
                end_condition: self.end_condition,
                end_date: self.end_date,
                occurrence_count: self.occurrence_count,
            },
            time_zone: self.time_zone,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ScheduleMeetingRequest {
    #[serde(deserialize_with = "null_as_default")]
    title: String,
    #[serde(deserialize_with = "null_as_default")]
    media: String,
    #[serde(rename = "scheduledAt", deserialize_with = "null_as_default")]
    scheduled_at: String,
    #[serde(rename = "durationMinutes")]
    duration_minutes: Option<i64>,
    #[serde(
        rename = "inviteeIds",
        deserialize_with = "crate::gojson::null_as_empty"
    )]
    invitee_ids: Vec<String>,
    #[serde(
        rename = "channelIds",
        deserialize_with = "crate::gojson::null_as_empty"
    )]
    channel_ids: Vec<String>,
    recurrence: Option<serde_json::Value>,
}

/// `parseIDList`: canonical UUIDs, no duplicates, at most `max`.
fn parse_id_list(ids: &[String], max: usize, what: &str) -> Result<Vec<Uuid>, ApiError> {
    if ids.len() > max {
        return Err(ApiError::bad_request(format!("too many {what}s")));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(ids.len());
    for raw in ids {
        let id =
            valid_uuid(raw).ok_or_else(|| ApiError::bad_request(format!("invalid {what} id")))?;
        if !seen.insert(id) {
            return Err(ApiError::bad_request(format!("duplicate {what}")));
        }
        out.push(id);
    }
    Ok(out)
}

/// `POST /meetings` (`scheduleMeeting`): a meeting, optionally recurring (recurrence needs the time-zone resolver: `501` until the owner decides).
pub async fn schedule_meeting(State(state): State<AppState>, request: Request<Body>) -> Response {
    run(async {
        let ctx = context(request).await?;
        let req: ScheduleMeetingRequest = decode_struct(
            &ctx.body,
            &[
                "title",
                "media",
                "scheduledAt",
                "durationMinutes",
                "inviteeIds",
                "channelIds",
                "recurrence",
            ],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        let schedule = parse_schedule(
            &state,
            &req.title,
            &req.media,
            &req.scheduled_at,
            req.duration_minutes,
        )
        .await
        .map_err(|e| map_store_error(&e))?
        .ok_or_else(|| ApiError::bad_request(BAD_SCHEDULE_MSG))?;
        let schedule =
            apply_meeting_limit(&state, &ctx.org, req.duration_minutes, schedule).await?;
        let invitees = parse_id_list(&req.invitee_ids, MAX_MEETING_INVITEES, "invitee")?;
        let channels = parse_id_list(
            &req.channel_ids,
            crate::store::calls_meetings::MAX_MEETING_CHANNELS,
            "channel",
        )?;
        let recurrence = match req.recurrence {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => {
                let bytes = serde_json::to_vec(&value)
                    .map_err(|_| ApiError::bad_request("invalid body"))?;
                let parsed: RecurrenceRequest = decode_struct(
                    &bytes,
                    &[
                        "frequency",
                        "interval",
                        "weekdays",
                        "endCondition",
                        "endDate",
                        "occurrenceCount",
                        "timeZone",
                    ],
                )
                .map_err(|_| ApiError::bad_request("invalid body"))?;
                let Some(start) = schedule.scheduled_at.as_deref() else {
                    return Err(ApiError::bad_request(
                        "a repeating meeting needs a start time",
                    ));
                };
                let input = parsed.input();
                let start_micros = state
                    .store
                    .instant_micros(start)
                    .await
                    .map_err(|e| map_store_error(&e))?;
                // `recurrence.New`: the same validation (and messages) the store repeats.
                if let Err(error) = crate::recurrence::Schedule::new(
                    state.store.zones.as_ref(),
                    input.rule.clone(),
                    start_micros,
                    &input.time_zone,
                ) {
                    return Err(match error {
                        crate::recurrence::RecurrenceError::Invalid(_) => {
                            ApiError::bad_request(error.to_string())
                        }
                        crate::recurrence::RecurrenceError::Zone(_) => map_store_error(
                            &crate::store::calls_meetings::recurrence_failure(error),
                        ),
                    });
                }
                Some(input)
            }
        };
        let call = state
            .store
            .schedule_meeting(
                ctx.org,
                ctx.user,
                &schedule.title,
                &schedule.media,
                schedule.scheduled_at.as_deref(),
                schedule.minutes,
                &invitees,
                &channels,
                recurrence.as_ref(),
            )
            .await
            .map_err(|e| map_store_error(&e))?;
        state
            .store
            .notify_call(&call, TYPE_CALL_SCHEDULED, &ctx.user.to_string())
            .await;
        Ok(json_response(201, &call))
    })
    .await
}

/// `GET /meeting-series/{id}` (`getMeetingSeries`).
pub async fn get_meeting_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let series = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid series id"))?;
        let dto = state
            .store
            .get_series(ctx.org, ctx.user, series)
            .await
            .map_err(|e| map_store_error(&e))?;
        Ok(json_response(200, &dto))
    })
    .await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct UpdateSeriesRequest {
    title: Option<String>,
    #[serde(rename = "inviteeIds")]
    invitee_ids: Option<Vec<String>>,
    #[serde(rename = "channelIds")]
    channel_ids: Option<Vec<String>>,
    recurrence: Option<serde_json::Value>,
}

/// `PATCH /meeting-series/{id}` (`updateMeetingSeries`): edit title, invitees, channels or the rule; the upcoming occurrences are re-planned.
/// Needs the time-zone resolver (501 until D-T1 is decided); the validation before the store call does not.
pub async fn update_meeting_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let series = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid series id"))?;
        let req: UpdateSeriesRequest = decode_struct(
            &ctx.body,
            &["title", "inviteeIds", "channelIds", "recurrence"],
        )
        .map_err(|_| ApiError::bad_request("invalid body"))?;
        // `seriesPatch`
        let recurrence_present = matches!(&req.recurrence, Some(value) if !value.is_null());
        if req.title.is_none()
            && req.invitee_ids.is_none()
            && req.channel_ids.is_none()
            && !recurrence_present
        {
            return Err(ApiError::bad_request("nothing to change"));
        }
        let mut patch = crate::store::calls_meetings::SeriesPatch::default();
        if let Some(title) = &req.title {
            patch.title = Some(truncate_title(title.trim()));
        }
        if let Some(ids) = &req.invitee_ids {
            patch.invitees = Some(parse_id_list(ids, MAX_MEETING_INVITEES, "invitee")?);
        }
        if let Some(ids) = &req.channel_ids {
            patch.channels = Some(parse_id_list(
                ids,
                crate::store::calls_meetings::MAX_MEETING_CHANNELS,
                "channel",
            )?);
        }
        if let Some(value) = req.recurrence.filter(|value| !value.is_null()) {
            let bytes =
                serde_json::to_vec(&value).map_err(|_| ApiError::bad_request("invalid body"))?;
            let parsed: RecurrenceRequest = decode_struct(
                &bytes,
                &[
                    "frequency",
                    "interval",
                    "weekdays",
                    "endCondition",
                    "endDate",
                    "occurrenceCount",
                    "timeZone",
                ],
            )
            .map_err(|_| ApiError::bad_request("invalid body"))?;
            patch.recurrence = Some(parsed.input());
        }
        let change = state
            .store
            .update_series(ctx.org, ctx.user, series, &patch)
            .await
            .map_err(|e| map_store_error(&e))?;
        let actor = ctx.user.to_string();
        if let Some(call) = &change.call {
            match &change.recipients {
                Some(recipients) if !recipients.is_empty() => {
                    state
                        .store
                        .ring_users(call, recipients, TYPE_CALL_SCHEDULED, &actor)
                        .await
                }
                _ => {
                    let notice = crate::store::calls_write::CallNotice {
                        kind_type: TYPE_CALL_SCHEDULED,
                        actor_id: actor.clone(),
                        change: "updated".to_owned(),
                        ..Default::default()
                    };
                    if let Err(error) = state.store.emit_call_lifecycle(call, &notice).await {
                        slog::warn(
                            "call notify failed",
                            &[
                                ("call", json!(call.id)),
                                ("type", json!(TYPE_CALL_SCHEDULED)),
                                ("err", json!(error.to_string())),
                            ],
                        );
                    }
                }
            }
        }
        Ok(json_response(200, &change.series))
    })
    .await
}

/// `DELETE /meeting-series/{id}` (`cancelMeetingSeries`).
pub async fn cancel_meeting_series(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    run(async {
        let ctx = context(request).await?;
        let series = valid_uuid(&id).ok_or_else(|| ApiError::bad_request("invalid series id"))?;
        let change = state
            .store
            .cancel_series(ctx.org, ctx.user, series)
            .await
            .map_err(|e| map_store_error(&e))?;
        if let (Some(call), Some(recipients)) = (&change.call, &change.recipients) {
            state
                .store
                .ring_users(
                    call,
                    recipients,
                    crate::events::TYPE_CALL_ENDED,
                    &ctx.user.to_string(),
                )
                .await;
        }
        Ok(empty_response(204))
    })
    .await
}
