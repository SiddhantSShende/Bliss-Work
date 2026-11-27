//! BOUNDARY: read-only access to the databases that own the admin analytics (`app/admin/db.py`, `app/admin/common.py`).
//!
//! auth-svc owns the Super Admin credential, so the admin API lives here, but it does not own activity or billing data. As in legacy, this module opens
//! ONE lazy read-only pool per source (`telemetrydb`, `billingdb`) and reports a source as unavailable (never as a convincing zero) when the database is
//! missing, unmigrated or unreachable. `bliss-db` is tenant/system-scoped to a single database, so these are service-local `sqlx::PgPool`s (docs/migration/rust/auth-svc-migration.md (section "Merged record: auth-svc requests to the lead")):
//!
//! * URL: `TELEMETRY_DATABASE_URL` / `BILLING_DATABASE_URL`, else `AUTH_DATABASE_URL` with the database name replaced (host, credentials and query kept).
//! * Pool 2 + 2 overflow = 4 connections, recycled every 30 minutes, `statement_timeout=30000`, lazy (no connect at startup).
//! * TLS as the legacy ssl context: `sslmode` absent or `disable` = plaintext; anything else REQUIRES a verified certificate (`verify-full` also checks the
//!   host name, every other mode maps to `verify-ca`); `sslrootcert` is honoured.
//! * Every use opens `SET TRANSACTION READ ONLY` (telemetry additionally sets `app.bypass_rls`, its tables are RLS-protected).
//! * `source_status` caches for 30 s and checks that the required tables exist (`to_regclass('public.<t>')`).
//!
//! Also here: `resolve_range` (inclusive UTC calendar days, default last 30, max 400, end exclusive, previous period of equal length) and the
//! `metric` / `unavailable` response helpers (there is no default-zero branch: a number is either measured or `available:false` with a reason).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgPool, Postgres, Transaction};
use std::str::FromStr;

use crate::config::Settings;
use crate::error::{ApiErr, ApiResult};

const CACHE_TTL: Duration = Duration::from_secs(30);
pub const MAX_RANGE_DAYS: i64 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Telemetry,
    Billing,
}

impl Source {
    pub fn database(self) -> &'static str {
        match self {
            Self::Telemetry => "telemetrydb",
            Self::Billing => "billingdb",
        }
    }
    fn required_tables(self) -> &'static [&'static str] {
        match self {
            Self::Telemetry => &["activity_daily", "user_sessions"],
            Self::Billing => &[
                "credit_ledger",
                "billing_accounts",
                "credit_purchases",
                "org_membership_billing",
            ],
        }
    }
}

#[derive(Clone, Debug)]
pub struct SourceStatus {
    pub available: bool,
    pub database: &'static str,
    pub reason: Option<String>,
}

impl SourceStatus {
    pub fn to_json(&self) -> Value {
        json!({"available": self.available, "database": self.database, "reason": self.reason})
    }
}

pub struct AdminSources {
    telemetry: Option<PgPool>,
    billing: Option<PgPool>,
    status: Mutex<HashMap<Source, (Instant, SourceStatus)>>,
}

/// `_admin_read_url`: the explicit URL, else `auth_database_url` with the database replaced (query kept).
pub fn derive_url(explicit: &str, auth_url: &str, database: &str) -> String {
    if !explicit.trim().is_empty() {
        return explicit.to_owned();
    }
    let (base, fragment) = auth_url
        .split_once('#')
        .map_or((auth_url, ""), |(b, f)| (b, f));
    let (head, query) = base.split_once('?').map_or((base, ""), |(h, q)| (h, q));
    let Some((scheme, rest)) = head.split_once("://") else {
        return auth_url.to_owned();
    };
    let netloc = rest.split('/').next().unwrap_or("");
    let mut out = format!("{scheme}://{netloc}/{database}");
    if !query.is_empty() {
        out.push('?');
        out.push_str(query);
    }
    if !fragment.is_empty() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

/// Map libpq `sslmode` to the legacy ssl-context semantics (see module docs).
pub fn normalize_sslmode(url: &str) -> String {
    let Some((head, query)) = url.split_once('?') else {
        return url.to_owned();
    };
    let mut mode = String::new();
    let pairs: Vec<String> = query
        .split('&')
        .map(|p| {
            if let Some(v) = p.strip_prefix("sslmode=") {
                mode = v.to_owned();
                let mapped = if v.is_empty() || v == "disable" {
                    "disable"
                } else if v == "verify-full" {
                    "verify-full"
                } else {
                    "verify-ca"
                };
                return format!("sslmode={mapped}");
            }
            p.to_owned()
        })
        .collect();
    let _ = mode;
    format!("{head}?{}", pairs.join("&"))
}

fn pool(url: &str) -> Option<PgPool> {
    let options = PgConnectOptions::from_str(&normalize_sslmode(url))
        .ok()?
        .options([("statement_timeout", "30000")]);
    Some(
        PgPoolOptions::new()
            .max_connections(4)
            .max_lifetime(Duration::from_secs(1800))
            .acquire_timeout(Duration::from_secs(5))
            .connect_lazy_with(options),
    )
}

impl AdminSources {
    pub fn new(settings: &Settings) -> Self {
        let tel = derive_url(
            &settings.admin_telemetry_database_url,
            &settings.auth_database_url,
            "telemetrydb",
        );
        let bil = derive_url(
            &settings.admin_billing_database_url,
            &settings.auth_database_url,
            "billingdb",
        );
        Self {
            telemetry: pool(&tel),
            billing: pool(&bil),
            status: Mutex::new(HashMap::new()),
        }
    }

    fn pool(&self, source: Source) -> Option<&PgPool> {
        match source {
            Source::Telemetry => self.telemetry.as_ref(),
            Source::Billing => self.billing.as_ref(),
        }
    }

    /// `source_status`: cached 30 s.
    pub async fn status(&self, source: Source) -> SourceStatus {
        if let Ok(cache) = self.status.lock()
            && let Some((at, s)) = cache.get(&source)
            && at.elapsed() < CACHE_TTL
        {
            return s.clone();
        }
        let database = source.database();
        let checked: Result<bool, String> = async {
            let pool = self
                .pool(source)
                .ok_or_else(|| "not configured".to_owned())?;
            let checks: Vec<String> = (1..=source.required_tables().len())
                .map(|i| format!("to_regclass(${i}) IS NOT NULL"))
                .collect();
            let checks_sql = format!("SELECT {}", checks.join(" AND "));
            let mut query = sqlx::query_scalar::<_, bool>(&checks_sql);
            for t in source.required_tables() {
                query = query.bind(format!("public.{t}"));
            }
            query.fetch_one(pool).await.map_err(|e| e.to_string())
        }
        .await;
        let status = match checked {
            Ok(true) => SourceStatus {
                available: true,
                database,
                reason: None,
            },
            Ok(false) => SourceStatus {
                available: false,
                database,
                reason: Some(format!(
                    "{database} is reachable but one or more required analytics tables are missing; the owning service has not run its migrations"
                )),
            },
            Err(_) => SourceStatus {
                available: false,
                database,
                reason: Some(format!("{database} is not reachable or is not configured")),
            },
        };
        if let Ok(mut cache) = self.status.lock() {
            cache.insert(source, (Instant::now(), status.clone()));
        }
        status
    }

    /// `availability_snapshot`.
    pub async fn snapshot(&self) -> Value {
        let (t, b) = (
            self.status(Source::Telemetry).await,
            self.status(Source::Billing).await,
        );
        json!({"auth": {"available": true, "database": "authdb", "reason": null}, "telemetry": t.to_json(), "billing": b.to_json()})
    }

    /// `telemetry_db()` / `billing_db()`: `None` when the source is unavailable; else a READ ONLY transaction.
    pub async fn read_tx(
        &self,
        source: Source,
    ) -> ApiResult<Option<Transaction<'static, Postgres>>> {
        if !self.status(source).await.available {
            return Ok(None);
        }
        let Some(pool) = self.pool(source) else {
            return Ok(None);
        };
        let mut tx = pool
            .begin()
            .await
            .map_err(|e| ApiErr::internal_logged("admin source", e))?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await?;
        if source == Source::Telemetry {
            sqlx::query("SELECT set_config('app.bypass_rls', 'on', true)")
                .execute(&mut *tx)
                .await?;
        }
        Ok(Some(tx))
    }
}

// ── range ────────────────────────────────────────────────────────────────────

/// `DateRange`. SQL fragments reference the first three bound parameters: `$1` = from date, `$2` = to date, `$3` = days.
#[derive(Clone, Debug)]
pub struct Range {
    pub from: String,
    pub to: String,
    pub days: i32,
}

pub const START: &str = "(($1::date)::timestamp AT TIME ZONE 'UTC')";
pub const END: &str = "((($2::date) + 1)::timestamp AT TIME ZONE 'UTC')";
pub const PREV_START: &str = "((($1::date) - $3::int)::timestamp AT TIME ZONE 'UTC')";
pub const PREV_END: &str = "(($1::date)::timestamp AT TIME ZONE 'UTC')";

impl Range {
    pub fn as_json(&self) -> Value {
        json!({"from": self.from, "to": self.to, "days": self.days, "timezone": "UTC"})
    }
}

/// `resolve_range`: validated by PostgreSQL date parsing; 400 `'from' must be on or before 'to'` / `date range cannot exceed 400 days`.
pub async fn resolve_range(
    conn: &mut sqlx::PgConnection,
    from: Option<&str>,
    to: Option<&str>,
) -> ApiResult<Range> {
    let row: (String, String, i32) = sqlx::query_as(
        "SELECT to_char(f, 'YYYY-MM-DD'), to_char(t, 'YYYY-MM-DD'), (t - f + 1) FROM \
         (SELECT COALESCE($2::date, (now() AT TIME ZONE 'UTC')::date) AS t, COALESCE($1::date, COALESCE($2::date, (now() AT TIME ZONE 'UTC')::date) - 29) AS f) r",
    )
    .bind(from.filter(|s| !s.is_empty()))
    .bind(to.filter(|s| !s.is_empty()))
    .fetch_one(conn)
    .await
    .map_err(|_| ApiErr::validation(vec![crate::error::FieldIssue::new("date_from_datetime_parsing", &["query", "from"], "Input should be a valid date or datetime, invalid character in year")]))?;
    if row.0 > row.1 {
        return Err(ApiErr::bad_request("'from' must be on or before 'to'"));
    }
    if i64::from(row.2) > MAX_RANGE_DAYS {
        return Err(ApiErr::bad_request(format!(
            "date range cannot exceed {MAX_RANGE_DAYS} days"
        )));
    }
    Ok(Range {
        from: row.0,
        to: row.1,
        days: row.2,
    })
}

// ── response helpers (`common.metric`, `unavailable`) ────────────────────────

pub fn pct_change(value: Option<f64>, previous: Option<f64>) -> Option<f64> {
    match (value, previous) {
        (Some(v), Some(p)) if p != 0.0 => Some(((v - p) / p.abs() * 1000.0).round() / 10.0),
        _ => None,
    }
}

/// `metric(value, previous, available, reason, lifetime, unit)`.
pub fn metric(
    value: Option<f64>,
    previous: Option<f64>,
    available: bool,
    reason: Option<&str>,
    lifetime: bool,
    unit: Option<&str>,
) -> Value {
    let change = if available {
        pct_change(value, previous)
    } else {
        None
    };
    let num = |v: Option<f64>| match v {
        Some(x) if x.fract() == 0.0 && x.abs() < 9.0e15 => json!(x as i64),
        Some(x) => json!(x),
        None => Value::Null,
    };
    json!({
        "value": if available { num(value) } else { Value::Null },
        "previous": if available { num(previous) } else { Value::Null },
        "changePct": change,
        "available": available,
        "reason": if available { Value::Null } else { json!(reason.unwrap_or("not available")) },
        "lifetime": lifetime,
        "unit": unit,
    })
}

pub fn m(value: i64, previous: Option<i64>) -> Value {
    metric(
        Some(value as f64),
        previous.map(|p| p as f64),
        true,
        None,
        false,
        None,
    )
}

pub fn unavailable(reason: &str, lifetime: bool, unit: Option<&str>) -> Value {
    metric(None, None, false, Some(reason), lifetime, unit)
}

pub fn clamp_page(page: i64, page_size: i64) -> (i64, i64) {
    (page.max(1), page_size.clamp(1, 200))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_derived_from_the_auth_url() {
        assert_eq!(
            derive_url(
                "",
                "postgresql://u:p@h:5432/authdb?sslmode=verify-full",
                "billingdb"
            ),
            "postgresql://u:p@h:5432/billingdb?sslmode=verify-full"
        );
        assert_eq!(
            derive_url("postgresql://x/y", "postgresql://u@h/authdb", "billingdb"),
            "postgresql://x/y"
        );
    }

    #[test]
    fn sslmode_maps_to_the_legacy_context() {
        assert!(
            normalize_sslmode("postgresql://h/d?sslmode=require").ends_with("sslmode=verify-ca")
        );
        assert!(
            normalize_sslmode("postgresql://h/d?sslmode=verify-full&sslrootcert=/ca")
                .contains("sslmode=verify-full")
        );
        assert!(normalize_sslmode("postgresql://h/d?sslmode=disable").ends_with("sslmode=disable"));
        assert_eq!(normalize_sslmode("postgresql://h/d"), "postgresql://h/d");
    }

    #[test]
    fn metric_contract() {
        let v = metric(Some(110.0), Some(100.0), true, None, false, None);
        assert_eq!(v["changePct"], json!(10.0));
        assert_eq!(v["value"], json!(110));
        let u = unavailable("nope", true, Some("cents"));
        assert_eq!(
            (
                u["available"].clone(),
                u["value"].clone(),
                u["reason"].clone()
            ),
            (json!(false), Value::Null, json!("nope"))
        );
        assert_eq!(pct_change(Some(5.0), Some(0.0)), None);
    }
}
