//! Runtime configuration from the environment, with the Go service's lenient parsing.
//! (`services/sticky-relay/internal/config/config.go`; verified against the real binary in
//! `bliss-config`'s `go_matrix.json`.)

use std::time::Duration;

use bliss_config::{ConfigError, Env, go};

/// `sticky-svc`'s own `_MAX_LIMIT`: its `/internal/pins/undelivered` rejects a larger `limit`
/// with 422, so a larger `SWEEP_BATCH_LIMIT` is capped here instead of failing every sweep.
pub const SWEEP_BATCH_LIMIT_CAP: i64 = 500;

#[derive(Clone, Debug)]
pub struct Config {
    pub sticky_base: String,
    pub internal_token: String,
    pub kafka_brokers: Vec<String>,
    pub metrics_port: String,
    pub log_level: String,
    pub sweep_interval: Duration,
    pub stale_after: Duration,
    pub batch_limit: i64,
    pub dry_run: bool,
    /// Variables that were set to something unusable and fell back to their default (the Go
    /// service ignored them silently; this is only used to log a warning).
    pub ignored: Vec<String>,
}

impl Config {
    pub fn load(env: &Env) -> Result<Self, ConfigError> {
        let mut l = go::Lenient::new(env);
        let brokers_raw = l.string("KAFKA_BROKERS", "kafka:9092");
        let cfg = Config {
            sticky_base: l.string("STICKY_INTERNAL_BASE", "http://sticky-svc:8008"),
            internal_token: env.get("STICKY_INTERNAL_TOKEN").unwrap_or("").to_owned(),
            kafka_brokers: brokers_raw
                .split(',')
                .map(go::trim_space)
                .filter(|b| !b.is_empty())
                .map(str::to_owned)
                .collect(),
            metrics_port: l.string("METRICS_PORT", "8010"),
            log_level: l.string("LOG_LEVEL", "info"),
            sweep_interval: l.seconds("SWEEP_INTERVAL_S", Duration::from_secs(60)),
            stale_after: l.seconds("STALE_AFTER_S", Duration::from_secs(300)),
            batch_limit: l
                .positive_int("SWEEP_BATCH_LIMIT", 100)
                .min(SWEEP_BATCH_LIMIT_CAP),
            dry_run: l.flag_true("DRY_RUN"),
            ignored: l.ignored().to_vec(),
        };
        // Fail closed rather than sweeping with an empty token and getting 403s forever while
        // reporting healthy.
        if cfg.internal_token.is_empty() {
            return Err(ConfigError::message("STICKY_INTERNAL_TOKEN is required"));
        }
        if cfg.kafka_brokers.is_empty() {
            return Err(ConfigError::message("KAFKA_BROKERS is required"));
        }
        Ok(cfg)
    }

    /// The slog threshold for `LOG_LEVEL`: an unparseable level means INFO.
    pub fn log_threshold(&self) -> i32 {
        go::slog_level(&self.log_level).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        Config::load(&Env::from_pairs(pairs.iter().copied()))
    }

    #[test]
    fn defaults() {
        let c = load(&[("STICKY_INTERNAL_TOKEN", "t")]).unwrap();
        assert_eq!(c.sticky_base, "http://sticky-svc:8008");
        assert_eq!(c.kafka_brokers, ["kafka:9092"]);
        assert_eq!(
            (c.metrics_port.as_str(), c.log_level.as_str()),
            ("8010", "info")
        );
        assert_eq!(
            (c.sweep_interval, c.stale_after, c.batch_limit, c.dry_run),
            (
                Duration::from_secs(60),
                Duration::from_secs(300),
                100,
                false
            )
        );
        assert!(c.ignored.is_empty());
    }

    #[test]
    fn token_is_required_and_checked_before_brokers() {
        assert_eq!(
            load(&[]).unwrap_err().to_string(),
            "STICKY_INTERNAL_TOKEN is required"
        );
        assert_eq!(
            load(&[("STICKY_INTERNAL_TOKEN", "")])
                .unwrap_err()
                .to_string(),
            "STICKY_INTERNAL_TOKEN is required"
        );
        assert_eq!(
            load(&[("STICKY_INTERNAL_TOKEN", "t"), ("KAFKA_BROKERS", " , ,")])
                .unwrap_err()
                .to_string(),
            "KAFKA_BROKERS is required"
        );
        assert_eq!(
            load(&[("KAFKA_BROKERS", " , ,")]).unwrap_err().to_string(),
            "STICKY_INTERNAL_TOKEN is required"
        );
    }

    #[test]
    fn brokers_are_split_trimmed_and_blanks_dropped() {
        let c = load(&[
            ("STICKY_INTERNAL_TOKEN", "t"),
            ("KAFKA_BROKERS", " a:1 ,, b:2,c:3 "),
        ])
        .unwrap();
        assert_eq!(c.kafka_brokers, ["a:1", "b:2", "c:3"]);
    }

    #[test]
    fn batch_limit_is_capped_and_unusable_values_are_reported_not_fatal() {
        let c = load(&[
            ("STICKY_INTERNAL_TOKEN", "t"),
            ("SWEEP_BATCH_LIMIT", "9000"),
            ("SWEEP_INTERVAL_S", "abc"),
            ("STALE_AFTER_S", "0"),
        ])
        .unwrap();
        assert_eq!(
            (c.batch_limit, c.sweep_interval, c.stale_after),
            (500, Duration::from_secs(60), Duration::from_secs(300))
        );
        assert_eq!(c.ignored, ["SWEEP_INTERVAL_S", "STALE_AFTER_S"]);
    }

    #[test]
    fn log_level_falls_back_to_info() {
        for (v, want) in [("debug", -4), ("WARN", 4), ("bogus", 0), ("INFO+2", 2)] {
            assert_eq!(
                load(&[("STICKY_INTERNAL_TOKEN", "t"), ("LOG_LEVEL", v)])
                    .unwrap()
                    .log_threshold(),
                want,
                "{v}"
            );
        }
    }
}
