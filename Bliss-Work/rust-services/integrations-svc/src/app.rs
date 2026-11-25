#![allow(clippy::result_large_err)]

use std::sync::Arc;

use crate::validate::{Field, validate_object};
use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use bliss_auth::authenticate::{AuthFailure, Authenticator, Principal};
use bliss_auth::jwks::HttpJwksFetcher;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{Cryptor, DevKekProvider};
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, OrgId, Tenant, UserId};
use bliss_error::ApiError;
use bliss_redis::Redis;
use metrics_exporter_prometheus::PrometheusHandle;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::creds::{self, AppCredentialOut, ServerCreds, iso};
use crate::provider::oauth::{self, ConfigCreds};
use crate::provider::{AuthKind, ProviderError, ProviderHttp, get_provider, slack, vendor_for};
use crate::{internal as internal_routes, oauth_routes};

pub type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;
pub type IntegrationCryptor = Cryptor<DevKekProvider, PgDekStore>;

/// The verified caller: the common principal plus the `plan` entitlement claim.
#[derive(Clone, Debug)]
pub struct Caller {
    pub principal: Principal,
    /// `str(claims.get("plan", "free") or "free")`
    pub plan: String,
}

pub type AuthResult = Result<Caller, AuthFailure>;

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub auth: Arc<AuthFlow>,
    pub cryptor: Arc<IntegrationCryptor>,
    pub http: Arc<ProviderHttp>,
    pub server_creds: Arc<ServerCreds>,
    pub public_base_url: Arc<str>,
    pub web_origin: Arc<str>,
    pub internal_token: Arc<str>,
    pub image_tag: Arc<str>,
    pub production: bool,
    pub trusted_proxy_hops: usize,
    pub rate_limiter: Arc<crate::middleware::RateLimiter>,
    pub metrics: PrometheusHandle,
}

/// Log the cause server-side, answer with the generic 500 (the cause is never in the body).
pub fn internal(context: &str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "operation_failed");
    ApiError::internal()
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDto {
    pub id: String,
    pub provider: String,
    pub status: String,
    pub scope_kind: String,
    pub display_label: String,
    pub scopes: Vec<String>,
    pub last_error: Option<String>,
    /// Always null: no provider in the legacy registry `receives_webhooks`.
    pub webhook_url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectStartOut {
    pub authorize_url: Option<String>,
    pub connection: Option<ConnectionDto>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .route(
            "/api/v1/integrations/app-credentials",
            get(list_app_credentials).delete(delete_collection_as_connection),
        )
        .route(
            "/api/v1/integrations/app-credentials/{vendor}",
            put(put_app_credentials).delete(delete_app_credentials),
        )
        .route("/api/v1/integrations", get(list_connections))
        .route(
            "/api/v1/integrations/{provider}/connect/start",
            post(connect_start),
        )
        .route(
            "/api/v1/integrations/{connection_id}",
            delete(disconnect_connection),
        )
        .route(
            "/ext/{provider}/oauth/callback",
            get(oauth_routes::oauth_callback),
        )
        .route(
            "/internal/messages/send",
            post(internal_routes::internal_send),
        )
        .fallback(method_or_not_found)
        .layer(axum::middleware::map_response(json_405))
        .with_state(state)
}

/// axum answers a wrong method on a KNOWN path with an empty 405 from the per-route method
/// router (never reaching the fallback). The legacy framework answers
/// `{"detail": "Method Not Allowed"}` with the `Allow` header.
async fn json_405(response: Response) -> Response {
    if response.status() == StatusCode::METHOD_NOT_ALLOWED
        && !response.headers().contains_key("content-type")
    {
        // Starlette lists the route's methods sorted, `", "`-separated, without the implicit HEAD.
        let allow = response
            .headers()
            .get("allow")
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                let mut methods: Vec<&str> = v
                    .split(',')
                    .map(str::trim)
                    .filter(|m| *m != "HEAD")
                    .collect();
                methods.sort_unstable();
                methods.join(", ")
            })
            .and_then(|v| axum::http::HeaderValue::from_str(&v).ok());
        let mut replaced = (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({"detail": "Method Not Allowed"})),
        )
            .into_response();
        if let Some(allow) = allow {
            replaced.headers_mut().insert("allow", allow);
        }
        return replaced;
    }
    response
}

const KNOWN_PATHS: [&str; 3] = ["/healthz", "/readyz", "/metrics"];

/// A path (no trailing slash) that is exactly a legacy route template.
fn is_route(path: &str) -> bool {
    if KNOWN_PATHS.contains(&path)
        || path == "/api/v1/integrations"
        || path == "/api/v1/integrations/app-credentials"
        || path == "/internal/messages/send"
    {
        return true;
    }
    let segments: Vec<&str> = path.split('/').collect();
    let single = |s: &&str| !s.is_empty();
    match segments.as_slice() {
        ["", "api", "v1", "integrations", id] => single(id),
        ["", "api", "v1", "integrations", "app-credentials", vendor] => single(vendor),
        [
            "",
            "api",
            "v1",
            "integrations",
            provider,
            "connect",
            "start",
        ] => single(provider),
        ["", "ext", provider, "oauth", "callback"] => single(provider),
        _ => false,
    }
}

async fn method_or_not_found(
    _method: Method,
    headers: axum::http::HeaderMap,
    uri: Uri,
) -> Response {
    let path = uri.path();
    // Starlette `redirect_slashes`: a path with trailing slashes whose stripped form is a route answers 307 to
    // `http://<host><stripped>?<query>` (scheme `http`: uvicorn rewrites it from X-Forwarded-Proto only for trusted
    // peers, which is not modelled here).
    if path != "/" && path.ends_with('/') {
        let stripped = path.trim_end_matches('/');
        if !stripped.is_empty() && is_route(stripped) {
            let host = headers
                .get("host")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("localhost");
            let query = uri.query().map_or_else(String::new, |q| format!("?{q}"));
            if let Ok(location) = HeaderValue::from_str(&format!("http://{host}{stripped}{query}"))
            {
                let mut response = StatusCode::TEMPORARY_REDIRECT.into_response();
                response.headers_mut().insert("location", location);
                return response;
            }
        }
    }
    let known = KNOWN_PATHS.contains(&path)
        || path == "/api/v1/integrations"
        || path.starts_with("/api/v1/integrations/")
        || path == "/internal/messages/send"
        || (path.starts_with("/ext/") && path.ends_with("/oauth/callback"));
    // FastAPI/Starlette answer an unknown path with {"detail": "Not Found"} and a known path
    // with the wrong method with {"detail": "Method Not Allowed"}.
    let (status, detail) = if known {
        (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed")
    } else {
        (StatusCode::NOT_FOUND, "Not Found")
    };
    (status, Json(json!({ "detail": detail }))).into_response()
}

async fn healthz(State(state): State<AppState>) -> Json<Value> {
    Json(json!({"status":"ok","version":state.image_tag.as_ref()}))
}

async fn readyz(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let unavailable = || ApiError::new(503, "database unavailable");
    let check = async {
        let mut tx = state
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|_| unavailable())?;
        sqlx::query("SELECT 1")
            .execute(tx.conn())
            .await
            .map_err(|_| unavailable())?;
        tx.commit().await.map_err(|_| unavailable())
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), check)
        .await
        .map_err(|_| unavailable())??;
    Ok(Json(json!({"status":"ready"})))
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

pub fn caller(result: AuthResult) -> Result<Caller, ApiError> {
    result.map_err(|e| ApiError::new(e.status, e.detail))
}

pub fn parse_org(value: &str) -> Result<OrgId, ApiError> {
    OrgId::parse(value).map_err(|_| claim_uuid_error())
}

pub fn parse_user(value: &str) -> Result<UserId, ApiError> {
    UserId::parse(value).map_err(|_| claim_uuid_error())
}

/// D-I7: an `org_id`/`sub` claim that is not a UUID. Rust: 401 `missing claims`; legacy: the value is bound to a
/// uuid column, so the database rejects it (unhandled 500 `internal_error`).
fn claim_uuid_error() -> ApiError {
    if crate::legacy_exact::D_I7_INVALID_CLAIM_UUID_IS_500 {
        ApiError::internal()
    } else {
        ApiError::new(401, "missing claims")
    }
}

fn is_admin(principal: &Principal) -> bool {
    principal.roles.iter().any(|role| role == "org_admin")
}

fn db_err(e: impl std::fmt::Display) -> ApiError {
    internal("database", e)
}

// ── app credentials ─────────────────────────────────────────────────────────────────────────

async fn list_app_credentials(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthResult>,
) -> Result<Json<Vec<AppCredentialOut>>, ApiError> {
    let caller = caller(auth)?;
    let org = parse_org(&caller.principal.org_id)?;
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    let rows = creds::describe_all(
        &state.cryptor,
        &mut tx,
        &state.server_creds,
        &state.public_base_url,
        org.as_uuid(),
    )
    .await?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(rows))
}

#[derive(Debug)]
struct AppCredentialIn {
    client_id: String,
    client_secret: String,
    tenant: Option<String>,
    pubsub_topic: Option<String>,
}

fn parse_app_credential_in(bytes: &[u8]) -> Result<AppCredentialIn, ApiError> {
    let map = validate_object(
        bytes,
        &[
            Field::required("clientId"),
            Field::required("clientSecret"),
            Field::optional("tenant"),
            Field::optional("pubsubTopic"),
        ],
    )?;
    let text = |key: &str| map.get(key).and_then(Value::as_str).map(str::to_owned);
    Ok(AppCredentialIn {
        client_id: text("clientId").unwrap_or_default(),
        client_secret: text("clientSecret").unwrap_or_default(),
        tenant: text("tenant"),
        pubsub_topic: text("pubsubTopic"),
    })
}

fn require_vendor(vendor: &str) -> Result<(), ApiError> {
    if crate::provider::VENDORS.contains(&vendor) {
        Ok(())
    } else {
        Err(ApiError::new(
            404,
            "unknown vendor (expected one of: google, microsoft)",
        ))
    }
}

async fn read_body(body: Body) -> Result<Vec<u8>, ApiError> {
    axum::body::to_bytes(body, 1 << 20)
        .await
        .map(|b| b.to_vec())
        .map_err(|_| ApiError::new(413, "request entity too large"))
}

/// The legacy registers `DELETE /integrations/{conn_id}` after the app-credentials routes, and has no
/// DELETE on the bare collection path, so `DELETE .../app-credentials` is a disconnect of a
/// connection whose id is the literal text "app-credentials".
async fn delete_collection_as_connection(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthResult>,
) -> Result<StatusCode, ApiError> {
    disconnect_connection(
        State(state),
        Path("app-credentials".to_owned()),
        Extension(auth),
    )
    .await
}

async fn put_app_credentials(
    State(state): State<AppState>,
    Path(vendor): Path<String>,
    Extension(auth): Extension<AuthResult>,
    body: Body,
) -> Result<Json<AppCredentialOut>, ApiError> {
    let caller = caller(auth)?;
    let bytes = read_body(body).await?;
    let input = parse_app_credential_in(&bytes)?;
    if !is_admin(&caller.principal) {
        return Err(ApiError::new(403, "org_admin role required"));
    }
    require_vendor(&vendor)?;
    if vendor == "microsoft" {
        return Err(ApiError::new(
            400,
            "Microsoft OAuth credentials are centrally managed by the BlissWork deployment operator and cannot be configured per workspace",
        ));
    }
    let client_id = input.client_id.trim().to_owned();
    let client_secret = input.client_secret.trim().to_owned();
    if client_id.is_empty() || client_secret.is_empty() {
        return Err(ApiError::new(
            400,
            "clientId and clientSecret are both required",
        ));
    }
    if ["your-client-secret", "client-secret", "xxx", "changeme"]
        .contains(&client_secret.to_lowercase().as_str())
    {
        return Err(ApiError::new(
            400,
            "that looks like placeholder text, not a real client secret",
        ));
    }
    let tenant = input
        .tenant
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let pubsub_topic = input
        .pubsub_topic
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    if vendor == "google" && tenant.is_some() {
        return Err(ApiError::new(400, "tenant applies to Microsoft only"));
    }
    let org = parse_org(&caller.principal.org_id)?;
    let user = parse_user(&caller.principal.user_id)?;
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    creds::save(
        &state.cryptor,
        &mut tx,
        org.as_uuid(),
        &vendor,
        &client_id,
        &client_secret,
        user.as_uuid(),
        tenant,
        pubsub_topic,
    )
    .await?;
    let rows = creds::describe_all(
        &state.cryptor,
        &mut tx,
        &state.server_creds,
        &state.public_base_url,
        org.as_uuid(),
    )
    .await?;
    tx.commit().await.map_err(db_err)?;
    rows.into_iter()
        .find(|row| row.vendor == vendor)
        .map(Json)
        .ok_or_else(ApiError::internal)
}

async fn delete_app_credentials(
    State(state): State<AppState>,
    Path(vendor): Path<String>,
    Extension(auth): Extension<AuthResult>,
) -> Result<StatusCode, ApiError> {
    let caller = caller(auth)?;
    if !is_admin(&caller.principal) {
        return Err(ApiError::new(403, "org_admin role required"));
    }
    require_vendor(&vendor)?;
    let org = parse_org(&caller.principal.org_id)?;
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    let removed = creds::delete(&mut tx, org.as_uuid(), &vendor).await?;
    tx.commit().await.map_err(db_err)?;
    if !removed {
        return Err(ApiError::new(404, "not configured"));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ── connections ─────────────────────────────────────────────────────────────────────────────

fn connection_dto(row: &sqlx::postgres::PgRow) -> Result<ConnectionDto, ApiError> {
    let id: Uuid = row.try_get(0).map_err(db_err)?;
    Ok(ConnectionDto {
        id: id.to_string(),
        provider: row.try_get(1).map_err(db_err)?,
        status: row.try_get(2).map_err(db_err)?,
        scope_kind: row.try_get(3).map_err(db_err)?,
        display_label: row.try_get(4).map_err(db_err)?,
        scopes: row.try_get(5).map_err(db_err)?,
        last_error: row.try_get(6).map_err(db_err)?,
        webhook_url: None,
        created_at: row.try_get(7).map_err(db_err)?,
        updated_at: row.try_get(8).map_err(db_err)?,
    })
}

fn connection_columns() -> String {
    format!(
        "id, provider, status, scope_kind, display_label, scopes, last_error, {}, {}",
        iso("created_at"),
        iso("updated_at")
    )
}

async fn list_connections(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthResult>,
) -> Result<Json<Vec<ConnectionDto>>, ApiError> {
    let caller = caller(auth)?;
    let org = parse_org(&caller.principal.org_id)?;
    let user = parse_user(&caller.principal.user_id)?;
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    let sql = format!(
        "SELECT {} FROM integration_connections \
         WHERE org_id = $1 AND status <> 'revoked' AND (owner_user_id = $2 OR owner_user_id IS NULL) \
         ORDER BY created_at DESC",
        connection_columns()
    );
    let rows = sqlx::query(&sql)
        .bind(org.as_uuid())
        .bind(user.as_uuid())
        .fetch_all(tx.conn())
        .await
        .map_err(db_err)?;
    let out = rows
        .iter()
        .map(connection_dto)
        .collect::<Result<Vec<_>, _>>()?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(out))
}

/// Python's `str(value)` for the JSON values a client may send in a credential field.
fn py_str(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "None".to_owned(),
        Some(Value::Bool(true)) => "True".to_owned(),
        Some(Value::Bool(false)) => "False".to_owned(),
        Some(other) => other.to_string(),
    }
}

fn json_response(status: StatusCode, body: &impl Serialize, cookie: Option<String>) -> Response {
    let mut response = (status, Json(body)).into_response();
    if let Some(cookie) = cookie
        && let Ok(value) = HeaderValue::from_str(&cookie)
    {
        response.headers_mut().append("set-cookie", value);
    }
    response
}

async fn connect_start(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    Extension(auth): Extension<AuthResult>,
    body: Body,
) -> Result<Response, ApiError> {
    let caller = caller(auth)?;
    let Some(spec) = get_provider(&provider) else {
        return Err(ApiError::new(404, "unknown provider"));
    };
    // External Integrations is an enterprise-only entitlement; both branches create a
    // connection through this function, so refusing here closes both.
    if caller.plan != "enterprise" {
        return Err(ApiError::new(
            403,
            "External Integrations requires the enterprise plan",
        ));
    }
    let bytes = read_body(body).await?;
    let parsed: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    let Value::Object(body) = parsed else {
        return Err(ApiError::new(400, "invalid body"));
    };
    let org = parse_org(&caller.principal.org_id)?;
    let user = parse_user(&caller.principal.user_id)?;

    if spec.auth_kind == AuthKind::Oauth2Code {
        return connect_start_oauth(&state, spec.label, &provider, org, user, &body).await;
    }

    // Token-paste connections are org-wide and can overwrite the org's credential for the
    // provider, so they need org_admin (the OAuth branch above is per-user self-service).
    if !is_admin(&caller.principal) {
        return Err(ApiError::new(403, "org_admin role required"));
    }
    let missing: Vec<&str> = spec
        .fields
        .iter()
        .filter(|f| py_str(body.get(f.key)).trim().is_empty())
        .map(|f| f.key)
        .collect();
    if !missing.is_empty() {
        return Err(ApiError::new(
            400,
            format!("missing credentials: {}", missing.join(", ")),
        ));
    }
    let primary = spec
        .primary_field
        .map(|key| py_str(body.get(key)))
        .unwrap_or_default();
    // Keep only the declared fields, so stray client input is never persisted.
    let metadata: Vec<(String, String)> = spec
        .fields
        .iter()
        .map(|f| (f.key.to_owned(), py_str(body.get(f.key))))
        .collect();

    let mut display_label = spec.label.to_owned();
    let mut external_account_id: Option<String> = None;
    if provider == "slack" {
        match slack::auth_test(&state.http, &primary).await {
            Ok(info) => {
                // `str(info.get("team") or spec.label)`
                display_label = info
                    .get("team")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(spec.label)
                    .to_owned();
                external_account_id = info
                    .get("team_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            Err(error @ (ProviderError::Definitive(_) | ProviderError::RateLimited { .. })) => {
                return Err(ApiError::new(
                    400,
                    format!("Slack rejected the token: {error}"),
                ));
            }
            Err(_) => {
                return Err(ApiError::new(
                    502,
                    "couldn't reach Slack to validate the token",
                ));
            }
        }
    }
    let metadata_json = crate::pyjson::dumps_str_map(
        &metadata
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect::<Vec<_>>(),
    );
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    let org_text = org.as_uuid().to_string();
    let access_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&primary))
        .await
        .map_err(|e| internal("encrypt", e))?;
    let meta_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&metadata_json))
        .await
        .map_err(|e| internal("encrypt", e))?;
    let (ext_enc, ext_bidx) = match &external_account_id {
        Some(id) if !id.is_empty() => (
            state
                .cryptor
                .encrypt(&mut tx, &org_text, Some(id))
                .await
                .map_err(|e| internal("encrypt", e))?,
            Some(state.cryptor.blind_index(id).to_vec()),
        ),
        _ => (None, None),
    };
    let scopes: Vec<String> = spec
        .default_scopes
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let sql = format!(
        "INSERT INTO integration_connections \
            (id, org_id, owner_user_id, created_by, scope_kind, provider, status, \
             display_label, access_token_enc, metadata_enc, \
             external_account_id_enc, external_account_id_bidx, scopes, webhook_token) \
         VALUES ($1, $2, NULL, $3, 'org', $4, 'connected', $5, $6, $7, $8, $9, $10, $11) \
         ON CONFLICT (org_id, provider, external_account_id_bidx) \
             WHERE external_account_id_bidx IS NOT NULL \
         DO UPDATE SET \
            access_token_enc = EXCLUDED.access_token_enc, \
            metadata_enc     = EXCLUDED.metadata_enc, \
            display_label    = EXCLUDED.display_label, \
            status           = CASE WHEN integration_connections.status = 'connected' \
                                    THEN 'connected' ELSE EXCLUDED.status END, \
            last_error       = NULL, \
            webhook_token    = COALESCE(integration_connections.webhook_token, EXCLUDED.webhook_token), \
            updated_at       = now() \
         RETURNING {}",
        connection_columns()
    );
    let row = sqlx::query(&sql)
        .bind(Uuid::now_v7())
        .bind(org.as_uuid())
        .bind(user.as_uuid())
        .bind(&provider)
        .bind(&display_label)
        .bind(access_enc)
        .bind(meta_enc)
        .bind(ext_enc)
        .bind(ext_bidx)
        .bind(&scopes)
        .bind(oauth::random_token(32).map_err(|e| internal("random", e))?)
        .fetch_one(tx.conn())
        .await
        .map_err(db_err)?;
    let dto = connection_dto(&row)?;
    tx.commit().await.map_err(db_err)?;
    Ok(json_response(
        StatusCode::OK,
        &ConnectStartOut {
            authorize_url: None,
            connection: Some(dto),
        },
        None,
    ))
}

async fn connect_start_oauth(
    state: &AppState,
    label: &str,
    provider: &str,
    org: OrgId,
    user: UserId,
    body: &serde_json::Map<String, Value>,
) -> Result<Response, ApiError> {
    let vendor = vendor_for(provider);
    let (verifier, challenge) = oauth::new_pkce().map_err(|e| internal("pkce", e))?;
    let state_token = oauth::random_token(32).map_err(|e| internal("random", e))?;
    let browser_session = oauth::random_token(32).map_err(|e| internal("random", e))?;
    let redirect_uri = oauth::redirect_uri_for(&state.public_base_url, provider);
    // The client picks a MODE; we map it to one of two server-known destinations. A
    // client-supplied URL is never stored (it would be an open redirect signed by our state).
    let redirect_after = if py_str(body.get("returnTo")) == "desktop" {
        crate::finish::DESKTOP_RETURN
    } else {
        "/app/integrations"
    };
    let org_text = org.as_uuid().to_string();
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    let loaded = match vendor {
        Some(vendor) => {
            creds::load(
                &state.cryptor,
                &mut tx,
                &state.server_creds,
                org.as_uuid(),
                vendor,
            )
            .await?
        }
        None => None,
    };
    let config_creds = loaded.as_ref().map(|c| ConfigCreds {
        client_id: &c.client_id,
        client_secret: &c.client_secret,
        tenant: c.tenant.as_deref(),
    });
    let Some(cfg) = oauth::config_for(provider, config_creds.as_ref(), &state.http.endpoints)
    else {
        return Err(ApiError::new(
            409,
            format!(
                "{label} isn't set up for this workspace yet. Add your {} OAuth app credentials first.",
                vendor.unwrap_or("provider")
            ),
        ));
    };
    let verifier_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&verifier))
        .await
        .map_err(|e| internal("encrypt", e))?;
    // Snapshot the credentials resolved for THIS flow, not just a pointer to their row: a secret
    // rotated mid-consent must not fail the exchange with an opaque invalid_client.
    let client_id_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&cfg.client_id))
        .await
        .map_err(|e| internal("encrypt", e))?;
    let client_secret_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&cfg.client_secret))
        .await
        .map_err(|e| internal("encrypt", e))?;
    sqlx::query(
        "INSERT INTO oauth_states \
            (state, org_id, owner_user_id, provider, code_verifier_enc, redirect_after, \
             app_credential_id, client_id_enc, client_secret_enc, tenant, browser_session_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now() + interval '10 minutes')",
    )
    .bind(&state_token)
    .bind(org.as_uuid())
    .bind(user.as_uuid())
    .bind(provider)
    .bind(verifier_enc)
    .bind(redirect_after)
    .bind(loaded.as_ref().and_then(|c| c.id))
    .bind(client_id_enc)
    .bind(client_secret_enc)
    .bind(loaded.as_ref().and_then(|c| c.tenant.clone()))
    .bind(oauth::browser_session_hash(&browser_session))
    .execute(tx.conn())
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    let secure = if redirect_uri.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    // Starlette `set_cookie(max_age=600, httponly, samesite="lax", path="/ext")`.
    let cookie = format!(
        "{}={browser_session}; HttpOnly; Max-Age=600; Path=/ext; SameSite=lax{secure}",
        oauth::browser_session_cookie_name(&state_token)
    );
    Ok(json_response(
        StatusCode::OK,
        &ConnectStartOut {
            authorize_url: Some(oauth::authorize_url(
                &cfg,
                &state_token,
                &challenge,
                &redirect_uri,
            )),
            connection: None,
        },
        Some(cookie),
    ))
}

struct DisconnectRow {
    provider: String,
    access_token_enc: Option<Vec<u8>>,
    refresh_token_enc: Option<Vec<u8>>,
}

/// Best-effort revocation at the provider; a failure never blocks the local credential purge.
async fn best_effort_revocation(
    state: &AppState,
    org: &str,
    row: &DisconnectRow,
    plain_access: Option<String>,
    plain_refresh: Option<String>,
) {
    let result: Result<(), ProviderError> = match row.provider.as_str() {
        "gmail" => match plain_refresh.or(plain_access).filter(|t| !t.is_empty()) {
            Some(token) => oauth::revoke_google_token(&state.http, &token).await,
            None => Ok(()),
        },
        "slack" => match plain_access.filter(|t| !t.is_empty()) {
            Some(token) => slack::revoke_token(&state.http, &token).await,
            None => Ok(()),
        },
        other => {
            tracing::info!(provider = other, "provider_token_revocation_unsupported");
            Ok(())
        }
    };
    if let Err(error) = result {
        tracing::warn!(provider = %row.provider, org, error = %error, "provider_token_revocation_failed");
    }
}

async fn disconnect_connection(
    State(state): State<AppState>,
    Path(connection_id): Path<String>,
    Extension(auth): Extension<AuthResult>,
) -> Result<StatusCode, ApiError> {
    let caller = caller(auth)?;
    let org = parse_org(&caller.principal.org_id)?;
    let user = parse_user(&caller.principal.user_id)?;
    // D-I1: a non-UUID id. Rust: 404 `connection not found`; legacy: the str is bound to a uuid column => 500.
    let id = Uuid::parse_str(&connection_id).map_err(|_| {
        if crate::legacy_exact::D_I1_NON_UUID_CONNECTION_ID_IS_500 {
            ApiError::internal()
        } else {
            ApiError::new(404, "connection not found")
        }
    })?;
    // A user's own connection is always theirs. An org-wide one (owner NULL) needs org_admin;
    // folded into the WHERE so a non-admin gets the same "not found" as a nonexistent id.
    let admin = is_admin(&caller.principal);
    let org_text = org.as_uuid().to_string();
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    let found = sqlx::query(
        "SELECT provider, access_token_enc, refresh_token_enc FROM integration_connections \
         WHERE id = $1 AND org_id = $2 AND (owner_user_id = $3 OR (owner_user_id IS NULL AND $4))",
    )
    .bind(id)
    .bind(org.as_uuid())
    .bind(user.as_uuid())
    .bind(admin)
    .fetch_optional(tx.conn())
    .await
    .map_err(db_err)?;
    let Some(found) = found else {
        return Err(ApiError::new(404, "connection not found"));
    };
    let row = DisconnectRow {
        provider: found.try_get(0).map_err(db_err)?,
        access_token_enc: found.try_get(1).map_err(db_err)?,
        refresh_token_enc: found.try_get(2).map_err(db_err)?,
    };
    // Decrypt inside the transaction, but call the provider only after it ends: no pooled
    // connection is held across a network call.
    let mut plain_access = None;
    let mut plain_refresh = None;
    if matches!(row.provider.as_str(), "gmail" | "slack") {
        match state
            .cryptor
            .decrypt(&mut tx, &org_text, row.access_token_enc.as_deref())
            .await
        {
            Ok(v) => plain_access = v,
            Err(error) => {
                tracing::warn!(provider = %row.provider, error = %error, "provider_token_revocation_failed")
            }
        }
        match state
            .cryptor
            .decrypt(&mut tx, &org_text, row.refresh_token_enc.as_deref())
            .await
        {
            Ok(v) => plain_refresh = v,
            Err(error) => {
                tracing::warn!(provider = %row.provider, error = %error, "provider_token_revocation_failed")
            }
        }
    }
    tx.commit().await.map_err(db_err)?;
    best_effort_revocation(&state, &org_text, &row, plain_access, plain_refresh).await;

    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(db_err)?;
    // `access_token_enc IS NOT DISTINCT FROM $5`: only purge the exact credential generation that
    // was read, so a reconnect that raced the revocation is not wiped.
    let result = sqlx::query(
        "UPDATE integration_connections SET status = 'revoked', access_token_enc = NULL, \
         refresh_token_enc = NULL, metadata_enc = NULL, external_account_id_enc = NULL, \
         external_account_id_bidx = NULL, updated_at = now() \
         WHERE id = $1 AND org_id = $2 AND (owner_user_id = $3 OR (owner_user_id IS NULL AND $4)) \
         AND access_token_enc IS NOT DISTINCT FROM $5",
    )
    .bind(id)
    .bind(org.as_uuid())
    .bind(user.as_uuid())
    .bind(admin)
    .bind(row.access_token_enc)
    .execute(tx.conn())
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    if result.rows_affected() == 0 {
        return Err(ApiError::new(404, "connection not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}
