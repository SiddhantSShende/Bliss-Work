//! Pool and connection settings, defaulting to what every Python service uses:
//! `pool_size=5, max_overflow=5` (10 connections), `pool_recycle=1800`,
//! `pool_pre_ping=True`, a 30 s pool timeout and `statement_timeout=30000`.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use sqlx::postgres::PgConnectOptions;

use crate::error::DbError;

/// A database URL. Never printed: it carries the password.
#[derive(Clone)]
pub struct SecretUrl(String);

impl SecretUrl {
    pub fn new(url: impl Into<String>) -> Self {
        Self(url.into())
    }

    pub(crate) fn connect_options(&self) -> Result<PgConnectOptions, DbError> {
        // The parse error would echo the URL (and so the password); report none of it.
        PgConnectOptions::from_str(&self.0).map_err(|_| DbError::Config("invalid database URL"))
    }
}

impl fmt::Debug for SecretUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretUrl(<redacted>)")
    }
}

/// What to do when the connecting role bypasses RLS (superuser or `BYPASSRLS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PrivilegedRolePolicy {
    /// Refuse to connect. Tenant isolation silently not applying is worse than not starting.
    #[default]
    Refuse,
    /// Log a warning and continue. For local development against a superuser only.
    Warn,
}

#[derive(Clone, Debug)]
pub struct DbConfig {
    pub url: SecretUrl,
    /// Bounded metrics label (a compile-time service name, never request-derived).
    pub service: &'static str,
    /// Bounded metrics label distinguishing a service's pools (`primary`, a replica, ...).
    pub pool: &'static str,
    pub max_connections: u32,
    /// Recycle connections after this long, so a database restart or failover is healed.
    pub max_lifetime: Duration,
    pub acquire_timeout: Duration,
    /// Server-side `statement_timeout`.
    pub statement_timeout: Duration,
    pub privileged_role: PrivilegedRolePolicy,
    /// Prepared-statement cache per connection. Set to 0 behind a transaction-pooling
    /// PgBouncer.
    pub statement_cache_capacity: usize,
}

impl DbConfig {
    pub fn new(service: &'static str, url: impl Into<String>) -> Self {
        Self {
            url: SecretUrl::new(url),
            service,
            pool: "primary",
            max_connections: 10,
            max_lifetime: Duration::from_secs(1800),
            acquire_timeout: Duration::from_secs(30),
            statement_timeout: Duration::from_secs(30),
            privileged_role: PrivilegedRolePolicy::Refuse,
            statement_cache_capacity: 100,
        }
    }

    pub(crate) fn connect_options(&self) -> Result<PgConnectOptions, DbError> {
        Ok(self
            .url
            .connect_options()?
            .options([(
                "statement_timeout",
                self.statement_timeout.as_millis().to_string(),
            )])
            .statement_cache_capacity(self.statement_cache_capacity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_python_services_settings() {
        let c = DbConfig::new("task-svc", "postgres://u:p@h/db");
        assert_eq!(
            (
                c.max_connections,
                c.max_lifetime,
                c.acquire_timeout,
                c.statement_timeout
            ),
            (
                10,
                Duration::from_secs(1800),
                Duration::from_secs(30),
                Duration::from_secs(30)
            )
        );
        assert_eq!(
            (c.privileged_role, c.pool),
            (PrivilegedRolePolicy::Refuse, "primary")
        );
    }

    #[test]
    fn the_url_and_its_password_never_appear_in_debug_output_or_errors() {
        let c = DbConfig::new(
            "s",
            "postgres://user:hunter2@db.internal:5432/app?sslmode=verify-full",
        );
        assert!(!format!("{c:?}").contains("hunter2") && !format!("{c:?}").contains("db.internal"));
        let bad = DbConfig::new("s", "postgres://user:hunter2@[not a host/app");
        let e = bad.connect_options().unwrap_err();
        assert_eq!(e, DbError::Config("invalid database URL"));
        assert!(!format!("{e} {e:?}").contains("hunter2"));
    }

    #[test]
    fn statement_timeout_is_sent_as_a_startup_option_in_milliseconds() {
        let o = DbConfig::new("s", "postgres://u:p@h/d")
            .connect_options()
            .unwrap();
        assert!(format!("{o:?}").contains("statement_timeout"), "{o:?}");
        assert!(format!("{o:?}").contains("30000"));
    }

    #[test]
    fn tls_settings_come_from_the_url_like_the_python_services() {
        // sslmode=verify-full and sslrootcert are what the Python settings validators require in production.
        let o = DbConfig::new(
            "s",
            "postgres://u:p@h/d?sslmode=verify-full&sslrootcert=/etc/ca.pem",
        )
        .connect_options()
        .unwrap();
        let dbg = format!("{o:?}");
        assert!(dbg.contains("VerifyFull"), "{dbg}");
    }
}
