use bliss_config::Env;
use bliss_kafka::security::SecurityConfig;
use bliss_redis::{Redis, RedisConfig};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub jwks_url: String,
    pub jwt_issuer: String,
    pub authz_redis_url: String,
    pub port: u16,
    pub image_tag: String,
    pub tb_env: String,
    pub data_kek_passphrase: String,
    pub data_kek_salt: String,
    pub data_blind_index_key: String,
    /// `DATA_KEK_VERSION` (legacy default 1).
    pub data_kek_version: i64,
    /// messaging-svc internal base URL and ITS shared secret (project-channel sync). Not the secret
    /// this service validates its own `/internal/*` callers with.
    pub messaging_internal_base: String,
    pub messaging_internal_token: String,
    /// This service's OWN internal-endpoint secret (`TASK_INTERNAL_TOKEN`): validates callers of
    /// `/api/v1/internal/*`. Fails closed when empty.
    pub internal_token: String,
    /// Kafka bootstrap servers (`KAFKA_BROKERS`, comma separated) and TLS/SASL settings shared by the
    /// consumer and the outbox publisher.
    pub kafka_brokers: Vec<String>,
    pub kafka_security: SecurityConfig,
    /// `WEB_ORIGIN` (CORS) and `TRUSTED_PROXY_HOPS` (client IP for the rate-limit key).
    pub web_origin: String,
    pub trusted_proxy_hops: usize,
    /// Rate-limit store: `SLOWAPI_STORAGE_URI`, else `REDIS_URL`; empty or `memory://` = in-process.
    pub rate_limit_redis_url: String,
    pub log_level: String,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

fn non_empty<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.get_ci(key).filter(|value| !value.is_empty())
}

impl Config {
    /// The rate-limit store (legacy `SLOWAPI_STORAGE_URI` / `REDIS_URL`); `None` selects the in-process
    /// per-replica buckets. Short timeouts: a slow store must not slow requests (it fails open).
    pub fn rate_limit_redis(&self) -> Result<Option<Redis>, bliss_redis::RedisError> {
        if self.rate_limit_redis_url.is_empty()
            || self.rate_limit_redis_url.starts_with("memory://")
        {
            return Ok(None);
        }
        Redis::open(RedisConfig {
            url: self.rate_limit_redis_url.clone(),
            connect_timeout: Duration::from_millis(250),
            response_timeout: Duration::from_millis(250),
        })
        .map(Some)
    }
}

impl Config {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let tb_env = env
            .get_ci("TB_ENV")
            .unwrap_or("development")
            .trim()
            .to_owned();
        let database_url = env
            .get_ci("TASK_DATABASE_URL")
            .unwrap_or("postgresql://taskboard:taskboard_dev_pw@postgres:5432/taskdb")
            .to_owned();
        if matches!(tb_env.to_ascii_lowercase().as_str(), "prod" | "production")
            && (!database_url.contains("sslmode=verify-full")
                || database_url.contains("taskboard_dev_pw"))
        {
            return Err(ConfigError("insecure TASK_DATABASE_URL".to_owned()));
        }

        let messaging_internal_token = env
            .get_ci("MESSAGING_INTERNAL_TOKEN")
            .unwrap_or("")
            .to_owned();
        if matches!(tb_env.to_ascii_lowercase().as_str(), "prod" | "production")
            && messaging_internal_token.is_empty()
        {
            return Err(ConfigError(
                "MESSAGING_INTERNAL_TOKEN must be set in production".to_owned(),
            ));
        }

        let internal_token = env.get_ci("TASK_INTERNAL_TOKEN").unwrap_or("").to_owned();
        if matches!(tb_env.to_ascii_lowercase().as_str(), "prod" | "production")
            && internal_token.is_empty()
        {
            return Err(ConfigError(
                "TASK_INTERNAL_TOKEN must be set in production".to_owned(),
            ));
        }

        let kafka_brokers = env
            .get_ci("KAFKA_BROKERS")
            .unwrap_or("kafka:9092")
            .split(',')
            .map(str::trim)
            .filter(|broker| !broker.is_empty())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        if kafka_brokers.is_empty() {
            return Err(ConfigError("invalid KAFKA_BROKERS".to_owned()));
        }
        let kafka_security =
            SecurityConfig::from_env(env).map_err(|error| ConfigError(error.to_string()))?;

        let trusted_proxy_hops = env
            .get_ci("TRUSTED_PROXY_HOPS")
            .filter(|value| !value.is_empty())
            .unwrap_or("1")
            .trim()
            .parse::<usize>()
            .map_err(|_| ConfigError("invalid TRUSTED_PROXY_HOPS".to_owned()))?;
        let rate_limit_redis_url = non_empty(env, "SLOWAPI_STORAGE_URI")
            .or_else(|| non_empty(env, "REDIS_URL"))
            .unwrap_or("")
            .to_owned();

        // Legacy `_enforce_prod_safety` (config.py): dev sentinels and the KEK provider.
        let provider = non_empty(env, "DATA_KEK_PROVIDER").unwrap_or("dev");
        let data_kek_version = non_empty(env, "DATA_KEK_VERSION")
            .unwrap_or("1")
            .trim()
            .parse::<i64>()
            .map_err(|_| ConfigError("invalid DATA_KEK_VERSION".to_owned()))?;
        if provider != "dev" {
            // The KMS / Vault Transit KEK providers are not ported; refuse rather than start on the wrong KEK.
            return Err(ConfigError(format!(
                "DATA_KEK_PROVIDER {provider:?} is not supported by the Rust task-svc (only \"dev\")"
            )));
        }
        if matches!(tb_env.to_ascii_lowercase().as_str(), "prod" | "production") {
            let mut problems = Vec::new();
            for (name, default) in [
                ("DATA_MASTER_PASSPHRASE", "dev-master-passphrase-change-me"),
                ("DATA_MASTER_SALT", "dev-master-salt-change-me-16+bytes"),
                (
                    "DATA_BLIND_INDEX_KEY",
                    "dev-blind-index-key-change-me-32+bytes",
                ),
            ] {
                if env.get_ci(name).unwrap_or(default) == default {
                    problems.push(format!("{name} is still the dev default"));
                }
            }
            if database_url
                .split("://")
                .nth(1)
                .and_then(|rest| rest.split('@').next())
                .is_some_and(|credentials| credentials.split(':').next() == Some("taskboard"))
            {
                problems
                    .push("TASK_DATABASE_URL must not use the taskboard superuser role".to_owned());
            }
            if !problems.is_empty() {
                return Err(ConfigError(format!(
                    "refusing to start in production with insecure configuration: {}",
                    problems.join("; ")
                )));
            }
        }

        Ok(Self {
            data_kek_version,
            web_origin: non_empty(env, "WEB_ORIGIN")
                .unwrap_or("http://localhost:5173")
                .to_owned(),
            trusted_proxy_hops,
            rate_limit_redis_url,
            log_level: non_empty(env, "LOG_LEVEL").unwrap_or("info").to_owned(),
            database_url,
            jwks_url: env
                .get_ci("JWKS_URL")
                .unwrap_or("http://auth-svc:8001/.well-known/jwks.json")
                .to_owned(),
            jwt_issuer: env.get_ci("JWT_ISSUER").unwrap_or("task-board").to_owned(),
            authz_redis_url: env
                .get_ci("AUTHZ_REDIS_URL")
                .or_else(|| env.get_ci("REDIS_URL"))
                .unwrap_or("")
                .to_owned(),
            port: env
                .get_ci("PORT")
                .unwrap_or("8002")
                .parse::<u16>()
                .map_err(|_| ConfigError("invalid PORT".to_owned()))?,
            image_tag: env.get_ci("IMAGE_TAG").unwrap_or("dev").to_owned(),
            tb_env,
            data_kek_passphrase: env
                .get_ci("DATA_MASTER_PASSPHRASE")
                .unwrap_or("dev-master-passphrase-change-me")
                .to_owned(),
            data_kek_salt: env
                .get_ci("DATA_MASTER_SALT")
                .unwrap_or("dev-master-salt-change-me-16+bytes")
                .to_owned(),
            data_blind_index_key: env
                .get_ci("DATA_BLIND_INDEX_KEY")
                .unwrap_or("dev-blind-index-key-change-me-32+bytes")
                .to_owned(),
            messaging_internal_base: env
                .get_ci("MESSAGING_INTERNAL_BASE")
                .unwrap_or("http://messaging-svc:8004")
                .to_owned(),
            messaging_internal_token,
            internal_token,
            kafka_brokers,
            kafka_security,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_requires_verified_database_tls() {
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            ("TASK_DATABASE_URL", "postgresql://taskboard:pw@db/taskdb"),
        ]);
        assert!(Config::from_env(&env).is_err());
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            (
                "TASK_DATABASE_URL",
                "postgresql://taskboard:pw@db/taskdb?sslmode=verify-full",
            ),
        ]);
        assert!(
            Config::from_env(&env).is_err(),
            "production also requires MESSAGING_INTERNAL_TOKEN"
        );
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            (
                "TASK_DATABASE_URL",
                "postgresql://taskboard:pw@db/taskdb?sslmode=verify-full",
            ),
            ("MESSAGING_INTERNAL_TOKEN", "x"),
        ]);
        assert!(
            Config::from_env(&env).is_err(),
            "production also requires TASK_INTERNAL_TOKEN"
        );
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            (
                "TASK_DATABASE_URL",
                "postgresql://taskboard:pw@db/taskdb?sslmode=verify-full",
            ),
            ("MESSAGING_INTERNAL_TOKEN", "x"),
            ("TASK_INTERNAL_TOKEN", "y"),
        ]);
        assert!(
            Config::from_env(&env).is_err(),
            "production refuses the dev DATA_* secrets and the taskboard role"
        );
        let env = Env::from_pairs([
            ("TB_ENV", " production "),
            (
                "TASK_DATABASE_URL",
                "postgresql://task_user:pw@db/taskdb?sslmode=verify-full",
            ),
            ("MESSAGING_INTERNAL_TOKEN", "x"),
            ("TASK_INTERNAL_TOKEN", "y"),
            ("DATA_MASTER_PASSPHRASE", "a-real-passphrase"),
            ("DATA_MASTER_SALT", "a-real-salt-of-sixteen-plus-bytes"),
            (
                "DATA_BLIND_INDEX_KEY",
                "a-real-blind-index-key-32-bytes-long",
            ),
        ]);
        assert!(Config::from_env(&env).is_ok());
        let kms = Env::from_pairs([("DATA_KEK_PROVIDER", "kms")]);
        assert!(Config::from_env(&kms).is_err());
    }

    #[test]
    fn proxy_hops_origin_and_rate_limit_store_defaults() {
        let config = Config::from_env(&Env::from_pairs([("REDIS_URL", "redis://r:6379/0")]))
            .expect("defaults");
        assert_eq!(config.trusted_proxy_hops, 1);
        assert_eq!(config.web_origin, "http://localhost:5173");
        assert_eq!(config.rate_limit_redis_url, "redis://r:6379/0");
        let config = Config::from_env(&Env::from_pairs([
            ("REDIS_URL", "redis://r:6379/0"),
            ("SLOWAPI_STORAGE_URI", "memory://"),
            ("TRUSTED_PROXY_HOPS", "2"),
        ]))
        .expect("overrides");
        assert_eq!(config.trusted_proxy_hops, 2);
        assert!(matches!(config.rate_limit_redis(), Ok(None)));
        assert!(Config::from_env(&Env::from_pairs([("TRUSTED_PROXY_HOPS", "x")])).is_err());
    }
}
