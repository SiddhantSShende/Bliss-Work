use bliss_config::Env;
use bliss_kafka::security::SecurityConfig;
use bliss_redis::{Redis, RedisConfig};
use std::time::Duration;

pub struct Config {
    pub database_url: String,
    pub kafka_brokers: Vec<String>,
    pub kafka_security: SecurityConfig,
    pub jwks_url: String,
    pub jwt_issuer: String,
    pub web_origin: String,
    pub trusted_proxy_hops: usize,
    pub port: u16,
    pub image_tag: String,
    pub tb_env: String,
    pub internal_token: String,
    pub authz_redis_url: String,
    pub rate_limit_redis_url: String,
    /// Legacy tracing switch: `OTEL_EXPORTER_OTLP_ENDPOINT` set and non-empty (see `trace.rs`).
    pub tracing_enabled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("invalid configuration for {0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Production(String),
    #[error("{0}")]
    Kafka(#[from] bliss_kafka::security::SecurityError),
}

impl Config {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let tb_env = value(env, "TB_ENV", "development");
        let database_url = value(
            env,
            "STICKY_DATABASE_URL",
            "postgresql://taskboard:taskboard_dev_pw@postgres:5432/stickydb",
        );
        let internal_token = value(env, "STICKY_INTERNAL_TOKEN", "");
        // Legacy `_enforce_prod_safety`: every problem is collected and reported in one message.
        if matches!(
            tb_env.trim().to_ascii_lowercase().as_str(),
            "prod" | "production"
        ) {
            let mut problems: Vec<&str> = Vec::new();
            if database_url.contains("taskboard_dev_pw") {
                problems.push("STICKY_DATABASE_URL still uses the dev password");
            }
            if !database_url.contains("sslmode=verify-full") {
                problems.push("STICKY_DATABASE_URL must use sslmode=verify-full in production");
            }
            if internal_token.is_empty() {
                problems.push("STICKY_INTERNAL_TOKEN must be set in production");
            }
            if !problems.is_empty() {
                return Err(ConfigError::Production(format!(
                    "refusing to start in production with insecure configuration:\n  - {}",
                    problems.join("\n  - ")
                )));
            }
        }

        let brokers = value(env, "KAFKA_BROKERS", "kafka:9092");
        let kafka_brokers: Vec<String> = brokers
            .split(',')
            .map(str::trim)
            .filter(|broker| !broker.is_empty())
            .map(str::to_owned)
            .collect();
        if kafka_brokers.is_empty() {
            return Err(ConfigError::Invalid("KAFKA_BROKERS"));
        }
        let hops = value(env, "TRUSTED_PROXY_HOPS", "1")
            .parse::<usize>()
            .map_err(|_| ConfigError::Invalid("TRUSTED_PROXY_HOPS"))?;
        let port = value(env, "PORT", "8008")
            .parse::<u16>()
            .map_err(|_| ConfigError::Invalid("PORT"))?;
        // `a or b` (empty falls through), as `guard_from_env` and `slowapi_storage_uri or redis_url` do.
        let redis_url = env.get("REDIS_URL").unwrap_or("");
        let first_non_empty = |key: &str| {
            env.get_ci(key)
                .filter(|v| !v.is_empty())
                .unwrap_or(redis_url)
                .to_owned()
        };
        let authz_redis_url = first_non_empty("AUTHZ_REDIS_URL");
        let rate_limit_redis_url = first_non_empty("SLOWAPI_STORAGE_URI");
        Ok(Self {
            database_url,
            kafka_brokers,
            kafka_security: SecurityConfig::from_env(env)?,
            jwks_url: value(
                env,
                "JWKS_URL",
                "http://auth-svc:8001/.well-known/jwks.json",
            ),
            jwt_issuer: value(env, "JWT_ISSUER", "task-board"),
            web_origin: value(env, "WEB_ORIGIN", "http://localhost:5173"),
            trusted_proxy_hops: hops,
            port,
            image_tag: value(env, "IMAGE_TAG", "dev"),
            tb_env,
            internal_token,
            authz_redis_url,
            rate_limit_redis_url,
            tracing_enabled: crate::trace::enabled(env),
        })
    }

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

fn value(env: &Env, key: &str, default: &str) -> String {
    // pydantic-settings: a variable that is SET but empty is an empty string, not "unset".
    env.get_ci(key).unwrap_or(default).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_requires_verified_database_tls_and_internal_auth() {
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            ("STICKY_DATABASE_URL", "postgresql://user:pw@db/sticky"),
            ("STICKY_INTERNAL_TOKEN", "secret"),
        ]);
        assert!(Config::from_env(&env).is_err());
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            (
                "STICKY_DATABASE_URL",
                "postgresql://user:pw@db/sticky?sslmode=verify-full",
            ),
        ]);
        assert!(Config::from_env(&env).is_err());
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            (
                "STICKY_DATABASE_URL",
                "postgresql://user:pw@db/sticky?sslmode=verify-full",
            ),
            ("STICKY_INTERNAL_TOKEN", "secret"),
        ]);
        assert!(Config::from_env(&env).is_ok());
    }

    #[test]
    fn every_production_problem_is_reported_together() {
        let env = Env::from_pairs([
            ("TB_ENV", "prod"),
            (
                "STICKY_DATABASE_URL",
                "postgresql://u:taskboard_dev_pw@db/s",
            ),
        ]);
        let message = Config::from_env(&env).err().expect("refused").to_string();
        assert!(
            message
                .starts_with("refusing to start in production with insecure configuration:\n  - ")
        );
        assert_eq!(message.matches("\n  - ").count(), 3);
    }

    #[test]
    fn kafka_security_and_proxy_settings_are_validated_at_startup() {
        let env = Env::from_pairs([
            ("KAFKA_SECURITY_PROTOCOL", "SASL_SSL"),
            ("KAFKA_SASL_USERNAME", "consumer"),
            ("KAFKA_SASL_PASSWORD", "not-logged"),
            ("TRUSTED_PROXY_HOPS", "2"),
        ]);
        let config = Config::from_env(&env).expect("valid SASL settings");
        assert_eq!(config.trusted_proxy_hops, 2);
        assert_eq!(config.kafka_brokers, ["kafka:9092"]);

        let env = Env::from_pairs([
            ("KAFKA_SECURITY_PROTOCOL", "SASL_SSL"),
            ("KAFKA_SASL_USERNAME", "consumer"),
        ]);
        assert!(Config::from_env(&env).is_err());
    }
}
