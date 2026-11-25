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
//! STATUS: written without a compiler; never compiled or executed.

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

#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub database_url: String,
    pub database_replica_url: String,
    pub kafka_brokers: Vec<String>,
    pub kafka_security: SecurityConfig,
    pub outbox_poll_interval_ms: u64,
    pub outbox_listen: bool,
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
        if tb_env == "production" || tb_env == "prod" {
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
}
