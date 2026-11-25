//! Shared harness for the real-Postgres workflow suites: migrates the legacy schema, builds the
//! real `AppState` (real `bliss-db` tenant isolation, real `bliss-crypto` envelope encryption)
//! and points the provider clients at the in-process fake provider.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod fake;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request};
use bliss_auth::authenticate::{Authenticator, Principal};
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, GuardOptions};
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor, DEFAULT_CACHE_TTL, DevKekProvider};
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use bliss_redis::Redis;
use integrations_svc::app::{AppState, AuthResult, Caller, IntegrationCryptor, router};
use integrations_svc::creds::ServerCreds;
use integrations_svc::middleware::RateLimiter;
use integrations_svc::provider::{Endpoints, ProviderHttp};
use serde_json::Value;
use tokio::sync::OnceCell;
use tower::ServiceExt as _;
use uuid::Uuid;

pub const PUBLIC_BASE: &str = "https://app.test.example";
pub const WEB_ORIGIN: &str = "https://web.test.example";
pub const INTERNAL_TOKEN: &str = "test-internal-token";

static MIGRATED: OnceCell<()> = OnceCell::const_new();

#[derive(Clone)]
pub struct Harness {
    pub admin: Db,
    pub app: Db,
    pub state: AppState,
    pub router: Router,
    pub fake: fake::Fake,
}

pub struct Resp {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&self.body)))
    }
    pub fn location(&self) -> String {
        self.headers
            .get("location")
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default()
    }
    pub fn set_cookies(&self) -> Vec<String> {
        self.headers
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect()
    }
}

pub fn caller(org: Uuid, user: Uuid, roles: &[&str], plan: &str) -> Caller {
    Caller {
        principal: Principal {
            user_id: user.to_string(),
            org_id: org.to_string(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            username: "tester".to_owned(),
            session_id: None,
        },
        plan: plan.to_owned(),
    }
}

impl Harness {
    pub async fn new() -> Self {
        Self::with(
            ServerCreds::default(),
            Duration::from_secs(10),
            Duration::from_secs(15),
        )
        .await
    }

    pub async fn with(server_creds: ServerCreds, short: Duration, long: Duration) -> Self {
        let admin_url = std::env::var("BLISS_TEST_INTEGRATIONS_ADMIN_URL").expect("admin DSN");
        let app_url = std::env::var("BLISS_TEST_INTEGRATIONS_APP_URL").expect("app DSN");
        assert!(admin_url.contains("integrations-test") && app_url.contains("integrations-test"));
        let mut admin_config = DbConfig::new("integrations-svc-test-admin", admin_url);
        admin_config.privileged_role = PrivilegedRolePolicy::Warn;
        let admin = Db::connect(&admin_config).await.unwrap();
        MIGRATED
            .get_or_init(|| async {
                bliss_db::migrate::run(&admin, Path::new("/services/integrations-svc/migrations"))
                    .await
                    .unwrap();
                let mut tx = admin.begin_system(SystemPurpose::CrossOrgWorker).await.unwrap();
                for statement in [
                    "GRANT USAGE ON SCHEMA public TO integrations_app_test",
                    "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO integrations_app_test",
                ] {
                    sqlx::query(statement).execute(tx.conn()).await.unwrap();
                }
                tx.commit().await.unwrap();
            })
            .await;
        let app = Db::connect(&DbConfig::new("integrations-svc-test-app", app_url))
            .await
            .unwrap();

        let fake = fake::start().await;
        let base = fake.base();
        let endpoints = Endpoints {
            slack_api: format!("{base}/slack"),
            gmail_api: format!("{base}/gmail"),
            graph_api: format!("{base}/graph"),
            google_revoke: format!("{base}/revoke"),
            google_authorize: format!("{base}/authorize"),
            google_token: format!("{base}/token"),
            google_userinfo: format!("{base}/userinfo"),
            ms_login_base: format!("{base}/ms"),
            ms_userinfo: format!("{base}/graph/me"),
        };
        let mut http = ProviderHttp::with_phase_timeouts(endpoints, short, long).unwrap();
        http.jitter = Arc::new(|_| 0.0);
        let kek = DevKekProvider::new("test-passphrase", b"test-salt-1234567890", 1).unwrap();
        let cryptor: Arc<IntegrationCryptor> = Arc::new(Cryptor::new(
            kek,
            PgDekStore,
            BlindIndexKey::from_secret("test-blind-index-key-32-bytes-long!!"),
            DEFAULT_CACHE_TTL,
        ));
        let auth = Authenticator::new(
            JwksCache::new(
                HttpJwksFetcher::new("http://127.0.0.1:1/jwks", Duration::from_millis(50)),
                JwksConfig::default(),
            ),
            AuthzGuard::<Redis>::build("", "development", GuardOptions::new("integrations-test"))
                .unwrap(),
            "task-board",
        );
        let state = AppState {
            db: app.clone(),
            auth: Arc::new(auth),
            cryptor,
            http: Arc::new(http),
            server_creds: Arc::new(server_creds),
            public_base_url: Arc::from(PUBLIC_BASE),
            web_origin: Arc::from(WEB_ORIGIN),
            internal_token: Arc::from(INTERNAL_TOKEN),
            image_tag: Arc::from("test"),
            production: false,
            trusted_proxy_hops: 1,
            rate_limiter: Arc::new(RateLimiter::new(None)),
            metrics: metrics_exporter_prometheus::PrometheusBuilder::new()
                .build_recorder()
                .handle(),
        };
        let router = router(state.clone());
        Self {
            admin,
            app,
            state,
            router,
            fake,
        }
    }

    pub async fn request(
        &self,
        method: Method,
        uri: &str,
        who: Option<&Caller>,
        headers: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Resp {
        let mut builder = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let mut request = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let auth: AuthResult = match who {
            Some(c) => Ok(c.clone()),
            None => Err(bliss_auth::authenticate::AuthFailure {
                status: 401,
                detail: "missing bearer token".into(),
                reason: "test".into(),
            }),
        };
        request.extensions_mut().insert(auth);
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = http_body_util::BodyExt::collect(response.into_body())
            .await
            .unwrap()
            .to_bytes()
            .to_vec();
        Resp {
            status,
            headers,
            body,
        }
    }

    pub async fn json(&self, method: Method, uri: &str, who: Option<&Caller>, body: Value) -> Resp {
        self.request(
            method,
            uri,
            who,
            &[("content-type", "application/json")],
            Some(serde_json::to_vec(&body).unwrap()),
        )
        .await
    }

    pub async fn get(&self, uri: &str, who: Option<&Caller>) -> Resp {
        self.request(Method::GET, uri, who, &[], None).await
    }

    /// Save an org's Google OAuth app through the public API (as an org admin).
    pub async fn save_google_app(&self, org: Uuid, admin: Uuid, id: &str, secret: &str) {
        let who = caller(org, admin, &["org_admin"], "enterprise");
        let r = self
            .json(
                Method::PUT,
                "/api/v1/integrations/app-credentials/google",
                Some(&who),
                serde_json::json!({"clientId": id, "clientSecret": secret}),
            )
            .await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    }

    /// Start an OAuth flow; returns (authorize_url query map, state, cookie header value).
    pub async fn start_oauth(
        &self,
        who: &Caller,
        provider: &str,
        body: Value,
    ) -> (std::collections::HashMap<String, String>, String, String) {
        let r = self
            .json(
                Method::POST,
                &format!("/api/v1/integrations/{provider}/connect/start"),
                Some(who),
                body,
            )
            .await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        let url = r.json()["authorizeUrl"].as_str().unwrap().to_owned();
        let query: std::collections::HashMap<String, String> =
            form_urlencoded::parse(url.split_once('?').unwrap().1.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
        let cookie = r.set_cookies().into_iter().next().expect("session cookie");
        let pair = cookie.split(';').next().unwrap().to_owned();
        (query.clone(), query["state"].clone(), pair)
    }

    pub async fn callback(&self, provider: &str, query: &str, cookie: Option<&str>) -> Resp {
        let headers: Vec<(&str, &str)> = cookie.map(|c| vec![("cookie", c)]).unwrap_or_default();
        self.request(
            Method::GET,
            &format!("/ext/{provider}/oauth/callback?{query}"),
            None,
            &headers,
            None,
        )
        .await
    }

    pub async fn decrypt(&self, org: Uuid, blob: Option<Vec<u8>>) -> Option<String> {
        let mut tx = self.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        let out = self
            .state
            .cryptor
            .decrypt(&mut tx, &org.to_string(), blob.as_deref())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        out
    }

    /// Run `sql` as the trusted cross-org scope (test fixtures and assertions only).
    pub async fn sys_exec(&self, sql: &str, binds: &[Uuid]) -> u64 {
        let mut tx = self
            .admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        let mut query = sqlx::query(sql);
        for b in binds {
            query = query.bind(*b);
        }
        let n = query.execute(tx.conn()).await.unwrap().rows_affected();
        tx.commit().await.unwrap();
        n
    }

    pub async fn sys_scalar<T>(&self, sql: &str, binds: &[Uuid]) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        let mut tx = self
            .admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        let mut query = sqlx::query_scalar(sql);
        for b in binds {
            query = query.bind(*b);
        }
        let v: T = query.fetch_one(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        v
    }

    /// A fresh worker sharing this harness's database, cryptor and provider client.
    pub fn refresh_worker(&self) -> integrations_svc::refresh::RefreshWorker {
        integrations_svc::refresh::RefreshWorker {
            db: self.app.clone(),
            cryptor: Arc::clone(&self.state.cryptor),
            http: Arc::clone(&self.state.http),
            server_creds: Arc::clone(&self.state.server_creds),
        }
    }

    /// Insert a connected OAuth connection directly (as a finished callback would have), returning
    /// (connection id, refresh ciphertext).
    #[allow(clippy::too_many_arguments)]
    pub async fn seed_connection(
        &self,
        org: Uuid,
        owner: Option<Uuid>,
        provider: &str,
        access: &str,
        refresh: Option<&str>,
        expires_in_secs: i64,
        external: Option<&str>,
    ) -> Uuid {
        let id = Uuid::now_v7();
        let org_text = org.to_string();
        let mut tx = self.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        let access_enc = self
            .state
            .cryptor
            .encrypt(&mut tx, &org_text, Some(access))
            .await
            .unwrap();
        let refresh_enc = match refresh {
            Some(r) => self
                .state
                .cryptor
                .encrypt(&mut tx, &org_text, Some(r))
                .await
                .unwrap(),
            None => None,
        };
        let (ext_enc, ext_bidx) = match external {
            Some(e) => (
                self.state
                    .cryptor
                    .encrypt(&mut tx, &org_text, Some(e))
                    .await
                    .unwrap(),
                Some(self.state.cryptor.blind_index(e).to_vec()),
            ),
            None => (None, None),
        };
        sqlx::query(
            "INSERT INTO integration_connections (id, org_id, owner_user_id, created_by, scope_kind, provider, \
             status, display_label, access_token_enc, refresh_token_enc, external_account_id_enc, \
             external_account_id_bidx, token_expires_at, scopes) \
             VALUES ($1, $2, $3, $3, $4, $5, 'connected', 'seeded', $6, $7, $8, $9, \
             now() + make_interval(secs => $10::double precision), ARRAY['s'])",
        )
        .bind(id)
        .bind(org)
        .bind(owner)
        .bind(if owner.is_some() { "user" } else { "org" })
        .bind(provider)
        .bind(access_enc)
        .bind(refresh_enc)
        .bind(ext_enc)
        .bind(ext_bidx)
        .bind(expires_in_secs as f64)
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }
}

impl Harness {
    /// The refresh sweep is global (it spans orgs), and the suites share one database: remove
    /// every other org's connections so a sweep only sees the rows this test created.
    pub async fn isolate(&self, org: Uuid) {
        self.sys_exec(
            "DELETE FROM integration_connections WHERE org_id <> $1",
            &[org],
        )
        .await;
    }
}

pub fn new_org() -> Uuid {
    Uuid::now_v7()
}
