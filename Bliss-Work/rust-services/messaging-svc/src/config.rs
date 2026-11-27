//! Runtime configuration, a port of `services/messaging-svc/internal/config/config.go` (`Load`).
//!
//! Go-family semantics (`bliss_config::go`): every variable is read by EXACT name (`os.Getenv`), an unset or
//! empty value takes the default, an unparseable integer silently takes the default, booleans accept
//! `1/true/yes/on` and `0/false/no/off` (anything else falls back to the default). Errors name the variable,
//! never its value.
//!
//! Only the settings the implemented slices read are carried as typed fields. The settings of unported
//! features (LiveKit, previews, maps, S3) are still VALIDATED exactly as the legacy `Load` does, so a
//! deployment that the Go service refuses is refused here too; and the two backends that the Rust service
//! cannot honour yet (`MEDIA_BACKEND=s3`, recordings) are refused with an explicit message rather than being
//! half-supported (an org purge that could not remove an S3 object would silently keep deleted data).
//!
//! External mail (`EXTMAIL_*`, `internal/extmail/**`) is NOT ported: `load_ext_mail` / `validate_ext_mail` reproduce the
//! legacy loader and validator (so a configuration the Go service refuses is refused here with the same message), and a
//! VALID `EXTMAIL_ENABLED=true` is then refused with an explicit message, like `MEDIA_BACKEND=s3`. With the variable unset
//! (the production default) nothing is read, validated or registered, exactly as in Go.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_config::Env;
use bliss_config::go::atoi;
use bliss_kafka::security::SecurityConfig;

pub const DEV_PASSPHRASE: &str = "dev-master-passphrase-change-me";
pub const DEV_SALT: &str = "dev-master-salt-change-me-16+bytes";

/// `DataConfig`: the at-rest encryption settings (BW2-03: the contract is fixed, see `crypto_boundary`).
#[derive(Clone)]
pub struct DataConfig {
    /// `"dev"` | `"kms"`.
    pub kek_provider: String,
    pub master_passphrase: String,
    pub master_salt: String,
    pub kek_version: i64,
    pub dek_cache_ttl_seconds: f64,
    pub kms_backend: String,
    pub kms_key_id: String,
    pub vault_addr: String,
    pub vault_token: String,
}

impl std::fmt::Debug for DataConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DataConfig(<redacted>)")
    }
}

#[derive(Clone, Debug)]
pub struct MediaConfig {
    pub root: String,
    pub max_bytes: i64,
    pub org_daily_bytes: i64,
    pub url_secret: String,
    pub url_ttl_seconds: i64,
    pub upload_ttl_seconds: i64,
    pub backend: String,
}

/// `PreviewConfig`: the Office Document Sandbox client (`CONVERTER_URL` empty disables previews).
#[derive(Clone, Debug)]
pub struct PreviewConfig {
    pub converter_url: String,
    pub max_input_bytes: i64,
    pub max_output_bytes: i64,
    pub max_sheets_bytes: i64,
    pub wait_seconds: i64,
    pub run_timeout_seconds: i64,
    pub max_in_flight: i64,
    pub failure_ttl_seconds: i64,
    pub user_per_minute: i64,
}

/// `LiveKitConfig`: the SFU (`LIVEKIT_API_KEY` / `LIVEKIT_API_SECRET` / `LIVEKIT_URL`, optional `LIVEKIT_API_URL`). All three set or none;
/// none = "calling is not configured" (token requests answer 503, 1:1 calls still work). The secret never appears in `Debug`.
#[derive(Clone, Default)]
pub struct LiveKitConfig {
    pub api_key: String,
    pub api_secret: String,
    pub url: String,
    pub api_url: String,
}

impl std::fmt::Debug for LiveKitConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveKitConfig")
            .field("url", &self.url)
            .field("api_key", &"<redacted>")
            .field("api_secret", &"<redacted>")
            .finish()
    }
}

/// `MapsConfig`: the server-side static map / geocode proxy (`MAPS_STATIC_API_KEY` empty disables it). The key is a
/// third-party billing credential and never appears in `Debug` output.
#[derive(Clone)]
pub struct MapsConfig {
    pub provider: String,
    pub api_key: String,
}

impl std::fmt::Debug for MapsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapsConfig")
            .field("provider", &self.provider)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// `ExtMailConfig`: external mailboxes (Gmail / Outlook / IMAP). OFF by default. The Rust service does not implement the feature:
/// the type exists so the legacy loader and validator can be reproduced (and tested) exactly, and `Config::from_env` refuses
/// `enabled`. Secrets (`google_client_secret`, `microsoft_client_secret`, `auth_token`) never appear in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct ExtMailConfig {
    /// `EXTMAIL_ENABLED` (default false).
    pub enabled: bool,
    /// `EXTMAIL_WORKERS` (default true).
    pub workers: bool,
    /// `EXTMAIL_SYNC_INTERVAL_SECONDS` (default 300, floor 30).
    pub sync_interval: Duration,
    /// `EXTMAIL_SYNC_CONCURRENCY` (default 4, floor 1).
    pub sync_concurrency: i64,
    /// `EXTMAIL_PER_HOST_CONNECTIONS` (default 2, floor 1).
    pub per_host_limit: i64,
    /// `EXTMAIL_FREE_PROVIDERS` (default `microsoft`), lower-cased and trimmed.
    pub free_providers: Vec<String>,
    pub google_client_id: String,
    pub google_client_secret: String,
    pub microsoft_client_id: String,
    pub microsoft_client_secret: String,
    /// `EXTMAIL_MICROSOFT_TENANT` (default `common`).
    pub microsoft_tenant: String,
    pub oauth_redirect_base: String,
    pub web_base: String,
    pub clamav_addr: String,
    /// `EXTMAIL_ATTACHMENT_MAX_BYTES` (default 25 MiB, floor 1).
    pub attachment_max: i64,
    /// `EXTMAIL_DEFAULT_RETENTION_DAYS` (default 90, clamped 1..=3650).
    pub retention_days: i64,
    /// `EXTMAIL_CONNECT_PER_HOUR` (default 10, floor 1).
    pub mail_per_minute: i64,
    pub auth_url: String,
    pub auth_token: String,
    /// `EXTMAIL_ENTITLEMENT_INTERVAL_SECONDS` (default 300, floor 30).
    pub entitlement_every: Duration,
    /// `EXTMAIL_ENTITLEMENT_WATCH_SECONDS` (default 30, floor 5).
    pub entitlement_watch: Duration,
    /// `EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS` (default 86400, floor 60).
    pub entitlement_max_age: Duration,
    /// `EXTMAIL_ORG_MAX_BYTES` (default 20 GiB, floor 1: 0 would read as "unlimited").
    pub org_max_bytes: i64,
    /// `EXTMAIL_ACCOUNT_MAX_BYTES` (default 5 GiB, floor 1).
    pub account_max_bytes: i64,
    /// `EXTMAIL_MAX_RETENTION_DAYS` (default 365, clamped 1..=3650).
    pub max_retention_days: i64,
    /// `EXTMAIL_ORG_STAGED_MAX_BYTES` (default 512 MiB, floor 1).
    pub org_staged_max_bytes: i64,
    /// `EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES` (default 18 MiB, floor 1).
    pub send_attachments_max: i64,
    /// `EXTMAIL_SEND_PER_DAY` (default 500, floor 1).
    pub send_per_day: i64,
    /// `EXTMAIL_ALLOW_PRIVATE_HOSTS` (default false); refused in production when the feature is on.
    pub allow_private_hosts: bool,
}

impl std::fmt::Debug for ExtMailConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtMailConfig")
            .field("enabled", &self.enabled)
            .field("workers", &self.workers)
            .field("secrets", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// `loadExtMail`: every `EXTMAIL_*` setting with the legacy defaults, floors and clamps. Byte caps are floored at 1, never 0
/// (the consumers read 0 as "unlimited", so a zeroed variable must not switch a quota off).
pub fn load_ext_mail(env: &Env) -> ExtMailConfig {
    let free_providers = getenv(env, "EXTMAIL_FREE_PROVIDERS", "microsoft")
        .split(',')
        .map(|part| part.trim().to_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    let raw = |key: &str| env.get(key).unwrap_or("").to_owned();
    let seconds = |key: &str, default: i64, floor: i64| {
        Duration::from_secs(getenv_int(env, key, default).max(floor) as u64)
    };
    ExtMailConfig {
        enabled: getenv_bool(env, "EXTMAIL_ENABLED", false),
        workers: getenv_bool(env, "EXTMAIL_WORKERS", true),
        sync_interval: seconds("EXTMAIL_SYNC_INTERVAL_SECONDS", 300, 30),
        sync_concurrency: getenv_int(env, "EXTMAIL_SYNC_CONCURRENCY", 4).max(1),
        per_host_limit: getenv_int(env, "EXTMAIL_PER_HOST_CONNECTIONS", 2).max(1),
        free_providers,
        google_client_id: raw("EXTMAIL_GOOGLE_CLIENT_ID"),
        google_client_secret: raw("EXTMAIL_GOOGLE_CLIENT_SECRET"),
        microsoft_client_id: raw("EXTMAIL_MICROSOFT_CLIENT_ID"),
        microsoft_client_secret: raw("EXTMAIL_MICROSOFT_CLIENT_SECRET"),
        microsoft_tenant: getenv(env, "EXTMAIL_MICROSOFT_TENANT", "common"),
        oauth_redirect_base: raw("EXTMAIL_OAUTH_REDIRECT_BASE")
            .trim_end_matches('/')
            .to_owned(),
        web_base: raw("EXTMAIL_WEB_BASE").trim_end_matches('/').to_owned(),
        clamav_addr: raw("EXTMAIL_CLAMAV_ADDR").trim().to_owned(),
        attachment_max: getenv_int(env, "EXTMAIL_ATTACHMENT_MAX_BYTES", 25 << 20).max(1),
        retention_days: getenv_int(env, "EXTMAIL_DEFAULT_RETENTION_DAYS", 90).clamp(1, 3650),
        mail_per_minute: getenv_int(env, "EXTMAIL_CONNECT_PER_HOUR", 10).max(1),
        allow_private_hosts: getenv_bool(env, "EXTMAIL_ALLOW_PRIVATE_HOSTS", false),
        auth_url: raw("EXTMAIL_AUTH_URL")
            .trim()
            .trim_end_matches('/')
            .to_owned(),
        auth_token: raw("EXTMAIL_AUTH_INTERNAL_TOKEN"),
        entitlement_every: seconds("EXTMAIL_ENTITLEMENT_INTERVAL_SECONDS", 300, 30),
        entitlement_watch: seconds("EXTMAIL_ENTITLEMENT_WATCH_SECONDS", 30, 5),
        entitlement_max_age: seconds("EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS", 86400, 60),
        org_max_bytes: getenv_int(env, "EXTMAIL_ORG_MAX_BYTES", 20 << 30).max(1),
        account_max_bytes: getenv_int(env, "EXTMAIL_ACCOUNT_MAX_BYTES", 5 << 30).max(1),
        max_retention_days: getenv_int(env, "EXTMAIL_MAX_RETENTION_DAYS", 365).clamp(1, 3650),
        org_staged_max_bytes: getenv_int(env, "EXTMAIL_ORG_STAGED_MAX_BYTES", 512 << 20).max(1),
        send_attachments_max: getenv_int(env, "EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES", 18 << 20)
            .max(1),
        send_per_day: getenv_int(env, "EXTMAIL_SEND_PER_DAY", 500).max(1),
    }
}

/// `validateExtMail`: refuses configurations that are unsafe in production. A disabled feature is never validated.
pub fn validate_ext_mail(config: &ExtMailConfig, production: bool) -> Result<(), ConfigError> {
    let fail = |message: &str| Err(ConfigError(message.to_owned()));
    if !config.enabled {
        return Ok(());
    }
    if !config.oauth_redirect_base.is_empty()
        && production
        && !config.oauth_redirect_base.starts_with("https://")
    {
        return fail(
            "EXTMAIL_OAUTH_REDIRECT_BASE must be https:// in production (OAuth codes cross it)",
        );
    }
    if production && config.allow_private_hosts {
        return fail(
            "EXTMAIL_ALLOW_PRIVATE_HOSTS must not be set in production (it disables the SSRF guard)",
        );
    }
    if production && (config.auth_url.is_empty() || config.auth_token.is_empty()) {
        return fail(
            "EXTMAIL_AUTH_URL and EXTMAIL_AUTH_INTERNAL_TOKEN are required when EXTMAIL_ENABLED in production: without them the workers cannot learn that an org was downgraded or suspended",
        );
    }
    if production && config.web_base.is_empty() {
        return fail(
            "EXTMAIL_WEB_BASE is required when EXTMAIL_ENABLED in production (the OAuth callback redirects relative to it)",
        );
    }
    if production && config.clamav_addr.is_empty() {
        return fail(
            "EXTMAIL_CLAMAV_ADDR is required when EXTMAIL_ENABLED in production: attachments are never served without a scanner",
        );
    }
    if config.google_client_id.is_empty() != config.google_client_secret.is_empty()
        || config.microsoft_client_id.is_empty() != config.microsoft_client_secret.is_empty()
    {
        return fail("an EXTMAIL OAuth client id and secret must be set together");
    }
    Ok(())
}

/// `MeetingLimitsConfig`: where auth-svc's internal entitlement API is, the single source of truth for whether an org is on a
/// paid subscription. Nothing the client sends (including the JWT `plan` claim) is trusted for the meeting-length cap.
#[derive(Clone, PartialEq, Eq)]
pub struct MeetingLimitsConfig {
    /// `MEETING_AUTH_URL`, else `EXTMAIL_AUTH_URL`, else `http://auth-svc:8001` (no trailing `/`).
    pub auth_url: String,
    /// `MEETING_AUTH_INTERNAL_TOKEN`, else `EXTMAIL_AUTH_INTERNAL_TOKEN`, else `AUTH_INTERNAL_TOKEN`. Never in `Debug`.
    pub auth_token: String,
    /// `MEETING_PLAN_CACHE_SECONDS` (default 60, floor 5): how stale a plan may be before auth-svc is asked again.
    pub cache_ttl: Duration,
}

impl std::fmt::Debug for MeetingLimitsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeetingLimitsConfig")
            .field("auth_url", &self.auth_url)
            .field("auth_token", &"<redacted>")
            .field("cache_ttl", &self.cache_ttl)
            .finish()
    }
}

/// `firstEnv`: the first of `keys` whose trimmed value is non-empty.
fn first_env(env: &Env, keys: &[&str]) -> String {
    keys.iter()
        .map(|key| env.get(key).unwrap_or("").trim())
        .find(|value| !value.is_empty())
        .unwrap_or("")
        .to_owned()
}

/// `loadMeetingLimits`.
pub fn load_meeting_limits(env: &Env) -> MeetingLimitsConfig {
    let mut url = first_env(env, &["MEETING_AUTH_URL", "EXTMAIL_AUTH_URL"]);
    if url.is_empty() {
        url = "http://auth-svc:8001".to_owned();
    }
    MeetingLimitsConfig {
        auth_url: url.trim_end_matches('/').to_owned(),
        auth_token: first_env(
            env,
            &[
                "MEETING_AUTH_INTERNAL_TOKEN",
                "EXTMAIL_AUTH_INTERNAL_TOKEN",
                "AUTH_INTERNAL_TOKEN",
            ],
        ),
        cache_ttl: Duration::from_secs(
            getenv_int(env, "MEETING_PLAN_CACHE_SECONDS", 60).max(5) as u64
        ),
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub database_url: String,
    pub database_replica_url: String,
    pub kafka_brokers: Vec<String>,
    pub kafka_security: SecurityConfig,
    pub outbox_poll_interval_ms: u64,
    pub outbox_listen: bool,
    /// `CALL_RECONNECT_GRACE_SECONDS` (default 90): how long a group call may have nobody connected before it is ended as empty.
    /// See `store::calls_sweep::MEETING_RECONNECT_GRACE_SECONDS` for the derivation; non-positive or invalid falls back to the default.
    pub call_reconnect_grace_seconds: i32,
    /// `CALL_PRESENCE_RECONCILE` (default true): lost-webhook reconciliation, the kill switch for the one rule that closes a participant
    /// row on the SFU's say-so.
    pub call_presence_reconcile: bool,
    pub jwks_url: String,
    pub jwt_issuer: String,
    pub web_origin: String,
    pub redis_url: String,
    /// `AUTHZ_REDIS_URL`, else `REDIS_URL` (shared authz guard; `authzver.FromEnv`).
    pub authz_redis_url: String,
    pub tb_env: String,
    pub data: DataConfig,
    pub media: MediaConfig,
    pub preview: PreviewConfig,
    pub maps: MapsConfig,
    pub livekit: LiveKitConfig,
    /// How the meeting-length cap learns an org's subscription (`MEETING_*`).
    pub meeting_limits: MeetingLimitsConfig,
    /// `MESSAGING_INTERNAL_TOKEN` (read once, at process start, by the Go `internal_delivery.go`).
    pub internal_token: String,
    pub image_tag: String,
    /// `TRUSTED_PROXY_HOPS` (`ratelimit_clientip.go`): default 1, invalid or negative -> 1, 0 disables XFF.
    pub trusted_proxy_hops: usize,
    pub migrations_dir: String,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(pub String);

fn getenv(env: &Env, key: &str, default: &str) -> String {
    match env.get(key) {
        Some(value) if !value.is_empty() => value.to_owned(),
        _ => default.to_owned(),
    }
}

fn getenv_int(env: &Env, key: &str, default: i64) -> i64 {
    match env.get(key).filter(|value| !value.is_empty()) {
        Some(value) => atoi(value).unwrap_or(default),
        None => default,
    }
}

fn getenv_float(env: &Env, key: &str, default: f64) -> f64 {
    match env.get(key).filter(|value| !value.is_empty()) {
        Some(value) => value.parse::<f64>().unwrap_or(default),
        None => default,
    }
}

/// `getenvBool`: an unset or unparseable value falls back to `default` (never silently to false).
fn getenv_bool(env: &Env, key: &str, default: bool) -> bool {
    match env
        .get(key)
        .map(|value| value.trim().to_lowercase())
        .as_deref()
    {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

impl Config {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let err = |message: &str| Err(ConfigError(message.to_owned()));
        let port_text = getenv(env, "MESSAGING_PORT", "8004");
        let port = port_text
            .parse::<u16>()
            .map_err(|_| ConfigError("invalid MESSAGING_PORT".to_owned()))?;
        let database_url = env.get("MESSAGING_DATABASE_URL").unwrap_or("").to_owned();
        let jwks_url = env.get("JWKS_URL").unwrap_or("").to_owned();
        let redis_url = env.get("REDIS_URL").unwrap_or("").to_owned();
        let authz_redis_url = match env.get("AUTHZ_REDIS_URL").filter(|value| !value.is_empty()) {
            Some(value) => value.to_owned(),
            None => redis_url.clone(),
        };
        let data = DataConfig {
            kek_provider: getenv(env, "DATA_KEK_PROVIDER", "dev"),
            master_passphrase: getenv(env, "DATA_MASTER_PASSPHRASE", DEV_PASSPHRASE),
            master_salt: getenv(env, "DATA_MASTER_SALT", DEV_SALT),
            kek_version: getenv_int(env, "DATA_KEK_VERSION", 1),
            dek_cache_ttl_seconds: getenv_float(env, "DATA_DEK_CACHE_TTL_SECONDS", 300.0),
            kms_backend: getenv(env, "DATA_KMS_BACKEND", "vault-transit"),
            kms_key_id: env.get("DATA_KMS_KEY_ID").unwrap_or("").to_owned(),
            vault_addr: env.get("VAULT_ADDR").unwrap_or("").to_owned(),
            vault_token: env.get("VAULT_TOKEN").unwrap_or("").to_owned(),
        };
        let media = MediaConfig {
            root: getenv(env, "MEDIA_ROOT", "/var/lib/blisswork/media"),
            max_bytes: getenv_int(env, "MEDIA_MAX_BYTES", 100 << 20),
            org_daily_bytes: getenv_int(env, "MEDIA_ORG_DAILY_BYTES", 5 << 30),
            url_secret: env.get("MEDIA_URL_SECRET").unwrap_or("").to_owned(),
            url_ttl_seconds: getenv_int(env, "MEDIA_URL_TTL_SECONDS", 600),
            upload_ttl_seconds: getenv_int(env, "MEDIA_UPLOAD_TTL_SECONDS", 86400),
            backend: getenv(env, "MEDIA_BACKEND", "fs").trim().to_lowercase(),
        };
        let kafka_brokers: Vec<String> = getenv(env, "KAFKA_BROKERS", "kafka:9092")
            .split(',')
            .map(str::trim)
            .filter(|broker| !broker.is_empty())
            .map(ToOwned::to_owned)
            .collect();

        // Clamped like the Go loader: anything under 10 ms is a busy loop against Postgres.
        let outbox_poll_interval_ms =
            getenv_int(env, "OUTBOX_POLL_INTERVAL_MS", 500).max(10) as u64;
        let outbox_listen = getenv_bool(env, "OUTBOX_LISTEN", true);
        let call_reconnect_grace_seconds =
            match getenv_int(env, "CALL_RECONNECT_GRACE_SECONDS", 90) {
                secs if secs > 0 && secs <= i64::from(i32::MAX) => secs as i32,
                _ => 90,
            };

        if database_url.is_empty() {
            return err("MESSAGING_DATABASE_URL is required");
        }
        if jwks_url.is_empty() {
            return err("JWKS_URL is required");
        }
        if kafka_brokers.is_empty() {
            return err("KAFKA_BROKERS is required");
        }
        let tb_env = getenv(env, "TB_ENV", "development").trim().to_lowercase();
        let production = tb_env == "production" || tb_env == "prod";
        let ext_mail = load_ext_mail(env);
        validate_ext_mail(&ext_mail, production)?;
        if ext_mail.enabled {
            // Rust-only refusal (not in the Go loader): the external-mail feature (internal/extmail/**: Gmail / Outlook /
            // IMAP sync, send, OAuth, ClamAV, entitlement workers and the /mail/ext routes) is not ported. Starting with
            // the variable set would silently serve a service without the feature the operator asked for.
            return err(
                "EXTMAIL_ENABLED is not implemented by the Rust messaging-svc (external mail is not ported; see docs/migration/rust/messaging-svc-migration.md); unset EXTMAIL_ENABLED or keep the Go service where external mail is on",
            );
        }
        if production {
            if data.master_passphrase == DEV_PASSPHRASE {
                return err(
                    "DATA_MASTER_PASSPHRASE is still the dev default; refusing to start in production",
                );
            }
            if data.master_salt == DEV_SALT {
                return err(
                    "DATA_MASTER_SALT is still the dev default; refusing to start in production",
                );
            }
            if database_url_user(&database_url).as_deref() == Some("taskboard") {
                return err(
                    "MESSAGING_DATABASE_URL must not use the taskboard superuser role — use the least-privileged messaging_user role (bypasses Row-Level Security); refusing to start in production",
                );
            }
            if data.kek_provider != "dev" && data.kek_provider != "kms" {
                return Err(ConfigError(format!(
                    "DATA_KEK_PROVIDER must be 'dev' or 'kms' (got {:?}); refusing to start in production",
                    data.kek_provider
                )));
            }
            if data.kek_provider == "kms" {
                if data.kms_key_id.is_empty() {
                    return err(
                        "DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms; refusing to start in production",
                    );
                }
                if data.kms_backend == "vault-transit"
                    && (data.vault_addr.is_empty() || data.vault_token.is_empty())
                {
                    return err(
                        "VAULT_ADDR and VAULT_TOKEN are required for vault-transit KMS; refusing to start in production",
                    );
                }
                if data.kms_backend == "vault-transit"
                    && !data.vault_addr.is_empty()
                    && !data.vault_addr.starts_with("https://")
                {
                    return Err(ConfigError(format!(
                        "VAULT_ADDR must use https:// in production (got {:?})",
                        data.vault_addr
                    )));
                }
            }
        }
        if media.url_secret.len() < 32 {
            return err(
                "MEDIA_URL_SECRET is required and must be at least 32 bytes (openssl rand -hex 32)",
            );
        }
        if media.max_bytes <= 0 {
            return err("MEDIA_MAX_BYTES must be positive");
        }
        match media.backend.as_str() {
            "fs" => {}
            "s3" => {
                for key in [
                    "MEDIA_S3_ENDPOINT",
                    "MEDIA_S3_BUCKET",
                    "MEDIA_S3_ACCESS_KEY",
                    "MEDIA_S3_SECRET_KEY",
                ] {
                    if env.get(key).unwrap_or("").trim().is_empty() {
                        return Err(ConfigError(format!(
                            "{key} is required when MEDIA_BACKEND=s3"
                        )));
                    }
                }
                // Rust-only refusal (not in the Go loader): there is no S3 client in the locked dependency set.
                return err(
                    "MEDIA_BACKEND=s3 is not implemented by the Rust messaging-svc yet (needs an S3 client crate, see REQUESTS.md); keep the Go service for s3 deployments",
                );
            }
            other => {
                return Err(ConfigError(format!(
                    "MEDIA_BACKEND must be \"fs\" or \"s3\", got {other:?}"
                )));
            }
        }
        if getenv_bool(env, "RECORDINGS_ENABLED", false) {
            if env.get("LIVEKIT_API_SECRET").unwrap_or("").is_empty() {
                return err("RECORDINGS_ENABLED needs LIVEKIT_API_KEY/SECRET/URL");
            }
            // Rust-only refusal: call recording (LiveKit Egress) is not ported yet.
            return err(
                "RECORDINGS_ENABLED is not implemented by the Rust messaging-svc yet; keep the Go service where recordings are on",
            );
        }
        let preview = PreviewConfig {
            converter_url: env
                .get("CONVERTER_URL")
                .unwrap_or("")
                .trim()
                .trim_end_matches('/')
                .to_owned(),
            max_input_bytes: getenv_int(
                env,
                "PREVIEW_MAX_INPUT_BYTES",
                getenv_int(env, "MEDIA_MAX_BYTES", 100 << 20),
            ),
            max_output_bytes: getenv_int(env, "PREVIEW_MAX_OUTPUT_BYTES", 100 << 20),
            max_sheets_bytes: getenv_int(env, "PREVIEW_MAX_SHEETS_BYTES", 16 << 20),
            wait_seconds: getenv_int(env, "PREVIEW_WAIT_SECONDS", 20),
            run_timeout_seconds: getenv_int(env, "PREVIEW_RUN_TIMEOUT_SECONDS", 150),
            max_in_flight: getenv_int(env, "PREVIEW_MAX_INFLIGHT", 2),
            failure_ttl_seconds: getenv_int(env, "PREVIEW_FAILURE_TTL_SECONDS", 300),
            user_per_minute: getenv_int(env, "PREVIEW_USER_PER_MINUTE", 30),
        };
        let maps = MapsConfig {
            provider: getenv(env, "MAPS_STATIC_PROVIDER", "geoapify"),
            api_key: env.get("MAPS_STATIC_API_KEY").unwrap_or("").to_owned(),
        };
        let livekit = LiveKitConfig {
            api_key: env.get("LIVEKIT_API_KEY").unwrap_or("").to_owned(),
            api_secret: env.get("LIVEKIT_API_SECRET").unwrap_or("").to_owned(),
            url: env.get("LIVEKIT_URL").unwrap_or("").to_owned(),
            api_url: env.get("LIVEKIT_API_URL").unwrap_or("").to_owned(),
        };
        let livekit_set = [&livekit.api_key, &livekit.api_secret, &livekit.url]
            .iter()
            .filter(|value| !value.is_empty())
            .count();
        if livekit_set != 0 && livekit_set != 3 {
            return err(
                "livekit: set all of LIVEKIT_API_KEY, LIVEKIT_API_SECRET and LIVEKIT_URL, or none",
            );
        }
        if livekit_set == 3 && livekit.api_secret.len() < 32 {
            return err("livekit: LIVEKIT_API_SECRET must be at least 32 characters");
        }
        let kafka_security =
            SecurityConfig::from_env(env).map_err(|error| ConfigError(error.to_string()))?;

        let trusted_proxy_hops = match env.get("TRUSTED_PROXY_HOPS").map(str::trim) {
            None | Some("") => 1,
            Some(value) => match atoi(value) {
                Some(n) if n >= 0 => n as usize,
                _ => 1,
            },
        };

        Ok(Self {
            port,
            database_url,
            database_replica_url: env
                .get("MESSAGING_DATABASE_REPLICA_URL")
                .unwrap_or("")
                .to_owned(),
            kafka_brokers,
            kafka_security,
            outbox_poll_interval_ms,
            outbox_listen,
            call_reconnect_grace_seconds,
            call_presence_reconcile: getenv_bool(env, "CALL_PRESENCE_RECONCILE", true),
            jwks_url,
            jwt_issuer: getenv(env, "JWT_ISSUER", "task-board"),
            web_origin: getenv(env, "WEB_ORIGIN", "http://localhost:5173"),
            redis_url,
            authz_redis_url,
            tb_env,
            data,
            media,
            preview,
            maps,
            livekit,
            meeting_limits: load_meeting_limits(env),
            internal_token: env.get("MESSAGING_INTERNAL_TOKEN").unwrap_or("").to_owned(),
            image_tag: getenv(env, "IMAGE_TAG", "dev"),
            trusted_proxy_hops,
            migrations_dir: getenv(env, "MIGRATIONS_DIR", "/migrations"),
        })
    }
}

/// The user part of a `postgres://user:pass@host/db` URL (Go: `url.Parse(...).User.Username()`).
fn database_url_user(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let (userinfo, _) = authority.rsplit_once('@')?;
    let user = userinfo.split(':').next()?;
    Some(user.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Vec<(&'static str, &'static str)> {
        vec![
            (
                "MESSAGING_DATABASE_URL",
                "postgres://messaging_user:pw@db/messagingdb",
            ),
            ("JWKS_URL", "http://auth-svc:8001/.well-known/jwks.json"),
            ("MEDIA_URL_SECRET", "0123456789abcdef0123456789abcdef"),
        ]
    }

    #[test]
    fn defaults_match_the_go_loader() {
        let config = Config::from_env(&Env::from_pairs(base())).unwrap();
        assert_eq!(config.port, 8004);
        assert_eq!(config.jwt_issuer, "task-board");
        assert_eq!(config.outbox_poll_interval_ms, 500);
        assert_eq!(config.call_reconnect_grace_seconds, 90);
        assert!(config.call_presence_reconcile);
        assert!(config.outbox_listen);
        assert_eq!(config.trusted_proxy_hops, 1);
        assert_eq!(config.kafka_brokers, vec!["kafka:9092".to_owned()]);
    }

    #[test]
    fn required_variables_are_enforced_in_the_go_order() {
        assert_eq!(
            Config::from_env(&Env::from_pairs::<String, String>([]))
                .unwrap_err()
                .0,
            "MESSAGING_DATABASE_URL is required"
        );
        let mut pairs = base();
        pairs.retain(|(key, _)| *key != "JWKS_URL");
        assert_eq!(
            Config::from_env(&Env::from_pairs(pairs)).unwrap_err().0,
            "JWKS_URL is required"
        );
        let mut pairs = base();
        pairs.retain(|(key, _)| *key != "MEDIA_URL_SECRET");
        assert!(Config::from_env(&Env::from_pairs(pairs)).is_err());
    }

    #[test]
    fn production_rejects_dev_keys_and_the_superuser_role() {
        let mut pairs = base();
        pairs.push(("TB_ENV", "production"));
        assert!(
            Config::from_env(&Env::from_pairs(pairs.clone())).is_err(),
            "dev passphrase"
        );
        pairs.push(("DATA_MASTER_PASSPHRASE", "a-real-passphrase"));
        assert!(
            Config::from_env(&Env::from_pairs(pairs.clone())).is_err(),
            "dev salt"
        );
        pairs.push(("DATA_MASTER_SALT", "a-real-salt-with-16-bytes-plus"));
        assert!(Config::from_env(&Env::from_pairs(pairs.clone())).is_ok());
        let mut superuser = pairs.clone();
        superuser.retain(|(key, _)| *key != "MESSAGING_DATABASE_URL");
        superuser.push((
            "MESSAGING_DATABASE_URL",
            "postgres://taskboard:pw@db/messagingdb",
        ));
        assert!(Config::from_env(&Env::from_pairs(superuser)).is_err());
    }

    #[test]
    fn s3_and_recordings_are_refused_explicitly() {
        let mut pairs = base();
        pairs.push(("MEDIA_BACKEND", "s3"));
        assert!(Config::from_env(&Env::from_pairs(pairs.clone())).is_err());
        let mut pairs = base();
        pairs.push(("MEDIA_BACKEND", "bogus"));
        assert!(
            Config::from_env(&Env::from_pairs(pairs))
                .unwrap_err()
                .0
                .contains("MEDIA_BACKEND must be")
        );
    }

    #[test]
    fn database_url_user_parses_userinfo() {
        assert_eq!(
            database_url_user("postgres://u:p@h/db").as_deref(),
            Some("u")
        );
        assert_eq!(database_url_user("postgres://h/db"), None);
    }

    #[test]
    fn bool_and_int_fall_back_to_defaults() {
        let env = Env::from_pairs([("A", "maybe"), ("B", "off"), ("C", "x")]);
        assert!(getenv_bool(&env, "A", true));
        assert!(!getenv_bool(&env, "B", true));
        assert_eq!(getenv_int(&env, "C", 7), 7);
    }

    // ── external mail (EXTMAIL_*): legacy loader/validator reproduced, the feature itself refused ──

    #[test]
    fn ext_mail_is_off_by_default_and_guarded_in_production() {
        let c = load_ext_mail(&Env::from_pairs::<String, String>([]));
        assert!(!c.enabled && !c.allow_private_hosts && c.workers);
        assert_eq!(c.free_providers, vec!["microsoft".to_owned()]);
        assert_eq!(c.retention_days, 90);
        let base = ExtMailConfig {
            enabled: true,
            clamav_addr: "clamav:3310".into(),
            oauth_redirect_base: "https://app.example/cb".into(),
            web_base: "https://app.example".into(),
            auth_url: "http://auth-svc:8001".into(),
            auth_token: "t".into(),
            ..c.clone()
        };
        assert!(
            validate_ext_mail(&base, true).is_ok(),
            "valid production config rejected"
        );
        type Mutation = fn(&mut ExtMailConfig);
        let cases: [(&str, Mutation); 8] = [
            ("http redirect", |e| {
                e.oauth_redirect_base = "http://app.example/cb".into()
            }),
            ("private hosts", |e| e.allow_private_hosts = true),
            ("no scanner", |e| e.clamav_addr.clear()),
            ("no web base", |e| e.web_base.clear()),
            ("no auth url", |e| e.auth_url.clear()),
            ("no auth token", |e| e.auth_token.clear()),
            ("half google app", |e| e.google_client_id = "x".into()),
            ("half ms app", |e| e.microsoft_client_secret = "x".into()),
        ];
        for (name, mutate) in cases {
            let mut e = base.clone();
            mutate(&mut e);
            assert!(
                validate_ext_mail(&e, true).is_err(),
                "{name}: production config accepted"
            );
        }
        // Disabled means nothing is validated: the feature does not exist.
        let disabled = ExtMailConfig {
            allow_private_hosts: true,
            ..c.clone()
        };
        assert!(
            validate_ext_mail(&disabled, true).is_ok(),
            "disabled feature must not be validated"
        );
        // Dev may skip the scanner and use http, but still not half-configured apps.
        let dev = ExtMailConfig { enabled: true, ..c };
        assert!(
            validate_ext_mail(&dev, false).is_ok(),
            "dev config rejected"
        );
    }

    #[test]
    fn load_ext_mail_reads_every_entitlement_and_quota_setting() {
        // Defaults: quotas are ON, not zero.
        let d = load_ext_mail(&Env::from_pairs::<String, String>([]));
        assert_eq!(d.org_max_bytes, 20 << 30);
        assert_eq!(d.account_max_bytes, 5 << 30);
        assert_eq!(d.org_staged_max_bytes, 512 << 20);
        assert_eq!(d.send_attachments_max, 18 << 20);
        assert_eq!(d.send_per_day, 500);
        assert_eq!(d.max_retention_days, 365);
        assert_eq!(d.entitlement_every, Duration::from_secs(300));
        assert_eq!(d.entitlement_watch, Duration::from_secs(30));
        assert_eq!(d.entitlement_max_age, Duration::from_secs(24 * 3600));
        assert!(
            d.auth_url.is_empty() && d.auth_token.is_empty(),
            "auth-svc must be unset unless configured"
        );

        let mut pairs = vec![
            ("EXTMAIL_AUTH_URL", " http://auth-svc:8001/ "),
            ("EXTMAIL_AUTH_INTERNAL_TOKEN", "tok"),
            ("EXTMAIL_ENTITLEMENT_INTERVAL_SECONDS", "120"),
            ("EXTMAIL_ENTITLEMENT_WATCH_SECONDS", "10"),
            ("EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS", "3600"),
            ("EXTMAIL_ORG_MAX_BYTES", "1000"),
            ("EXTMAIL_ACCOUNT_MAX_BYTES", "500"),
            ("EXTMAIL_MAX_RETENTION_DAYS", "30"),
            ("EXTMAIL_ORG_STAGED_MAX_BYTES", "2000"),
            ("EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES", "3000"),
            ("EXTMAIL_SEND_PER_DAY", "7"),
        ];
        let c = load_ext_mail(&Env::from_pairs(pairs.clone()));
        assert_eq!(
            (c.auth_url.as_str(), c.auth_token.as_str()),
            ("http://auth-svc:8001", "tok")
        );
        assert_eq!(c.entitlement_every, Duration::from_secs(120));
        assert_eq!(c.entitlement_watch, Duration::from_secs(10));
        assert_eq!(c.entitlement_max_age, Duration::from_secs(3600));
        assert_eq!(
            (
                c.org_max_bytes,
                c.account_max_bytes,
                c.max_retention_days,
                c.org_staged_max_bytes,
                c.send_attachments_max,
                c.send_per_day
            ),
            (1000, 500, 30, 2000, 3000, 7)
        );

        // A zero/negative value must not switch a quota off.
        pairs.retain(|(k, _)| *k != "EXTMAIL_ORG_MAX_BYTES" && *k != "EXTMAIL_SEND_PER_DAY");
        pairs.push(("EXTMAIL_ORG_MAX_BYTES", "0"));
        pairs.push(("EXTMAIL_SEND_PER_DAY", "-5"));
        let z = load_ext_mail(&Env::from_pairs(pairs.clone()));
        assert!(
            z.org_max_bytes >= 1 && z.send_per_day >= 1,
            "a zeroed variable disabled a quota"
        );

        // End to end: production validation passes from the environment alone, and fails without EXTMAIL_AUTH_URL.
        let mut full = vec![
            ("EXTMAIL_ENABLED", "true"),
            ("EXTMAIL_CLAMAV_ADDR", "clamav:3310"),
            ("EXTMAIL_OAUTH_REDIRECT_BASE", "https://app.example/cb"),
            ("EXTMAIL_WEB_BASE", "https://app.example"),
            ("EXTMAIL_AUTH_URL", "http://auth-svc:8001"),
            ("EXTMAIL_AUTH_INTERNAL_TOKEN", "tok"),
        ];
        let config = load_ext_mail(&Env::from_pairs(full.clone()));
        assert!(
            validate_ext_mail(&config, true).is_ok(),
            "a fully configured production environment was refused"
        );
        full.retain(|(k, _)| *k != "EXTMAIL_AUTH_URL");
        let config = load_ext_mail(&Env::from_pairs(full));
        assert!(
            validate_ext_mail(&config, true).is_err(),
            "production without EXTMAIL_AUTH_URL must be refused"
        );
    }

    #[test]
    fn ext_mail_loader_floors_clamps_and_trims_like_go() {
        let env = Env::from_pairs([
            ("EXTMAIL_SYNC_INTERVAL_SECONDS", "1"),
            ("EXTMAIL_SYNC_CONCURRENCY", "0"),
            ("EXTMAIL_PER_HOST_CONNECTIONS", "-3"),
            ("EXTMAIL_DEFAULT_RETENTION_DAYS", "99999"),
            ("EXTMAIL_MAX_RETENTION_DAYS", "0"),
            ("EXTMAIL_FREE_PROVIDERS", " Microsoft, GOOGLE ,,"),
            ("EXTMAIL_OAUTH_REDIRECT_BASE", "https://a.example/cb///"),
            ("EXTMAIL_CLAMAV_ADDR", "  clamav:3310 "),
            ("EXTMAIL_ENTITLEMENT_INTERVAL_SECONDS", "5"),
            ("EXTMAIL_ENTITLEMENT_WATCH_SECONDS", "1"),
            ("EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS", "1"),
        ]);
        let c = load_ext_mail(&env);
        assert_eq!(c.sync_interval, Duration::from_secs(30));
        assert_eq!((c.sync_concurrency, c.per_host_limit), (1, 1));
        assert_eq!((c.retention_days, c.max_retention_days), (3650, 1));
        assert_eq!(
            c.free_providers,
            vec!["microsoft".to_owned(), "google".to_owned()]
        );
        assert_eq!(c.oauth_redirect_base, "https://a.example/cb");
        assert_eq!(c.clamav_addr, "clamav:3310");
        assert_eq!(c.entitlement_every, Duration::from_secs(30));
        assert_eq!(c.entitlement_watch, Duration::from_secs(5));
        assert_eq!(c.entitlement_max_age, Duration::from_secs(60));
        assert_eq!(c.microsoft_tenant, "common");
    }

    #[test]
    fn enabling_ext_mail_is_refused_and_the_variable_is_named() {
        // Valid in dev: passes the legacy validator, then the Rust-only refusal names the variable.
        let mut pairs = base();
        pairs.push(("EXTMAIL_ENABLED", "true"));
        let error = Config::from_env(&Env::from_pairs(pairs)).unwrap_err().0;
        assert!(
            error.starts_with("EXTMAIL_ENABLED is not implemented"),
            "{error}"
        );
        // Every legacy spelling of true is refused too.
        for spelling in ["1", "yes", "ON", " True "] {
            let mut pairs = base();
            pairs.push(("EXTMAIL_ENABLED", spelling));
            assert!(
                Config::from_env(&Env::from_pairs(pairs)).is_err(),
                "{spelling}"
            );
        }
        // The legacy validator still speaks first when the configuration is also invalid (half an OAuth app).
        let mut pairs = base();
        pairs.push(("EXTMAIL_ENABLED", "true"));
        pairs.push(("EXTMAIL_GOOGLE_CLIENT_ID", "x"));
        assert_eq!(
            Config::from_env(&Env::from_pairs(pairs)).unwrap_err().0,
            "an EXTMAIL OAuth client id and secret must be set together"
        );
    }

    #[test]
    fn ext_mail_unset_or_false_changes_nothing() {
        // Unset (production default), explicitly false, an unparseable value (falls back to false): all start normally,
        // and none of the EXTMAIL_* validation runs (a private-hosts flag alone is inert while the feature is off).
        for value in [None, Some("false"), Some("0"), Some("maybe"), Some("")] {
            let mut pairs = base();
            if let Some(value) = value {
                pairs.push(("EXTMAIL_ENABLED", value));
            }
            pairs.push(("EXTMAIL_ALLOW_PRIVATE_HOSTS", "true"));
            pairs.push(("TB_ENV", "production"));
            pairs.push(("DATA_MASTER_PASSPHRASE", "a-real-passphrase"));
            pairs.push(("DATA_MASTER_SALT", "a-real-salt-with-16-bytes-plus"));
            assert!(
                Config::from_env(&Env::from_pairs(pairs)).is_ok(),
                "{value:?}"
            );
        }
    }

    // ── meeting limits (MEETING_*) ──

    #[test]
    fn meeting_limits_defaults_and_fallback_chain() {
        let d = load_meeting_limits(&Env::from_pairs::<String, String>([]));
        assert_eq!(d.auth_url, "http://auth-svc:8001");
        assert_eq!(d.auth_token, "");
        assert_eq!(d.cache_ttl, Duration::from_secs(60));

        // URL: MEETING_AUTH_URL beats EXTMAIL_AUTH_URL; trimmed, trailing slash dropped.
        let c = load_meeting_limits(&Env::from_pairs([
            ("EXTMAIL_AUTH_URL", "http://ext:1/"),
            ("MEETING_AUTH_URL", " http://meet:2// "),
        ]));
        assert_eq!(c.auth_url, "http://meet:2");
        let c = load_meeting_limits(&Env::from_pairs([("EXTMAIL_AUTH_URL", "http://ext:1/")]));
        assert_eq!(c.auth_url, "http://ext:1");

        // Token: MEETING_AUTH_INTERNAL_TOKEN, else EXTMAIL_AUTH_INTERNAL_TOKEN, else AUTH_INTERNAL_TOKEN; blank values are skipped.
        let c = load_meeting_limits(&Env::from_pairs([
            ("MEETING_AUTH_INTERNAL_TOKEN", "   "),
            ("EXTMAIL_AUTH_INTERNAL_TOKEN", ""),
            ("AUTH_INTERNAL_TOKEN", " shared "),
        ]));
        assert_eq!(c.auth_token, "shared");
        let c = load_meeting_limits(&Env::from_pairs([
            ("MEETING_AUTH_INTERNAL_TOKEN", "m"),
            ("EXTMAIL_AUTH_INTERNAL_TOKEN", "e"),
            ("AUTH_INTERNAL_TOKEN", "a"),
        ]));
        assert_eq!(c.auth_token, "m");
        let c = load_meeting_limits(&Env::from_pairs([
            ("EXTMAIL_AUTH_INTERNAL_TOKEN", "e"),
            ("AUTH_INTERNAL_TOKEN", "a"),
        ]));
        assert_eq!(c.auth_token, "e");

        // TTL floor of 5 s; an unparseable value takes the default.
        let ttl = |value: &'static str| {
            load_meeting_limits(&Env::from_pairs([("MEETING_PLAN_CACHE_SECONDS", value)])).cache_ttl
        };
        assert_eq!(ttl("1"), Duration::from_secs(5));
        assert_eq!(ttl("-9"), Duration::from_secs(5));
        assert_eq!(ttl("300"), Duration::from_secs(300));
        assert_eq!(ttl("soon"), Duration::from_secs(60));
    }

    #[test]
    fn meeting_limits_token_never_appears_in_debug() {
        let c = load_meeting_limits(&Env::from_pairs([("AUTH_INTERNAL_TOKEN", "super-secret")]));
        assert!(!format!("{c:?}").contains("super-secret"));
        let e = ExtMailConfig {
            auth_token: "super-secret".into(),
            google_client_secret: "gs".into(),
            ..load_ext_mail(&Env::from_pairs::<String, String>([]))
        };
        let shown = format!("{e:?}");
        assert!(!shown.contains("super-secret") && !shown.contains("gs\""));
    }
}
