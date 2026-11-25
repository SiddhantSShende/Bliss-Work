//! `Settings` (`app/config.py`): pydantic-settings semantics, via `bliss_config::py::Reader`.
//!
//! Every field keeps the legacy default and env name (case-insensitive; a value of the wrong type
//! fails startup; values are never echoed). In production (`TB_ENV` = `production`/`prod`) the
//! `_enforce_prod_safety` refusals are reproduced with their fixed messages.
//!
//! Variables read outside `Settings` by the legacy code and read here too: `AUTH_INTERNAL_TOKEN`,
//! `IMAGE_TAG`, `JWT_PUBLIC_KEY_PATH_PREVIOUS`, `JWT_KID_PREVIOUS`, `AUTHZ_REDIS_URL` (falls back to
//! `REDIS_URL`), `PORT`, `MIGRATIONS_DIR`, the Kafka security variables (`bliss_kafka::security`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;

use bliss_config::py::{Reader, is_production, refuse_insecure_in_production};
use bliss_config::{ConfigError, Env};
use bliss_kafka::security::SecurityConfig;

pub const DEV_PASSPHRASE: &str = "dev-master-passphrase-change-me";
pub const DEV_SALT: &str = "dev-master-salt-change-me-16+bytes";
pub const DEV_BLIND: &str = "dev-blind-index-key-change-me-32+bytes";

#[derive(Clone, Debug)]
pub struct Settings {
    pub auth_database_url: String,
    pub kafka_brokers: String,
    pub kafka_security: SecurityConfig,
    pub jwt_issuer: String,
    pub jwt_access_ttl_seconds: i64,
    pub jwt_refresh_ttl_seconds: i64,
    pub jwt_private_key_path: String,
    pub jwt_public_key_path: String,
    pub jwt_kid: String,
    pub jwks_url: String,
    pub jwt_public_key_path_previous: String,
    pub jwt_kid_previous: String,
    pub super_admin_email: String,
    pub super_admin_password_hash: String,
    pub super_admin_session_ttl_seconds: i64,
    pub admin_telemetry_database_url: String,
    pub admin_billing_database_url: String,
    pub web_origin: String,
    pub invite_base_url: String,
    pub billing_internal_base: String,
    pub billing_internal_token: String,
    pub aeiv_billing_origin: String,
    pub aeiv_billing_page_url: String,
    pub aeiv_api_base: String,
    pub aeiv_event_secrets: String,
    pub aeiv_api_secrets: String,
    pub blisswork_app_url: String,
    /// `DONATIONS_ENABLED`: stops new donation records and hand-over tokens without disabling the shared AEIV webhook, event feed, or reconciliation.
    pub donations_enabled: bool,
    /// `DONATION_RECONCILE_MIN_AGE_MINUTES` (>= 1, default 5): reconciliation asks AEIV about donations still `pending` after this long.
    pub donation_reconcile_min_age_minutes: i64,
    /// `DONATION_RECONCILE_MAX_AGE_DAYS` (>= 1, default 30): it stops asking about older ones.
    pub donation_reconcile_max_age_days: i64,
    /// `DONATION_RECONCILE_BATCH` (1..=500, default 200).
    pub donation_reconcile_batch: i64,
    /// `AEIV_FEED_LOOKBACK_MINUTES` (5..=10080, default 120): how far behind the feed's head the replay starts.
    pub aeiv_feed_lookback_minutes: i64,
    pub billing_trial_days: i64,
    pub billing_trial_member_limit: i64,
    pub billing_renewal_reminder_days: i64,
    pub billing_recovery_hours: i64,
    pub billing_deletion_days: i64,
    pub billing_deletion_warning_hours: i64,
    pub doc_converter_base: String,
    pub prometheus_url: String,
    pub alertmanager_url: String,
    pub grafana_public_url: String,
    pub reset_password_url: String,
    pub verify_email_url: String,
    pub reset_token_ttl_minutes: i64,
    pub email_verify_ttl_hours: i64,
    pub login_max_failed_attempts: i64,
    pub lockout_minutes: i64,
    pub require_email_verification: bool,
    pub mfa_pending_ttl_minutes: i64,
    pub mfa_grace_period_days: i64,
    pub org_delete_grace_days: i64,
    pub captcha_enabled: bool,
    pub captcha_length: i64,
    pub captcha_ttl_seconds: i64,
    pub captcha_max_attempts: i64,
    pub captcha_rate_limit_per_minute: i64,
    pub captcha_exempt_platforms: String,
    pub redis_url: String,
    pub slowapi_storage_uri: String,
    pub authz_redis_url: String,
    pub cookie_secure: bool,
    pub cookie_samesite: String,
    pub data_kek_provider: String,
    pub data_master_passphrase: String,
    pub data_master_salt: String,
    pub data_kek_version: i64,
    pub data_blind_index_key: String,
    pub data_dek_cache_ttl_seconds: f64,
    pub data_kms_backend: String,
    pub data_kms_key_id: String,
    pub vault_addr: String,
    pub vault_token: String,
    pub argon2_time_cost: i64,
    pub argon2_memory_kib: i64,
    pub argon2_parallelism: i64,
    pub trusted_proxy_hops: i64,
    pub log_level: String,
    pub tb_env: String,
    pub site_id: String,
    pub site_endpoints: String,
    pub placement_candidates: String,
    pub site_storage_ceiling_gb: i64,
    pub site_capacity_report_seconds: i64,
    pub site_capacity_max_age_seconds: i64,
    pub ops_alert_webhook_url: String,
    // Read outside `Settings` in the legacy code.
    pub internal_token: String,
    pub image_tag: String,
    pub port: u16,
    pub migrations_dir: String,
    pub audit_archive_database_url: String,
}

impl Settings {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let mut r = Reader::new(env);
        let s = Settings {
            auth_database_url: r.string(
                "AUTH_DATABASE_URL",
                "postgresql://taskboard:taskboard_dev_pw@postgres:5432/authdb",
            ),
            kafka_brokers: r.string("KAFKA_BROKERS", "kafka:9092"),
            kafka_security: SecurityConfig::plaintext(),
            jwt_issuer: r.string("JWT_ISSUER", "task-board"),
            jwt_access_ttl_seconds: r.int("JWT_ACCESS_TTL_SECONDS", 300),
            jwt_refresh_ttl_seconds: r.int("JWT_REFRESH_TTL_SECONDS", 2_592_000),
            jwt_private_key_path: r.string("JWT_PRIVATE_KEY_PATH", "/keys/ed25519_private.pem"),
            jwt_public_key_path: r.string("JWT_PUBLIC_KEY_PATH", "/keys/ed25519_public.pem"),
            jwt_kid: r.string("JWT_KID", "dev-ed25519-1"),
            jwks_url: r.string("JWKS_URL", "http://auth-svc:8001/.well-known/jwks.json"),
            // Read with os.getenv in security/keys.py: an empty value means "not mid-rotation".
            jwt_public_key_path_previous: env
                .get("JWT_PUBLIC_KEY_PATH_PREVIOUS")
                .unwrap_or("")
                .to_owned(),
            jwt_kid_previous: env.get("JWT_KID_PREVIOUS").unwrap_or("").to_owned(),
            super_admin_email: r.string("SUPER_ADMIN_EMAIL", ""),
            super_admin_password_hash: r.string("SUPER_ADMIN_PASSWORD_HASH", ""),
            super_admin_session_ttl_seconds: r.int("SUPER_ADMIN_SESSION_TTL_SECONDS", 3600),
            admin_telemetry_database_url: r.string("TELEMETRY_DATABASE_URL", ""),
            admin_billing_database_url: r.string("BILLING_DATABASE_URL", ""),
            web_origin: r.string("WEB_ORIGIN", "http://localhost:5173"),
            invite_base_url: r.string("INVITE_BASE_URL", "http://localhost:5173/invite"),
            billing_internal_base: r.string("BILLING_INTERNAL_BASE", ""),
            billing_internal_token: r.string("BILLING_INTERNAL_TOKEN", ""),
            aeiv_billing_origin: r.string("AEIV_BILLING_ORIGIN", "https://aeivinternational.com"),
            aeiv_billing_page_url: r.string(
                "AEIV_BILLING_PAGE_URL",
                "https://aeivinternational.com/billing/blisswork",
            ),
            aeiv_api_base: r.string(
                "AEIV_API_BASE",
                "https://aeivinternational.com/billing/api/integrations/blisswork",
            ),
            aeiv_event_secrets: r.string("AEIV_EVENT_SECRETS", ""),
            aeiv_api_secrets: r.string("AEIV_API_SECRETS", ""),
            blisswork_app_url: r.string("BLISSWORK_APP_URL", ""),
            donations_enabled: r.boolean("DONATIONS_ENABLED", true),
            donation_reconcile_min_age_minutes: ranged(
                &mut r,
                "DONATION_RECONCILE_MIN_AGE_MINUTES",
                5,
                1,
                i64::MAX,
            ),
            donation_reconcile_max_age_days: ranged(
                &mut r,
                "DONATION_RECONCILE_MAX_AGE_DAYS",
                30,
                1,
                i64::MAX,
            ),
            donation_reconcile_batch: ranged(&mut r, "DONATION_RECONCILE_BATCH", 200, 1, 500),
            aeiv_feed_lookback_minutes: ranged(
                &mut r,
                "AEIV_FEED_LOOKBACK_MINUTES",
                120,
                5,
                10_080,
            ),
            billing_trial_days: r.int("BILLING_TRIAL_DAYS", 7),
            billing_trial_member_limit: r.int("BILLING_TRIAL_MEMBER_LIMIT", 9),
            billing_renewal_reminder_days: r.int("BILLING_RENEWAL_REMINDER_DAYS", 7),
            billing_recovery_hours: r.int("BILLING_RECOVERY_HOURS", 48),
            billing_deletion_days: r.int("BILLING_DELETION_DAYS", 7),
            billing_deletion_warning_hours: r.int("BILLING_DELETION_WARNING_HOURS", 24),
            doc_converter_base: r.string("AUTH_SVC_DOC_CONVERTER_URL", ""),
            prometheus_url: r.string("PROMETHEUS_URL", "http://prometheus:9090"),
            alertmanager_url: r.string("ALERTMANAGER_URL", "http://alertmanager:9093"),
            grafana_public_url: r.string("GRAFANA_PUBLIC_URL", "http://localhost:3000"),
            reset_password_url: r
                .string("RESET_PASSWORD_URL", "http://localhost:5173/reset-password"),
            verify_email_url: r.string("VERIFY_EMAIL_URL", "http://localhost:5173/verify-email"),
            reset_token_ttl_minutes: r.int("RESET_TOKEN_TTL_MINUTES", 30),
            email_verify_ttl_hours: r.int("EMAIL_VERIFY_TTL_HOURS", 48),
            login_max_failed_attempts: r.int("LOGIN_MAX_FAILED_ATTEMPTS", 8),
            lockout_minutes: r.int("LOCKOUT_MINUTES", 15),
            require_email_verification: r.boolean("REQUIRE_EMAIL_VERIFICATION", false),
            mfa_pending_ttl_minutes: r.int("MFA_PENDING_TTL_MINUTES", 5),
            mfa_grace_period_days: r.int("MFA_GRACE_PERIOD_DAYS", 14),
            org_delete_grace_days: r.int("ORG_DELETE_GRACE_DAYS", 7),
            captcha_enabled: r.boolean("CAPTCHA_ENABLED", true),
            captcha_length: r.int("CAPTCHA_LENGTH", 6),
            captcha_ttl_seconds: r.int("CAPTCHA_TTL_SECONDS", 300),
            captcha_max_attempts: r.int("CAPTCHA_MAX_ATTEMPTS", 5),
            captcha_rate_limit_per_minute: r.int("CAPTCHA_RATE_LIMIT_PER_MINUTE", 20),
            captcha_exempt_platforms: r.string("CAPTCHA_EXEMPT_PLATFORMS", "macos,ios"),
            redis_url: r.string("REDIS_URL", ""),
            slowapi_storage_uri: r.string("SLOWAPI_STORAGE_URI", ""),
            authz_redis_url: String::new(),
            cookie_secure: r.boolean("COOKIE_SECURE", false),
            cookie_samesite: r.string("COOKIE_SAMESITE", "lax"),
            data_kek_provider: r.string("DATA_KEK_PROVIDER", "dev"),
            data_master_passphrase: r.string("DATA_MASTER_PASSPHRASE", DEV_PASSPHRASE),
            data_master_salt: r.string("DATA_MASTER_SALT", DEV_SALT),
            data_kek_version: r.int("DATA_KEK_VERSION", 1),
            data_blind_index_key: r.string("DATA_BLIND_INDEX_KEY", DEV_BLIND),
            data_dek_cache_ttl_seconds: r.float("DATA_DEK_CACHE_TTL_SECONDS", 300.0),
            data_kms_backend: r.string("DATA_KMS_BACKEND", "vault-transit"),
            data_kms_key_id: r.string("DATA_KMS_KEY_ID", ""),
            vault_addr: r.string("VAULT_ADDR", ""),
            vault_token: r.string("VAULT_TOKEN", ""),
            argon2_time_cost: r.int("ARGON2_TIME_COST", 0),
            argon2_memory_kib: r.int("ARGON2_MEMORY_KIB", 0),
            argon2_parallelism: r.int("ARGON2_PARALLELISM", 0),
            trusted_proxy_hops: r.int("TRUSTED_PROXY_HOPS", 1),
            log_level: r.string("LOG_LEVEL", "info"),
            tb_env: r.string("TB_ENV", "development"),
            site_id: r.string("SITE_ID", "site-a"),
            site_endpoints: r.string("SITE_ENDPOINTS", ""),
            placement_candidates: r.string("PLACEMENT_CANDIDATES", ""),
            site_storage_ceiling_gb: r.int("SITE_STORAGE_CEILING_GB", 100_000),
            site_capacity_report_seconds: r.int("SITE_CAPACITY_REPORT_SECONDS", 60),
            site_capacity_max_age_seconds: r.int("SITE_CAPACITY_MAX_AGE_SECONDS", 900),
            ops_alert_webhook_url: r.string("OPS_ALERT_WEBHOOK_URL", ""),
            internal_token: env.get("AUTH_INTERNAL_TOKEN").unwrap_or("").to_owned(),
            image_tag: env.get("IMAGE_TAG").unwrap_or("dev").to_owned(),
            port: env
                .get_ci("PORT")
                .and_then(|v| v.parse::<u16>().ok())
                .unwrap_or(8001),
            audit_archive_database_url: env
                .get("AUDIT_ARCHIVE_DATABASE_URL")
                .unwrap_or("")
                .to_owned(),
            migrations_dir: env
                .get_ci("MIGRATIONS_DIR")
                .filter(|v| !v.is_empty())
                .unwrap_or("/migrations")
                .to_owned(),
        };
        r.finish()?;
        let mut s = s;
        s.kafka_security =
            SecurityConfig::from_env(env).map_err(|e| ConfigError::message(e.to_string()))?;
        // `os.environ.get("AUTHZ_REDIS_URL") or os.environ.get("REDIS_URL", "")` (authz_publish.build_publisher).
        s.authz_redis_url = env
            .get("AUTHZ_REDIS_URL")
            .filter(|v| !v.is_empty())
            .or_else(|| env.get("REDIS_URL"))
            .unwrap_or("")
            .to_owned();
        refuse_insecure_in_production(&s.tb_env, s.production_problems(env))?;
        Ok(s)
    }

    pub fn production(&self) -> bool {
        is_production(&self.tb_env)
    }

    /// `Settings._enforce_prod_safety`, same order and messages.
    fn production_problems(&self, env: &Env) -> Vec<String> {
        let mut p = Vec::new();
        if self.data_master_passphrase == DEV_PASSPHRASE {
            p.push("DATA_MASTER_PASSPHRASE is still the dev default".to_owned());
        }
        if self.data_master_salt == DEV_SALT {
            p.push("DATA_MASTER_SALT is still the dev default".to_owned());
        }
        if self.data_blind_index_key == DEV_BLIND {
            p.push("DATA_BLIND_INDEX_KEY is still the dev default".to_owned());
        }
        if self.auth_database_url.contains("taskboard_dev_pw") {
            p.push("AUTH_DATABASE_URL still uses the dev password".to_owned());
        }
        if database_url_username(&self.auth_database_url).as_deref() == Some("taskboard") {
            p.push("AUTH_DATABASE_URL must not use the taskboard superuser role \u{2014} use the least-privileged auth_user role (superuser bypasses Row-Level Security)".to_owned());
        }
        if !self.auth_database_url.contains("sslmode=verify-full") {
            p.push("AUTH_DATABASE_URL must use sslmode=verify-full in production".to_owned());
        }
        if !self.cookie_secure {
            p.push("COOKIE_SECURE must be true behind TLS in production".to_owned());
        }
        if env.get("AUTH_INTERNAL_TOKEN").is_none_or(str::is_empty) {
            p.push("AUTH_INTERNAL_TOKEN must be set in production".to_owned());
        }
        if !self.billing_internal_base.is_empty() && self.billing_internal_token.is_empty() {
            p.push(
                "BILLING_INTERNAL_TOKEN must be set in production when BILLING_INTERNAL_BASE is"
                    .to_owned(),
            );
        }
        if self.data_kek_provider != "dev" && self.data_kek_provider != "kms" {
            p.push(format!(
                "DATA_KEK_PROVIDER must be 'dev' or 'kms' (got {})",
                py_repr_str(&self.data_kek_provider)
            ));
        } else if self.data_kek_provider == "kms" {
            if self.data_kms_key_id.is_empty() {
                p.push("DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms".to_owned());
            }
            if self.data_kms_backend == "vault-transit"
                && !(!self.vault_addr.is_empty() && !self.vault_token.is_empty())
            {
                p.push("VAULT_ADDR and VAULT_TOKEN are required for vault-transit KMS".to_owned());
            }
            if self.data_kms_backend == "vault-transit"
                && !self.vault_addr.is_empty()
                && !self.vault_addr.starts_with("https://")
            {
                p.push(format!(
                    "VAULT_ADDR must use https:// in production (got {})",
                    py_repr_str(&self.vault_addr)
                ));
            }
        }
        p
    }

    /// `site_endpoint_map`: malformed entries are dropped.
    pub fn site_endpoint_map(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for part in self.site_endpoints.split(',') {
            if let Some((name, url)) = part.split_once('=') {
                let (name, url) = (name.trim(), url.trim());
                if !name.is_empty() && !url.is_empty() {
                    out.insert(name.to_owned(), url.to_owned());
                }
            }
        }
        out
    }

    pub fn captcha_exempt_platform_set(&self) -> Vec<String> {
        self.captcha_exempt_platforms
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }

    pub fn placement_candidate_list(&self) -> Vec<String> {
        self.placement_candidates
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// Redis URL the rate limiters use: `settings.redis_url or settings.slowapi_storage_uri` for the
    /// sensitive limiter, `slowapi_storage_uri or redis_url or "memory://"` for the default limiter.
    pub fn sensitive_limiter_redis_url(&self) -> String {
        if self.redis_url.is_empty() {
            self.slowapi_storage_uri.clone()
        } else {
            self.redis_url.clone()
        }
    }

    pub fn default_limiter_storage_uri(&self) -> String {
        if !self.slowapi_storage_uri.is_empty() {
            self.slowapi_storage_uri.clone()
        } else if !self.redis_url.is_empty() {
            self.redis_url.clone()
        } else {
            "memory://".to_owned()
        }
    }
}

/// A pydantic `Field(default=..., ge=lo, le=hi)` integer: out of range fails startup (the variable's name only, never its value).
fn ranged(r: &mut Reader<'_>, name: &str, default: i64, lo: i64, hi: i64) -> i64 {
    let v = r.int(name, default);
    if v < lo || v > hi {
        if hi == i64::MAX {
            r.problem(format!("{name} must be at least {lo}"));
        } else {
            r.problem(format!("{name} must be between {lo} and {hi}"));
        }
        return default;
    }
    v
}

/// `urlsplit(url).username`.
fn database_url_username(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let (userinfo, _host) = authority.rsplit_once('@')?;
    Some(userinfo.split(':').next().unwrap_or("").to_owned())
}

/// Python `repr(str)` for the two production messages that embed a value.
fn py_repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prod_env(extra: &[(&str, &str)]) -> Env {
        let mut pairs: Vec<(String, String)> = vec![
            ("TB_ENV".into(), "production".into()),
            ("DATA_MASTER_PASSPHRASE".into(), "p".into()),
            ("DATA_MASTER_SALT".into(), "salt-salt-salt-salt-salt".into()),
            ("DATA_BLIND_INDEX_KEY".into(), "k".repeat(40)),
            (
                "AUTH_DATABASE_URL".into(),
                "postgresql://auth_user:pw@db/authdb?sslmode=verify-full".into(),
            ),
            ("COOKIE_SECURE".into(), "true".into()),
            ("AUTH_INTERNAL_TOKEN".into(), "t".into()),
        ];
        pairs.extend(extra.iter().map(|(k, v)| ((*k).into(), (*v).into())));
        Env::from_pairs(pairs)
    }

    #[test]
    fn development_defaults_load() {
        let s =
            Settings::from_env(&Env::from_pairs([("TB_ENV", "development")])).expect("defaults");
        assert_eq!(s.jwt_access_ttl_seconds, 300);
        assert_eq!(s.jwt_issuer, "task-board");
        assert_eq!(s.port, 8001);
    }

    #[test]
    fn production_refuses_dev_sentinels_and_superuser_role() {
        let err = Settings::from_env(&Env::from_pairs([("TB_ENV", "production")])).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("DATA_MASTER_PASSPHRASE is still the dev default"));
        assert!(text.contains("AUTH_INTERNAL_TOKEN must be set in production"));
        let err = Settings::from_env(&prod_env(&[(
            "AUTH_DATABASE_URL",
            "postgresql://taskboard:pw@db/authdb?sslmode=verify-full",
        )]))
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("must not use the taskboard superuser role")
        );
        assert!(Settings::from_env(&prod_env(&[])).is_ok());
    }

    #[test]
    fn donation_and_feed_settings_default_and_validate_like_the_legacy_fields() {
        let s =
            Settings::from_env(&Env::from_pairs([("TB_ENV", "development")])).expect("defaults");
        assert!(s.donations_enabled);
        assert_eq!(
            (
                s.donation_reconcile_min_age_minutes,
                s.donation_reconcile_max_age_days,
                s.donation_reconcile_batch,
                s.aeiv_feed_lookback_minutes
            ),
            (5, 30, 200, 120)
        );
        let s = Settings::from_env(&Env::from_pairs([
            ("TB_ENV", "development"),
            ("DONATIONS_ENABLED", "false"),
            ("DONATION_RECONCILE_BATCH", "500"),
            ("AEIV_FEED_LOOKBACK_MINUTES", "5"),
        ]))
        .expect("bounds are inclusive");
        assert!(!s.donations_enabled);
        assert_eq!(
            (s.donation_reconcile_batch, s.aeiv_feed_lookback_minutes),
            (500, 5)
        );
        for (name, value) in [
            ("DONATION_RECONCILE_BATCH", "501"),
            ("DONATION_RECONCILE_BATCH", "0"),
            ("DONATION_RECONCILE_MIN_AGE_MINUTES", "0"),
            ("DONATION_RECONCILE_MAX_AGE_DAYS", "0"),
            ("AEIV_FEED_LOOKBACK_MINUTES", "4"),
            ("AEIV_FEED_LOOKBACK_MINUTES", "10081"),
            ("AEIV_FEED_LOOKBACK_MINUTES", "soon"),
        ] {
            let err =
                Settings::from_env(&Env::from_pairs([("TB_ENV", "development"), (name, value)]))
                    .unwrap_err()
                    .to_string();
            assert!(err.contains(name), "{name}={value}: {err}");
            assert!(
                !err.contains(value) || value.len() < 3,
                "values are never echoed"
            );
        }
    }

    #[test]
    fn username_extraction() {
        assert_eq!(
            database_url_username("postgresql://a:b@h/d").as_deref(),
            Some("a")
        );
        assert_eq!(database_url_username("postgresql://h/d"), None);
    }
}
