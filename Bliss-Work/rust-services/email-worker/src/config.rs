//! Environment configuration: the Rust port of `app/config.py` (`pydantic-settings`).
//!
//! Reading follows `bliss_config::py::Reader`: names match case-insensitively; a variable that is set and
//! cannot be parsed as its type fails startup. Aliases follow the legacy `AliasChoices` (first present wins).
//! The production fail-closed validator (`_enforce_prod_safety`) is reproduced with the same messages.
//!
//! Not ported: pydantic's implicit `.env` file read (the container has none; the host `.env*` files are never
//! read by this code).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_config::py::{Reader, is_production, refuse_insecure_in_production};
use bliss_config::{ConfigError, Env};

#[derive(Clone, Debug)]
pub struct Settings {
    pub kafka_brokers: String,
    pub auth_topic: String,
    pub messaging_topic: String,
    pub task_topic: String,
    pub consumer_group: String,
    pub relay_consumer_group: String,
    pub dlq_topic: String,
    pub poison_max_failures: i64,
    pub email_db_url: String,
    pub auth_internal_base: String,
    pub auth_internal_token: String,
    pub messaging_internal_base: String,
    pub messaging_internal_token: String,
    pub integrations_internal_base: String,
    pub integrations_internal_token: String,
    pub mail_attachment_budget_bytes: i64,
    pub redis_url: String,
    pub offline_threshold_seconds: i64,
    pub web_origin: String,
    pub support_contact_email: String,
    pub relay_max_concurrency: i64,
    pub smtp_host: String,
    pub smtp_port: i64,
    pub smtp_from: String,
    pub smtp_username: String,
    pub smtp_password: String,
    pub smtp_starttls: bool,
    pub log_level: String,
    pub tb_env: String,
}

/// The first name of `names` that is present in the environment (pydantic `AliasChoices` order), else the first.
fn pick<'a>(env: &Env, names: &[&'a str]) -> &'a str {
    names
        .iter()
        .copied()
        .find(|n| env.get_ci(n).is_some())
        .unwrap_or(names[0])
}

const DEV_TOKEN: &str = "dev-internal-token";

impl Settings {
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let mut r = Reader::new(env);
        let s = |r: &Reader<'_>, names: &[&str], default: &str| r.string(pick(env, names), default);
        let kafka_brokers = s(&r, &["KAFKA_BROKERS", "kafka_brokers"], "kafka:9092");
        let auth_topic = s(&r, &["auth_topic"], "auth.events");
        let messaging_topic = s(&r, &["messaging_topic"], "messaging.events.v1");
        let task_topic = s(&r, &["task_topic"], "task.events.v1");
        let consumer_group = s(&r, &["consumer_group"], "email-worker");
        let relay_consumer_group = s(&r, &["relay_consumer_group"], "email-worker-relay");
        let dlq_topic = s(&r, &["EMAIL_DLQ_TOPIC", "dlq_topic"], "email-worker-dlq");
        let poison_max_failures = r.int(
            pick(env, &["POISON_MAX_FAILURES", "poison_max_failures"]),
            3,
        );
        let email_db_url = s(
            &r,
            &["EMAIL_DATABASE_URL", "email_db_url"],
            "postgres://postgres:postgres@postgres:5432/emaildb",
        );
        let auth_internal_base = s(
            &r,
            &["AUTH_INTERNAL_BASE", "auth_internal_base"],
            "http://auth-svc:8001",
        );
        let auth_internal_token = s(
            &r,
            &["AUTH_INTERNAL_TOKEN", "auth_internal_token"],
            DEV_TOKEN,
        );
        let messaging_internal_base = s(
            &r,
            &["MESSAGING_INTERNAL_BASE", "messaging_internal_base"],
            "http://messaging-svc:8004",
        );
        let messaging_internal_token = s(
            &r,
            &["MESSAGING_INTERNAL_TOKEN", "messaging_internal_token"],
            DEV_TOKEN,
        );
        let integrations_internal_base = s(
            &r,
            &["INTEGRATIONS_INTERNAL_BASE", "integrations_internal_base"],
            "http://integrations-svc:8005",
        );
        let integrations_internal_token = s(
            &r,
            &["INTEGRATIONS_INTERNAL_TOKEN", "integrations_internal_token"],
            DEV_TOKEN,
        );
        let mail_attachment_budget_bytes = r.int(
            pick(
                env,
                &[
                    "MAIL_ATTACHMENT_BUDGET_BYTES",
                    "mail_attachment_budget_bytes",
                ],
            ),
            10 * 1024 * 1024,
        );
        let redis_url = s(&r, &["REDIS_URL", "redis_url"], "redis://redis:6379/0");
        let offline_threshold_seconds = r.int(
            pick(
                env,
                &["OFFLINE_THRESHOLD_SECONDS", "offline_threshold_seconds"],
            ),
            60,
        );
        let web_origin = s(&r, &["WEB_ORIGIN", "web_origin"], "http://localhost:5173");
        let support_contact_email = s(
            &r,
            &["SUPPORT_CONTACT_EMAIL", "support_contact_email"],
            "support@blissworknetwork.com",
        );
        let relay_max_concurrency = r.int(
            pick(env, &["RELAY_MAX_CONCURRENCY", "relay_max_concurrency"]),
            16,
        );
        let smtp_host = s(&r, &["SMTP_HOST", "smtp_host"], "mailpit");
        let smtp_port = r.int(pick(env, &["SMTP_PORT", "smtp_port"]), 1025);
        let smtp_from = s(&r, &["SMTP_FROM", "smtp_from"], "no-reply@task-board.local");
        let smtp_username = s(&r, &["SMTP_USERNAME", "smtp_username"], "");
        let smtp_password = s(&r, &["SMTP_PASSWORD", "smtp_password"], "");
        let smtp_starttls = r.boolean(pick(env, &["SMTP_STARTTLS", "smtp_starttls"]), false);
        let log_level = s(&r, &["LOG_LEVEL", "log_level"], "info");
        let tb_env = s(&r, &["TB_ENV", "tb_env"], "development");
        r.finish()?;

        let cfg = Self {
            kafka_brokers,
            auth_topic,
            messaging_topic,
            task_topic,
            consumer_group,
            relay_consumer_group,
            dlq_topic,
            poison_max_failures,
            email_db_url,
            auth_internal_base,
            auth_internal_token,
            messaging_internal_base,
            messaging_internal_token,
            integrations_internal_base,
            integrations_internal_token,
            mail_attachment_budget_bytes,
            redis_url,
            offline_threshold_seconds,
            web_origin,
            support_contact_email,
            relay_max_concurrency,
            smtp_host,
            smtp_port,
            smtp_from,
            smtp_username,
            smtp_password,
            smtp_starttls,
            log_level,
            tb_env,
        };
        refuse_insecure_in_production(&cfg.tb_env, cfg.prod_problems())?;
        Ok(cfg)
    }

    /// `_enforce_prod_safety`'s problem list (empty outside production).
    pub fn prod_problems(&self) -> Vec<String> {
        if !is_production(&self.tb_env) {
            return Vec::new();
        }
        let mut p = Vec::new();
        if self.auth_internal_token.is_empty() || self.auth_internal_token == DEV_TOKEN {
            p.push("AUTH_INTERNAL_TOKEN must be set to a real value in production".to_owned());
        }
        if self.messaging_internal_token.is_empty() || self.messaging_internal_token == DEV_TOKEN {
            p.push("MESSAGING_INTERNAL_TOKEN must be set to a real value in production".to_owned());
        }
        if self.integrations_internal_token.is_empty()
            || self.integrations_internal_token == DEV_TOKEN
        {
            p.push(
                "INTEGRATIONS_INTERNAL_TOKEN must be set to a real value in production".to_owned(),
            );
        }
        if !self.email_db_url.contains("sslmode=verify-full") {
            p.push("EMAIL_DATABASE_URL must use sslmode=verify-full in production".to_owned());
        }
        if self.email_db_url.contains("taskboard_dev_pw")
            || self.email_db_url.contains("postgres:postgres@")
        {
            p.push("EMAIL_DATABASE_URL still uses dev credentials".to_owned());
        }
        if !self.smtp_host.is_empty()
            && self.smtp_host != "mailpit"
            && (self.smtp_password.is_empty() || self.smtp_password == "CHANGE_ME_smtp")
        {
            p.push("SMTP_PASSWORD must be set when using a real SMTP host".to_owned());
        }
        let origin = self.web_origin.trim().trim_end_matches('/');
        if origin.is_empty() || origin == "http://localhost:5173" {
            p.push("WEB_ORIGIN must be set to the real deployment URL in production".to_owned());
        }
        p
    }

    /// `KAFKA_BROKERS` as a bootstrap list.
    pub fn broker_list(&self) -> Vec<String> {
        self.kafka_brokers
            .split(',')
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    }

    /// `max(float(offline_threshold_seconds), 180)`: the reaper's abandonment window (`_reap_after_seconds`).
    pub fn reap_after_seconds(&self) -> f64 {
        (self.offline_threshold_seconds as f64).max(crate::relay::REAP_SEND_BUDGET_SECONDS)
    }

    /// Relay concurrency, clamped to >= 1 (legacy `Semaphore(0)` would deadlock the consumer).
    pub fn relay_concurrency(&self) -> usize {
        usize::try_from(self.relay_max_concurrency)
            .unwrap_or(1)
            .max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good_prod() -> Vec<(&'static str, &'static str)> {
        vec![
            ("TB_ENV", "production"),
            ("AUTH_INTERNAL_TOKEN", "a"),
            ("MESSAGING_INTERNAL_TOKEN", "b"),
            ("INTEGRATIONS_INTERNAL_TOKEN", "c"),
            (
                "EMAIL_DATABASE_URL",
                "postgres://email_user:pw@db/emaildb?sslmode=verify-full",
            ),
            ("SMTP_HOST", "smtp.example.com"),
            ("SMTP_PASSWORD", "pw"),
            ("WEB_ORIGIN", "https://app.example.com"),
        ]
    }

    #[test]
    fn dev_defaults_load() {
        let c = Settings::from_env(&Env::from_pairs(Vec::<(String, String)>::new()));
        assert!(c.is_ok());
        let c = c.unwrap_or_else(|_| unreachable!());
        assert_eq!(c.poison_max_failures, 3);
        assert_eq!(c.consumer_group, "email-worker");
        assert_eq!(c.dlq_topic, "email-worker-dlq");
    }

    #[test]
    fn prod_good_config_passes() {
        assert!(Settings::from_env(&Env::from_pairs(good_prod())).is_ok());
    }

    #[test]
    fn prod_rejects_each_sentinel() {
        for (key, bad) in [
            ("AUTH_INTERNAL_TOKEN", "dev-internal-token"),
            ("MESSAGING_INTERNAL_TOKEN", ""),
            ("INTEGRATIONS_INTERNAL_TOKEN", "dev-internal-token"),
            ("EMAIL_DATABASE_URL", "postgres://u:p@h/db"),
            (
                "EMAIL_DATABASE_URL",
                "postgres://postgres:postgres@h/db?sslmode=verify-full",
            ),
            ("SMTP_PASSWORD", "CHANGE_ME_smtp"),
            ("WEB_ORIGIN", "http://localhost:5173/"),
        ] {
            let mut pairs = good_prod();
            pairs.retain(|(k, _)| *k != key);
            pairs.push((key, bad));
            assert!(
                Settings::from_env(&Env::from_pairs(pairs)).is_err(),
                "{key}={bad}"
            );
        }
    }

    #[test]
    fn a_bad_integer_fails_startup() {
        let env = Env::from_pairs([("SMTP_PORT", "abc")]);
        assert!(Settings::from_env(&env).is_err());
    }

    #[test]
    fn alias_order_prefers_the_first_present_name() {
        let env = Env::from_pairs([("EMAIL_DLQ_TOPIC", "x-dlq"), ("dlq_topic", "y")]);
        let c = Settings::from_env(&env).unwrap_or_else(|_| unreachable!());
        assert_eq!(c.dlq_topic, "x-dlq");
    }
}
