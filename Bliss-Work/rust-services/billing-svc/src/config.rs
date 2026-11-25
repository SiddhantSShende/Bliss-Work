//! Settings, ported from `services/billing-svc/app/config.py` (pydantic-settings).
//!
//! Semantics reproduced via `bliss_config::py`: names match case-insensitively; a variable that is
//! SET but of the wrong type (even `""`) fails startup; in production an insecure configuration is
//! refused with the legacy fixed header and one line per problem. Values are never echoed.
//!
//! Variables read by the legacy shared helpers and NOT by `Settings` (so not fields here, but the
//! Rust binary must read them too): `AUTHZ_REDIS_URL` / `REDIS_URL` (authz guard, via
//! `guard_from_env("billing-svc")`), and the Kafka security variables (`services/shared/
//! kafka_security`), represented here by [`bliss_kafka::security::SecurityConfig`].
//!
//! The SQLAlchemy URL rewriting is `Settings::sqlx_database_url`; the ssl context of
//! `sqlalchemy_connect_args` (`sslmode`, `sslrootcert`, verify-full => hostname check) is built by sqlx from the
//! same URL parameters. The pool constants below mirror `create_async_engine(...)`; they are applied in `main`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_config::{ConfigError, Env, py};
use bliss_kafka::security::SecurityConfig;

/// `create_async_engine(pool_size=5, max_overflow=5, pool_recycle=1800, pool_pre_ping=True)`.
pub const DB_POOL_SIZE: u32 = 5;
pub const DB_MAX_OVERFLOW: u32 = 5;
pub const DB_POOL_RECYCLE_SECONDS: u64 = 1800;
/// `connect_args={"server_settings": {"statement_timeout": "30000"}}`.
pub const DB_STATEMENT_TIMEOUT_MS: u32 = 30_000;
/// `MIGRATION_LOCK_KEY` used for the `pg_advisory_xact_lock(hashtext($1)::bigint)` migration lock.
pub const MIGRATION_LOCK_KEY: &str = "billing-svc:migrations";

#[derive(Clone, Debug)]
pub struct Settings {
    pub billing_database_url: String,
    pub kafka_brokers: String,
    pub kafka_security: SecurityConfig,
    pub jwks_url: String,
    pub jwt_issuer: String,
    pub web_origin: String,
    pub trusted_proxy_hops: i64,
    pub log_level: String,
    pub port: i64,
    pub tb_env: String,
    /// `BILLING_INTERNAL_TOKEN` (this service's own `/internal/*` secret).
    pub internal_token: String,
    pub auth_internal_base: String,
    pub auth_internal_token: String,
    pub razorpay_enabled: bool,
    pub razorpay_key_id: String,
    pub razorpay_key_secret: String,
    pub razorpay_webhook_secret: String,
    pub checkout_return_url: String,
    /// `DONATIONS_ENABLED` (default true). Gates donation CREATION only; AEIV snapshots, webhooks and history
    /// stay available.
    pub donations_enabled: bool,
    /// `DONATION_MAX_PER_HOUR` (default 10, ge=1).
    pub donation_max_per_hour: i64,
    /// `DONATION_OPEN_MINUTES` (default 30, ge=1).
    pub donation_open_minutes: i64,
    /// `DONATION_MAX_USD` (default 5000, 1..=1_000_000), whole USD.
    pub donation_max_usd: i64,
}

const DEV_DB_PASSWORD_MARKER: &str = "billing_dev_pw";

/// `Field(default=d, ge=min[, le=max])` on an int setting: a set value that does not parse OR is out of bounds
/// fails startup (names only, never values), like pydantic-settings.
fn bounded(r: &mut py::Reader<'_>, name: &str, default: i64, min: i64, max: Option<i64>) -> i64 {
    let value = r.int(name, default);
    if value < min || max.is_some_and(|m| value > m) {
        r.problem(format!("{name} is out of range"));
        return default;
    }
    value
}

impl Settings {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let mut r = py::Reader::new(env);
        let billing_database_url = r.string(
            "BILLING_DATABASE_URL",
            "postgresql://billing:billing_dev_pw@postgres:5432/billingdb",
        );
        let kafka_brokers = r.string("KAFKA_BROKERS", "kafka:9092");
        let jwks_url = r.string("JWKS_URL", "http://auth-svc:8001/.well-known/jwks.json");
        let jwt_issuer = r.string("JWT_ISSUER", "task-board");
        let web_origin = r.string("WEB_ORIGIN", "http://localhost:5173");
        let trusted_proxy_hops = r.int("TRUSTED_PROXY_HOPS", 1);
        let log_level = r.string("LOG_LEVEL", "info");
        let port = r.int("PORT", 8010);
        let tb_env = r.string("TB_ENV", "development");
        let internal_token = r.string("BILLING_INTERNAL_TOKEN", "");
        let auth_internal_base = r.string("AUTH_INTERNAL_BASE", "http://auth-svc:8001");
        let auth_internal_token = r.string("AUTH_INTERNAL_TOKEN", "");
        let razorpay_enabled = r.boolean("RAZORPAY_ENABLED", false);
        let razorpay_key_id = r.string("RAZORPAY_KEY_ID", "");
        let razorpay_key_secret = r.string("RAZORPAY_KEY_SECRET", "");
        let razorpay_webhook_secret = r.string("RAZORPAY_WEBHOOK_SECRET", "");
        let checkout_return_url = r.string(
            "CHECKOUT_RETURN_URL",
            "http://localhost:5173/billing/purchase/return",
        );
        let donations_enabled = r.boolean("DONATIONS_ENABLED", true);
        let donation_max_per_hour = bounded(&mut r, "DONATION_MAX_PER_HOUR", 10, 1, None);
        let donation_open_minutes = bounded(&mut r, "DONATION_OPEN_MINUTES", 30, 1, None);
        let donation_max_usd = bounded(&mut r, "DONATION_MAX_USD", 5000, 1, Some(1_000_000));
        r.finish()?;

        // `_enforce_prod_safety` (model_validator mode="after"), only in production.
        let mut problems = Vec::new();
        if billing_database_url.contains(DEV_DB_PASSWORD_MARKER) {
            problems.push("BILLING_DATABASE_URL still uses the dev password".to_owned());
        }
        if !billing_database_url.contains("sslmode=verify-full") {
            problems
                .push("BILLING_DATABASE_URL must use sslmode=verify-full in production".to_owned());
        }
        if internal_token.is_empty() {
            problems.push("BILLING_INTERNAL_TOKEN must be set in production".to_owned());
        }
        py::refuse_insecure_in_production(&tb_env, problems)?;

        let kafka_security =
            SecurityConfig::from_env(env).map_err(|e| ConfigError::message(e.to_string()))?;

        Ok(Self {
            billing_database_url,
            kafka_brokers,
            kafka_security,
            jwks_url,
            jwt_issuer,
            web_origin,
            trusted_proxy_hops,
            log_level,
            port,
            tb_env,
            internal_token,
            auth_internal_base,
            auth_internal_token,
            razorpay_enabled,
            razorpay_key_id,
            razorpay_key_secret,
            razorpay_webhook_secret,
            checkout_return_url,
            donations_enabled,
            donation_max_per_hour,
            donation_open_minutes,
            donation_max_usd,
        })
    }

    /// The URL handed to sqlx. Legacy also accepted the SQLAlchemy scheme `postgresql+asyncpg://`; `sslmode` /
    /// `sslrootcert` query parameters are understood by sqlx itself (the constants of `sqlalchemy_connect_args`
    /// are `DB_STATEMENT_TIMEOUT_MS` etc., applied by `bliss_db::DbConfig`).
    pub fn sqlx_database_url(&self) -> String {
        match self
            .billing_database_url
            .strip_prefix("postgresql+asyncpg://")
        {
            Some(rest) => format!("postgresql://{rest}"),
            None => self.billing_database_url.clone(),
        }
    }

    /// `KAFKA_BROKERS` as a list (comma separated, blanks dropped).
    pub fn kafka_broker_list(&self) -> Vec<String> {
        self.kafka_brokers
            .split(',')
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// `PORT` as a TCP port, or `None` if out of range.
    pub fn listen_port(&self) -> Option<u16> {
        u16::try_from(self.port).ok()
    }

    pub fn production(&self) -> bool {
        py::is_production(&self.tb_env)
    }

    /// `razorpay_config_errors`: NAMES (never values) of missing required settings while the
    /// gateway is enabled. The webhook secret is required as soon as the gateway is enabled.
    pub fn razorpay_config_errors(&self) -> Vec<&'static str> {
        if !self.razorpay_enabled {
            return Vec::new();
        }
        let mut missing = Vec::new();
        if self.razorpay_key_id.is_empty() {
            missing.push("RAZORPAY_KEY_ID");
        }
        if self.razorpay_key_secret.is_empty() {
            missing.push("RAZORPAY_KEY_SECRET");
        }
        if self.razorpay_webhook_secret.is_empty() {
            missing.push("RAZORPAY_WEBHOOK_SECRET");
        }
        missing
    }

    /// `razorpay_ready`: enabled AND fully configured.
    pub fn razorpay_ready(&self) -> bool {
        self.razorpay_enabled && self.razorpay_config_errors().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prod(extra: &[(&str, &str)]) -> Env {
        let mut pairs: Vec<(String, String)> = [
            ("TB_ENV", "production"),
            (
                "BILLING_DATABASE_URL",
                "postgresql://billing:pw@db/billingdb?sslmode=verify-full",
            ),
            ("BILLING_INTERNAL_TOKEN", "t"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        for (key, value) in extra {
            pairs.retain(|(k, _)| k != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        Env::from_pairs(pairs)
    }

    #[test]
    fn defaults_match_the_legacy_settings() {
        let s = Settings::from_env(&Env::from_pairs(Vec::<(String, String)>::new())).unwrap();
        assert_eq!(s.port, 8010);
        assert_eq!(s.trusted_proxy_hops, 1);
        assert_eq!(s.jwt_issuer, "task-board");
        assert!(!s.razorpay_enabled);
        assert!(!s.razorpay_ready());
        assert!(s.razorpay_config_errors().is_empty());
    }

    #[test]
    fn production_refuses_each_insecure_setting() {
        assert!(Settings::from_env(&prod(&[])).is_ok());
        for (key, bad) in [
            (
                "BILLING_DATABASE_URL",
                "postgresql://b:billing_dev_pw@db/x?sslmode=verify-full",
            ),
            ("BILLING_DATABASE_URL", "postgresql://b:pw@db/x"),
            ("BILLING_INTERNAL_TOKEN", ""),
        ] {
            assert!(
                Settings::from_env(&prod(&[(key, bad)])).is_err(),
                "{key}={bad}"
            );
        }
    }

    #[test]
    fn a_mistyped_int_or_bool_fails_startup_even_when_empty() {
        for (k, v) in [
            ("PORT", "x"),
            ("PORT", ""),
            ("RAZORPAY_ENABLED", "maybe"),
            ("TRUSTED_PROXY_HOPS", ""),
        ] {
            let env = Env::from_pairs([(k, v)]);
            assert!(Settings::from_env(&env).is_err(), "{k}={v:?}");
        }
    }

    #[test]
    fn donation_settings_defaults_and_bounds() {
        let s = Settings::from_env(&Env::from_pairs(Vec::<(String, String)>::new())).unwrap();
        assert!(s.donations_enabled);
        assert_eq!(s.donation_max_per_hour, 10);
        assert_eq!(s.donation_open_minutes, 30);
        assert_eq!(s.donation_max_usd, 5000);
        let ok = Env::from_pairs([
            ("DONATIONS_ENABLED", "false"),
            ("DONATION_MAX_PER_HOUR", "1"),
            ("DONATION_OPEN_MINUTES", "1"),
            ("DONATION_MAX_USD", "1000000"),
        ]);
        let s = Settings::from_env(&ok).unwrap();
        assert!(!s.donations_enabled);
        assert_eq!(s.donation_max_usd, 1_000_000);
        for (k, v) in [
            ("DONATION_MAX_PER_HOUR", "0"),
            ("DONATION_OPEN_MINUTES", "0"),
            ("DONATION_MAX_USD", "0"),
            ("DONATION_MAX_USD", "1000001"),
            ("DONATION_MAX_USD", ""),
            ("DONATIONS_ENABLED", "maybe"),
        ] {
            assert!(
                Settings::from_env(&Env::from_pairs([(k, v)])).is_err(),
                "{k}={v:?}"
            );
        }
    }

    #[test]
    fn razorpay_readiness_needs_the_webhook_secret_too() {
        let env = Env::from_pairs([
            ("RAZORPAY_ENABLED", "true"),
            ("RAZORPAY_KEY_ID", "k"),
            ("RAZORPAY_KEY_SECRET", "s"),
        ]);
        let s = Settings::from_env(&env).unwrap();
        assert_eq!(s.razorpay_config_errors(), vec!["RAZORPAY_WEBHOOK_SECRET"]);
        assert!(!s.razorpay_ready());
    }
}
