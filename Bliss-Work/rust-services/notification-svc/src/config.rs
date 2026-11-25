//! Configuration, a port of `services/notification-svc/internal/config/config.go` (Go `os.Getenv`
//! semantics: names are case-sensitive and an EMPTY value counts as unset).
//!
//! | Variable | Legacy behaviour |
//! |---|---|
//! | `NOTIFICATION_DATABASE_URL` | required |
//! | `JWKS_URL` | required |
//! | `KAFKA_BROKERS` | comma list, default `kafka:9092`, entries trimmed, empty entries dropped |
//! | `JWT_ISSUER` | default `task-board` |
//! | `WEB_ORIGIN` | default `http://localhost:5173` |
//! | `LOG_LEVEL` | default `info` (an unknown level falls back to info) |
//! | `FCM_SERVICE_ACCOUNT_JSON`, `FCM_SERVICE_ACCOUNT_FILE` | optional push credentials |
//! | `AUTH_INTERNAL_BASE` | default `http://auth-svc:8001` |
//! | `AUTH_INTERNAL_TOKEN` | optional; unset disables the org-admins lookup |
//! | port | FIXED at 8003 (not configurable, as in Go) |
//!
//! Read elsewhere, as in the legacy shared modules: `KAFKA_SECURITY_PROTOCOL` and friends
//! (`bliss_kafka::security`), `AUTHZ_REDIS_URL` / `REDIS_URL` / `TB_ENV` (`bliss_authz`), `IMAGE_TAG`.
//! New (Rust only): `MIGRATIONS_DIR` (default `/migrations`), as in the other Rust services.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_config::Env;

pub const PORT: u16 = 8003;

#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub database_url: String,
    pub kafka_brokers: Vec<String>,
    pub jwks_url: String,
    pub jwt_issuer: String,
    pub web_origin: String,
    pub log_level: String,
    pub fcm_service_account: String,
    pub fcm_service_account_file: String,
    pub auth_internal_base: String,
    pub auth_internal_token: String,
    pub tb_env: String,
    pub image_tag: String,
    pub migrations_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(pub String);

fn get_env(env: &Env, key: &str, default: &str) -> String {
    match env.get(key) {
        Some(v) if !v.is_empty() => v.to_owned(),
        _ => default.to_owned(),
    }
}

impl Config {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let kafka_brokers: Vec<String> = get_env(env, "KAFKA_BROKERS", "kafka:9092")
            .split(',')
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let cfg = Self {
            port: PORT,
            database_url: get_env(env, "NOTIFICATION_DATABASE_URL", ""),
            kafka_brokers,
            jwks_url: get_env(env, "JWKS_URL", ""),
            jwt_issuer: get_env(env, "JWT_ISSUER", "task-board"),
            web_origin: get_env(env, "WEB_ORIGIN", "http://localhost:5173"),
            log_level: get_env(env, "LOG_LEVEL", "info"),
            fcm_service_account: get_env(env, "FCM_SERVICE_ACCOUNT_JSON", ""),
            fcm_service_account_file: get_env(env, "FCM_SERVICE_ACCOUNT_FILE", ""),
            auth_internal_base: get_env(env, "AUTH_INTERNAL_BASE", "http://auth-svc:8001"),
            auth_internal_token: get_env(env, "AUTH_INTERNAL_TOKEN", ""),
            tb_env: get_env(env, "TB_ENV", "development"),
            image_tag: get_env(env, "IMAGE_TAG", "dev"),
            migrations_dir: get_env(env, "MIGRATIONS_DIR", "/migrations"),
        };
        if cfg.database_url.is_empty() {
            return Err(ConfigError(
                "NOTIFICATION_DATABASE_URL is required".to_owned(),
            ));
        }
        if cfg.jwks_url.is_empty() {
            return Err(ConfigError("JWKS_URL is required".to_owned()));
        }
        if cfg.kafka_brokers.is_empty() {
            return Err(ConfigError("KAFKA_BROKERS is required".to_owned()));
        }
        Ok(cfg)
    }

    /// The `tracing` filter directive for `LOG_LEVEL` (Go: unparseable means info).
    pub fn tracing_level(&self) -> &'static str {
        match self.log_level.trim().to_ascii_uppercase().as_str() {
            "DEBUG" => "debug",
            "WARN" => "warn",
            "ERROR" => "error",
            _ => "info",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().map(|(k, v)| (*k, *v)))
    }

    #[test]
    fn required_variables_are_enforced_in_legacy_order() {
        assert_eq!(
            Config::from_env(&env(&[])).unwrap_err().0,
            "NOTIFICATION_DATABASE_URL is required"
        );
        assert_eq!(
            Config::from_env(&env(&[("NOTIFICATION_DATABASE_URL", "postgres://x")]))
                .unwrap_err()
                .0,
            "JWKS_URL is required"
        );
        assert_eq!(
            Config::from_env(&env(&[
                ("NOTIFICATION_DATABASE_URL", "postgres://x"),
                ("JWKS_URL", "http://j"),
                ("KAFKA_BROKERS", " , ")
            ]))
            .unwrap_err()
            .0,
            "KAFKA_BROKERS is required"
        );
    }

    #[test]
    fn defaults_and_empty_means_unset() {
        let c = Config::from_env(&env(&[
            ("NOTIFICATION_DATABASE_URL", "postgres://x"),
            ("JWKS_URL", "http://j"),
            ("JWT_ISSUER", ""),
            ("KAFKA_BROKERS", "a:1, b:2,"),
        ]))
        .unwrap();
        assert_eq!(c.jwt_issuer, "task-board");
        assert_eq!(c.kafka_brokers, ["a:1", "b:2"]);
        assert_eq!(c.port, 8003);
        assert_eq!(c.auth_internal_base, "http://auth-svc:8001");
        assert_eq!(c.tracing_level(), "info");
    }
}
