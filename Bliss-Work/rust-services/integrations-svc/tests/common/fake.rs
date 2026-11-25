//! An in-process provider that enforces the rules a real OAuth/Slack/Gmail/Graph server enforces
//! (PKCE, single-use and expiring authorization codes, client-secret checks, refresh-token
//! rotation, throttling), plus fault injection and a request log.
//!
//! It is a TEST DOUBLE: passing against it is not real-provider parity.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct Req {
    pub path: String,
    pub authorization: Option<String>,
    pub form: HashMap<String, String>,
    pub json: Value,
}

#[derive(Clone, Debug)]
pub struct CodeInfo {
    pub challenge: String,
    pub redirect_uri: String,
    pub client_id: String,
    pub client_secret: String,
    pub expires_at: Instant,
    pub used: bool,
    pub identity: Value,
    pub refresh_token: Option<String>,
    pub expires_in: i64,
    pub scope: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RefreshInfo {
    pub valid: bool,
    pub rotate: bool,
    pub identity: Value,
    pub expires_in: i64,
    pub client_secret: String,
}

#[derive(Clone, Debug, Default)]
pub struct Fault {
    pub status: Option<u16>,
    pub retry_after: Option<String>,
    pub body: Option<Value>,
    pub delay: Option<Duration>,
    /// Apply to the next N requests only (None = every request).
    pub remaining: Option<u32>,
}

#[derive(Default)]
pub struct FakeState {
    pub log: Vec<Req>,
    pub codes: HashMap<String, CodeInfo>,
    pub refresh: HashMap<String, RefreshInfo>,
    pub access: HashMap<String, Value>,
    pub faults: HashMap<String, Fault>,
    pub slack_tokens: HashSet<String>,
    pub counter: u64,
}

#[derive(Clone)]
pub struct Fake {
    pub addr: SocketAddr,
    pub state: Arc<Mutex<FakeState>>,
}

impl Fake {
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn calls(&self, path_prefix: &str) -> Vec<Req> {
        self.state
            .lock()
            .unwrap()
            .log
            .iter()
            .filter(|r| r.path.starts_with(path_prefix))
            .cloned()
            .collect()
    }

    pub fn fault(&self, key: &str, fault: Fault) {
        self.state
            .lock()
            .unwrap()
            .faults
            .insert(key.to_owned(), fault);
    }

    pub fn clear_faults(&self) {
        self.state.lock().unwrap().faults.clear();
    }

    /// Register an authorization code as the provider's consent screen would have issued it.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_code(
        &self,
        code: &str,
        challenge: &str,
        redirect_uri: &str,
        client_id: &str,
        client_secret: &str,
        identity: Value,
        refresh_token: Option<&str>,
    ) {
        self.state.lock().unwrap().codes.insert(
            code.to_owned(),
            CodeInfo {
                challenge: challenge.to_owned(),
                redirect_uri: redirect_uri.to_owned(),
                client_id: client_id.to_owned(),
                client_secret: client_secret.to_owned(),
                expires_at: Instant::now() + Duration::from_secs(600),
                used: false,
                identity,
                refresh_token: refresh_token.map(str::to_owned),
                expires_in: 3600,
                scope: None,
            },
        );
    }

    pub fn expire_code(&self, code: &str) {
        if let Some(info) = self.state.lock().unwrap().codes.get_mut(code) {
            info.expires_at = Instant::now() - Duration::from_secs(1);
        }
    }

    pub fn add_refresh_token(
        &self,
        token: &str,
        identity: Value,
        rotate: bool,
        client_secret: &str,
    ) {
        self.state.lock().unwrap().refresh.insert(
            token.to_owned(),
            RefreshInfo {
                valid: true,
                rotate,
                identity,
                expires_in: 3600,
                client_secret: client_secret.to_owned(),
            },
        );
    }

    pub fn revoke_refresh_token(&self, token: &str) {
        if let Some(info) = self.state.lock().unwrap().refresh.get_mut(token) {
            info.valid = false;
        }
    }

    pub fn allow_slack_token(&self, token: &str) {
        self.state
            .lock()
            .unwrap()
            .slack_tokens
            .insert(token.to_owned());
    }
}

type Shared = Arc<Mutex<FakeState>>;

fn record(
    state: &Shared,
    path: &str,
    headers: &HeaderMap,
    form: HashMap<String, String>,
    json: Value,
) {
    state.lock().unwrap().log.push(Req {
        path: path.to_owned(),
        authorization: headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
        form,
        json,
    });
}

/// Apply an injected fault: sleeps, then maybe returns the faulty response.
async fn faulted(state: &Shared, key: &str) -> Option<Response> {
    let fault = {
        let mut guard = state.lock().unwrap();
        let fault = guard.faults.get_mut(key)?;
        if let Some(remaining) = fault.remaining.as_mut() {
            if *remaining == 0 {
                return None;
            }
            *remaining -= 1;
        }
        fault.clone()
    };
    if let Some(delay) = fault.delay {
        tokio::time::sleep(delay).await;
    }
    let status = fault.status?;
    let mut response = (
        StatusCode::from_u16(status).unwrap(),
        axum::Json(
            fault
                .body
                .unwrap_or_else(|| json!({"error": {"message": "injected"}})),
        ),
    )
        .into_response();
    if let Some(retry) = fault.retry_after {
        response
            .headers_mut()
            .insert("retry-after", retry.parse().unwrap());
    }
    Some(response)
}

fn json_response(status: u16, body: Value) -> Response {
    (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response()
}

fn next_id(state: &Shared) -> u64 {
    let mut guard = state.lock().unwrap();
    guard.counter += 1;
    guard.counter
}

async fn token(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(_tenant): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    token_inner(state, headers, form).await
}

async fn token_plain(
    State(state): State<Shared>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    token_inner(state, headers, form).await
}

async fn token_inner(state: Shared, headers: HeaderMap, form: HashMap<String, String>) -> Response {
    record(&state, "/token", &headers, form.clone(), Value::Null);
    if let Some(response) = faulted(&state, "token").await {
        return response;
    }
    let get = |k: &str| form.get(k).cloned().unwrap_or_default();
    match get("grant_type").as_str() {
        "authorization_code" => {
            let n = next_id(&state);
            let mut guard = state.lock().unwrap();
            let Some(info) = guard.codes.get(&get("code")).cloned() else {
                return json_response(
                    400,
                    json!({"error": "invalid_grant", "error_description": "Malformed auth code."}),
                );
            };
            if info.client_id != get("client_id") || info.client_secret != get("client_secret") {
                return json_response(
                    401,
                    json!({"error": "invalid_client", "error_description": "Unauthorized"}),
                );
            }
            if info.used {
                return json_response(
                    400,
                    json!({"error": "invalid_grant", "error_description": "Bad Request"}),
                );
            }
            if Instant::now() > info.expires_at {
                return json_response(
                    400,
                    json!({"error": "invalid_grant", "error_description": "Expired authorization code."}),
                );
            }
            if info.redirect_uri != get("redirect_uri") {
                return json_response(400, json!({"error": "redirect_uri_mismatch"}));
            }
            let verifier = get("code_verifier");
            let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            if computed != info.challenge {
                return json_response(
                    400,
                    json!({"error": "invalid_grant", "error_description": "Invalid code verifier."}),
                );
            }
            if let Some(entry) = guard.codes.get_mut(&get("code")) {
                entry.used = true;
            }
            let access = format!("at-{n}");
            guard.access.insert(access.clone(), info.identity.clone());
            let mut body = json!({
                "access_token": access,
                "expires_in": info.expires_in,
                "token_type": "Bearer",
            });
            if let Some(scope) = &info.scope {
                body["scope"] = json!(scope);
            }
            if let Some(refresh) = &info.refresh_token {
                body["refresh_token"] = json!(refresh);
                guard.refresh.insert(
                    refresh.clone(),
                    RefreshInfo {
                        valid: true,
                        rotate: false,
                        identity: info.identity.clone(),
                        expires_in: info.expires_in,
                        client_secret: info.client_secret.clone(),
                    },
                );
            }
            json_response(200, body)
        }
        "refresh_token" => {
            let n = next_id(&state);
            let mut guard = state.lock().unwrap();
            let rt = get("refresh_token");
            let Some(info) = guard.refresh.get(&rt).cloned() else {
                return json_response(
                    400,
                    json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."}),
                );
            };
            if !info.valid {
                return json_response(
                    400,
                    json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."}),
                );
            }
            if info.client_secret != get("client_secret") {
                return json_response(401, json!({"error": "invalid_client"}));
            }
            let access = format!("at-r{n}");
            guard.access.insert(access.clone(), info.identity.clone());
            let mut body = json!({"access_token": access, "expires_in": info.expires_in, "token_type": "Bearer"});
            if info.rotate {
                if let Some(entry) = guard.refresh.get_mut(&rt) {
                    entry.valid = false;
                }
                let new_rt = format!("rt-rot-{n}");
                guard.refresh.insert(
                    new_rt.clone(),
                    RefreshInfo {
                        valid: true,
                        ..info
                    },
                );
                body["refresh_token"] = json!(new_rt);
            }
            json_response(200, body)
        }
        _ => json_response(400, json!({"error": "unsupported_grant_type"})),
    }
}

async fn userinfo(State(state): State<Shared>, headers: HeaderMap) -> Response {
    record(&state, "/userinfo", &headers, HashMap::new(), Value::Null);
    if let Some(response) = faulted(&state, "userinfo").await {
        return response;
    }
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned();
    match state.lock().unwrap().access.get(&bearer) {
        Some(identity) => json_response(200, identity.clone()),
        None => json_response(401, json!({"error": "invalid_token"})),
    }
}

async fn revoke(
    State(state): State<Shared>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    record(&state, "/revoke", &headers, form, Value::Null);
    if let Some(response) = faulted(&state, "revoke").await {
        return response;
    }
    json_response(200, json!({}))
}

async fn slack_auth_test(State(state): State<Shared>, headers: HeaderMap) -> Response {
    record(
        &state,
        "/slack/auth.test",
        &headers,
        HashMap::new(),
        Value::Null,
    );
    if let Some(response) = faulted(&state, "slack.auth_test").await {
        return response;
    }
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned();
    if state.lock().unwrap().slack_tokens.contains(&bearer) {
        json_response(
            200,
            json!({"ok": true, "team": "Acme", "team_id": "T-ACME", "user_id": "U1"}),
        )
    } else {
        json_response(200, json!({"ok": false, "error": "invalid_auth"}))
    }
}

async fn slack_revoke(State(state): State<Shared>, headers: HeaderMap) -> Response {
    record(
        &state,
        "/slack/auth.revoke",
        &headers,
        HashMap::new(),
        Value::Null,
    );
    if let Some(response) = faulted(&state, "slack.revoke").await {
        return response;
    }
    json_response(200, json!({"ok": true, "revoked": true}))
}

async fn slack_post(
    State(state): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(
        &state,
        "/slack/chat.postMessage",
        &headers,
        HashMap::new(),
        body.clone(),
    );
    if let Some(response) = faulted(&state, "slack.post").await {
        return response;
    }
    if body["channel"]
        .as_str()
        .unwrap_or_default()
        .starts_with('C')
    {
        let n = next_id(&state);
        json_response(
            200,
            json!({"ok": true, "ts": format!("1700000000.{n:06}"), "channel": body["channel"]}),
        )
    } else {
        json_response(200, json!({"ok": false, "error": "channel_not_found"}))
    }
}

async fn gmail_send(
    State(state): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(
        &state,
        "/gmail/users/me/messages/send",
        &headers,
        HashMap::new(),
        body,
    );
    if let Some(response) = faulted(&state, "gmail.send").await {
        return response;
    }
    let n = next_id(&state);
    json_response(
        200,
        json!({"id": format!("gm-{n}"), "threadId": "t1", "labelIds": ["SENT"]}),
    )
}

async fn graph_send(
    State(state): State<Shared>,
    headers: HeaderMap,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    Path(_chat): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    // The RAW path: percent-encoding is part of what the adapter must get right.
    record(&state, uri.path(), &headers, HashMap::new(), body);
    if let Some(response) = faulted(&state, "graph.send").await {
        return response;
    }
    let n = next_id(&state);
    json_response(201, json!({"id": format!("msg-{n}")}))
}

pub async fn start() -> Fake {
    let state: Shared = Arc::new(Mutex::new(FakeState::default()));
    let app = Router::new()
        .route("/token", post(token_plain))
        .route("/ms/{tenant}/oauth2/v2.0/token", post(token))
        .route("/userinfo", get(userinfo))
        .route("/graph/me", get(userinfo))
        .route("/revoke", post(revoke))
        .route("/slack/auth.test", post(slack_auth_test))
        .route("/slack/auth.revoke", post(slack_revoke))
        .route("/slack/chat.postMessage", post(slack_post))
        .route("/gmail/users/me/messages/send", post(gmail_send))
        .route("/graph/chats/{chat}/messages", post(graph_send))
        .with_state(Arc::clone(&state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Fake { addr, state }
}
