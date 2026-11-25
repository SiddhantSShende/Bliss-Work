//! Configuration of telemetry-svc. Port of `services/telemetry-svc/app/config.py` (`pydantic-settings`).
//!
//! Reading follows the shared Python-service rules in `bliss_config::py::Reader`: names match case
//! insensitively, a variable that is SET and cannot be parsed as its type fails startup (naming the variable,
//! never its value), and in production the insecure-default checks refuse to start with one aggregated message
//! (legacy `_enforce_prod_safety`).
//!
//! Every legacy setting is accounted for in the report's mapping table. Settings that exist in Python but
//! are deliberately NOT read here:
//! * Rate limits: the legacy numbers and scopes are reproduced in `ratelimit.rs` (default 600/min, beacon 120/min,
//!   intervals 60/min, export 10/min); only slowapi BUCKET compatibility is open (owner decision D-06). The store URL
//!   follows the legacy rule `SLOWAPI_STORAGE_URI`, else `REDIS_URL`, else in-process (`rate_limit_redis_url`).
//! * `DATA_KEK_VERSION`, `DATA_DEK_CACHE_TTL_SECONDS`, `DATA_KMS_BACKEND`, `DATA_KMS_KEY_ID`, `VAULT_ADDR`,
//!   `VAULT_TOKEN`: only the dev KEK provider is wired in this crate (D-03), so a `DATA_KEK_PROVIDER` other
//!   than `dev` is refused at startup instead of decrypting with the wrong key hierarchy.
//! * the pool/TLS parts of `sqlalchemy_connect_args` (`statement_timeout`, ssl context from the URL): those
//!   belong to `bliss-db`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_config::Env;
use bliss_config::py::{Reader, is_production, refuse_insecure_in_production};
use bliss_kafka::security::SecurityConfig;

const DEV_PASSPHRASE: &str = "dev-master-passphrase-change-me";
const DEV_SALT: &str = "dev-master-salt-change-me-16+bytes";
const DEV_BLIND_INDEX_KEY: &str = "dev-blind-index-key-change-me-32+bytes";

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub kafka_brokers: Vec<String>,
    pub kafka_security: SecurityConfig,
    pub jwks_url: String,
    pub jwt_issuer: String,
    pub authz_redis_url: String,
    /// `WEB_ORIGIN`: the one browser origin allowed by CORS besides the desktop (`app://`, `file://`, `null`)
    /// origins (and `localhost` outside production).
    pub web_origin: String,
    /// `TRUSTED_PROXY_HOPS`: reverse-proxy hops in front of the service; the rate limiter's per-IP key skips this many
    /// `X-Forwarded-For` entries from the right.
    pub trusted_proxy_hops: i64,
    /// Rate-limit store: `SLOWAPI_STORAGE_URI`, else `REDIS_URL`; empty (or `memory://...`) means in-process per replica,
    /// as `storage_uri=settings.slowapi_storage_uri or settings.redis_url or "memory://"` in the legacy `rate_limit.py`.
    pub rate_limit_redis_url: String,
    /// `LOG_LEVEL` (default `info`): the `tracing` filter directive.
    pub log_level: String,
    /// `OTEL_EXPORTER_OTLP_ENDPOINT`. The legacy service wires OpenTelemetry only when this is set; here it
    /// only switches W3C `traceparent` propagation on (see `trace.rs`). Spans are NOT exported.
    pub otel_endpoint: String,
    pub task_internal_base: String,
    pub task_internal_token: String,
    /// auth-svc internal base URL and ITS secret, used to forward audited org-setting changes and file acts.
    pub auth_internal_base: String,
    pub auth_internal_token: String,
    /// messaging-svc's internal API (meeting stints) and its own secret. An unset token is NOT a startup
    /// failure: the sync reports "unavailable" and meeting time reads zero.
    pub messaging_internal_base: String,
    pub messaging_internal_token: String,
    pub meeting_sync_enabled: bool,
    pub meeting_sync_overlap_s: i64,
    pub meeting_sync_page_size: i64,
    pub meeting_sync_max_pages: i64,
    pub meeting_stint_max_hours: i64,
    pub data_kek_passphrase: String,
    pub data_kek_salt: String,
    pub data_blind_index_key: String,
    /// Beacon / session / write-path limits (legacy `settings.*`, same defaults).
    pub first_beat_max_credit_ms: i64,
    pub max_new_sessions_per_minute: i64,
    pub max_clock_skew_future_seconds: i64,
    pub max_clock_backdate_seconds: i64,
    pub partition_days_ahead: i32,
    pub max_intervals_per_user_day: usize,
    pub max_devices_per_user: usize,
    pub rollup_timezone: String,
    /// Retention and cadence (legacy names and defaults).
    pub raw_retention_days: i64,
    pub interval_retention_days: i64,
    pub derived_interval_retention_days: i64,
    pub visible_window_days: i64,
    pub session_timeout_seconds: i64,
    pub sweeper_interval_seconds: i64,
    pub rollup_interval_seconds: i64,
    /// `IN_APP_EXECUTABLES`: lowercase, sorted, de-duplicated executable names that ARE BlissWork.
    pub in_app_executables: Vec<String>,
    pub port: u16,
    pub image_tag: String,
    pub tb_env: String,
}

impl Config {
    pub fn production(&self) -> bool {
        is_production(&self.tb_env)
    }

    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let mut reader = Reader::new(env);
        let tb_env = env
            .get_ci("TB_ENV")
            .filter(|value| !value.is_empty())
            .unwrap_or("development")
            .to_owned();
        let database_url = env
            .get_ci("TELEMETRY_DATABASE_URL")
            .filter(|value| !value.is_empty())
            .unwrap_or("postgresql://taskboard:taskboard_dev_pw@postgres:5432/telemetrydb")
            .to_owned();

        let port = u16::try_from(reader.int("PORT", 8006)).unwrap_or_else(|_| {
            reader.problem("PORT is not a valid port");
            8006
        });
        let brokers = env
            .get_ci("KAFKA_BROKERS")
            .unwrap_or("kafka:9092")
            .split(',')
            .map(str::trim)
            .filter(|broker| !broker.is_empty())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        if brokers.is_empty() {
            reader.problem("KAFKA_BROKERS names no broker");
        }

        let max_intervals_per_user_day = reader.int("MAX_INTERVALS_PER_USER_DAY", 10_000);
        let max_devices_per_user = reader.int("MAX_DEVICES_PER_USER", 20);
        if max_intervals_per_user_day <= 0 {
            reader.problem("MAX_INTERVALS_PER_USER_DAY must be positive");
        }
        if max_devices_per_user <= 0 {
            reader.problem("MAX_DEVICES_PER_USER must be positive");
        }
        let first_beat_max_credit_ms = reader.int("FIRST_BEAT_MAX_CREDIT_MS", 120_000);
        let max_new_sessions_per_minute = reader.int("MAX_NEW_SESSIONS_PER_MINUTE", 10);
        let max_clock_skew_future_seconds = reader.int("MAX_CLOCK_SKEW_FUTURE_SECONDS", 300);
        let max_clock_backdate_seconds = reader.int("MAX_CLOCK_BACKDATE_SECONDS", 86_400);
        let partition_days_ahead = i32::try_from(reader.int("PARTITION_DAYS_AHEAD", 30))
            .unwrap_or_else(|_| {
                reader.problem("PARTITION_DAYS_AHEAD is out of range");
                30
            });

        let meeting_stint_max_hours = reader.int("MEETING_STINT_MAX_HOURS", 8);
        let raw_retention_days = reader.int("RAW_RETENTION_DAYS", 90);
        let interval_retention_days = reader.int("INTERVAL_RETENTION_DAYS", 90);
        let derived_interval_retention_days = reader.int("DERIVED_INTERVAL_RETENTION_DAYS", 30);
        let rollup_interval_seconds = reader.int("ROLLUP_INTERVAL_SECONDS", 900);
        let visible_window_days = reader.int("VISIBLE_WINDOW_DAYS", 7);
        let session_timeout_seconds = reader.int("SESSION_TIMEOUT_SECONDS", 180);
        let sweeper_interval_seconds = reader.int("SWEEPER_INTERVAL_SECONDS", 60);
        let meeting_sync_overlap_s = reader.int("MEETING_SYNC_OVERLAP_S", 300);
        let meeting_sync_page_size = reader.int("MEETING_SYNC_PAGE_SIZE", 500);
        let meeting_sync_max_pages = reader.int("MEETING_SYNC_MAX_PAGES", 40);
        let meeting_sync_enabled = reader.boolean("MEETING_SYNC_ENABLED", true);
        let trusted_proxy_hops = reader.int("TRUSTED_PROXY_HOPS", 1);

        let rollup_timezone = reader.string("ROLLUP_TIMEZONE", "UTC");
        // Local-time arithmetic for the reconciled analytics needs a time-zone library, which is owner
        // decision D-T1. Until then only UTC is accepted, so a non-UTC deployment fails at startup instead
        // of silently producing wrong day boundaries and hour heatmaps.
        if !matches!(rollup_timezone.as_str(), "UTC" | "Etc/UTC") {
            reader.problem(
                "ROLLUP_TIMEZONE needs the time-zone decision D-T1 (only UTC is supported)",
            );
        }

        let mut in_app_executables: Vec<String> = reader
            .string("IN_APP_EXECUTABLES", "blisswork.exe")
            .split(',')
            .map(|name| name.trim().to_lowercase())
            .filter(|name| !name.is_empty())
            .collect();
        in_app_executables.sort();
        in_app_executables.dedup();

        let data_kek_passphrase = reader.string("DATA_MASTER_PASSPHRASE", DEV_PASSPHRASE);
        let data_kek_salt = reader.string("DATA_MASTER_SALT", DEV_SALT);
        let data_blind_index_key = reader.string("DATA_BLIND_INDEX_KEY", DEV_BLIND_INDEX_KEY);
        let kek_provider = reader.string("DATA_KEK_PROVIDER", "dev");
        let auth_internal_token = reader.string("AUTH_INTERNAL_TOKEN", "");

        // Legacy `_validate_interval_retention` (a model validator that runs after field parsing).
        if interval_retention_days < 1 {
            reader.problem("INTERVAL_RETENTION_DAYS must be at least 1");
        }
        if derived_interval_retention_days < 1 {
            reader.problem("DERIVED_INTERVAL_RETENTION_DAYS must be at least 1");
        }
        if derived_interval_retention_days > interval_retention_days {
            reader
                .problem("DERIVED_INTERVAL_RETENTION_DAYS must not exceed INTERVAL_RETENTION_DAYS");
        }
        reader
            .finish()
            .map_err(|error| ConfigError(error.to_string()))?;

        // Legacy `_enforce_prod_safety`: the same checks, in the same order, with the same wording.
        let mut problems: Vec<String> = Vec::new();
        if data_kek_passphrase == DEV_PASSPHRASE {
            problems.push("DATA_MASTER_PASSPHRASE is still the dev default".to_owned());
        }
        if data_kek_salt == DEV_SALT {
            problems.push("DATA_MASTER_SALT is still the dev default".to_owned());
        }
        if data_blind_index_key == DEV_BLIND_INDEX_KEY {
            problems.push("DATA_BLIND_INDEX_KEY is still the dev default".to_owned());
        }
        if auth_internal_token.is_empty() || auth_internal_token.starts_with("dev-internal-token") {
            problems.push(
                "AUTH_INTERNAL_TOKEN must be set to a real value (file-access audit forwarding)"
                    .to_owned(),
            );
        }
        if database_url.contains("taskboard_dev_pw") {
            problems.push("TELEMETRY_DATABASE_URL still uses the dev password".to_owned());
        }
        if !database_url.contains("sslmode=verify-full") {
            problems.push(
                "TELEMETRY_DATABASE_URL must use sslmode=verify-full in production".to_owned(),
            );
        }
        if kek_provider != "dev" && kek_provider != "kms" {
            problems.push(format!(
                "DATA_KEK_PROVIDER must be 'dev' or 'kms' (got {kek_provider:?})"
            ));
        }
        refuse_insecure_in_production(&tb_env, problems)
            .map_err(|error| ConfigError(error.to_string()))?;
        // `kms` is a valid legacy provider that this crate does not implement (D-03): never decrypt with the
        // wrong key hierarchy. A KMS deployment stays on the Python service.
        if kek_provider != "dev" {
            return Err(ConfigError(format!(
                "DATA_KEK_PROVIDER={kek_provider:?} is not implemented by the Rust telemetry-svc; \
                 only 'dev' is supported (owner decision D-03)"
            )));
        }

        let rate_limit_redis_url = {
            let configured = env
                .get_ci("SLOWAPI_STORAGE_URI")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| env.get_ci("REDIS_URL").unwrap_or(""));
            if configured.starts_with("memory:") {
                String::new()
            } else {
                configured.to_owned()
            }
        };
        let authz_redis_url = env
            .get_ci("AUTHZ_REDIS_URL")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| env.get_ci("REDIS_URL").unwrap_or(""))
            .to_owned();
        Ok(Self {
            database_url,
            kafka_brokers: brokers,
            kafka_security: SecurityConfig::from_env(env)
                .map_err(|error| ConfigError(error.to_string()))?,
            jwks_url: env
                .get_ci("JWKS_URL")
                .filter(|value| !value.is_empty())
                .unwrap_or("http://auth-svc:8001/.well-known/jwks.json")
                .to_owned(),
            jwt_issuer: env
                .get_ci("JWT_ISSUER")
                .filter(|value| !value.is_empty())
                .unwrap_or("task-board")
                .to_owned(),
            authz_redis_url,
            web_origin: env
                .get_ci("WEB_ORIGIN")
                .unwrap_or("http://localhost:5173")
                .to_owned(),
            trusted_proxy_hops,
            rate_limit_redis_url,
            log_level: env.get_ci("LOG_LEVEL").unwrap_or("info").to_owned(),
            otel_endpoint: env
                .get("OTEL_EXPORTER_OTLP_ENDPOINT")
                .unwrap_or("")
                .to_owned(),
            task_internal_base: env
                .get_ci("TASK_INTERNAL_BASE")
                .filter(|value| !value.is_empty())
                .unwrap_or("http://task-svc:8002")
                .to_owned(),
            task_internal_token: env.get_ci("TASK_INTERNAL_TOKEN").unwrap_or("").to_owned(),
            auth_internal_base: env
                .get_ci("AUTH_INTERNAL_BASE")
                .filter(|value| !value.is_empty())
                .unwrap_or("http://auth-svc:8001")
                .to_owned(),
            auth_internal_token,
            messaging_internal_base: env
                .get_ci("MESSAGING_INTERNAL_BASE")
                .filter(|value| !value.is_empty())
                .unwrap_or("http://messaging-svc:8004")
                .to_owned(),
            messaging_internal_token: env
                .get_ci("MESSAGING_INTERNAL_TOKEN")
                .unwrap_or("")
                .to_owned(),
            meeting_sync_enabled,
            meeting_sync_overlap_s,
            meeting_sync_page_size,
            meeting_sync_max_pages,
            meeting_stint_max_hours,
            data_kek_passphrase,
            data_kek_salt,
            data_blind_index_key,
            first_beat_max_credit_ms,
            max_new_sessions_per_minute,
            max_clock_skew_future_seconds,
            max_clock_backdate_seconds,
            partition_days_ahead,
            max_intervals_per_user_day: usize::try_from(max_intervals_per_user_day)
                .unwrap_or(10_000),
            max_devices_per_user: usize::try_from(max_devices_per_user).unwrap_or(20),
            rollup_timezone,
            raw_retention_days,
            interval_retention_days,
            derived_interval_retention_days,
            visible_window_days,
            session_timeout_seconds,
            sweeper_interval_seconds,
            rollup_interval_seconds,
            in_app_executables,
            port,
            image_tag: env.get_ci("IMAGE_TAG").unwrap_or("dev").to_owned(),
            tb_env,
        })
    }

    /// The `tracing` filter for `LOG_LEVEL` (legacy: `getattr(logging, level.upper(), logging.INFO)`, so an
    /// unknown name means INFO). `critical` maps to `error`, the closest `tracing` level.
    pub fn log_directive(&self) -> &'static str {
        match self.log_level.trim().to_ascii_lowercase().as_str() {
            "debug" => "debug",
            "warning" | "warn" => "warn",
            "error" | "critical" | "fatal" => "error",
            _ => "info",
        }
    }
}

impl Config {
    /// The settings the background workers and maintenance jobs read.
    pub fn worker_settings(&self) -> crate::workers::WorkerSettings {
        let positive = |seconds: i64| {
            std::time::Duration::from_secs(u64::try_from(seconds.max(1)).unwrap_or(1))
        };
        crate::workers::WorkerSettings {
            rollup_timezone: self.rollup_timezone.clone(),
            rollup_interval: positive(self.rollup_interval_seconds),
            sweeper_interval: positive(self.sweeper_interval_seconds),
            session_timeout_seconds: self.session_timeout_seconds,
            raw_retention_days: self.raw_retention_days,
            interval_retention_days: self.interval_retention_days,
            derived_interval_retention_days: self.derived_interval_retention_days,
            partition_days_ahead: self.partition_days_ahead,
            store: crate::reconcile_store::StoreSettings {
                meeting_stint_max_hours: self.meeting_stint_max_hours,
                late_keep_days: self
                    .derived_interval_retention_days
                    .min(self.interval_retention_days)
                    - 1,
            },
        }
    }

    pub fn meeting_sync(&self) -> crate::meeting_sync::MeetingSyncConfig {
        crate::meeting_sync::MeetingSyncConfig {
            enabled: self.meeting_sync_enabled,
            base: self.messaging_internal_base.clone(),
            token: self.messaging_internal_token.clone(),
            overlap_seconds: self.meeting_sync_overlap_s,
            page_size: self.meeting_sync_page_size,
            max_pages: self.meeting_sync_max_pages,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD_DB: &str = "postgresql://taskboard:pw@db/telemetrydb?sslmode=verify-full";

    fn production(extra: &[(&str, &str)]) -> Env {
        let mut pairs = vec![
            ("TB_ENV", "production"),
            ("TELEMETRY_DATABASE_URL", GOOD_DB),
            ("DATA_MASTER_PASSPHRASE", "a-real-passphrase"),
            ("DATA_MASTER_SALT", "a-real-salt-of-sixteen-plus-bytes"),
            (
                "DATA_BLIND_INDEX_KEY",
                "a-real-blind-index-key-of-32-plus-bytes",
            ),
            ("AUTH_INTERNAL_TOKEN", "a-real-token"),
        ];
        pairs.extend_from_slice(extra);
        Env::from_pairs(pairs)
    }

    #[test]
    fn production_requires_verified_database_tls() {
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            (
                "TELEMETRY_DATABASE_URL",
                "postgresql://taskboard:pw@db/telemetrydb",
            ),
        ]);
        let error = Config::from_env(&env).unwrap_err().to_string();
        assert!(error.starts_with("refusing to start in production with insecure configuration:"));
        assert!(
            error.contains("TELEMETRY_DATABASE_URL must use sslmode=verify-full in production")
        );
        assert!(Config::from_env(&production(&[])).is_ok());
    }

    #[test]
    fn production_refuses_dev_sentinels_and_a_missing_internal_token() {
        let env = Env::from_pairs([("TB_ENV", "prod"), ("TELEMETRY_DATABASE_URL", GOOD_DB)]);
        let error = Config::from_env(&env).unwrap_err().to_string();
        for needle in [
            "DATA_MASTER_PASSPHRASE is still the dev default",
            "DATA_MASTER_SALT is still the dev default",
            "DATA_BLIND_INDEX_KEY is still the dev default",
            "AUTH_INTERNAL_TOKEN must be set to a real value (file-access audit forwarding)",
        ] {
            assert!(error.contains(needle), "{needle}");
        }
        let dev_token = production(&[("AUTH_INTERNAL_TOKEN", "dev-internal-token-x")]);
        assert!(Config::from_env(&dev_token).is_err());
    }

    #[test]
    fn development_accepts_the_defaults() {
        let config = Config::from_env(&Env::from_pairs([("TB_ENV", "development")])).unwrap();
        assert_eq!(config.port, 8006);
        assert_eq!(config.raw_retention_days, 90);
        assert_eq!(config.derived_interval_retention_days, 30);
        assert_eq!(config.session_timeout_seconds, 180);
        assert_eq!(config.messaging_internal_base, "http://messaging-svc:8004");
        assert!(config.meeting_sync_enabled);
        assert_eq!(config.in_app_executables, ["blisswork.exe"]);
        assert_eq!(config.web_origin, "http://localhost:5173");
        assert_eq!(config.trusted_proxy_hops, 1);
        assert_eq!(config.log_directive(), "info");
    }

    #[test]
    fn the_rate_limit_store_follows_the_legacy_precedence() {
        let url = |pairs: &[(&str, &str)]| {
            Config::from_env(&Env::from_pairs(pairs.iter().copied()))
                .unwrap()
                .rate_limit_redis_url
        };
        assert_eq!(url(&[]), "");
        assert_eq!(
            url(&[("REDIS_URL", "redis://r:6379/0")]),
            "redis://r:6379/0"
        );
        assert_eq!(
            url(&[
                ("REDIS_URL", "redis://r:6379/0"),
                ("SLOWAPI_STORAGE_URI", "redis://s:6379/1")
            ]),
            "redis://s:6379/1"
        );
        assert_eq!(url(&[("SLOWAPI_STORAGE_URI", "memory://")]), "");
    }

    #[test]
    fn a_set_but_unparseable_number_fails_startup_naming_only_the_variable() {
        let env = Env::from_pairs([("SESSION_TIMEOUT_SECONDS", "soon")]);
        let error = Config::from_env(&env).unwrap_err().to_string();
        assert!(error.contains("SESSION_TIMEOUT_SECONDS is not a valid integer"));
        assert!(!error.contains("soon"));
    }

    #[test]
    fn retention_validators_match_the_legacy_model_validator() {
        let env = Env::from_pairs([
            ("INTERVAL_RETENTION_DAYS", "10"),
            ("DERIVED_INTERVAL_RETENTION_DAYS", "11"),
        ]);
        let error = Config::from_env(&env).unwrap_err().to_string();
        assert!(
            error.contains(
                "DERIVED_INTERVAL_RETENTION_DAYS must not exceed INTERVAL_RETENTION_DAYS"
            )
        );
        let env = Env::from_pairs([("INTERVAL_RETENTION_DAYS", "0")]);
        assert!(
            Config::from_env(&env)
                .unwrap_err()
                .to_string()
                .contains("must be at least 1")
        );
    }

    #[test]
    fn meeting_sync_flag_uses_pydantic_booleans_and_rejects_junk() {
        let off = Env::from_pairs([("MEETING_SYNC_ENABLED", "off")]);
        assert!(!Config::from_env(&off).unwrap().meeting_sync_enabled);
        let junk = Env::from_pairs([("MEETING_SYNC_ENABLED", "maybe")]);
        assert!(
            Config::from_env(&junk)
                .unwrap_err()
                .to_string()
                .contains("MEETING_SYNC_ENABLED")
        );
    }

    #[test]
    fn only_utc_and_the_dev_kek_provider_are_accepted() {
        let tz = Env::from_pairs([("ROLLUP_TIMEZONE", "Europe/Paris")]);
        assert!(
            Config::from_env(&tz)
                .unwrap_err()
                .to_string()
                .contains("D-T1")
        );
        let kms = Env::from_pairs([("DATA_KEK_PROVIDER", "kms")]);
        assert!(
            Config::from_env(&kms)
                .unwrap_err()
                .to_string()
                .contains("D-03")
        );
    }

    #[test]
    fn in_app_executables_are_lowercased_sorted_and_deduplicated() {
        let env = Env::from_pairs([(
            "IN_APP_EXECUTABLES",
            " Electron.exe, blisswork.exe,ELECTRON.EXE,",
        )]);
        let config = Config::from_env(&env).unwrap();
        assert_eq!(config.in_app_executables, ["blisswork.exe", "electron.exe"]);
    }

    #[test]
    fn log_level_follows_python_logging_names() {
        let level = |name: &str| {
            Config::from_env(&Env::from_pairs([("LOG_LEVEL", name)]))
                .unwrap()
                .log_directive()
        };
        assert_eq!(level("DEBUG"), "debug");
        assert_eq!(level("warning"), "warn");
        assert_eq!(level("critical"), "error");
        assert_eq!(level("nonsense"), "info");
    }
}
