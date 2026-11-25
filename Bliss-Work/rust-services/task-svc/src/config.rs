use bliss_config::Env;
use bliss_kafka::security::SecurityConfig;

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
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

impl Config {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let tb_env = env.get_ci("TB_ENV").unwrap_or("development").to_owned();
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

        Ok(Self {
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
        assert!(Config::from_env(&env).is_ok());
    }
}
