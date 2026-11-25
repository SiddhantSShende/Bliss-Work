//! Application state, the authenticator and guard construction, health/readiness/metrics handlers and the router
//! (`internal/api/api.go` `Router`).
//!
//! Layer order, outermost first (axum applies the LAST `.layer` outermost):
//! `bliss_http_metrics::go::instrument` (so the 401/429 of the middleware below are counted; `/metrics` is never
//! counted) -> `middleware::request_context` (request id, CORS, security headers) -> per group:
//! * `/api/v1`: per-IP limiter -> JWT verifier (`auth::middleware`, BW2-03 boundary) -> per-user limiter -> handler;
//! * `/internal/*`: per-IP budget `internal` 6000/min -> handler (`X-Internal-Token` checked in the handler).
//!
//! Unknown path -> `404 page not found` and wrong method -> empty `405`, both PLAIN as Go's chi answers them (not JSON).
//!
//! NOT mounted (REMAINING): the signed `/recordings` group and the recording routes (refused at boot, see the migration doc). External mail
//! (`/mail/unified`, `/mail/ext/*`, `/ext-mail/oauth/callback/*`) is never mounted: the feature is off in Go unless `EXTMAIL_ENABLED`, and the
//! Rust service refuses to start with it on, so those paths answer exactly what the Go service answers while it is off (`/mail/unified` is
//! read as a mail id by `GET /mail/{id}`; the rest is the plain 404). The signed `/media/{id}` and `/media/{id}/preview` group IS mounted. The Idempotency middleware wraps `/messages/{id}/dismiss|hide`, `DELETE /messages/{id}` and the channel twins `/channel-messages/{id}/hide` and `DELETE /channel-messages/{id}`
//! (the other gated routes, `/threads/*`, inbox items, mail send, are not ported yet).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, GuardOptions};
use bliss_redis::Redis;
use metrics_exporter_prometheus::PrometheusHandle;
use serde_json::json;

use crate::apierror::ApiError;
use crate::auth::{self, AuthFlow};
use crate::config::Config;
use crate::gojson::{http_error, json_response};
use crate::middleware::{
    CorsConfig, DEFAULT_LIMITS, INTERNAL_PER_MINUTE, IdempotencyState, LimitKind, LimitState,
    Limiter, idempotency, rate_limit, request_context,
};
use crate::store::Store;
use crate::{api, internal, media_api};

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub internal_token: Arc<str>,
    pub image_tag: Arc<str>,
    /// `MEDIA_ROOT` (fs blob backend): channel delete unlinks unreferenced blobs.
    pub media_root: Arc<str>,
    /// `MEDIA_UPLOAD_TTL_SECONDS`: how long a saved draft keeps its uncommitted attachments alive.
    pub upload_ttl_seconds: f64,
    pub media_max_bytes: i64,
    pub media_org_daily_bytes: i64,
    pub media_url_ttl_seconds: i64,
    pub blobs: crate::media::BlobStore,
    pub signer: crate::media::Signer,
    /// The authenticator, kept so the signed `/media` route (no JWT) can ask the shared guard whether an org is suspended.
    pub auth: Arc<AuthFlow>,
    pub metrics: PrometheusHandle,
    /// The per-pod limiter, for per-user budgets taken inside handlers (`preview:<user>`).
    pub limiter: Arc<Limiter>,
    /// `convert.Service`; `None` when `CONVERTER_URL` is empty (previews answer 503, the app offers Download).
    pub preview: Option<crate::preview::PreviewService>,
    pub preview_cfg: crate::config::PreviewConfig,
    pub maps: crate::maps::MapsState,
    /// The SFU (room tokens, room close, webhook verification); `None` when `LIVEKIT_*` is unset ("calling is not configured").
    pub livekit: Option<crate::livekit::LiveKit>,
    /// Caps meeting length by the org's subscription (auth-svc is the source of truth); `None` applies no cap (tests), `main` always sets it.
    pub meeting_limits: Option<Arc<crate::meeting_limits::MeetingLimiter>>,
}

/// `jwtauth.NewVerifier`: JWKS cache + the authz guard built as the Go `authzver.FromEnv("go-http")` builds it
/// (service label `go-http`, `ProbeAfterWindow`, `AUTHZ_REDIS_URL` else `REDIS_URL`, required in production).
pub fn build_authenticator(config: &Config) -> Result<AuthFlow, String> {
    let guard = AuthzGuard::<Redis>::build(
        &config.authz_redis_url,
        &config.tb_env,
        GuardOptions::new("go-http"),
    )
    .map_err(|error| format!("jwks verifier init failed: {error}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&config.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    Ok(Authenticator::new(jwks, guard, config.jwt_issuer.clone()))
}

/// The read cache of projected names: optional; a bad URL is a boot failure, an unreachable Redis is not.
pub fn build_cache(redis_url: &str) -> Result<Option<Arc<Redis>>, String> {
    let first = redis_url
        .split(',')
        .map(str::trim)
        .find(|url| !url.is_empty());
    let Some(url) = first else { return Ok(None) };
    let config = bliss_redis::RedisConfig {
        url: url.to_owned(),
        connect_timeout: Duration::from_millis(250),
        response_timeout: Duration::from_millis(250),
    };
    Redis::open(config)
        .map(|redis| Some(Arc::new(redis)))
        .map_err(|error| format!("read cache redis config invalid: {error}"))
}

pub fn router(
    state: AppState,
    auth: Arc<AuthFlow>,
    limiter: Arc<Limiter>,
    cors: CorsConfig,
) -> Router {
    // ── /api/v1: per-IP -> verifier -> per-user (innermost last) ──
    let per_ip = LimitState {
        limiter: Arc::clone(&limiter),
        kind: LimitKind::PerIp,
    };
    let per_user = LimitState {
        limiter: Arc::clone(&limiter),
        kind: LimitKind::PerUser,
    };
    // Idempotent state-mutators (no natural client_msg_id): the Idempotency-Key claim middleware wraps ONLY these.
    let idempotent = Router::new()
        .route(
            "/inbox/items/{kind}/{refId}/ignore",
            post(api::ignore_inbox_item),
        )
        .route(
            "/inbox/items/{kind}/{refId}/restore",
            post(api::restore_inbox_item),
        )
        .route(
            "/inbox/items/{kind}/{refId}/read",
            post(api::mark_inbox_item_read),
        )
        .route("/mail/drafts/{id}/send", post(api::send_mail))
        .route("/mail/{id}/read", post(api::mark_mail_read))
        .route("/threads/{id}/ignore", post(api::ignore_thread))
        .route("/threads/{id}/read", post(api::read_thread))
        .route("/messages/{id}/dismiss", post(api::dismiss_message))
        .route("/messages/{id}/hide", post(api::hide_message))
        .route("/messages/{id}", axum::routing::delete(api::delete_message))
        .route(
            "/channel-messages/{id}/hide",
            post(api::hide_channel_message),
        )
        .route(
            "/channel-messages/{id}",
            axum::routing::delete(api::delete_channel_message),
        )
        .layer(from_fn_with_state(
            IdempotencyState {
                db: state.store.db.clone(),
            },
            idempotency,
        ));
    let v1 = Router::new()
        .merge(idempotent)
        .route("/conversations/messages", post(api::send_message))
        .route(
            "/conversations",
            post(api::open_conversation).get(api::list_conversations),
        )
        .route("/conversations/{id}/messages", get(api::list_messages))
        .route("/conversations/{id}/read", post(api::mark_read))
        .route("/users/{id}/block", post(api::block).delete(api::unblock))
        .route("/conversations/self", post(api::open_self_chat))
        .route("/conversations/{id}/reply", post(api::reply))
        .route("/conversations/{id}/ignore", post(api::ignore))
        .route("/conversations/{id}/clear", post(api::clear_conversation))
        .route(
            "/conversations/{id}/messages/delete",
            post(api::delete_messages),
        )
        .route(
            "/conversations/{id}/reactions",
            get(api::list_conversation_reactions),
        )
        .route(
            "/conversations/{id}/stars",
            get(api::list_conversation_stars),
        )
        .route("/unread-counts", get(api::unread_counts))
        .route("/stars", get(api::list_starred_messages))
        .route(
            "/mail/drafts",
            get(api::list_mail_drafts).post(api::create_mail_draft),
        )
        .route(
            "/mail/drafts/{id}",
            axum::routing::patch(api::save_mail_draft).delete(api::discard_mail_draft),
        )
        .route(
            "/mail/drafts/{id}/attachments/{attachmentId}",
            axum::routing::delete(media_api::remove_draft_attachment),
        )
        .route("/attachments", post(media_api::upload_attachment))
        .route(
            "/attachments/{id}/commit",
            post(media_api::commit_attachment),
        )
        .route("/attachments/links", post(media_api::attachment_links))
        .route("/mail/{id}", get(api::get_mail))
        .route(
            "/mail/{id}/attachments/{attachmentId}/downloaded",
            post(api::record_mail_attachment_download),
        )
        .route("/inbox", get(api::list_inbox))
        .route("/inbox/peers", get(api::list_inbox_peers))
        .route(
            "/conversations/self/share-task",
            post(api::share_task_to_self_chat),
        )
        .route("/threads/{id}", get(api::get_thread))
        .route("/threads/{id}/messages", get(api::list_thread_messages))
        .route("/threads/{id}/reply", post(api::reply_to_thread))
        .route(
            "/tasks/{taskId}/discussion",
            post(api::open_task_discussion),
        )
        .route("/tasks/discussions", get(api::bulk_task_discussions))
        .route(
            "/tasks/{taskId}/discussion/messages",
            post(api::send_task_discussion_message),
        )
        .route(
            "/messages/{id}/reactions/{emoji}",
            put(api::put_reaction).delete(api::delete_reaction),
        )
        .route(
            "/messages/{id}/star",
            put(api::put_star).delete(api::delete_star),
        )
        .route("/messages/{id}/forward-link", post(api::forward_link))
        .route("/messages/{id}/forward", post(api::forward_message))
        .route("/forwards", post(api::forward_messages))
        .route("/calls", get(api::list_my_calls))
        .route("/calls/on-call", get(api::on_call_users))
        .route("/calls/range", get(api::list_my_calls_in_range))
        .route("/calls/history", get(api::list_my_call_history))
        .route("/calls/ringing", get(api::list_my_ringing_calls))
        .route("/calls/{id}", get(api::get_call))
        .route(
            "/channels/{id}/calls",
            get(api::list_channel_calls).post(crate::calls_api::schedule_channel_call),
        )
        .route("/calls/direct", post(crate::calls_api::start_direct_call))
        .route("/calls/join", post(crate::calls_api::join_call_by_token))
        .route(
            "/calls/{id}/invites",
            post(crate::calls_api::create_call_invite),
        )
        .route(
            "/calls/{id}/invites/{inviteId}",
            axum::routing::delete(crate::calls_api::revoke_call_invite),
        )
        .route("/meetings", post(crate::calls_api::schedule_meeting))
        .route(
            "/meetings/limits",
            get(crate::meeting_limits::get_meeting_limits),
        )
        .route(
            "/meeting-series/{id}",
            get(crate::calls_api::get_meeting_series)
                .patch(crate::calls_api::update_meeting_series)
                .delete(crate::calls_api::cancel_meeting_series),
        )
        .route(
            "/calls/{id}/participants",
            post(crate::calls_api::add_call_participant),
        )
        .route(
            "/calls/{id}/chat",
            post(crate::calls_api::post_call_chat).get(crate::calls_api::list_call_chat),
        )
        .route(
            "/calls/{id}/notes",
            post(crate::calls_api::post_call_note).get(crate::calls_api::list_call_notes),
        )
        .route("/calls/{id}/token", post(crate::calls_api::call_token))
        .route(
            "/calls/{id}/telemetry",
            post(crate::calls_api::call_telemetry),
        )
        .route("/calls/{id}/start", post(crate::calls_api::start_call))
        .route(
            "/calls/{id}/share",
            post(crate::calls_api::start_screen_share),
        )
        .route(
            "/calls/{id}/share/stop",
            post(crate::calls_api::stop_screen_share),
        )
        .route("/calls/{id}/leave", post(crate::calls_api::leave_call))
        .route("/calls/{id}/decline", post(crate::calls_api::decline_call))
        .route("/calls/{id}/end", post(crate::calls_api::end_call))
        .route("/maps/static", get(crate::maps::static_map))
        .route("/maps/reverse", get(crate::maps::reverse_geocode))
        .route("/maps/whereami", get(crate::maps::whereami))
        .route(
            "/channel-messages/{id}/star",
            put(api::put_channel_star).delete(api::delete_channel_star),
        )
        .route("/channels/{id}/stars", get(api::list_channel_stars))
        .route(
            "/channels",
            post(api::create_channel).get(api::list_channels),
        )
        // The literal `open` segment is distinct from `{id}`; axum ranks static segments first.
        .route("/channels/open", get(api::list_open_channels))
        .route("/channels/mine", get(api::list_my_channels_page))
        .route("/channels/{id}/members/roster", get(api::channel_roster))
        .route(
            "/channels/{id}/members/{userId}",
            axum::routing::delete(api::kick_channel_member).patch(api::set_channel_role),
        )
        .route(
            "/channels/{id}/blocks/{userId}",
            post(api::block_channel_member).delete(api::unblock_channel_member),
        )
        .route(
            "/channels/{id}/receipts",
            get(api::list_channel_read_receipts),
        )
        .route(
            "/channels/{id}/receipts/summary",
            get(api::list_channel_seen_counts),
        )
        .route(
            "/channels/{id}/messages/{messageId}/seen-by",
            get(api::list_channel_message_seen_by),
        )
        .route(
            "/channels/{id}/messages/delete",
            post(api::delete_channel_messages),
        )
        .route("/channels/{id}/starred", get(api::list_channel_starred))
        .route(
            "/channels/{id}",
            axum::routing::patch(api::rename_channel).delete(api::delete_channel),
        )
        .route("/channels/{id}/clear", post(api::clear_channel))
        .route("/channels/{id}/read", post(api::mark_channel_read))
        .route("/channels/{id}/reactions", get(api::list_channel_reactions))
        .route(
            "/channel-messages/{id}/reactions/{emoji}",
            put(api::put_channel_reaction).delete(api::delete_channel_reaction),
        )
        .route(
            "/channel-messages/{id}/pin",
            put(api::put_pin).delete(api::delete_pin),
        )
        .route(
            "/channels/{id}/members",
            get(api::list_channel_members).post(api::add_channel_members),
        )
        .route("/channels/{id}/join", post(api::join_channel))
        .route("/channels/{id}/leave", post(api::leave_channel))
        .route(
            "/channels/{id}/messages",
            post(api::send_channel_message).get(api::list_channel_messages),
        )
        .layer(from_fn_with_state(per_user, rate_limit))
        .layer(from_fn_with_state(auth, auth::middleware))
        .layer(from_fn_with_state(per_ip, rate_limit));

    // ── /internal/*: its own per-IP budget; token checked in the handler ──
    let internal_budget = LimitState {
        limiter: Arc::clone(&limiter),
        kind: LimitKind::IpBudget("internal", INTERNAL_PER_MINUTE),
    };
    let internal = Router::new()
        .route(
            "/internal/messages/delivered",
            post(internal::mark_delivered),
        )
        .route(
            "/internal/messages/hydrate",
            post(internal::hydrate_messages),
        )
        .route("/internal/calls/blocked", get(internal::call_blocked))
        .route("/internal/calls/stints", get(internal::call_stints))
        .route("/internal/channels", post(internal::create_channel))
        .route(
            "/internal/channels/{id}/members",
            get(internal::channel_members).post(internal::add_channel_members),
        )
        .route(
            "/internal/keys/rotate/{orgId}",
            post(internal::rotate_org_dek),
        )
        .route(
            "/internal/mail/inbound",
            post(internal::receive_inbound_mail),
        )
        .route(
            "/internal/mail/{mailId}/attachments/{id}",
            get(media_api::internal_mail_attachment),
        )
        .route(
            "/internal/mail/{mailId}/external-ref",
            axum::routing::patch(internal::set_mail_external_ref),
        )
        .route(
            "/internal/mail/{mailId}/hide-for-owner",
            post(internal::hide_mail_for_owner),
        )
        .route(
            "/internal/mail/{mailId}/read-for-owner",
            post(internal::mark_mail_read_for_owner),
        )
        .layer(from_fn_with_state(internal_budget, rate_limit));

    // ── signed media: per-IP limiter only (no JWT, no body); the HMAC grant authenticates ──
    let signed = Router::new()
        .route("/media/{id}", get(media_api::download_media))
        .route("/media/{id}/preview", get(crate::preview::preview_media))
        .layer(from_fn_with_state(
            LimitState {
                limiter: Arc::clone(&limiter),
                kind: LimitKind::PerIp,
            },
            rate_limit,
        ));

    // ── SFU webhook: its own per-IP budget (`livekit` 3000/min); authenticated by the SFU's signed JWT, never a user JWT ──
    let livekit_group = Router::new()
        .route("/livekit/webhook", post(crate::calls_api::livekit_webhook))
        .layer(from_fn_with_state(
            LimitState {
                limiter: Arc::clone(&limiter),
                kind: LimitKind::IpBudget("livekit", crate::middleware::LIVEKIT_PER_MINUTE),
            },
            rate_limit,
        ));

    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(scrape))
        .merge(internal)
        .merge(signed)
        .merge(livekit_group)
        .nest("/api/v1", v1)
        .fallback(not_found)
        .with_state(state)
        .layer(from_fn_with_state(cors, request_context));
    // Outermost: HTTP RED metrics must also count the 401/429 answered by the layers above.
    bliss_http_metrics::go::instrument(app)
}

pub fn default_limiter(config: &Config) -> Arc<Limiter> {
    Arc::new(Limiter::new(DEFAULT_LIMITS, config.trusted_proxy_hops))
}

/// `GET /healthz`: `{"status":"ok","version":IMAGE_TAG}` (Go `writeJSON`).
async fn healthz(State(state): State<AppState>) -> Response {
    json_response(
        200,
        &json!({ "status": "ok", "version": state.image_tag.as_ref() }),
    )
}

/// `GET /readyz`: Postgres reachable within 3 s -> `200 ready`; else `503` in the canonical envelope.
async fn readyz(State(state): State<AppState>) -> Response {
    let probe = async {
        let mut tx = state.store.begin_bypass().await.map_err(|_| ())?;
        sqlx::query("SELECT 1")
            .execute(tx.conn())
            .await
            .map_err(|_| ())?;
        tx.commit().await.map_err(|_| ())
    };
    match tokio::time::timeout(Duration::from_secs(3), probe).await {
        Ok(Ok(())) => (StatusCode::OK, "ready").into_response(),
        _ => {
            crate::slog::warn("readyz: database not ready", &[]);
            ApiError::with_code(503, "service_unavailable", "database not ready").into_response()
        }
    }
}

async fn scrape(State(state): State<AppState>) -> Response {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        state.metrics.render(),
    )
        .into_response()
}

/// chi's default `NotFound`: `404 page not found` as plain text.
async fn not_found() -> Response {
    let mut response = http_error(404, "404 page not found");
    // `http.NotFound` writes exactly this; keep the status/body and drop nothing else.
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}
