use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{DefaultBodyLimit, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, GuardOptions};
use bliss_redis::{Redis, RedisConfig};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;
use ws_gateway::ack::AckDispatcher;
use ws_gateway::claims::Claims;
use ws_gateway::frames::{
    CLOSE_REASON_ABUSE, CLOSE_REASON_HELLO_LIMIT, Decision, FrameKind, FrameLimits, HelloRefusal,
    Inbound, QueueOutcome, UserBudget,
};
use ws_gateway::gateway::{
    ClientFrame, Connection, Hub, PING_INTERVAL, Principal, ReadyFrame, SEND_QUEUE_CAPACITY,
    WRITE_TIMEOUT, allowed_origin, parse_bearer,
};
use ws_gateway::presence_service::PresenceService;
use ws_gateway::presence_store::{self, PresenceStore};
use ws_gateway::renew::{
    self, RENEW_AUTHZ, RENEW_IDENTITY_MISMATCH, RENEW_INVALID, RENEW_REQUIRED_FRAME,
    RENEW_SESSION_MISMATCH, RenewDecision, RenewNudge,
};
use ws_gateway::turn::TurnConfig;
use ws_gateway::ws_metrics;

/// One `message.ack` frame is truncated to this many ids (`maxAckBatch`).
const MAX_ACK_BATCH: usize = 64;
/// `/presence/query` bounds (`maxPresenceQuery`, `http.MaxBytesReader`).
const MAX_PRESENCE_QUERY: usize = 500;
const MAX_PRESENCE_QUERY_BODY: usize = 1 << 20;
const NODE_HEARTBEAT: Duration = Duration::from_secs(10);
const NODE_TTL_SECONDS: u64 = 30;
const MAX_PUSH_BODY: usize = 8 << 20;

type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;
type RouteError = (StatusCode, String);

fn route_error(status: StatusCode, message: impl Into<String>) -> RouteError {
    (status, format!("{}\n", message.into()))
}

fn status_error(status: StatusCode) -> RouteError {
    route_error(
        status,
        status.canonical_reason().unwrap_or("Internal Server Error"),
    )
}

#[derive(Clone)]
struct AppState {
    auth: Arc<AuthFlow>,
    hub: Arc<Hub>,
    redis: Arc<Redis>,
    metrics: metrics_exporter_prometheus::PrometheusHandle,
    hydrator: Option<Arc<ws_gateway::hydrate::Hydrator>>,
    presence: PresenceStore,
    /// Transitions (online/offline broadcast with batching, offline grace) and the cached hello snapshot.
    presence_svc: Arc<PresenceService>,
    /// RTC signalling, typing and call relay (`None` leaves those frames ignored).
    signalling: Option<Arc<SignallingDispatcher>>,
    /// Sockets between upgrade and the end of their cleanup, so a graceful shutdown can wait for presence to
    /// be withdrawn instead of racing process exit.
    active: Arc<std::sync::atomic::AtomicUsize>,
    /// `WS_TOKEN_RENEW_LEAD_SECONDS` after the two-ping floor; zero disables renewal requests.
    renew_lead: Duration,
    turn: Arc<TurnConfig>,
    /// `None` leaves `message.ack` frames ignored, as Go does with a nil dispatcher.
    acks: Option<Arc<AckDispatcher>>,
    hello_budget: Arc<UserBudget>,
    web_origin: String,
    internal_token: String,
    push: Arc<ws_gateway::push::PushAuth>,
    redis_clustered: bool,
    node_id: String,
    shutdown: watch::Receiver<bool>,
    max_connections: usize,
    max_connections_per_user: usize,
}

struct WsRuntime {
    signalling: Option<Arc<SignallingDispatcher>>,
    presence_svc: Arc<PresenceService>,
    active: Arc<std::sync::atomic::AtomicUsize>,
    /// Verifies replacement tokens and re-checks the authorization version on every ping tick.
    auth: Arc<AuthFlow>,
    renew_lead: Duration,
    /// Expands compact replay records into full events. `None` only in tests with no messaging-svc.
    hydrator: Option<Arc<ws_gateway::hydrate::Hydrator>>,
    presence: PresenceStore,
    acks: Option<Arc<AckDispatcher>>,
    hello_budget: Arc<UserBudget>,
    hub: Arc<Hub>,
    redis: Arc<Redis>,
    shutdown: watch::Receiver<bool>,
    node_id: String,
    redis_clustered: bool,
    max_connections: usize,
    max_connections_per_user: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PushResult {
    accepted: usize,
    missing: usize,
}

/// `{"status":"ok","version":<IMAGE_TAG or "dev">}` (`handleHealthz`).
async fn health() -> Json<Value> {
    let version = std::env::var("IMAGE_TAG")
        .ok()
        .filter(|tag| !tag.is_empty())
        .unwrap_or_else(|| "dev".to_owned());
    Json(json!({"status":"ok","version":version}))
}

/// Redis answers within 3 s: 200 `ready`, else 503 `not ready` (`handleReadyz`; plain text, as Go).
async fn ready(State(state): State<AppState>) -> Result<&'static str, RouteError> {
    match tokio::time::timeout(Duration::from_secs(3), state.redis.ping()).await {
        Ok(Ok(())) => Ok("ready"),
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "readiness check failed");
            Err(route_error(StatusCode::SERVICE_UNAVAILABLE, "not ready"))
        }
        Err(_) => {
            tracing::warn!("readiness check timed out");
            Err(route_error(StatusCode::SERVICE_UNAVAILABLE, "not ready"))
        }
    }
}

const HEADER_REQUEST_ID: &str = "x-request-id";

/// `requestID`: honour an incoming `X-Request-Id` (non-empty, at most 128 bytes) or mint one, and echo it.
async fn request_id_layer(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let request_id = request
        .headers()
        .get(HEADER_REQUEST_ID)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && value.len() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let mut response = next.run(request).await;
    if let Ok(value) = axum::http::HeaderValue::from_str(&request_id) {
        response.headers_mut().insert(HEADER_REQUEST_ID, value);
    }
    response
}

/// `securityHeaders`: set each header unless the handler already did.
async fn security_headers_layer(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    for (name, value) in [
        (
            "strict-transport-security",
            "max-age=31536000; includeSubDomains",
        ),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        ),
        (
            "content-security-policy",
            "default-src 'none'; frame-ancestors 'none'",
        ),
    ] {
        if !response.headers().contains_key(name) {
            response
                .headers_mut()
                .insert(name, axum::http::HeaderValue::from_static(value));
        }
    }
    response
}

/// `cors`: for an allowed origin echo it with credentials; ANY `OPTIONS` is answered 204 here and never reaches a
/// route.
async fn cors_layer(
    State(web_origin): State<String>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::HeaderValue;
    let origin = request
        .headers()
        .get("origin")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && allowed_origin(&web_origin, value))
        .map(str::to_owned);
    let requested_headers = request
        .headers()
        .get("access-control-request-headers")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .unwrap_or("Authorization, Content-Type")
        .to_owned();
    let preflight = request.method() == axum::http::Method::OPTIONS;
    let mut response = if preflight {
        let mut response = axum::response::Response::new(axum::body::Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        response
    } else {
        next.run(request).await
    };
    if let Some(origin) = origin
        && let Ok(origin_value) = HeaderValue::from_str(&origin)
    {
        let headers = response.headers_mut();
        headers.insert("access-control-allow-origin", origin_value);
        headers.insert("vary", HeaderValue::from_static("Origin"));
        headers.insert(
            "access-control-allow-credentials",
            HeaderValue::from_static("true"),
        );
        headers.insert(
            "access-control-allow-methods",
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
        if let Ok(value) = HeaderValue::from_str(&requested_headers) {
            headers.insert("access-control-allow-headers", value);
        }
    }
    response
}

async fn metrics(
    State(state): State<AppState>,
) -> ([(axum::http::header::HeaderName, &'static str); 1], String) {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        state.metrics.render(),
    )
}

async fn ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    upgrade: WebSocketUpgrade,
) -> Result<axum::response::Response, RouteError> {
    let origin = headers
        .get("origin")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !allowed_origin(&state.web_origin, origin) {
        return Err(route_error(StatusCode::FORBIDDEN, "forbidden"));
    }

    let authorization = extract_token(&headers, &uri).map(|token| format!("Bearer {token}"));
    let (verified, verified_claims) = state
        .auth
        .verify_bearer_with_claims(authorization.as_deref(), "GET", None)
        .await
        .map_err(|error| status_error(authz_status(&error)))?;
    let claims = Claims::from_verified(&verified, &verified_claims);
    let principal = Principal {
        user_id: verified.user_id,
        org_id: verified.org_id,
        session_id: verified.session_id,
    };

    let runtime = WsRuntime {
        signalling: state.signalling.clone(),
        presence_svc: Arc::clone(&state.presence_svc),
        active: Arc::clone(&state.active),
        auth: Arc::clone(&state.auth),
        renew_lead: state.renew_lead,
        hydrator: state.hydrator.clone(),
        presence: state.presence.clone(),
        acks: state.acks.clone(),
        hello_budget: Arc::clone(&state.hello_budget),
        hub: Arc::clone(&state.hub),
        redis: Arc::clone(&state.redis),
        shutdown: state.shutdown.clone(),
        node_id: state.node_id.clone(),
        redis_clustered: state.redis_clustered,
        max_connections: state.max_connections,
        max_connections_per_user: state.max_connections_per_user,
    };
    Ok(upgrade
        .max_message_size(32 << 10)
        .max_frame_size(32 << 10)
        .on_upgrade(move |socket| run_ws(socket, runtime, principal, claims, verified_claims)))
}

/// `retryAfter`: past the gateway's own minimum interval between hellos, plus jitter so clients that failed
/// together do not retry together.
fn retry_after_ms(elapsed: Duration) -> u64 {
    let wait = ws_gateway::frames::HELLO_MIN_INTERVAL
        .saturating_sub(elapsed)
        .max(Duration::from_secs(1));
    let jitter = bliss_auth::resilience::random_fraction() * 3000.0;
    wait.as_millis() as u64 + jitter as u64
}

fn replay_failed(reason: &str, retryable: bool, elapsed: Duration) -> Value {
    let mut frame = json!({"type":"replay.failed","reason":reason,"retryable":retryable});
    if retryable {
        frame["retryAfterMs"] = json!(retry_after_ms(elapsed));
    }
    frame
}

async fn close_with(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(axum::extract::ws::CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

/// How one `auth.renew` ended.
enum RenewOutcome {
    Accepted(Box<Claims>, serde_json::Map<String, Value>),
    /// Refused; the socket stays (the client refreshes and tries once more).
    Failed(&'static str),
    /// Refused and the socket is closed with the given reason.
    FailedAndClose(&'static str, &'static str),
}

/// Validate a client-supplied replacement token. It must verify exactly as a handshake token does, name the
/// SAME user and (when the socket was opened by one) the SAME session, and not shorten the session.
async fn handle_renew(
    auth: &AuthFlow,
    current: &Claims,
    connection_session: Option<&str>,
    token: &str,
) -> RenewOutcome {
    let header = format!("Bearer {token}");
    let (verified, map) = match auth
        .verify_bearer_with_claims(Some(&header), "GET", None)
        .await
    {
        Ok(result) => result,
        Err(failure) => {
            tracing::warn!(reason = %failure.reason, detail = %failure.detail, "auth.renew rejected");
            // The holder's authorization changed (or cannot be vouched for): this socket must not continue
            // under the old claims; the reconnect authenticates from scratch.
            if renew::is_authz_refusal(&failure.detail) {
                return RenewOutcome::FailedAndClose(RENEW_AUTHZ, "authorization changed");
            }
            return RenewOutcome::Failed(RENEW_INVALID);
        }
    };
    let new = Claims::from_verified(&verified, &map);
    match renew::decide_renewal(current, &new, connection_session) {
        RenewDecision::Accept => RenewOutcome::Accepted(Box::new(new), map),
        RenewDecision::Invalid => {
            tracing::warn!(user = %current.user_id, "auth.renew would shorten the session");
            RenewOutcome::Failed(RENEW_INVALID)
        }
        RenewDecision::CloseIdentity => {
            tracing::warn!(old = %current.user_id, new = %new.user_id, "auth.renew identity mismatch");
            RenewOutcome::FailedAndClose(RENEW_IDENTITY_MISMATCH, "identity mismatch")
        }
        RenewDecision::CloseSession => {
            tracing::warn!(user = %current.user_id, "auth.renew session mismatch");
            RenewOutcome::FailedAndClose(RENEW_SESSION_MISMATCH, "session mismatch")
        }
    }
}

/// What the connection's worker asks the socket loop to do. The worker never touches the socket: the loop owns
/// it, so ONE task writes and reads the socket and the worker only produces output.
enum WorkerOut {
    Text(String),
    /// Close the socket with this code and reason.
    Close(u16, &'static str),
    /// The work ended in a way that leaves nothing to say: drop the socket.
    End,
}

/// The mutable per-connection auth state. Replaced WHOLESALE on every accepted renewal and read through a
/// snapshot, so the socket loop and the worker never see a half-updated session (Go: an atomic pointer swap).
struct SessionState {
    claims: Claims,
    map: serde_json::Map<String, Value>,
}

type SharedSession = Arc<std::sync::RwLock<Arc<SessionState>>>;

fn snapshot(session: &SharedSession) -> Arc<SessionState> {
    Arc::clone(
        &session
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

type SignallingDispatcher = ws_gateway::signalling::Dispatcher<
    PresenceStore,
    ws_gateway::blocklist::BlocklistClient,
    Arc<ws_gateway::peer::PeerFanout>,
>;

/// The queue between the read loop and the worker. A single worker per connection runs the slow frames one at a
/// time, IN ARRIVAL ORDER: a renewal is applied before the signalling frame behind it is attributed to the
/// session, and the hello burst finishes before later frames are interleaved with it.
struct WorkerShared {
    queue: std::sync::Mutex<ws_gateway::frames::WorkerQueue<ClientFrame>>,
    wake: tokio::sync::Notify,
}

struct WorkerCtx {
    auth: Arc<AuthFlow>,
    presence_svc: Arc<PresenceService>,
    redis: Arc<Redis>,
    redis_clustered: bool,
    hydrator: Option<Arc<ws_gateway::hydrate::Hydrator>>,
    signalling: Option<Arc<SignallingDispatcher>>,
    principal: Principal,
    node_id: String,
    conn_id: String,
    session: SharedSession,
    authz_version: Arc<std::sync::atomic::AtomicI64>,
    out: tokio::sync::mpsc::UnboundedSender<WorkerOut>,
}

fn emit_text(out: &tokio::sync::mpsc::UnboundedSender<WorkerOut>, text: String) -> Result<(), ()> {
    out.send(WorkerOut::Text(text)).map_err(|_| ())
}

fn emit_json(
    out: &tokio::sync::mpsc::UnboundedSender<WorkerOut>,
    value: &impl Serialize,
) -> Result<(), ()> {
    emit_text(out, serde_json::to_string(value).map_err(|_| ())?)
}

async fn worker_loop(ctx: WorkerCtx, shared: Arc<WorkerShared>, mut stop: watch::Receiver<bool>) {
    let mut limiter = ws_gateway::signalling::Limiter::default();
    loop {
        if *stop.borrow() {
            return;
        }
        let next = shared
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next();
        let Some((kind, frame)) = next else {
            tokio::select! {
                _ = shared.wake.notified() => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
            continue;
        };
        let wants_failures = frame.caps.iter().any(|cap| cap == "replay.failed");
        let started = std::time::Instant::now();
        // Bounds ONE frame's dependency work (hello is the long one); a frame that blows it delays itself and
        // nothing else.
        let finished =
            tokio::time::timeout(kind.timeout(), run_frame(&ctx, &mut limiter, kind, &frame)).await;
        if finished.is_err() {
            ws_metrics::stage_error(ws_metrics::STAGE_FRAME, true);
            tracing::warn!(kind = ?kind, "frame handler exceeded its deadline");
            if kind == FrameKind::Hello {
                // Every exit that is not a completed replay ends in replay.failed for a client that
                // understands it, never in silence.
                ws_metrics::replay_outcome("unavailable");
                if wants_failures {
                    let _ = emit_json(
                        &ctx.out,
                        &replay_failed("unavailable", true, started.elapsed()),
                    );
                }
            }
        }
        shared
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .finished(kind);
    }
}

async fn run_frame(
    ctx: &WorkerCtx,
    limiter: &mut ws_gateway::signalling::Limiter,
    kind: FrameKind,
    frame: &ClientFrame,
) {
    match kind {
        FrameKind::Hello => {
            let started = std::time::Instant::now();
            if replay_inner(ctx, frame, started).await.is_err() {
                let _ = ctx.out.send(WorkerOut::End);
            }
            ws_metrics::hello_duration(started.elapsed().as_secs_f64());
        }
        FrameKind::AuthRenew => renew_frame(ctx, frame).await,
        FrameKind::Relay => relay_frame(ctx, limiter, frame).await,
        _ => {}
    }
}

async fn renew_frame(ctx: &WorkerCtx, frame: &ClientFrame) {
    let token = frame.token.clone().unwrap_or_default();
    let current = snapshot(&ctx.session);
    match handle_renew(
        &ctx.auth,
        &current.claims,
        ctx.principal.session_id.as_deref(),
        &token,
    )
    .await
    {
        RenewOutcome::Accepted(new_claims, new_map) => {
            // Presence first (it only reacts to a membership delta), then the pointer swap every other task
            // reads claims through.
            let delta =
                renew::membership_delta(&current.claims.memberships, &new_claims.memberships);
            ctx.presence_svc
                .register(&delta.added, &ctx.node_id, &ctx.conn_id)
                .await;
            ctx.presence_svc
                .withdraw(&delta.removed, &ctx.node_id, &ctx.conn_id)
                .await;
            let expires_at = new_claims.expiry.unwrap_or_default();
            ctx.authz_version.store(
                new_claims.authz_version,
                std::sync::atomic::Ordering::SeqCst,
            );
            *ctx.session
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(SessionState {
                claims: *new_claims,
                map: new_map,
            });
            ws_metrics::token_renewal("success");
            let _ = emit_json(&ctx.out, &renew::renewed_frame(expires_at));
        }
        RenewOutcome::Failed(reason) => {
            ws_metrics::token_renewal(reason);
            let _ = emit_json(&ctx.out, &renew::renew_failed_frame(reason));
        }
        RenewOutcome::FailedAndClose(reason, close_reason) => {
            ws_metrics::token_renewal(reason);
            let _ = emit_json(&ctx.out, &renew::renew_failed_frame(reason));
            let _ = ctx.out.send(WorkerOut::Close(1008, close_reason));
        }
    }
}

async fn relay_frame(
    ctx: &WorkerCtx,
    limiter: &mut ws_gateway::signalling::Limiter,
    frame: &ClientFrame,
) {
    let Some(dispatcher) = &ctx.signalling else {
        return;
    };
    // Attributed to the session AS OF NOW: the worker is ordered, so a renewal queued ahead has been applied.
    let current = snapshot(&ctx.session);
    let who = ws_gateway::signalling::Sender {
        org_id: current.claims.org_id.clone(),
        user_id: current.claims.user_id.clone(),
        username: current.claims.username.clone(),
    };
    let now = std::time::Instant::now();
    let reply = if ws_gateway::signalling::is_signalling(&frame.kind) {
        dispatcher
            .handle_signalling(&who, limiter, now, frame)
            .await
    } else if frame.kind == "typing" {
        dispatcher.handle_typing(&who, limiter, now, frame).await;
        None
    } else if ws_gateway::signalling::is_call(&frame.kind) {
        dispatcher.handle_call(&who, limiter, now, frame).await
    } else {
        None
    };
    if let Some(text) = reply
        .as_deref()
        .and_then(ws_gateway::signalling::reply_text)
    {
        let _ = emit_text(&ctx.out, text);
    }
}

async fn run_ws(
    mut socket: WebSocket,
    mut runtime: WsRuntime,
    principal: Principal,
    claims: Claims,
    claims_map: serde_json::Map<String, Value>,
) {
    let conn_id = uuid::Uuid::new_v4().to_string();
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(SEND_QUEUE_CAPACITY);
    let closer = Arc::new(ws_gateway::gateway::Closer::default());
    let authz_version = Arc::new(std::sync::atomic::AtomicI64::new(claims.authz_version));
    if !runtime
        .hub
        .add(
            Connection {
                conn_id: conn_id.clone(),
                principal: principal.clone(),
                outbound: sender,
                close: Arc::clone(&closer),
                authz_version: Arc::clone(&authz_version),
            },
            runtime.max_connections,
            runtime.max_connections_per_user,
        )
        .await
    {
        // Which cap refused it: this node's total, or this person's per-user limit.
        ws_metrics::connection_rejected(
            if runtime.max_connections > 0 && runtime.hub.count() >= runtime.max_connections {
                "node"
            } else {
                "per_user"
            },
        );
        close_with(&mut socket, 1013, "connection limit reached").await;
        return;
    }
    metrics::gauge!("ws_connections").set(runtime.hub.count() as f64);

    runtime
        .active
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    runtime
        .presence_svc
        .register(&claims.memberships, &runtime.node_id, &conn_id)
        .await;

    let session: SharedSession = Arc::new(std::sync::RwLock::new(Arc::new(SessionState {
        claims,
        map: claims_map,
    })));
    // The connection's ordered worker: hello, auth.renew and the signalling/call relay frames, one at a time.
    let shared = Arc::new(WorkerShared {
        queue: std::sync::Mutex::new(ws_gateway::frames::WorkerQueue::new()),
        wake: tokio::sync::Notify::new(),
    });
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<WorkerOut>();
    let (stop_tx, stop_rx) = watch::channel(false);
    let worker = tokio::spawn(worker_loop(
        WorkerCtx {
            auth: Arc::clone(&runtime.auth),
            presence_svc: Arc::clone(&runtime.presence_svc),
            redis: Arc::clone(&runtime.redis),
            redis_clustered: runtime.redis_clustered,
            hydrator: runtime.hydrator.clone(),
            signalling: runtime.signalling.clone(),
            principal: principal.clone(),
            node_id: runtime.node_id.clone(),
            conn_id: conn_id.clone(),
            session: Arc::clone(&session),
            authz_version: Arc::clone(&authz_version),
            out: out_tx,
        },
        Arc::clone(&shared),
        stop_rx,
    ));

    let mut ping = tokio::time::interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    let mut heartbeat = tokio::time::interval_at(
        Instant::now() + presence_store::HEARTBEAT_INTERVAL,
        presence_store::HEARTBEAT_INTERVAL,
    );
    // Heartbeats THIS connection has sent, counted from 1: the TTL cadence is per socket, never shared.
    let mut beat: u64 = 0;
    let mut limits = FrameLimits::new(std::time::Instant::now());
    let mut nudge = RenewNudge::default();
    let mut awaiting_pong = false;
    let pong_deadline = tokio::time::sleep(Duration::from_secs(86_400));
    tokio::pin!(pong_deadline);

    'connection: loop {
        tokio::select! {
            frame = socket.recv() => {
                let (is_text, text) = match frame {
                    Some(Ok(Message::Text(text))) => (true, Some(text)),
                    Some(Ok(Message::Binary(_))) => (false, None),
                    Some(Ok(Message::Pong(_))) => { awaiting_pong = false; continue; }
                    Some(Ok(Message::Ping(payload))) => {
                        if send_frame(&mut socket, Message::Pong(payload)).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(error)) => {
                        tracing::debug!(user = %principal.user_id, error = %error, "WebSocket receive ended");
                        break;
                    }
                };
                let now = std::time::Instant::now();
                let size = text.as_ref().map_or(0, |text| text.len());
                let parsed = text
                    .as_ref()
                    .and_then(|text| serde_json::from_slice::<ClientFrame>(text.as_bytes()).ok());
                let inbound = Inbound {
                    is_text,
                    frame_type: parsed.as_ref().map(|frame| frame.kind.as_str()),
                    len: size,
                };
                let decision = limits.admit(
                    inbound,
                    Some((runtime.hello_budget.as_ref(), principal.user_id.as_str())),
                    now,
                );
                match (decision, parsed) {
                    (Decision::Inline(FrameKind::Ping), _) => {
                        if send_json(&mut socket, &json!({"type":"pong"})).await.is_err() {
                            break;
                        }
                    }
                    (Decision::Inline(FrameKind::MessageAck), Some(frame)) => {
                        // Cheap and non-blocking (an in-memory enqueue), so it runs right here. The recipient
                        // acked receipt: batched per recipient and POSTed to messaging-svc, the canonical
                        // producer of MessageDelivered. Over-batching is throttled at the source.
                        if let Some(acks) = &runtime.acks {
                            let user = snapshot(&session).claims.user_id.clone();
                            for id in frame.message_ids.iter().take(MAX_ACK_BATCH) {
                                if id.len() <= ws_gateway::frames::MAX_ACK_ID_LEN {
                                    acks.ack(&user, id);
                                }
                            }
                        }
                    }
                    // hello, auth.renew and the relay frames touch Redis, HTTP or the verifier: the read loop
                    // only validates and queues them, so it is always back in `recv` (where pings are
                    // answered) within microseconds (audit F-13).
                    (Decision::Queue(kind), Some(frame)) => {
                        let wants_failures = frame.caps.iter().any(|cap| cap == "replay.failed");
                        let submitted = shared
                            .queue
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .submit(kind, size, frame);
                        match limits.queue_outcome(kind, submitted, now) {
                            QueueOutcome::Queued => shared.wake.notify_one(),
                            QueueOutcome::Ignored => {}
                            QueueOutcome::Refused { tell_hello, decision } => {
                                if let Some(refusal) = tell_hello {
                                    let reason = match refusal {
                                        HelloRefusal::TooSoon => "too_soon",
                                        HelloRefusal::Unavailable => "unavailable",
                                    };
                                    if wants_failures {
                                        ws_metrics::replay_outcome(reason);
                                        if send_json(&mut socket, &replay_failed(reason, true, Duration::ZERO)).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                                if let Decision::Refused { verdict, close } = decision {
                                    ws_metrics::frame_rejected(verdict.as_str());
                                    if close {
                                        ws_metrics::frame_abuse_close();
                                        close_with(&mut socket, 1008, CLOSE_REASON_ABUSE).await;
                                        break 'connection;
                                    }
                                }
                            }
                        }
                    }
                    (Decision::HelloTooSoon { since, close }, Some(frame)) => {
                        ws_metrics::frame_rejected("duplicate");
                        if frame.caps.iter().any(|cap| cap == "replay.failed") {
                            ws_metrics::replay_outcome("too_soon");
                            if send_json(&mut socket, &replay_failed("too_soon", true, since)).await.is_err() {
                                break;
                            }
                        }
                        if close {
                            ws_metrics::frame_abuse_close();
                            close_with(&mut socket, 1008, CLOSE_REASON_ABUSE).await;
                            break 'connection;
                        }
                    }
                    (Decision::HelloUserBudget, _) => {
                        // Cycling connections to repeat the expensive hello: 1013 is the "try again later"
                        // signal the client's backoff already handles.
                        ws_metrics::frame_rejected("user_hello_budget");
                        close_with(&mut socket, 1013, CLOSE_REASON_HELLO_LIMIT).await;
                        break 'connection;
                    }
                    (Decision::Refused { verdict, close }, _) => {
                        ws_metrics::frame_rejected(verdict.as_str());
                        if close {
                            ws_metrics::frame_abuse_close();
                            tracing::warn!(user = %principal.user_id, last = verdict.as_str(), "ws closing: sustained invalid or excessive client traffic");
                            close_with(&mut socket, 1008, CLOSE_REASON_ABUSE).await;
                            break 'connection;
                        }
                    }
                    // Unknown frames (`subscribe`, ...) are ignored: fan-out is implicit.
                    _ => {}
                }
            }
            output = out_rx.recv() => {
                match output {
                    Some(WorkerOut::Text(text)) => {
                        if send_frame(&mut socket, Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(WorkerOut::Close(code, reason)) => {
                        close_with(&mut socket, code, reason).await;
                        break 'connection;
                    }
                    Some(WorkerOut::End) | None => break,
                }
            }
            payload = receiver.recv() => {
                match payload {
                    Some(payload) => {
                        let text = match String::from_utf8(payload) {
                            Ok(text) => text,
                            Err(_) => break,
                        };
                        if send_frame(&mut socket, Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            reason = closer.requested() => {
                // Session revoked, authorization changed or organization suspended (hub-initiated).
                let code = if reason == ws_gateway::gateway::SEND_BUFFER_FULL { 1011 } else { 1008 };
                close_with(&mut socket, code, reason).await;
                break 'connection;
            }
            _ = ping.tick() => {
                // The token is verified at the handshake; nothing after that re-checks it against the clock,
                // so a socket stayed authorized for as long as it stayed open. Piggybacked on the ping tick.
                let current = snapshot(&session);
                let now_secs = now_ms() / 1000;
                if current.claims.is_expired(now_secs) {
                    tracing::info!(user = %current.claims.user_id, "ws closing: token expired");
                    ws_metrics::token_expiry_close();
                    close_with(&mut socket, 1008, "token expired").await;
                    break 'connection;
                }
                // Unexpired and still stale: the holder's role, standing or ownership may have changed. The
                // authz:changed announcement is the fast path; this is the backstop for one missed during a
                // Redis blip, and where an administrator's socket is dropped when Redis cannot vouch for it.
                if let Err(refusal) = runtime.auth.guard.check(&current.map, "GET").await {
                    tracing::info!(user = %current.claims.user_id, reason = %refusal.code(), "ws closing: authorization");
                    ws_metrics::authz_close(refusal.code());
                    close_with(&mut socket, 1008, "authorization changed").await;
                    break 'connection;
                }
                // Ask the client to renew BEFORE the expiry above can fire.
                if nudge.due(now_secs, current.claims.expiry, runtime.renew_lead) {
                    if send_frame(&mut socket, Message::Text(RENEW_REQUIRED_FRAME.into())).await.is_err() {
                        break;
                    }
                    ws_metrics::token_renew_request();
                }
                if awaiting_pong {
                    break;
                }
                awaiting_pong = true;
                pong_deadline.as_mut().reset(Instant::now() + Duration::from_secs(10));
                if send_frame(&mut socket, Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            _ = &mut pong_deadline, if awaiting_pong => break,
            _ = heartbeat.tick() => {
                beat += 1;
                // Reads the LATEST memberships each beat: a membership added or removed by a renewal must be
                // reflected on the very next heartbeat.
                let current = snapshot(&session);
                for membership in &current.claims.memberships {
                    if let Err(error) = runtime
                        .presence
                        .touch(&membership.org_id, &membership.user_id, &runtime.node_id, &conn_id, beat)
                        .await
                    {
                        tracing::warn!(org = %membership.org_id, error = %error, "WebSocket presence heartbeat failed");
                    }
                }
            }
            changed = runtime.shutdown.changed() => {
                if changed.is_err() || *runtime.shutdown.borrow() {
                    break;
                }
            }
        }
    }
    // Stop the worker and WAIT for it before withdrawing presence: a handler still running (a renewal's presence
    // reconciliation, a hello) could otherwise re-add what cleanup is about to remove.
    shared
        .queue
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .close();
    let _ = stop_tx.send(true);
    if tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .is_err()
    {
        tracing::warn!(conn = %conn_id, "frame worker did not stop before presence cleanup");
    }
    // Mirror of the connect loop, over the LATEST memberships (a renewal may have changed them).
    let latest = snapshot(&session);
    runtime
        .presence_svc
        .withdraw(&latest.claims.memberships, &runtime.node_id, &conn_id)
        .await;
    runtime.hub.remove(&principal, &conn_id).await;
    runtime
        .active
        .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    metrics::gauge!("ws_connections").set(runtime.hub.count() as f64);
}

async fn replay_inner(
    ctx: &WorkerCtx,
    frame: &ClientFrame,
    started: std::time::Instant,
) -> Result<(), ()> {
    let current = snapshot(&ctx.session);
    let principal = &ctx.principal;
    emit_json(
        &ctx.out,
        &ReadyFrame::for_principal(&Principal {
            user_id: current.claims.user_id.clone(),
            org_id: current.claims.org_id.clone(),
            session_id: principal.session_id.clone(),
        }),
    )?;
    // An authoritative presence snapshot, so a (re)connecting client renders correct online/offline state
    // immediately. Best effort: skipped on failure, the client's own presence poll fills it in.
    match ctx
        .presence_svc
        .broadcaster
        .online_snapshot(&current.claims.org_id)
        .await
    {
        Ok(online) => {
            emit_json(
                &ctx.out,
                &ws_gateway::presence_service::snapshot_frame(&current.claims.org_id, &online),
            )?;
        }
        Err(error) => {
            ws_metrics::stage_error(
                ws_metrics::STAGE_HELLO,
                error.to_string().contains("timed out"),
            );
            tracing::debug!(user = %principal.user_id, error = %error, "presence snapshot skipped");
        }
    }
    let supports_replay_failures = frame.caps.iter().any(|cap| cap == "replay.failed");
    let cursor = frame.last_seen_seq.unwrap_or_default();
    if supports_replay_failures {
        if cursor < 0
            || cursor > now_ms().saturating_add(Duration::from_secs(3600).as_millis() as i64)
        {
            ws_metrics::replay_outcome("bad_request");
            emit_json(
                &ctx.out,
                &replay_failed("bad_request", false, started.elapsed()),
            )?;
            return Ok(());
        }
        // The credentials this hello arrived with are no longer valid: not retryable on this socket (the
        // client's renewal/reconnect path owns it).
        if current.claims.is_expired(now_ms() / 1000) {
            ws_metrics::replay_outcome("auth");
            emit_json(&ctx.out, &replay_failed("auth", false, started.elapsed()))?;
            return Ok(());
        }
    }
    let key = outbox_key(ctx.redis_clustered, &principal.user_id);
    let outbox_started = std::time::Instant::now();
    let outbox_read = ctx.redis.replay_outbox(&key, cursor, 100).await;
    ws_gateway::metrics::observe_redis(
        ws_gateway::metrics::PURPOSE_OUTBOX,
        outbox_started,
        outbox_read.is_ok(),
    );
    let (events, truncated) = match outbox_read {
        Ok(result) => result,
        Err(error) => {
            ws_metrics::stage_error(
                ws_metrics::STAGE_HELLO,
                error.to_string().contains("timed out"),
            );
            tracing::warn!(user = %principal.user_id, error = %error, "WebSocket replay read failed");
            ws_metrics::replay_outcome("unavailable");
            if supports_replay_failures {
                emit_json(
                    &ctx.out,
                    &replay_failed("unavailable", true, started.elapsed()),
                )?;
                return Ok(());
            }
            // A legacy client (one that did not announce `replay.failed`) keeps its socket OPEN and simply gets
            // no `replay.done`, exactly as Go does for a Redis read failure: deployed clients reset their
            // backoff on every open, so closing here would turn a Redis blip into a fleet-wide redial loop.
            // (A failed HYDRATE is different and DOES close a legacy client; see below.)
            return Ok(());
        }
    };
    if truncated {
        ws_metrics::replay_truncated();
    }
    // Compact `message.created` references become full events before anything reaches the client. If a
    // reference cannot be resolved NOTHING from this replay is delivered: half a replay would silently skip
    // messages while the client's cursor moves past them.
    let events = match ctx.hydrator.as_deref() {
        Some(hydrator) => match hydrator.hydrate(events).await {
            Ok(events) => events,
            Err(error) => {
                tracing::error!(user = %principal.user_id, error = %error, "replay hydrate failed; nothing from this replay was delivered");
                ws_metrics::replay_outcome("unavailable");
                if supports_replay_failures {
                    emit_json(
                        &ctx.out,
                        &replay_failed("unavailable", true, started.elapsed()),
                    )?;
                    return Ok(());
                }
                return Err(());
            }
        },
        None => events,
    };
    for event in events {
        // Entries are JSON; one that is not valid UTF-8 cannot be a frame and is skipped, not fatal.
        if let Ok(text) = String::from_utf8(event) {
            emit_text(&ctx.out, text)?;
        }
    }
    emit_json(
        &ctx.out,
        &json!({"type":"replay.done","truncated":truncated}),
    )?;
    ws_metrics::replay_outcome("ok");
    Ok(())
}

async fn send_json(socket: &mut WebSocket, value: &impl Serialize) -> Result<(), ()> {
    let text = serde_json::to_string(value).map_err(|_| ())?;
    send_frame(socket, Message::Text(text.into())).await
}

async fn send_frame(socket: &mut WebSocket, message: Message) -> Result<(), ()> {
    tokio::time::timeout(WRITE_TIMEOUT, socket.send(message))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}

/// Counted per outcome: delivered / missing for recipients, and WHY a request was refused.
fn push_rejected(rejection: ws_gateway::push::Rejection) -> RouteError {
    metrics::counter!("ws_push_received_total", "result" => rejection.result).increment(1);
    status_error(StatusCode::from_u16(rejection.status).unwrap_or(StatusCode::UNAUTHORIZED))
}

async fn internal_push(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<PushResult>, RouteError> {
    use ws_gateway::push::{
        Batch, CALLER_HEADER, PUSH_JWT_HEADER, Rejection, authorize_batch, has_payload,
    };
    // Factor one: the shared secret ("an internal caller"), constant time, fail closed when unset.
    if !bliss_internal_auth::matches(
        headers
            .get(bliss_internal_auth::HEADER)
            .and_then(|value| value.to_str().ok()),
        &state.internal_token,
    ) {
        return Err(push_rejected(Rejection {
            result: "unauthorized",
            status: 401,
        }));
    }
    // The body is read before identity is decided: the signed credential is bound to its exact bytes.
    if body.len() > MAX_PUSH_BODY {
        return Err(route_error(StatusCode::BAD_REQUEST, "invalid body"));
    }
    // Factor two: WHICH caller, for THIS body, ONCE.
    let caller = state
        .push
        .authenticate(
            headers
                .get(PUSH_JWT_HEADER)
                .and_then(|value| value.to_str().ok()),
            headers
                .get(CALLER_HEADER)
                .and_then(|value| value.to_str().ok()),
            &body,
        )
        .map_err(push_rejected)?;
    let batch: Batch = serde_json::from_slice(&body)
        .map_err(|_| route_error(StatusCode::BAD_REQUEST, "invalid body"))?;
    authorize_batch(&caller, &batch).map_err(push_rejected)?;

    let mut accepted = 0;
    let mut missing = 0;
    let mut deliver = |delivered: bool| {
        if delivered {
            accepted += 1;
            metrics::counter!("ws_push_received_total", "result" => "delivered").increment(1);
        } else {
            // The user disconnected between the sender reading the routing table and this landing:
            // ordinary, not an error (the event is in their replay outbox).
            missing += 1;
            metrics::counter!("ws_push_received_total", "result" => "missing").increment(1);
        }
    };
    for delivery in &batch.deliveries {
        if delivery.user_id.is_empty() || !has_payload(&delivery.payload) {
            continue;
        }
        let payload = serde_json::to_vec(&delivery.payload)
            .map_err(|_| status_error(StatusCode::INTERNAL_SERVER_ERROR))?;
        deliver(state.hub.deliver_to_user(&delivery.user_id, &payload).await > 0);
    }
    // One payload, many recipients: the presence shape. Handled alongside deliveries, not instead of them.
    if let Some(broadcast) = &batch.broadcast
        && has_payload(&broadcast.payload)
    {
        let payload = serde_json::to_vec(&broadcast.payload)
            .map_err(|_| status_error(StatusCode::INTERNAL_SERVER_ERROR))?;
        for user_id in &broadcast.user_ids {
            if user_id.is_empty() {
                continue;
            }
            deliver(state.hub.deliver_to_user(user_id, &payload).await > 0);
        }
    }
    Ok(Json(PushResult { accepted, missing }))
}

async fn register_node(
    redis: &Redis,
    clustered: bool,
    node_id: &str,
    address: &str,
) -> Result<(), bliss_redis::RedisError> {
    redis
        .set_with_expiry(&node_key(clustered, node_id), address, NODE_TTL_SECONDS)
        .await
}

fn node_key(clustered: bool, node_id: &str) -> String {
    if clustered {
        format!("node:{{{node_id}}}")
    } else {
        format!("node:{node_id}")
    }
}

fn outbox_key(clustered: bool, user_id: &str) -> String {
    if clustered {
        format!("outbox:user:{{{user_id}}}")
    } else {
        format!("outbox:user:{user_id}")
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn env_bool(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| matches!(value.as_str(), "1" | "true" | "TRUE"))
}

/// The bearer token from the `Authorization` header or, failing that, the `?token=` query parameter
/// (`extractToken`).
fn extract_token(headers: &HeaderMap, uri: &axum::http::Uri) -> Option<String> {
    parse_bearer(headers).map(str::to_owned).or_else(|| {
        uri.query().and_then(|query| {
            url::form_urlencoded::parse(query.as_bytes())
                .find_map(|(key, value)| (key == "token").then(|| value.trim().to_owned()))
        })
    })
}

/// `authzStatus`: 503 when Redis cannot vouch for an administrator, 403 for a suspended organization, 401 for
/// anything else (including an unreachable JWKS, which Go also answers 401).
fn authz_status(failure: &bliss_auth::authenticate::AuthFailure) -> StatusCode {
    match failure.detail.as_str() {
        "authorization_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "organization_suspended" => StatusCode::FORBIDDEN,
        _ => StatusCode::UNAUTHORIZED,
    }
}

async fn authenticate_http(
    state: &AppState,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    method: &axum::http::Method,
) -> Result<bliss_auth::authenticate::Principal, RouteError> {
    let authorization = extract_token(headers, uri).map(|token| format!("Bearer {token}"));
    state
        .auth
        .verify_bearer(authorization.as_deref(), method.as_str(), None)
        .await
        .map_err(|failure| status_error(authz_status(&failure)))
}

/// The ids of users currently connected within the caller's org.
async fn presence(
    State(state): State<AppState>,
    method: axum::http::Method,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Json<Vec<String>>, RouteError> {
    let principal = authenticate_http(&state, &headers, &uri, &method).await?;
    match state.presence.online_user_ids(&principal.org_id).await {
        Ok(ids) => Ok(Json(ids)),
        Err(error) => {
            tracing::error!(error = %error, "presence query failed");
            Err(route_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            ))
        }
    }
}

#[derive(serde::Deserialize)]
struct PresenceQuery {
    #[serde(rename = "userIds", default)]
    user_ids: Vec<String>,
}

/// "Which of THESE users are online": the bounded counterpart to `/presence`, reading per-user keys only. POST
/// because the user list is the request.
async fn presence_query(
    State(state): State<AppState>,
    method: axum::http::Method,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Result<Json<Vec<String>>, RouteError> {
    if method != axum::http::Method::POST {
        return Err(route_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "method not allowed",
        ));
    }
    authenticate_http(&state, &headers, &uri, &method).await?;
    if body.len() > MAX_PRESENCE_QUERY_BODY {
        return Err(route_error(StatusCode::BAD_REQUEST, "invalid body"));
    }
    let query: PresenceQuery = serde_json::from_slice(&body)
        .map_err(|_| route_error(StatusCode::BAD_REQUEST, "invalid body"))?;
    if query.user_ids.len() > MAX_PRESENCE_QUERY {
        return Err(route_error(StatusCode::BAD_REQUEST, "too many userIds"));
    }
    // NOT filtered by the caller's org: presence for a user id you already hold is not a disclosure.
    match state.presence.online_among(&query.user_ids).await {
        Ok(online) => Ok(Json(online)),
        Err(error) => {
            tracing::error!(error = %error, "presence query failed");
            Err(route_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            ))
        }
    }
}

/// ICE servers for a WebRTC call; a valid access token is required so only authenticated users can mint TURN
/// credentials.
async fn turn_credentials(
    State(state): State<AppState>,
    method: axum::http::Method,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<axum::response::Response, RouteError> {
    use axum::response::IntoResponse;
    let principal = authenticate_http(&state, &headers, &uri, &method).await?;
    let now = (now_ms() / 1000).max(0);
    let (body, offered) = state.turn.ice_servers(&principal.user_id, now);
    ws_metrics::turn_credentials(if offered {
        ws_metrics::TURN_OFFERED
    } else {
        ws_metrics::TURN_UNAVAILABLE
    });
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        Json(body),
    )
        .into_response())
}

fn app(state: AppState) -> Router {
    let web_origin_for_cors = state.web_origin.clone();
    let router = Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/metrics", get(metrics))
        .route("/ws", get(ws))
        .route("/presence", any(presence))
        .route("/presence/query", any(presence_query))
        .route("/turn-credentials", any(turn_credentials))
        .route("/internal/push", post(internal_push))
        .layer(DefaultBodyLimit::max(MAX_PUSH_BODY))
        .with_state(state);
    // The Go chain, outermost first: requestID, securityHeaders, recoverer, cors, metrics, mux. The metrics layer is
    // INNERMOST on purpose here (unlike the Python-style services): the Go gateway authenticates inside its
    // handlers, there is no auth/rate-limit middleware whose 401/429 it would miss, and a CORS preflight answered by
    // the cors layer is not counted. Route template (`path`), `unmatched` for no route, `/metrics` never counted.
    let web_origin = web_origin_for_cors;
    bliss_http_metrics::go::instrument(router)
        .layer(axum::middleware::from_fn_with_state(web_origin, cors_layer))
        .layer(axum::middleware::from_fn(security_headers_layer))
        .layer(axum::middleware::from_fn(request_id_layer))
}

async fn run() -> Result<(), String> {
    let redis_url = std::env::var("REDIS_CLUSTER_URLS")
        .or_else(|_| std::env::var("REDIS_URL"))
        .unwrap_or_else(|_| "redis://redis:6379/0".to_owned());
    let redis_clustered = redis_url.contains(',');
    if redis_clustered {
        // Key NAMES are hash-tagged for a cluster, but `bliss-redis` speaks to ONE node (a single multiplexed
        // connection): there is no cluster client yet (it needs the `redis` crate's `cluster-async` feature and a
        // dev-host build). Refuse clearly instead of failing obscurely on the first command.
        return Err("REDIS_CLUSTER_URLS lists several nodes, but the Rust gateway has no Redis Cluster client yet (bliss-redis is single-node); see docs/migration/rust/ws-gateway-migration.md".to_owned());
    }
    // The production refusal below must run before ANY Redis/TLS option is read or
    // acted on, not merely before a connection is opened. `open_with_tls` is documented
    // as never connecting today, but that is an accident of its current implementation,
    // not a guarantee — a future change there must not have to remember this ordering.
    let environment = std::env::var("TB_ENV").unwrap_or_else(|_| "development".to_owned());
    if bliss_config::py::is_production(&environment) {
        return Err(
            "Rust gateway is not production-ready: it has never been compiled, tested or validated against the Go \
             gateway (see docs/migration/rust/ws-gateway-migration.md); remove this refusal only after that"
                .to_owned(),
        );
    }
    // `REDIS_CA_CERT` (a PEM path) and `REDIS_TLS_SKIP_VERIFY=1` (testing only), as the Go gateway reads them.
    let redis_tls = bliss_redis::TlsOptions {
        root_ca_pem: match std::env::var("REDIS_CA_CERT") {
            Ok(path) if !path.is_empty() => {
                Some(std::fs::read(&path).map_err(|error| format!("read REDIS_CA_CERT: {error}"))?)
            }
            _ => None,
        },
        insecure: std::env::var("REDIS_TLS_SKIP_VERIFY").is_ok_and(|value| value == "1"),
    };
    let redis = Arc::new(
        Redis::open_with_tls(RedisConfig::guard(redis_url), redis_tls)
            .map_err(|error| error.to_string())?,
    );
    let jwks_url = std::env::var("JWKS_URL")
        .unwrap_or_else(|_| "http://auth-svc:8001/.well-known/jwks.json".to_owned());
    let issuer = std::env::var("JWT_ISSUER").unwrap_or_else(|_| "task-board".to_owned());
    let push_allow_legacy = env_bool("WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH");
    // Verify keys, one per caller role. An invalid configured key is fatal: silently ignoring it would
    // leave the role on the weaker unsigned path.
    let mut verify_keys = std::collections::HashMap::new();
    for (variable, role) in [
        (
            "WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC",
            ws_gateway::push::CALLER_DELIVERY_SVC,
        ),
        (
            "WS_GATEWAY_PUSH_VERIFY_KEY_GATEWAY_PEER",
            ws_gateway::push::CALLER_GATEWAY_PEER,
        ),
    ] {
        match std::env::var(variable) {
            Ok(value) if !value.is_empty() => {
                let key = ws_gateway::push::parse_verify_key(&value)
                    .map_err(|error| format!("{variable}: {error}"))?;
                verify_keys.insert(role.to_owned(), key);
            }
            _ => {}
        }
    }
    // Posture, as the Go gateway reports it: a single gateway has no push callers and an endpoint that
    // rejects everything; the unsigned form is a migration aid that must be switched on explicitly.
    if push_allow_legacy {
        tracing::warn!(
            "push: WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH is set - unsigned internal pushes are accepted for roles without a verify key; remove it once callers sign"
        );
    }
    if verify_keys.is_empty() && !push_allow_legacy {
        tracing::info!(
            "push: no verify keys configured - /internal/push rejects every request (correct for a single gateway)"
        );
    }
    let push = Arc::new(ws_gateway::push::PushAuth::new(
        verify_keys,
        push_allow_legacy,
    ));
    let internal_token = std::env::var("WS_GATEWAY_INTERNAL_TOKEN")
        .map_err(|_| "WS_GATEWAY_INTERNAL_TOKEN is required".to_owned())?;
    if internal_token.is_empty() {
        return Err("WS_GATEWAY_INTERNAL_TOKEN must not be empty".to_owned());
    }
    let authz_url = std::env::var("AUTHZ_REDIS_URL")
        .or_else(|_| std::env::var("REDIS_URL"))
        .unwrap_or_default();
    let guard =
        AuthzGuard::<Redis>::build(&authz_url, &environment, GuardOptions::new("ws-gateway"))
            .map_err(|error| error.to_string())?;
    let auth: AuthFlow = Authenticator::new(
        JwksCache::new(
            HttpJwksFetcher::new(&jwks_url, Duration::from_secs(3)),
            JwksConfig::default(),
        ),
        guard,
        issuer,
    );
    let metrics = ws_metrics::install_recorder().map_err(|error| error.to_string())?;
    ws_metrics::preinit();
    let node_id = std::env::var("WS_NODE_ID").unwrap_or_else(|_| uuid::Uuid::new_v4().to_string());
    // `WS_FANOUT_MODE`: `broadcast` (the DEFAULT, also for anything unrecognised: a typo must leave the
    // gateway serving traffic the way it always has) or `routed`.
    let routed = std::env::var("WS_FANOUT_MODE")
        .is_ok_and(|value| value.trim().eq_ignore_ascii_case("routed"));
    // `WS_ADVERTISE_ADDR` (Go), with the earlier Rust name accepted. Registration happens whenever an address
    // is configured (routed delivery needs it, and so do RTC and presence in either mode).
    let node_address = std::env::var("WS_ADVERTISE_ADDR")
        .or_else(|_| std::env::var("WS_NODE_ADDRESS"))
        .ok()
        .map(|address| ws_gateway::peer::normalize_addr(&address))
        .filter(|address| !address.is_empty());
    if routed && node_address.is_none() {
        return Err("WS_FANOUT_MODE=routed requires WS_ADVERTISE_ADDR: delivery-svc has no other way to reach this pod".to_owned());
    }
    if let Some(address) = &node_address {
        register_node(&redis, redis_clustered, &node_id, address)
            .await
            .map_err(|error| format!("register gateway node: {error}"))?;
    }

    // Replay hydration: `message.created` is stored in the outbox as a compact reference and rebuilt by
    // messaging-svc before it reaches a client (`TB_MESSAGING_INTERNAL_BASE` / `MESSAGING_INTERNAL_TOKEN`).
    let hydrator = Arc::new(ws_gateway::hydrate::Hydrator::new(
        std::env::var("TB_MESSAGING_INTERNAL_BASE")
            .unwrap_or_else(|_| "http://messaging-svc:8004".to_owned()),
        std::env::var("MESSAGING_INTERNAL_TOKEN").unwrap_or_default(),
    )?);
    let hub = Arc::new(Hub::new());
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // Presence transitions: batch window, snapshot TTL and offline grace (Go defaults 200 ms / 300 ms / 5 s).
    // Cross-node delivery (presence transitions, later signalling). A node that advertises an address can be
    // pushed to by peers and pushes to them: SIGNED, with the `ws-gateway-peer` role. There is no unsigned
    // fallback: advertising an address without a signing key is refused unless the operator explicitly opted
    // into the deprecated unsigned form (the Go gateway only logs an error here and continues).
    let peer_signing_key = match std::env::var("WS_GATEWAY_PUSH_SIGNING_KEY") {
        Ok(value) if !value.trim().is_empty() => Some(Arc::new(
            ws_gateway::push::SigningKey::parse(value.trim())
                .map_err(|error| format!("WS_GATEWAY_PUSH_SIGNING_KEY: {error}"))?,
        )),
        _ => None,
    };
    let peer = if node_address.is_some() {
        if peer_signing_key.is_none() && !push_allow_legacy {
            return Err("WS_ADVERTISE_ADDR is set but WS_GATEWAY_PUSH_SIGNING_KEY is not: this node's cross-node pushes would be rejected by peers (set the key, or WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH to opt into the deprecated unsigned form)".to_owned());
        }
        ws_gateway::peer::PeerFanout::with_peers(
            Arc::clone(&hub),
            Arc::clone(&redis),
            redis_clustered,
            node_id.clone(),
            internal_token.clone(),
            peer_signing_key,
        )?
    } else {
        tracing::warn!(
            "WS_ADVERTISE_ADDR is not set: this node is not reachable by others. Fine for a single gateway; on a fleet, presence and calls between users on different nodes will not be delivered"
        );
        ws_gateway::peer::PeerFanout::local_only(
            Arc::clone(&hub),
            Arc::clone(&redis),
            redis_clustered,
            node_id.clone(),
        )
    };
    let presence_svc = PresenceService::new(
        Arc::clone(&peer),
        PresenceStore::new(redis.clone(), redis_clustered),
        Duration::from_millis(env_usize("WS_PRESENCE_BATCH_MS", 200) as u64),
        Duration::from_millis(env_usize("WS_PRESENCE_SNAPSHOT_TTL_MS", 300) as u64),
        Duration::from_millis(env_usize("WS_PRESENCE_OFFLINE_GRACE_MS", 5000) as u64),
    );
    // `WS_TOKEN_RENEW_LEAD_SECONDS` (default 60; 0 disables the request and restores close-at-expiry),
    // floored at two ping intervals at the point of use.
    let renew_lead = renew::effective_renew_lead(
        Duration::from_secs(env_usize(
            "WS_TOKEN_RENEW_LEAD_SECONDS",
            renew::DEFAULT_RENEW_LEAD_SECONDS as usize,
        ) as u64),
        PING_INTERVAL,
    );
    ws_metrics::token_renew_lead(renew_lead.as_secs_f64());
    // Delivery acks go to messaging-svc's internal endpoint; `message.ack` frames are batched per recipient.
    let acks = AckDispatcher::new(
        std::env::var("TB_MESSAGING_INTERNAL_BASE")
            .unwrap_or_else(|_| "http://messaging-svc:8004".to_owned()),
        std::env::var("MESSAGING_INTERNAL_TOKEN").unwrap_or_default(),
    )?;
    let ack_task = tokio::spawn(Arc::clone(&acks).run(shutdown_rx.clone()));
    let state = AppState {
        presence: PresenceStore::new(redis.clone(), redis_clustered),
        presence_svc: Arc::clone(&presence_svc),
        signalling: Some(Arc::new(ws_gateway::signalling::Dispatcher::new(
            PresenceStore::new(redis.clone(), redis_clustered),
            ws_gateway::blocklist::BlocklistClient::new(
                std::env::var("TB_MESSAGING_INTERNAL_BASE")
                    .unwrap_or_else(|_| "http://messaging-svc:8004".to_owned()),
                std::env::var("MESSAGING_INTERNAL_TOKEN").unwrap_or_default(),
            )?,
            Arc::clone(&peer),
        ))),
        active: Arc::clone(&active),
        renew_lead,
        turn: Arc::new(TurnConfig::from_env()),
        acks: Some(acks),
        // Idle buckets are dropped after ten minutes; at most 100k users are tracked.
        hello_budget: Arc::new(UserBudget::hello(Duration::from_secs(600), 100_000)),
        auth: Arc::new(auth),
        hub: hub.clone(),
        redis: redis.clone(),
        metrics,
        hydrator: Some(hydrator),
        web_origin: std::env::var("WEB_ORIGIN")
            .unwrap_or_else(|_| "http://localhost:5173".to_owned()),
        internal_token,
        push,
        redis_clustered,
        node_id: node_id.clone(),
        shutdown: shutdown_rx.clone(),
        max_connections: env_usize("WS_MAX_CONNECTIONS", 12_000),
        max_connections_per_user: env_usize("WS_MAX_CONNS_PER_USER", 20),
    };

    // Kafka fan-out. broadcast: this pod runs its own consumer under a group id that is unique per pod AND
    // stable across restarts, receives EVERY event and discards those it does not hold; routed: no consumer,
    // delivery-svc pushes only this pod's users' events. Both may run at once during a migration (delivery is
    // idempotent, clients dedupe on eventId).
    let brokers: Vec<String> = std::env::var("KAFKA_BROKERS")
        .unwrap_or_else(|_| "kafka:9092".to_owned())
        .split(',')
        .map(str::trim)
        .filter(|broker| !broker.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let security =
        bliss_kafka::security::SecurityConfig::from_env(&bliss_config::Env::from_process())
            .map_err(|error| error.to_string())?;
    let mut background = Vec::new();
    if routed {
        tracing::info!(advertise = ?node_address, "fan-out mode: routed");
    } else {
        // An empty id would be worse than the bug it avoids: every pod would share ONE group, Kafka would give
        // each partition to exactly one of them, and a pod would stop receiving events for users it holds.
        let hostname = std::env::var("HOSTNAME")
            .ok()
            .or_else(|| std::fs::read_to_string("/etc/hostname").ok());
        let explicit_group = std::env::var("WS_BROADCAST_GROUP_ID").ok();
        let group_id = ws_gateway::fanout::broadcast_group_id(explicit_group.as_deref(), hostname.as_deref())
            .ok_or_else(|| {
                "broadcast fan-out needs a stable per-pod consumer group and the hostname was unreadable: set \
                 WS_BROADCAST_GROUP_ID to something unique per pod and stable across its restarts, or use \
                 WS_FANOUT_MODE=routed"
                    .to_owned()
            })?;
        let park_topic = ws_gateway::delivery::park_topic_from_env(
            std::env::var("WS_FANOUT_PARK_TOPIC").ok().as_deref(),
        );
        let park_after = std::env::var("WS_FANOUT_PARK_AFTER_S")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
            .map_or(
                ws_gateway::delivery::DEFAULT_PARK_AFTER,
                Duration::from_secs,
            );
        let parking = match &park_topic {
            None => {
                metrics::gauge!(ws_gateway::metrics::PARKING_ENABLED).set(0.0);
                tracing::warn!(
                    "WS_FANOUT_PARK_TOPIC is empty: replay-outbox parking is DISABLED; a write that can never succeed will hold its partition's offset indefinitely"
                );
                None
            }
            Some(topic) => {
                match ws_gateway::delivery::check_park_topic(&brokers, &security, topic).await {
                    Ok(()) => {}
                    Err(ws_gateway::delivery::TopicCheck::Missing) => {
                        return Err(format!(
                            "replay-outbox parking is enabled but its topic {topic} does not exist; create it (infra/kafka/create-topics.sh) or set WS_FANOUT_PARK_TOPIC= to disable parking"
                        ));
                    }
                    Err(ws_gateway::delivery::TopicCheck::Unverified(error)) => {
                        tracing::warn!(topic = %topic, error = %error, "could not verify the parked topic at startup; continuing");
                    }
                }
                metrics::gauge!(ws_gateway::metrics::PARKING_ENABLED).set(1.0);
                Some(ws_gateway::route_consumer::Parking {
                    parker: ws_gateway::park::KafkaParker::new(
                        brokers.clone(),
                        topic.clone(),
                        security.clone(),
                    ),
                    policy: ws_gateway::park::ParkPolicy {
                        rejected_attempts: ws_gateway::park::DEFAULT_PARK_POLICY.rejected_attempts,
                        after: park_after,
                    },
                })
            }
        };
        tracing::info!(group = %group_id, "fan-out mode: broadcast (this pod consumes the entire event stream)");
        if explicit_group
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        {
            tracing::warn!(
                "WS_BROADCAST_GROUP_ID is unset: the hostname is stable across a container restart but NOT across a Deployment rollout, which mints new pod names; the new pod then starts a new group at the tip and events published between the old pod stopping and the new one joining never reach anybody's catch-up buffer"
            );
        }
        let fanout = ws_gateway::fanout::Fanout::new(
            Arc::clone(&hub),
            Arc::new(ws_gateway::router::OutboxWriter::new(
                Arc::clone(&redis),
                redis_clustered,
            )),
            brokers.clone(),
            group_id,
            security.clone(),
            parking,
        );
        background.push(fanout.spawn(shutdown_rx.clone()));
    }
    // Session revocation: close this node's sockets of a revoked session (every mode).
    background.push(ws_gateway::revoke::spawn(
        Arc::clone(&hub),
        brokers.clone(),
        node_id.clone(),
        security.clone(),
        shutdown_rx.clone(),
    ));

    // Authorization announcements (`authz:changed`, `orgsusp:changed`, Redis pub/sub on the AUTHORIZATION Redis):
    // the fast path that closes a revoked holder's sockets at once; the per-ping re-check is the backstop.
    let authz_redis = if authz_url.is_empty() {
        None
    } else {
        Some(Arc::new(
            Redis::open(RedisConfig::guard(authz_url.clone()))
                .map_err(|error| error.to_string())?,
        ))
    };
    background.push(ws_gateway::authz_watch::spawn(
        authz_redis,
        Arc::clone(&hub),
        shutdown_rx.clone(),
    ));

    let node_redis = redis.clone();
    let node_id_for_task = node_id.clone();
    let node_address_for_task = node_address.clone();
    let mut node_shutdown = shutdown_rx;
    let node_refresh = tokio::spawn(async move {
        let mut interval = tokio::time::interval(NODE_HEARTBEAT);
        interval.tick().await;
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    let Some(address) = &node_address_for_task else { continue };
                    if let Err(error) = register_node(&node_redis, redis_clustered, &node_id_for_task, address).await {
                        tracing::warn!(error = %error, "gateway node registry refresh failed");
                    }
                }
                changed = node_shutdown.changed() => {
                    if changed.is_err() || *node_shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    });

    let port = std::env::var("PORT")
        .unwrap_or_else(|_| "8080".to_owned())
        .parse::<u16>()
        .map_err(|_| "invalid PORT".to_owned())?;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|error| error.to_string())?;
    let local_address = listener.local_addr().map_err(|error| error.to_string())?;
    tracing::info!(%node_id, node_address = ?node_address, %local_address, "Rust WebSocket gateway listening");

    let shutdown_hub = hub.clone();
    let shutdown_signal = shutdown_tx.clone();
    // SIGTERM (docker stop / Kubernetes) as well as Ctrl-C: see `ws_gateway::shutdown` (F-ws-01).
    let signal = ws_gateway::shutdown::shutdown_signal();
    let shutdown = async move {
        signal.await;
        let _ = shutdown_signal.send(true);
        shutdown_hub.close_all().await;
    };
    let server_result = axum::serve(listener, app(state))
        .with_graceful_shutdown(shutdown)
        .await;
    let _ = shutdown_tx.send(true);
    hub.close_all().await;
    // Wait (bounded) for every socket's cleanup so presence is withdrawn before the grace actions are forced.
    let cleanup_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while active.load(std::sync::atomic::Ordering::SeqCst) > 0
        && tokio::time::Instant::now() < cleanup_deadline
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if active.load(std::sync::atomic::Ordering::SeqCst) > 0 {
        tracing::warn!(
            open = active.load(std::sync::atomic::Ordering::SeqCst),
            "shutdown: connections still cleaning up"
        );
    }
    // Run the waiting offline decisions now and flush the presence batches.
    presence_svc.stop().await;
    metrics::gauge!("ws_connections").set(0.0);
    let _ = node_refresh.await;
    for task in background {
        let _ = task.await;
    }
    // The dispatcher's final drain runs on the shutdown signal sent above.
    let _ = ack_task.await;
    if node_address.is_some()
        && let Err(error) = redis.del(&node_key(redis_clustered, &node_id)).await
    {
        tracing::warn!(error = %error, "gateway node deregistration failed");
    }
    server_result.map_err(|error| error.to_string())
}

/// `ws-gateway healthcheck`: container health probe. The runtime image has no wget/curl, so the binary probes
/// itself: exit 0 only on an HTTP 200 from `/readyz` on `$PORT` (default 8080), the same contract as the legacy
/// `wget -q -O /dev/null http://localhost:8080/readyz`. Refused, timed out or non-200 all exit 1.
fn healthcheck() -> std::process::ExitCode {
    use std::io::{Read, Write};
    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8080);
    let result = (|| -> std::io::Result<bool> {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let timeout = Duration::from_secs(4);
        let mut stream = std::net::TcpStream::connect_timeout(&address, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.write_all(b"GET /readyz HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response)?;
        Ok(response.starts_with(b"HTTP/1.1 200") || response.starts_with(b"HTTP/1.0 200"))
    })();
    if result.unwrap_or(false) {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck();
    }
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init()
        .ok();
    if let Err(error) = run().await {
        eprintln!("ws-gateway: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
    use bliss_authz::{AuthzGuard, GuardOptions};
    use futures_util::{SinkExt, StreamExt};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::Message as ClientMessage;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    fn test_state(hub: Arc<Hub>, redis: Arc<Redis>) -> (AppState, watch::Sender<bool>) {
        test_state_with_jwks(hub, redis, "http://127.0.0.1:1/jwks")
    }

    fn test_state_with_jwks(
        hub: Arc<Hub>,
        redis: Arc<Redis>,
        jwks_url: &str,
    ) -> (AppState, watch::Sender<bool>) {
        static METRICS: std::sync::OnceLock<metrics_exporter_prometheus::PrometheusHandle> =
            std::sync::OnceLock::new();
        let guard = AuthzGuard::<Redis>::build("", "development", GuardOptions::new("ws-gateway"))
            .expect("disabled test authz guard");
        let auth = Authenticator::new(
            JwksCache::new(
                HttpJwksFetcher::new(jwks_url, Duration::from_secs(1)),
                JwksConfig::default(),
            ),
            guard,
            "test",
        );
        let (shutdown_tx, shutdown) = watch::channel(false);
        let redis_for_presence = Arc::clone(&redis);
        let hub_for_presence = Arc::clone(&hub);
        (
            AppState {
                auth: Arc::new(auth),
                hub,
                redis,
                metrics: METRICS
                    .get_or_init(|| {
                        ws_gateway::ws_metrics::install_recorder().expect("test metrics recorder")
                    })
                    .clone(),
                hydrator: None,
                presence: PresenceStore::new(Arc::clone(&redis_for_presence), false),
                renew_lead: Duration::from_secs(60),
                presence_svc: PresenceService::new(
                    ws_gateway::peer::PeerFanout::local_only(
                        Arc::clone(&hub_for_presence),
                        Arc::clone(&redis_for_presence),
                        false,
                        "node-test".to_owned(),
                    ),
                    PresenceStore::new(Arc::clone(&redis_for_presence), false),
                    Duration::ZERO,
                    Duration::ZERO,
                    Duration::ZERO,
                ),
                signalling: None,
                active: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                turn: Arc::new(TurnConfig::default()),
                acks: None,
                hello_budget: Arc::new(UserBudget::hello(Duration::from_secs(600), 1000)),
                web_origin: "http://localhost:5173".to_owned(),
                internal_token: "unit-test-secret".to_owned(),
                push: Arc::new(ws_gateway::push::PushAuth::new(
                    std::collections::HashMap::new(),
                    true,
                )),
                redis_clustered: false,
                node_id: "node-test".to_owned(),
                shutdown,
                max_connections: 10,
                max_connections_per_user: 10,
            },
            shutdown_tx,
        )
    }

    #[test]
    fn tenant_keys_are_cluster_tagged_without_changing_single_node_keys() {
        assert_eq!(
            presence_store::user_key(false, "user-1"),
            "presence:u:user-1"
        );
        assert_eq!(
            presence_store::user_key(true, "user-1"),
            "presence:u:{user-1}"
        );
        assert_eq!(node_key(true, "node-1"), "node:{node-1}");
        assert_eq!(outbox_key(true, "user-1"), "outbox:user:{user-1}");
    }

    #[test]
    fn peer_event_vocabulary_is_not_accepted_from_delivery_role() {
        use ws_gateway::push::is_peer_frame;
        assert!(is_peer_frame("rtc.offer"));
        assert!(is_peer_frame("presence.online"));
        assert!(!is_peer_frame("message.created"));
    }

    #[test]
    fn the_token_comes_from_the_bearer_header_or_the_token_query_parameter() {
        let uri: axum::http::Uri = "/presence?token=%20from-query%20".parse().unwrap();
        assert_eq!(
            extract_token(&HeaderMap::new(), &uri).as_deref(),
            Some("from-query")
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_static("bearer from-header"),
        );
        assert_eq!(
            extract_token(&headers, &uri).as_deref(),
            Some("from-header")
        );
        let plain: axum::http::Uri = "/presence".parse().unwrap();
        assert_eq!(extract_token(&HeaderMap::new(), &plain), None);
    }

    #[test]
    fn only_authorization_outages_and_suspension_change_the_http_status() {
        let failure = |status: u16, detail: &str| bliss_auth::authenticate::AuthFailure {
            status,
            detail: detail.to_owned(),
            reason: String::new(),
        };
        assert_eq!(
            authz_status(&failure(503, "authorization_unavailable")),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            authz_status(&failure(403, "organization_suspended")),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            authz_status(&failure(401, "stale_authorization")),
            StatusCode::UNAUTHORIZED
        );
        // Go answers 401 even when the JWKS cannot be fetched.
        assert_eq!(
            authz_status(&failure(503, "auth keys unavailable")),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn presence_query_refuses_other_methods_before_authentication() {
        let redis = Arc::new(Redis::open(RedisConfig::guard("redis://127.0.0.1:1/0")).unwrap());
        let (state, _shutdown_tx) = test_state(Arc::new(Hub::new()), redis);
        let result = presence_query(
            State(state),
            axum::http::Method::GET,
            HeaderMap::new(),
            "/presence/query".parse().unwrap(),
            Bytes::new(),
        )
        .await;
        assert_eq!(
            result.err().map(|error| error.0),
            Some(StatusCode::METHOD_NOT_ALLOWED)
        );
    }

    #[tokio::test]
    async fn internal_push_requires_secret_and_routes_only_allowed_event_shapes() {
        let hub = Arc::new(Hub::new());
        let (outbound, mut receiver) = mpsc::channel(SEND_QUEUE_CAPACITY);
        let principal = Principal {
            user_id: "user-1".to_owned(),
            org_id: "org-1".to_owned(),
            session_id: None,
        };
        assert!(
            hub.add(
                Connection {
                    conn_id: "connection-1".to_owned(),
                    principal,
                    outbound,
                    close: Default::default(),
                    authz_version: Default::default(),
                },
                10,
                10,
            )
            .await
        );
        let redis = Arc::new(Redis::open(RedisConfig::guard("redis://127.0.0.1:1/0")).unwrap());
        let (state, _shutdown_tx) = test_state(hub, redis);
        let body = Bytes::from_static(
            br#"{"deliveries":[{"userId":"user-1","payload":{"type":"message.created","eventId":"e1"}}]}"#,
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            bliss_internal_auth::HEADER,
            HeaderValue::from_static("unit-test-secret"),
        );
        headers.insert(
            "X-Internal-Caller",
            HeaderValue::from_static("delivery-svc"),
        );
        let Json(result) = internal_push(State(state.clone()), headers.clone(), body.clone())
            .await
            .unwrap();
        assert_eq!(result.accepted, 1);
        assert_eq!(result.missing, 0);
        assert_eq!(
            String::from_utf8(receiver.recv().await.unwrap()).unwrap(),
            r#"{"type":"message.created","eventId":"e1"}"#
        );

        headers.insert(
            bliss_internal_auth::HEADER,
            HeaderValue::from_static("wrong"),
        );
        let error = internal_push(State(state.clone()), headers, body)
            .await
            .unwrap_err();
        assert_eq!(error.0, StatusCode::UNAUTHORIZED);
        assert_eq!(error.1, "Unauthorized\n");

        let forbidden = Bytes::from_static(
            br#"{"deliveries":[{"userId":"user-1","payload":{"type":"message.created"}},{"userId":"user-1","payload":{"type":"rtc.offer"}}]}"#,
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            bliss_internal_auth::HEADER,
            HeaderValue::from_static("unit-test-secret"),
        );
        headers.insert(
            "X-Internal-Caller",
            HeaderValue::from_static("delivery-svc"),
        );
        let error = internal_push(State(state), headers, forbidden)
            .await
            .unwrap_err();
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        assert_eq!(error.1, "Forbidden\n");
        assert!(
            receiver.try_recv().is_err(),
            "rejected batch must not partially deliver"
        );
    }

    #[tokio::test]
    async fn websocket_handshake_rejects_bad_origin_before_auth() {
        let redis = Arc::new(Redis::open(RedisConfig::guard("redis://127.0.0.1:1/0")).unwrap());
        let (state, _shutdown_tx) = test_state(Arc::new(Hub::new()), redis);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app(state)).await.unwrap();
        });
        let client = reqwest::Client::builder().http1_only().build().unwrap();
        let request = |origin: &'static str| {
            client
                .get(format!("http://{address}/ws"))
                .header("origin", origin)
                .header("connection", "Upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        };

        let rejected = request("https://evil.example").send().await.unwrap();
        assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
        assert_eq!(rejected.text().await.unwrap(), "forbidden\n");
        let missing_token = request("http://localhost:5173").send().await.unwrap();
        assert_eq!(missing_token.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(missing_token.text().await.unwrap(), "Unauthorized\n");
        server.abort();
    }

    #[tokio::test]
    async fn authenticated_websocket_accepts_a_valid_jwt_and_handles_ping() {
        use base64::Engine as _;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;

        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let jwks = json!({
            "keys": [{
                "kty": "OKP",
                "crv": "Ed25519",
                "kid": "gateway-test",
                "x": URL_SAFE_NO_PAD.encode(key.public_key().as_ref())
            }]
        });
        let jwks_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let jwks_address = jwks_listener.local_addr().unwrap();
        let jwks_app = Router::new().route(
            "/jwks",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        );
        let jwks_server = tokio::spawn(async move {
            axum::serve(jwks_listener, jwks_app).await.unwrap();
        });

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let header = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({"alg":"EdDSA","kid":"gateway-test","typ":"JWT"})).unwrap(),
        );
        let claims = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({
                "sub":"user-1",
                "org_id":"org-1",
                "iss":"test",
                "iat":now - 1,
                "exp":now + 300
            }))
            .unwrap(),
        );
        let signing_input = format!("{header}.{claims}");
        let signature = URL_SAFE_NO_PAD.encode(key.sign(signing_input.as_bytes()).as_ref());
        let token = format!("{signing_input}.{signature}");

        let redis = Arc::new(Redis::open(RedisConfig::guard("redis://127.0.0.1:1/0")).unwrap());
        let (state, _shutdown_tx) = test_state_with_jwks(
            Arc::new(Hub::new()),
            redis,
            &format!("http://{jwks_address}/jwks"),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app(state)).await.unwrap();
        });

        let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
        request
            .headers_mut()
            .insert("origin", HeaderValue::from_static("http://localhost:5173"));
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        let (mut socket, response) = tokio_tungstenite::connect_async(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        socket
            .send(ClientMessage::Text(r#"{"type":"ping"}"#.into()))
            .await
            .unwrap();
        let response = tokio::time::timeout(Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(response, ClientMessage::Text(r#"{"type":"pong"}"#.into()));

        socket.close(None).await.unwrap();
        server.abort();
        jwks_server.abort();
    }
}
