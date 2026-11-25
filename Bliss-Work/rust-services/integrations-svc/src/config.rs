use bliss_config::Env;
use bliss_kafka::security::SecurityConfig;
use bliss_redis::{Redis, RedisConfig};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub kafka_brokers: Vec<String>,
    pub kafka_security: SecurityConfig,
    pub jwks_url: String,
    pub jwt_issuer: String,
    pub authz_redis_url: String,
    pub rate_limit_redis_url: String,
    pub web_origin: String,
    pub trusted_proxy_hops: usize,
    pub public_base_url: String,
    pub internal_token: String,
    pub google_client_id: String,
    pub google_client_secret: String,
    pub ms_client_id: String,
    pub ms_client_secret: String,
    pub ms_tenant: String,
    pub port: u16,
    pub image_tag: String,
    pub tb_env: String,
    pub data_kek_passphrase: String,
    pub data_kek_salt: String,
    pub data_blind_index_key: String,
    /// `DATA_KEK_VERSION` (legacy `data_kek_version`, default 1): the KEK version new DEKs are wrapped under.
    pub data_kek_version: i64,
    /// `DATA_DEK_CACHE_TTL_SECONDS` (legacy `data_dek_cache_ttl_seconds`, default 300.0).
    pub data_dek_cache_ttl: Duration,
    /// `OTEL_EXPORTER_OTLP_ENDPOINT` set and non-empty (see `trace.rs`).
    pub tracing_enabled: bool,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

const DEV_PASSPHRASE: &str = "dev-master-passphrase-change-me";
const DEV_SALT: &str = "dev-master-salt-change-me-16+bytes";
const DEV_BLIND: &str = "dev-blind-index-key-change-me-32+bytes";

fn value(env: &Env, key: &str, default: &str) -> String {
    // pydantic-settings treats an empty variable as an EMPTY string, not as unset.
    env.get_ci(key).unwrap_or(default).to_owned()
}

impl Config {
    pub fn production(&self) -> bool {
        is_production(&self.tb_env)
    }

    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let tb_env = value(env, "TB_ENV", "development");
        let database_url = value(
            env,
            "INTEGRATIONS_DATABASE_URL",
            "postgresql://taskboard:taskboard_dev_pw@postgres:5432/integrationsdb",
        );
        let internal_token = value(env, "INTEGRATIONS_INTERNAL_TOKEN", "");
        let public_base_url = value(env, "PUBLIC_BASE_URL", "");
        let data_kek_passphrase = value(env, "DATA_MASTER_PASSPHRASE", DEV_PASSPHRASE);
        let data_kek_salt = value(env, "DATA_MASTER_SALT", DEV_SALT);
        let data_blind_index_key = value(env, "DATA_BLIND_INDEX_KEY", DEV_BLIND);
        let kek_provider = value(env, "DATA_KEK_PROVIDER", "dev");

        // The legacy refuses to start in production with any leftover development
        // sentinel; this reproduces its checks and messages.
        if is_production(&tb_env) {
            let mut problems: Vec<String> = Vec::new();
            if data_kek_passphrase == DEV_PASSPHRASE {
                problems.push("DATA_MASTER_PASSPHRASE is still the dev default".into());
            }
            if data_kek_salt == DEV_SALT {
                problems.push("DATA_MASTER_SALT is still the dev default".into());
            }
            if data_blind_index_key == DEV_BLIND {
                problems.push("DATA_BLIND_INDEX_KEY is still the dev default".into());
            }
            if database_url.contains("taskboard_dev_pw") {
                problems.push("INTEGRATIONS_DATABASE_URL still uses the dev password".into());
            }
            if !database_url.contains("sslmode=verify-full") {
                problems.push(
                    "INTEGRATIONS_DATABASE_URL must use sslmode=verify-full in production".into(),
                );
            }
            if internal_token.is_empty() {
                problems.push("INTEGRATIONS_INTERNAL_TOKEN must be set in production".into());
            }
            if value(env, "MESSAGING_INTERNAL_TOKEN", "").is_empty() {
                problems.push("MESSAGING_INTERNAL_TOKEN must be set in production".into());
            }
            if public_base_url.is_empty() {
                problems.push(
                    "PUBLIC_BASE_URL must be set in production (OAuth/webhook callbacks)".into(),
                );
            }
            if kek_provider != "dev" && kek_provider != "kms" {
                problems.push(format!(
                    "DATA_KEK_PROVIDER must be 'dev' or 'kms' (got {kek_provider:?})"
                ));
            }
            if !problems.is_empty() {
                return Err(ConfigError(format!(
                    "refusing to start in production with insecure configuration:\n  - {}",
                    problems.join("\n  - ")
                )));
            }
        }
        // The Rust service only implements the dev KEK provider. A deployment that selects the
        // KMS backend must stay on the Python service rather than silently decrypt with the
        // wrong key hierarchy.
        if kek_provider != "dev" {
            return Err(ConfigError(format!(
                "DATA_KEK_PROVIDER={kek_provider:?} is not implemented by the Rust integrations-svc; \
                 only 'dev' is supported (owner decision D-03)"
            )));
        }

        // pydantic-settings: a variable that is set and cannot be parsed as its type fails startup.
        let data_kek_version = value(env, "DATA_KEK_VERSION", "1")
            .trim()
            .parse::<i64>()
            .map_err(|_| ConfigError("invalid DATA_KEK_VERSION".into()))?;
        let data_dek_cache_ttl = value(env, "DATA_DEK_CACHE_TTL_SECONDS", "300.0")
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .map(Duration::from_secs_f64)
            .ok_or_else(|| ConfigError("invalid DATA_DEK_CACHE_TTL_SECONDS".into()))?;

        let brokers = value(env, "KAFKA_BROKERS", "kafka:9092");
        let kafka_brokers: Vec<String> = brokers
            .split(',')
            .map(str::trim)
            .filter(|broker| !broker.is_empty())
            .map(str::to_owned)
            .collect();
        if kafka_brokers.is_empty() {
            return Err(ConfigError("invalid KAFKA_BROKERS".into()));
        }
        let kafka_security =
            SecurityConfig::from_env(env).map_err(|e| ConfigError(e.to_string()))?;
        let redis_url = env.get("REDIS_URL").unwrap_or("").to_owned();
        Ok(Self {
            database_url,
            kafka_brokers,
            kafka_security,
            jwks_url: value(
                env,
                "JWKS_URL",
                "http://auth-svc:8001/.well-known/jwks.json",
            ),
            jwt_issuer: value(env, "JWT_ISSUER", "task-board"),
            authz_redis_url: value(env, "AUTHZ_REDIS_URL", &redis_url),
            rate_limit_redis_url: {
                let slowapi = value(env, "SLOWAPI_STORAGE_URI", "");
                if slowapi.is_empty() {
                    redis_url
                } else {
                    slowapi
                }
            },
            web_origin: value(env, "WEB_ORIGIN", "http://localhost:5173"),
            trusted_proxy_hops: value(env, "TRUSTED_PROXY_HOPS", "1")
                .parse::<usize>()
                .map_err(|_| ConfigError("invalid TRUSTED_PROXY_HOPS".into()))?,
            public_base_url,
            internal_token,
            google_client_id: value(env, "GOOGLE_CLIENT_ID", ""),
            google_client_secret: value(env, "GOOGLE_CLIENT_SECRET", ""),
            ms_client_id: value(env, "MS_CLIENT_ID", ""),
            ms_client_secret: value(env, "MS_CLIENT_SECRET", ""),
            ms_tenant: value(env, "MS_TENANT", "common"),
            port: value(env, "PORT", "8005")
                .parse::<u16>()
                .map_err(|_| ConfigError("invalid PORT".to_owned()))?,
            image_tag: value(env, "IMAGE_TAG", "dev"),
            tb_env,
            data_kek_passphrase,
            data_kek_salt,
            data_blind_index_key,
            data_kek_version,
            data_dek_cache_ttl,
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

pub fn is_production(tb_env: &str) -> bool {
    matches!(
        tb_env.trim().to_ascii_lowercase().as_str(),
        "production" | "prod"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prod(extra: &[(&str, &str)]) -> Env {
        let mut pairs: Vec<(String, String)> = [
            ("TB_ENV", "production"),
            (
                "INTEGRATIONS_DATABASE_URL",
                "postgresql://taskboard:pw@db/integrationsdb?sslmode=verify-full",
            ),
            ("DATA_MASTER_PASSPHRASE", "p"),
            ("DATA_MASTER_SALT", "s"),
            ("DATA_BLIND_INDEX_KEY", "b"),
            ("INTEGRATIONS_INTERNAL_TOKEN", "t"),
            ("MESSAGING_INTERNAL_TOKEN", "m"),
            ("PUBLIC_BASE_URL", "https://app.example"),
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
    fn production_requires_verified_database_tls() {
        let env = Env::from_pairs([
            ("TB_ENV", "production"),
            (
                "INTEGRATIONS_DATABASE_URL",
                "postgresql://taskboard:pw@db/integrationsdb",
            ),
        ]);
        assert!(Config::from_env(&env).is_err());
        assert!(Config::from_env(&prod(&[])).is_ok());
    }

    #[test]
    fn production_refuses_every_legacy_sentinel_and_missing_secret() {
        for (key, bad) in [
            ("DATA_MASTER_PASSPHRASE", DEV_PASSPHRASE),
            ("DATA_MASTER_SALT", DEV_SALT),
            ("DATA_BLIND_INDEX_KEY", DEV_BLIND),
            ("INTEGRATIONS_INTERNAL_TOKEN", ""),
            ("MESSAGING_INTERNAL_TOKEN", ""),
            ("PUBLIC_BASE_URL", ""),
        ] {
            let env = prod(&[(key, bad)]);
            assert!(
                Config::from_env(&env).is_err(),
                "{key}={bad:?} must be refused"
            );
        }
    }

    #[test]
    fn kek_version_and_dek_cache_ttl_are_read_like_the_legacy_settings() {
        let config = Config::from_env(&prod(&[])).unwrap();
        assert_eq!(config.data_kek_version, 1);
        assert_eq!(config.data_dek_cache_ttl, Duration::from_secs(300));
        let config = Config::from_env(&prod(&[
            ("DATA_KEK_VERSION", "2"),
            ("DATA_DEK_CACHE_TTL_SECONDS", "12.5"),
        ]))
        .unwrap();
        assert_eq!(config.data_kek_version, 2);
        assert_eq!(config.data_dek_cache_ttl, Duration::from_millis(12_500));
        assert!(Config::from_env(&prod(&[("DATA_KEK_VERSION", "x")])).is_err());
    }

    #[test]
    fn kms_provider_is_refused_rather_than_silently_downgraded() {
        let error = Config::from_env(&prod(&[("DATA_KEK_PROVIDER", "kms")])).unwrap_err();
        assert!(error.to_string().contains("not implemented"));
    }
}
