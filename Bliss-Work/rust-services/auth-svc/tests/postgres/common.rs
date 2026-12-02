//! Shared harness for the real-PostgreSQL auth-svc tests.
//!
//! * One TEMPLATE database per test process: the LEGACY migrations (`/services/auth-svc/migrations`, mounted read-only by
//!   `tools/dev/cargo.sh`) are applied once, as the least-privileged service role `auth_user` (it OWNS the tables, so FORCE RLS
//!   is what protects them, exactly as in production).
//! * A fresh database per test cloned from the template, so every test starts from a known empty state.
//! * A superuser pool (`admin`) for seeding and ground truth ONLY; every service call goes through the `auth_user` pool.
//! * The real axum router + middleware served on a loopback port; the JWKS URL points back at it, so bearer verification is the
//!   production path. AEIV and billing-svc are in-process fakes on loopback ports (nothing leaves the test network).
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use auth_svc::authz_publish::Publisher;
use auth_svc::config::Settings;
use auth_svc::keys::SigningKeys;
use auth_svc::password::HashParams;
use auth_svc::ratelimit::RateLimiter;
use auth_svc::state::{AppState, build_cryptor};
use auth_svc::{adminsrc, aeiv, captcha, middleware, routes};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as AxPath, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, FailFastPolicy, GuardOptions};
use bliss_config::Env as ConfEnv;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_redis::Redis;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

pub const MIGRATIONS: &str = "/services/auth-svc/migrations";
pub const INTERNAL_TOKEN: &str = "internal-token-0123456789abcdef-0123456789";
pub const BILLING_TOKEN: &str = "billing-svc-token-0123456789abcdef-0123456789";
pub const EVENT_KID: &str = "av1";
pub const EVENT_SECRET: &str = "aeiv-test-secret-0123456789abcdef0123456789";
pub const API_KID: &str = "bw1";
pub const API_SECRET: &str = "blisswork-test-secret-0123456789abcdef01234";
pub const API_PATH: &str = "/billing/api/integrations/blisswork";
pub const PASSWORD: &str = "Correct-Horse-Battery-9!";

fn var(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| {
        panic!("{k} is not set: run auth-svc/tests/run-postgres-tests.sh (it starts an isolated Postgres and sets it)")
    })
}

// ── database lifecycle ───────────────────────────────────────────────────────

fn connect_options(db: &str, user: &str, pw: &str) -> PgConnectOptions {
    let host = var("BLISS_TEST_AUTH_HOST");
    assert!(
        host.contains("auth-test"),
        "BLISS_TEST_AUTH_HOST must name the isolated test database (got {host:?})"
    );
    PgConnectOptions::new()
        .host(&host)
        .username(user)
        .password(pw)
        .database(db)
}

async fn admin_pool(db: &str, n: u32) -> PgPool {
    PgPoolOptions::new()
        .max_connections(n)
        .connect_with(connect_options(
            db,
            "postgres",
            &var("BLISS_TEST_AUTH_ADMIN_PW"),
        ))
        .await
        .expect("superuser connection to the throwaway database")
}

pub fn app_url(db: &str) -> String {
    format!(
        "postgres://auth_user:{}@{}/{db}",
        var("BLISS_TEST_AUTH_APP_PW"),
        var("BLISS_TEST_AUTH_HOST")
    )
}

const TEMPLATE: &str = "auth_template";

/// Drop every per-test database left by the previous test (the suite runs with `--test-threads=1`): clones of the template are ~10 MB each
/// and the throwaway Postgres lives on a size-capped tmpfs.
async fn drop_stale(boot: &PgPool) {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT datname FROM pg_database WHERE datname LIKE 't\\_%' OR datname LIKE 'e\\_%'",
    )
    .fetch_all(boot)
    .await
    .unwrap();
    for n in names {
        let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{n}\" WITH (FORCE)"))
            .execute(boot)
            .await;
    }
}
static TEMPLATE_READY: tokio::sync::Mutex<bool> = tokio::sync::Mutex::const_new(false);

async fn ensure_template() {
    let mut ready = TEMPLATE_READY.lock().await;
    if *ready {
        return;
    }
    let boot = admin_pool("postgres", 1).await;
    sqlx::query(&format!("DROP DATABASE IF EXISTS {TEMPLATE}"))
        .execute(&boot)
        .await
        .unwrap();
    sqlx::query(&format!("CREATE DATABASE {TEMPLATE} OWNER auth_user"))
        .execute(&boot)
        .await
        .unwrap();
    boot.close().await;
    let mut cfg = DbConfig::new("auth-svc-test-template", app_url(TEMPLATE));
    cfg.privileged_role = PrivilegedRolePolicy::Refuse;
    let db = Db::connect(&cfg)
        .await
        .expect("auth_user must be NOSUPERUSER NOBYPASSRLS");
    bliss_db::migrate::run(&db, Path::new(MIGRATIONS))
        .await
        .expect("apply the unchanged legacy auth-svc migrations");
    db.close().await;
    *ready = true;
}

/// A brand-new EMPTY database owned by `auth_user` (no migrations): returns its name and a service-role `Db` on it.
pub async fn empty_db() -> (String, Db) {
    let name = format!("e_{}", Uuid::new_v4().simple());
    let boot = admin_pool("postgres", 1).await;
    drop_stale(&boot).await;
    sqlx::query(&format!("CREATE DATABASE \"{name}\" OWNER auth_user"))
        .execute(&boot)
        .await
        .unwrap();
    boot.close().await;
    let mut cfg = DbConfig::new("auth-svc-test-empty", app_url(&name));
    cfg.privileged_role = PrivilegedRolePolicy::Refuse;
    let db = Db::connect(&cfg).await.unwrap();
    (name, db)
}

pub async fn admin_pool_for(db: &str) -> PgPool {
    admin_pool(db, 2).await
}

// ── key material ─────────────────────────────────────────────────────────────

fn key_dir() -> &'static std::path::PathBuf {
    static DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        use base64::Engine as _;
        let dir = std::env::temp_dir().join(format!("auth-itest-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----\n");
        std::fs::write(dir.join("private.pem"), pem).unwrap();
        dir
    })
}

fn metrics_handle() -> metrics_exporter_prometheus::PrometheusHandle {
    static H: OnceLock<metrics_exporter_prometheus::PrometheusHandle> = OnceLock::new();
    H.get_or_init(|| {
        let h = bliss_http_metrics::install_recorder().expect("metrics recorder");
        auth_svc::routes::billing::init_webhook_metrics();
        h
    })
    .clone()
}

// ── HTTP response wrapper ────────────────────────────────────────────────────

pub struct Resp {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("not JSON ({}): {}", self.status, self.text()))
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    /// The value of the `refresh_token` cookie set by this response, if any (None for the cleared cookie).
    pub fn refresh_cookie(&self) -> Option<String> {
        for v in self.headers.get_all("set-cookie") {
            let s = v.to_str().unwrap_or("");
            if let Some(rest) = s.strip_prefix("refresh_token=") {
                let val = rest.split(';').next().unwrap_or("").trim_matches('"');
                return (!val.is_empty()).then(|| val.to_owned());
            }
        }
        None
    }
}

// ── the environment ──────────────────────────────────────────────────────────

pub struct Env {
    pub db_name: String,
    /// SUPERUSER: seeding / ground truth only.
    pub admin: PgPool,
    /// The service role (`auth_user`): subject to FORCE RLS.
    pub db: Db,
    /// A plain sqlx pool for the same role, to run statements with NO scope (what an un-plumbed code path would do).
    pub raw: PgPool,
    pub state: AppState,
    pub base: String,
    pub http: reqwest::Client,
    pub aeiv: Arc<FakeAeiv>,
    pub billing: Arc<FakeBilling>,
    counter: AtomicU64,
}

pub type Overrides = Vec<(&'static str, &'static str)>;

impl Env {
    pub async fn new() -> Self {
        Self::with(vec![]).await
    }

    /// `overrides` replace (or, with an empty value, blank) settings variables.
    pub async fn with(overrides: Overrides) -> Self {
        Self::build(overrides, true).await
    }

    async fn build(overrides: Overrides, serve: bool) -> Self {
        ensure_template().await;
        let db_name = format!("t_{}", Uuid::new_v4().simple());
        let boot = admin_pool("postgres", 1).await;
        drop_stale(&boot).await;
        sqlx::query(&format!(
            "CREATE DATABASE \"{db_name}\" TEMPLATE {TEMPLATE} OWNER auth_user"
        ))
        .execute(&boot)
        .await
        .unwrap();
        boot.close().await;
        let admin = admin_pool(&db_name, 4).await;
        // Placement needs a fresh capacity report for this site (the reporter task is not running).
        sqlx::query("INSERT INTO site_capacity (site, used_bytes, ceiling_bytes, reported_at) VALUES ('site-a', 1, 1000000000000, now())")
            .execute(&admin)
            .await
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let aeiv = FakeAeiv::start().await;
        let billing = FakeBilling::start().await;

        let mut vars: HashMap<String, String> = HashMap::new();
        for (k, v) in [
            ("TB_ENV", "development".to_owned()),
            ("AUTH_DATABASE_URL", app_url(&db_name)),
            (
                "JWT_PRIVATE_KEY_PATH",
                key_dir().join("private.pem").display().to_string(),
            ),
            ("JWKS_URL", format!("{base}/.well-known/jwks.json")),
            ("CAPTCHA_ENABLED", "false".to_owned()),
            ("ARGON2_TIME_COST", "1".to_owned()),
            ("ARGON2_MEMORY_KIB", "64".to_owned()),
            ("ARGON2_PARALLELISM", "1".to_owned()),
            ("AUTH_INTERNAL_TOKEN", INTERNAL_TOKEN.to_owned()),
            ("AEIV_EVENT_SECRETS", format!("{EVENT_KID}:{EVENT_SECRET}")),
            ("AEIV_API_SECRETS", format!("{API_KID}:{API_SECRET}")),
            ("AEIV_API_BASE", format!("{}{API_PATH}", aeiv.base)),
            ("BILLING_INTERNAL_BASE", billing.base.clone()),
            ("BILLING_INTERNAL_TOKEN", BILLING_TOKEN.to_owned()),
            ("BLISSWORK_APP_URL", "https://app.test.invalid".to_owned()),
            ("SITE_ID", "site-a".to_owned()),
            ("TRUSTED_PROXY_HOPS", "1".to_owned()),
        ] {
            vars.insert(k.to_owned(), v);
        }
        for (k, v) in overrides {
            vars.insert(k.to_owned(), v.to_owned());
        }
        let settings = Settings::from_env(&ConfEnv::from_pairs(vars)).expect("settings");

        let mut cfg = DbConfig::new("auth-svc-test", settings.auth_database_url.clone());
        cfg.privileged_role = PrivilegedRolePolicy::Refuse;
        let db = Db::connect(&cfg).await.expect("service-role database");
        db.require_forced_rls(&[
            "orgs",
            "users",
            "user_roles",
            "invites",
            "audit_log",
            "org_keys",
            "user_tokens",
            "invite_batches",
        ])
        .await
        .expect("FORCE RLS on every org-bearing table");

        let keys = Arc::new(SigningKeys::load(&settings).expect("signing key"));
        let cryptor = Arc::new(build_cryptor(&settings).expect("cryptor"));
        let mut go = GuardOptions::new("auth-svc");
        go.allow_admins = true;
        go.policy = FailFastPolicy::RearmOnReject;
        // No Redis in this suite: the guard and the publisher are the explicitly-disabled development variants.
        let guard = AuthzGuard::<Redis>::build("", &settings.tb_env, go).expect("guard");
        let jwks = JwksCache::new(
            HttpJwksFetcher::new(&settings.jwks_url, Duration::from_secs(3)),
            JwksConfig::default(),
        );
        let publisher = Arc::new(Publisher::build(db.clone(), "", false).expect("publisher"));
        let limiter = RateLimiter::new(
            &settings.sensitive_limiter_redis_url(),
            &settings.default_limiter_storage_uri(),
        );
        let captcha_store = captcha::Store::new(&settings);
        let hash_params = HashParams::from_settings(
            settings.argon2_time_cost,
            settings.argon2_memory_kib,
            settings.argon2_parallelism,
        );
        let admin_src = Arc::new(adminsrc::AdminSources::new(&settings));
        let state = AppState {
            settings: Arc::new(settings),
            db: db.clone(),
            cryptor,
            keys,
            jwks: Arc::new(jwks),
            guard: Arc::new(guard),
            publisher,
            limiter: Arc::new(limiter),
            captcha: Arc::new(captcha_store),
            metrics: metrics_handle(),
            hash_params,
            http: reqwest::Client::new(),
            admin: admin_src,
        };
        if serve {
            let app = middleware::apply(routes::router(state.clone()), state.clone());
            tokio::spawn(async move {
                let _ = axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await;
            });
        }
        let raw = PgPoolOptions::new()
            .max_connections(4)
            .connect(&state.settings.auth_database_url)
            .await
            .expect("raw service-role pool");
        Self {
            db_name,
            admin,
            db,
            raw,
            state,
            base,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
            aeiv,
            billing,
            counter: AtomicU64::new(1),
        }
    }

    // ── HTTP ──

    /// A unique client address per call (X-Forwarded-For, one trusted hop) so the per-IP limiters never interfere.
    fn next_ip(&self) -> String {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        format!("10.{}.{}.{}", (n >> 16) & 255, (n >> 8) & 255, n & 255)
    }

    pub async fn send(
        &self,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        body: Option<Value>,
        extra: &[(&str, &str)],
    ) -> Resp {
        let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let mut r = self
            .http
            .request(m, format!("{}{path}", self.base))
            .header("x-forwarded-for", self.next_ip());
        if let Some(t) = bearer {
            r = r.header("authorization", format!("Bearer {t}"));
        }
        for (k, v) in extra {
            r = r.header(*k, *v);
        }
        if let Some(b) = body {
            r = r
                .header("content-type", "application/json")
                .body(b.to_string());
        }
        let resp = r.send().await.expect("request");
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp.bytes().await.unwrap().to_vec();
        Resp {
            status,
            headers,
            body,
        }
    }

    /// Deliver an AEIV envelope to the public webhook, signed with the first event key.
    pub async fn webhook(&self, envelope: &Value) -> Resp {
        let (body, headers) = self.aeiv.sign(envelope);
        self.webhook_raw(body, headers).await
    }

    pub async fn webhook_raw(&self, body: Vec<u8>, headers: Vec<(String, String)>) -> Resp {
        let mut r = self
            .http
            .post(format!(
                "{}/v1/integrations/aeiv/billing/webhook",
                self.base
            ))
            .header("x-forwarded-for", self.next_ip());
        for (k, v) in headers {
            r = r.header(k, v);
        }
        let resp = r.body(body).send().await.expect("webhook request");
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp.bytes().await.unwrap().to_vec();
        Resp {
            status,
            headers,
            body,
        }
    }

    pub async fn get(&self, path: &str, bearer: Option<&str>) -> Resp {
        self.send("GET", path, bearer, None, &[]).await
    }
    pub async fn post(&self, path: &str, bearer: Option<&str>, body: Value) -> Resp {
        self.send("POST", path, bearer, Some(body), &[]).await
    }
    pub async fn internal_get(&self, path: &str, token: Option<&str>) -> Resp {
        let h: Vec<(&str, &str)> = token
            .map(|t| vec![("x-internal-token", t)])
            .unwrap_or_default();
        self.send("GET", path, None, None, &h).await
    }

    // ── ground truth (superuser) ──

    pub async fn scalar_i64(&self, sql: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(&format!("SELECT ({sql})::bigint"))
            .fetch_one(&self.admin)
            .await
            .unwrap()
    }
    pub async fn scalar_str(&self, sql: &str) -> Option<String> {
        sqlx::query_scalar::<_, Option<String>>(sql)
            .fetch_optional(&self.admin)
            .await
            .unwrap()
            .flatten()
    }
    pub async fn exec(&self, sql: &str) {
        sqlx::raw_sql(sql).execute(&self.admin).await.unwrap();
    }

    // ── seeding ──

    /// An org with `active` members (bare rows, like the Python fixtures) and a trial. `trial_ended` backdates the trial.
    pub async fn seed_org(&self, name: &str, active: usize, trial_ended: bool) -> Uuid {
        let org = Uuid::now_v7();
        sqlx::query("INSERT INTO orgs (id, name, slug) VALUES ($1, $2, $3)")
            .bind(org)
            .bind(name)
            .bind(format!("o-{org}"))
            .execute(&self.admin)
            .await
            .unwrap();
        for _ in 0..active {
            self.seed_bare_user(org).await;
        }
        // Like the Python fixture (`create_trial(c, oid, NOW - 7 days)`): a trial that ended moments ago is TRIAL_EXPIRED, inside its
        // 48 h recovery window; otherwise a fresh 7-day trial.
        sqlx::query("INSERT INTO organization_subscriptions (org_id, plan_type, subscription_status, member_limit, trial_started_at, trial_ends_at) \
             VALUES ($1, 'trial', 'TRIAL_ACTIVE', 9, now() - make_interval(secs => $2), now() + make_interval(secs => $3))")
            .bind(org)
            .bind(if trial_ended { 7.0 * 86_400.0 + 60.0 } else { 0.0 })
            .bind(if trial_ended { -60.0 } else { 7.0 * 86_400.0 })
            .execute(&self.admin)
            .await
            .unwrap();
        org
    }

    pub async fn seed_bare_user(&self, org: Uuid) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO users (id, org_id, username, password_hash) VALUES ($1, $2, $3, 'x')",
        )
        .bind(id)
        .bind(org)
        .bind(format!("u-{}", Uuid::new_v4().simple()))
        .execute(&self.admin)
        .await
        .unwrap();
        id
    }

    /// Sign up through the real endpoint (`POST /auth/orgs`): returns (org id, user id, access token, refresh token).
    pub async fn signup(&self, org_name: &str, email: &str) -> Account {
        let r = self
            .post(
                "/auth/orgs",
                None,
                json!({"orgName": org_name, "email": email, "password": PASSWORD, "displayName": "Founder"}),
            )
            .await;
        assert_eq!(r.status, 201, "signup failed: {}", r.text());
        let body = r.json();
        Account {
            access: body["accessToken"]
                .as_str()
                .unwrap_or_else(|| panic!("no accessToken in {body}"))
                .to_owned(),
            refresh: r.refresh_cookie().expect("refresh cookie"),
            user_id: body["user"]["id"].as_str().unwrap().to_owned(),
            org_id: body["user"]["orgId"].as_str().unwrap().to_owned(),
            email: email.to_owned(),
        }
    }

    /// A bare user with `role` (`member` / `org_admin`) in `org` and an access token minted by the service's own key for it
    /// (the principal the Python tests injected). The database, not the token, decides what the user may do.
    pub async fn seed_role_user(&self, org: Uuid, role: &str) -> (Uuid, String) {
        let uid = self.seed_bare_user(org).await;
        sqlx::query("INSERT INTO user_roles (user_id, role_id, org_id) SELECT $1, id, $2 FROM roles WHERE name = $3")
            .bind(uid)
            .bind(org)
            .bind(role)
            .execute(&self.admin)
            .await
            .unwrap();
        let token = self.token_for(uid, org, &[role]).await;
        (uid, token)
    }

    /// Mint an access token for `user` claiming `roles` (which may disagree with the database on purpose).
    pub async fn token_for(&self, user: Uuid, org: Uuid, roles: &[&str]) -> String {
        let av: i64 = sqlx::query_scalar("SELECT authz_version FROM users WHERE id = $1")
            .bind(user)
            .fetch_one(&self.admin)
            .await
            .unwrap();
        let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
        let (u, o) = (user.to_string(), org.to_string());
        let mut req = auth_svc::keys::MintRequest::new(&u, &o, &roles, "tester");
        req.authz_version = Some(av);
        self.state.keys.mint(&req).expect("mint").0
    }

    pub async fn login(&self, email: &str, password: &str) -> Resp {
        self.post(
            "/auth/login",
            None,
            json!({"email": email, "password": password}),
        )
        .await
    }

    /// Run `f` in a bypass-scope service transaction and commit.
    pub async fn bypass<T, F>(&self, f: F) -> T
    where
        F: for<'a> FnOnce(
            &'a mut bliss_db::Tx,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>,
    {
        let mut tx = auth_svc::dbx::begin_bypass(&self.state.db).await.unwrap();
        let out = f(&mut tx).await;
        tx.commit().await.unwrap();
        out
    }
}

pub struct Account {
    pub access: String,
    pub refresh: String,
    pub user_id: String,
    pub org_id: String,
    pub email: String,
}

// ── fake AEIV ────────────────────────────────────────────────────────────────

pub fn iso(secs_from_now: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    auth_svc::clock::iso_from_micros((now + secs_from_now) * 1_000_000)
}

pub const DAY: i64 = 86_400;

#[derive(Default)]
struct AeivInner {
    n: u64,
    log: Vec<Value>,
    subs: HashMap<String, Value>,
    donations: HashMap<String, Value>,
    donation_errors: HashMap<String, u16>,
    pull_calls: Vec<String>,
    hidden: HashSet<String>,
    feed_afters: Vec<Option<String>>,
    feed_forced: Option<(u16, String)>,
    deleted: Vec<String>,
    cursor_code: String,
    bad_signature_seen: u32,
    down: bool,
}

/// In-process stand-in for AEIV's signed pull API (port of `tests/aeiv_sim.py`).
pub struct FakeAeiv {
    inner: Mutex<AeivInner>,
    pub base: String,
}

impl FakeAeiv {
    async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let me = Arc::new(Self {
            inner: Mutex::new(AeivInner {
                cursor_code: "unknown_cursor".into(),
                ..Default::default()
            }),
            base,
        });
        let app = Router::new().fallback(aeiv_handler).with_state(me.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        me
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AeivInner> {
        self.inner.lock().unwrap()
    }

    pub fn snapshot(&self, org_ref: &str, o: Snap) -> Value {
        let mut d = json!({
            "organization_ref": org_ref, "aeiv_customer_id": o.cus, "aeiv_subscription_id": o.sub, "status": o.status,
            "grants_access": o.grants, "plan_type": o.plan, "sku": "BLISS_SEAT_MONTHLY", "currency": "USD",
            "amount_minor": 3540, "quantity": o.qty, "period_start": iso(o.start), "period_end": iso(o.end),
            "next_billing_date": if o.status == "active" && !o.cancel { json!(iso(o.end)) } else { Value::Null },
            "cancel_at_period_end": o.cancel, "version": o.version
        });
        if let Some(extra) = o.extra {
            for (k, v) in extra.as_object().unwrap() {
                d[k] = v.clone();
            }
        }
        d
    }

    pub fn event(&self, etype: &str, data: Value) -> Value {
        self.event_opt(etype, data, true)
    }

    pub fn event_opt(&self, etype: &str, data: Value, record: bool) -> Value {
        let mut i = self.lock();
        i.n += 1;
        let env = json!({"id": format!("evt_{:026}", i.n), "type": etype, "api_version": "1",
                         "created_at": iso(0), "data": data});
        if record {
            i.log.push(env.clone());
            if etype.starts_with("donation.") {
                let id = env["data"]["donation_id"].as_str().unwrap().to_owned();
                i.donations.insert(id, env["data"].clone());
            } else {
                let r = env["data"]["organization_ref"].as_str().unwrap().to_owned();
                i.subs.insert(r, env["data"].clone());
            }
        }
        env
    }

    /// Make issued-but-hidden events visible in the feed.
    pub fn hide(&self, id: &str) {
        self.lock().hidden.insert(id.to_owned());
    }
    pub fn commit(&self, id: &str) {
        self.lock().hidden.remove(id);
    }
    pub fn set_donation(&self, id: &str, snap: Value) {
        self.lock().donations.insert(id.to_owned(), snap);
    }
    pub fn force_donation_error(&self, id: &str, status: u16) {
        self.lock().donation_errors.insert(id.to_owned(), status);
    }
    pub fn clear_donation_errors(&self) {
        self.lock().donation_errors.clear();
    }
    pub fn force_feed(&self, status: u16, body: Value) {
        self.lock().feed_forced = Some((status, body.to_string()));
    }
    /// Answer every feed request with this exact (possibly non-JSON) body.
    pub fn force_feed_raw(&self, status: u16, body: &str) {
        self.lock().feed_forced = Some((status, body.to_owned()));
    }
    pub fn clear_feed_forced(&self) {
        self.lock().feed_forced = None;
    }
    pub fn set_cursor_code(&self, c: &str) {
        self.lock().cursor_code = c.to_owned();
    }
    pub fn set_down(&self, down: bool) {
        self.lock().down = down;
    }
    pub fn pull_calls(&self) -> Vec<String> {
        self.lock().pull_calls.clone()
    }
    pub fn feed_afters(&self) -> Vec<Option<String>> {
        self.lock().feed_afters.clone()
    }
    pub fn deleted(&self) -> Vec<String> {
        self.lock().deleted.clone()
    }
    pub fn bad_signature_seen(&self) -> u32 {
        self.lock().bad_signature_seen
    }
    pub fn log_len(&self) -> usize {
        self.lock().log.len()
    }

    /// Body + headers for delivering `env` to the webhook, signed with the first event key.
    pub fn sign(&self, env: &Value) -> (Vec<u8>, Vec<(String, String)>) {
        self.sign_with(env, EVENT_SECRET, EVENT_KID, None, None)
    }

    pub fn sign_with(
        &self,
        env: &Value,
        secret: &str,
        kid: &str,
        t: Option<i64>,
        body: Option<&str>,
    ) -> (Vec<u8>, Vec<(String, String)>) {
        let raw = body.map_or_else(|| env.to_string(), str::to_owned);
        let t = t.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
        });
        let headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            (
                "X-AEIV-Event-Id".to_owned(),
                env["id"].as_str().unwrap_or("").to_owned(),
            ),
            (
                "X-AEIV-Event-Type".to_owned(),
                env["type"].as_str().unwrap_or("").to_owned(),
            ),
            ("X-AEIV-Key-Id".to_owned(), kid.to_owned()),
            (
                "X-AEIV-Signature".to_owned(),
                aeiv::sign_event(secret, t, &raw),
            ),
            ("X-AEIV-Delivery-Attempt".to_owned(), "1".to_owned()),
        ];
        (raw.into_bytes(), headers)
    }
}

pub struct Snap {
    pub sub: &'static str,
    pub version: i64,
    pub status: &'static str,
    pub grants: bool,
    pub plan: &'static str,
    pub qty: i64,
    /// seconds relative to now
    pub start: i64,
    pub end: i64,
    pub cancel: bool,
    pub cus: &'static str,
    pub extra: Option<Value>,
}

impl Default for Snap {
    fn default() -> Self {
        Self {
            sub: "sub_A",
            version: 1,
            status: "active",
            grants: true,
            plan: "monthly",
            qty: 10,
            start: 0,
            end: 30 * DAY,
            cancel: false,
            cus: "cus_A",
            extra: None,
        }
    }
}

fn json_resp(status: u16, body: Value) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", "application/json")],
        body.to_string(),
    )
        .into_response()
}

async fn aeiv_handler(State(me): State<Arc<FakeAeiv>>, req: Request) -> Response {
    let method = req.method().as_str().to_owned();
    let path = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    let headers = req.headers().clone();
    let body: Bytes = axum::body::to_bytes(req.into_body(), 1 << 20)
        .await
        .unwrap();
    let mut i = me.lock();
    if i.down {
        return json_resp(503, json!({"error": "down"}));
    }
    let sig = headers
        .get("x-blisswork-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let kid_ok = headers
        .get("x-blisswork-key-id")
        .and_then(|v| v.to_str().ok())
        == Some(API_KID);
    let parts: HashMap<&str, &str> = sig.split(',').filter_map(|p| p.split_once('=')).collect();
    let t: i64 = parts.get("t").and_then(|t| t.parse().ok()).unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let want = aeiv::sign_pull_request(API_SECRET, t, &method, &path, &body);
    let valid = kid_ok
        && t > 0
        && (now - t).abs() <= 300
        && want == format!("t={t},v1={}", parts.get("v1").copied().unwrap_or(""));
    if !valid {
        i.bad_signature_seen += 1;
        return json_resp(401, json!({"error": "unauthorized"}));
    }
    i.pull_calls.push(format!("{method} {path}"));
    let rel = path.strip_prefix(API_PATH).unwrap_or(&path).to_owned();
    let (rel_path, query) = rel.split_once('?').unwrap_or((&rel, ""));
    let q: HashMap<String, String> = form_urlencoded::parse(query.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if method == "GET" {
        if let Some(id) = rel_path.strip_prefix("/donations/") {
            let forced = i
                .donation_errors
                .get(id)
                .or_else(|| i.donation_errors.get("*"))
                .copied();
            if let Some(f) = forced {
                return json_resp(f, json!({"error": "forced"}));
            }
            return match i.donations.get(id) {
                Some(s) => json_resp(
                    200,
                    json!({"object": "donation", "as_of": iso(0), "donation": s}),
                ),
                None => json_resp(404, json!({"error": "not_found", "message": "unknown"})),
            };
        }
        if let Some(id) = rel_path.strip_prefix("/subscriptions/") {
            return match i.subs.get(id) {
                Some(s) => json_resp(
                    200,
                    json!({"object": "subscription", "as_of": iso(0), "subscription": s}),
                ),
                None => json_resp(404, json!({"error": "not_found", "message": "unknown"})),
            };
        }
        if rel_path == "/events" {
            let after = q.get("after").cloned();
            let limit: usize = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(50);
            i.feed_afters.push(after.clone());
            if let Some((s, b)) = i.feed_forced.clone() {
                return (
                    StatusCode::from_u16(s).unwrap(),
                    [("content-type", "application/json")],
                    b,
                )
                    .into_response();
            }
            if let Some(a) = &after
                && !i.log.iter().any(|e| e["id"] == json!(a))
            {
                return json_resp(400, json!({"error": i.cursor_code, "message": "x"}));
            }
            let evs: Vec<Value> = i
                .log
                .iter()
                .filter(|e| {
                    after
                        .as_ref()
                        .is_none_or(|a| e["id"].as_str().unwrap_or("") > a.as_str())
                        && !i.hidden.contains(e["id"].as_str().unwrap_or(""))
                        && q.get("organization_ref")
                            .is_none_or(|o| e["data"]["organization_ref"] == json!(o))
                })
                .cloned()
                .collect();
            let page: Vec<Value> = evs.iter().take(limit).cloned().collect();
            let next = page.last().map(|e| e["id"].clone()).unwrap_or(Value::Null);
            return json_resp(
                200,
                json!({"events": page, "next_cursor": next, "has_more": evs.len() > limit}),
            );
        }
    }
    if method == "POST" {
        if let Some(rest) = rel_path.strip_prefix("/organizations/")
            && let Some(org) = rest.strip_suffix("/deleted")
        {
            i.deleted.push(org.to_owned());
            return json_resp(
                200,
                json!({"organization_ref": org, "cancelled": [], "announced_deleted": []}),
            );
        }
    }
    json_resp(404, json!({"error": "not_found"}))
}

// ── fake billing-svc (internal donation contract) ────────────────────────────

#[derive(Default)]
struct BillingInner {
    /// donation id -> billing-svc's own record
    records: HashMap<String, Value>,
    pending: Vec<Value>,
    applies: Vec<Value>,
    /// outcome for /apply (default "applied")
    outcome: Option<Value>,
    down: bool,
    unauthorized_seen: u32,
}

pub struct FakeBilling {
    inner: Mutex<BillingInner>,
    pub base: String,
}

impl FakeBilling {
    async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let me = Arc::new(Self {
            inner: Mutex::new(BillingInner::default()),
            base,
        });
        let app = Router::new()
            .route(
                "/internal/v1/billing/donations/pending",
                axum::routing::get(billing_pending),
            )
            .route(
                "/internal/v1/billing/donations/apply",
                axum::routing::post(billing_apply),
            )
            .route(
                "/internal/v1/billing/donations/{id}",
                axum::routing::get(billing_get),
            )
            .with_state(me.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        me
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BillingInner> {
        self.inner.lock().unwrap()
    }
    pub fn set_record(&self, id: &str, rec: Value) {
        self.lock().records.insert(id.to_owned(), rec);
    }
    pub fn set_pending(&self, items: Vec<Value>) {
        self.lock().pending = items;
    }
    pub fn set_outcome(&self, o: Option<Value>) {
        self.lock().outcome = o;
    }
    pub fn set_down(&self, d: bool) {
        self.lock().down = d;
    }
    pub fn applies(&self) -> Vec<Value> {
        self.lock().applies.clone()
    }
    pub fn unauthorized_seen(&self) -> u32 {
        self.lock().unauthorized_seen
    }
}

fn billing_gate(me: &FakeBilling, h: &HeaderMap) -> Option<Response> {
    let mut i = me.lock();
    if i.down {
        return Some(json_resp(503, json!({"error": "down"})));
    }
    if h.get("x-internal-token").and_then(|v| v.to_str().ok()) != Some(BILLING_TOKEN) {
        i.unauthorized_seen += 1;
        return Some(json_resp(401, json!({"error": "unauthorized"})));
    }
    None
}

async fn billing_pending(
    State(me): State<Arc<FakeBilling>>,
    h: HeaderMap,
    Query(_q): Query<HashMap<String, String>>,
) -> Response {
    if let Some(r) = billing_gate(&me, &h) {
        return r;
    }
    json_resp(200, json!({"donations": me.lock().pending.clone()}))
}

async fn billing_apply(State(me): State<Arc<FakeBilling>>, h: HeaderMap, body: Bytes) -> Response {
    if let Some(r) = billing_gate(&me, &h) {
        return r;
    }
    let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let mut i = me.lock();
    i.applies.push(b);
    let out = i.outcome.clone().unwrap_or_else(|| json!("applied"));
    json_resp(200, json!({"outcome": out}))
}

async fn billing_get(
    State(me): State<Arc<FakeBilling>>,
    h: HeaderMap,
    AxPath(id): AxPath<String>,
) -> Response {
    if let Some(r) = billing_gate(&me, &h) {
        return r;
    }
    match me.lock().records.get(&id) {
        Some(r) => json_resp(200, r.clone()),
        None => json_resp(404, json!({"error": "not_found"})),
    }
}
