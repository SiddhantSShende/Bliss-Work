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
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("invalid configuration for {0}")]
    Invalid(&'static str),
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
        if matches!(
            tb_env.trim().to_ascii_lowercase().as_str(),
            "prod" | "production"
        ) {
            if database_url.contains("taskboard_dev_pw") {
                return Err(ConfigError::Invalid("STICKY_DATABASE_URL"));
            }
            if !database_url.contains("sslmode=verify-full") {
                return Err(ConfigError::Invalid("STICKY_DATABASE_URL sslmode"));
            }
            if internal_token.is_empty() {
                return Err(ConfigError::Invalid("STICKY_INTERNAL_TOKEN"));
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
        let authz_redis_url = value(env, "AUTHZ_REDIS_URL", env.get("REDIS_URL").unwrap_or(""));
        let rate_limit_redis_url = value(
            env,
            "SLOWAPI_STORAGE_URI",
            env.get("REDIS_URL").unwrap_or(""),
        );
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
    env.get_ci(key)
        .filter(|v| !v.is_empty())
        .unwrap_or(default)
        .to_owned()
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
