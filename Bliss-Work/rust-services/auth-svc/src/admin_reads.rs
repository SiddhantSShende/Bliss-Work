//! Admin read models over authdb, telemetrydb and billingdb (`app/admin/authdata.py`, `telemetry.py`, `billing.py`).
//!
//! Every function takes a `&mut PgConnection` of the right source (authdb: the bypass transaction; telemetry/billing: the READ ONLY transaction of
//! `adminsrc::AdminSources::read_tx`) and returns the legacy JSON shape. Conventions:
//!
//! * SQL range expressions reference the bound parameters `$1` (from), `$2` (to), `$3` (days) - see `adminsrc::{START, END, PREV_START, PREV_END}`; optional
//!   filters are appended with the next numbers ([`Filter`]). Every aggregate is cast in SQL (`::bigint`, `::float8`): sqlx here has no numeric type.
//! * No query decrypts an IP or user agent; only the coarse `ip_prefix` and the derived `device_label` leave this module.
//! * Money and credits are never mixed: revenue is grouped by the purchase's ORIGINAL currency and totalled only when there is one currency; FX fields are
//!   returned verbatim, nothing is recalculated.
//!
//! Difference (deliberate): legacy `authdata.list_users` calls `cryptor.blind_index` / `await cryptor.decrypt` on the `cryptor()` FACTORY function, so for
//! rows with only encrypted columns the attribute lookups raise, are swallowed, and `email` comes back null; here the intended decryption through
//! `bliss-crypto` is done (a decrypt failure still yields `null`, never a failed page).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Row};

use crate::adminsrc::{END, PREV_END, PREV_START, Range, START, pct_change};
use crate::error::ApiResult;
use crate::state::AppState;

/// Appended `AND ...` filter with its binds, numbered from `$4`.
#[derive(Default)]
pub struct Filter {
    pub sql: String,
    pub binds: Vec<String>,
}

impl Filter {
    fn push(&mut self, clause: &str, value: String) {
        self.binds.push(value);
        self.sql
            .push_str(&clause.replace("$N", &format!("${}", self.binds.len() + 3)));
    }
    pub fn workspace(mut self, ws: Option<&str>, column: &str) -> Self {
        if let Some(w) = ws {
            self.push(&format!(" AND {column} = $N::uuid"), w.to_owned());
        }
        self
    }
    pub fn source(mut self, platform: Option<&str>) -> Self {
        if let Some(s) = platform.and_then(|p| match p {
            "website" | "web" => Some("web"),
            "desktop" => Some("desktop"),
            _ => None,
        }) {
            self.push(" AND source = $N", s.to_owned());
        }
        self
    }
}

fn q<'a>(
    sql: &'a str,
    r: &'a Range,
    f: &'a Filter,
) -> sqlx::query::Query<'a, sqlx::Postgres, sqlx::postgres::PgArguments> {
    let mut query = sqlx::query(sql).bind(&r.from).bind(&r.to).bind(r.days);
    for b in &f.binds {
        query = query.bind(b);
    }
    query
}

fn n(row: &sqlx::postgres::PgRow, col: &str) -> i64 {
    row.try_get::<Option<i64>, _>(col)
        .ok()
        .flatten()
        .unwrap_or(0)
}

fn fl(row: &sqlx::postgres::PgRow, col: &str) -> f64 {
    row.try_get::<Option<f64>, _>(col)
        .ok()
        .flatten()
        .unwrap_or(0.0)
}

fn minutes(ms: f64) -> f64 {
    (ms / 60_000.0 * 10.0).round() / 10.0
}

// ── telemetry ────────────────────────────────────────────────────────────────

pub const SUPPORTED_SOURCES: [&str; 2] = ["web", "desktop"];

pub fn normalize_platform(p: &str) -> String {
    let l = p.trim().to_lowercase();
    match l.as_str() {
        "website" | "web" => "web".to_owned(),
        _ => l,
    }
}

/// Users with a session overlapping `[start, end)` (both SQL expressions).
async fn distinct_users(
    conn: &mut PgConnection,
    r: &Range,
    start: &str,
    end: &str,
    ws: Option<&str>,
    platform: Option<&str>,
) -> ApiResult<i64> {
    let f = Filter::default().source(platform).workspace(ws, "org_id");
    let sql = format!(
        "SELECT count(DISTINCT user_id)::bigint AS c FROM user_sessions WHERE started_at < {end} AND COALESCE(ended_at, last_seen_at) >= {start}{}",
        f.sql
    );
    Ok(n(&q(&sql, r, &f).fetch_one(&mut *conn).await?, "c"))
}

pub async fn active_summary(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
    platform: Option<&str>,
) -> ApiResult<Value> {
    if platform == Some("android") {
        return Ok(json!({
            "available": false,
            "reason": "Android app sessions are not instrumented; telemetry currently records web and desktop sources only.",
            "dau": null, "mau": null, "totalSessions": null, "avgSessionMinutes": null,
        }));
    }
    let last_start = "(($2::date)::timestamp AT TIME ZONE 'UTC')";
    let last_end = "GREATEST(CASE WHEN $2::date >= (now() AT TIME ZONE 'UTC')::date THEN now() ELSE ((($2::date) + 1)::timestamp AT TIME ZONE 'UTC') END, (($2::date)::timestamp AT TIME ZONE 'UTC') + interval '1 microsecond')";
    let prev_day_start = "((($2::date) - 1)::timestamp AT TIME ZONE 'UTC')";
    let mau_start = "((($2::date) + 1 - 30)::timestamp AT TIME ZONE 'UTC')";
    let prev_mau_start = "((($2::date) + 1 - 60)::timestamp AT TIME ZONE 'UTC')";
    let dau = distinct_users(conn, r, last_start, last_end, ws, platform).await?;
    let prev_dau = distinct_users(conn, r, prev_day_start, last_start, ws, platform).await?;
    let mau = distinct_users(conn, r, mau_start, END, ws, platform).await?;
    let prev_mau = distinct_users(conn, r, prev_mau_start, mau_start, ws, platform).await?;
    let range_users = distinct_users(conn, r, START, END, ws, platform).await?;
    let f = Filter::default().source(platform).workspace(ws, "org_id");
    let summary = q(
        &format!("SELECT count(*)::bigint AS sessions, COALESCE(avg(NULLIF(active_ms, 0)), 0)::float8 AS avg_ms FROM user_sessions WHERE started_at >= {START} AND started_at < {END}{}", f.sql),
        r,
        &f,
    )
    .fetch_one(&mut *conn)
    .await?;
    let daily = q(
        &format!(
            "SELECT to_char(date_trunc('day', started_at)::date, 'YYYY-MM-DD') AS day, count(DISTINCT user_id)::bigint AS active_users, count(*)::bigint AS sessions \
               FROM user_sessions WHERE started_at >= {START} AND started_at < {END}{} GROUP BY 1 ORDER BY 1",
            f.sql
        ),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(json!({
        "available": true, "reason": null, "dau": dau, "prevDau": prev_dau, "mau": mau, "prevMau": prev_mau, "rangeUsers": range_users,
        "totalSessions": n(&summary, "sessions"), "avgSessionMinutes": minutes(fl(&summary, "avg_ms")),
        "daily": daily.iter().map(|d| json!({"date": d.try_get::<String, _>("day").unwrap_or_default(), "activeUsers": n(d, "active_users"), "sessions": n(d, "sessions")})).collect::<Vec<_>>(),
    }))
}

/// Membership ids active in the period among the supplied new accounts (a two-step intersection across databases).
pub async fn active_user_ids(
    conn: &mut PgConnection,
    r: &Range,
    ids: &[String],
    ws: Option<&str>,
    platform: Option<&str>,
) -> ApiResult<Vec<String>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut f = Filter::default().source(platform).workspace(ws, "org_id");
    f.binds.push(String::new());
    let idx = f.binds.len() + 3;
    f.binds.pop();
    let sql = format!(
        "SELECT DISTINCT user_id::text AS u FROM user_sessions WHERE user_id::text = ANY(${idx}) AND started_at < {END} AND COALESCE(ended_at, last_seen_at) >= {START}{}",
        f.sql
    );
    let mut query = q(&sql, r, &f);
    query = query.bind(ids);
    Ok(query
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .filter_map(|row| row.try_get::<String, _>("u").ok())
        .collect())
}

pub async fn user_activity_map(
    conn: &mut PgConnection,
    r: &Range,
    ids: &[String],
) -> ApiResult<Map<String, Value>> {
    let mut out = Map::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let sql = format!(
        "SELECT user_id::text AS u, {} AS last_seen, count(*)::bigint AS sessions, array_agg(DISTINCT source) AS sources, COALESCE(max(active_ms), 0)::float8 AS active_ms \
           FROM user_sessions WHERE user_id::text = ANY($4) AND started_at < {END} AND COALESCE(ended_at, last_seen_at) >= {START} GROUP BY user_id",
        crate::dbx::isoformat("max(last_seen_at)")
    );
    let rows = sqlx::query(&sql)
        .bind(&r.from)
        .bind(&r.to)
        .bind(r.days)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await?;
    for row in &rows {
        let sources: Vec<String> = row
            .try_get::<Option<Vec<String>>, _>("sources")?
            .unwrap_or_default();
        out.insert(
            row.try_get::<String, _>("u")?,
            json!({"lastSeenAt": row.try_get::<Option<String>, _>("last_seen")?, "sessions": n(row, "sessions"), "platforms": sources, "maxSessionMinutes": minutes(fl(row, "active_ms"))}),
        );
    }
    Ok(out)
}

pub async fn workspace_activity_map(
    conn: &mut PgConnection,
    r: &Range,
    org_ids: &[String],
) -> ApiResult<Map<String, Value>> {
    let mut out = Map::new();
    if org_ids.is_empty() {
        return Ok(out);
    }
    let sql = format!(
        "SELECT org_id::text AS o, count(DISTINCT user_id)::bigint AS active_users, count(*)::bigint AS sessions, COALESCE(avg(NULLIF(active_ms, 0)), 0)::float8 AS avg_ms \
           FROM user_sessions WHERE org_id::text = ANY($4) AND started_at < {END} AND COALESCE(ended_at, last_seen_at) >= {START} GROUP BY org_id"
    );
    for row in &sqlx::query(&sql)
        .bind(&r.from)
        .bind(&r.to)
        .bind(r.days)
        .bind(org_ids)
        .fetch_all(&mut *conn)
        .await?
    {
        out.insert(row.try_get::<String, _>("o")?, json!({"activeUsers": n(row, "active_users"), "sessions": n(row, "sessions"), "avgSessionMinutes": minutes(fl(row, "avg_ms"))}));
    }
    Ok(out)
}

pub async fn workspace_platform_map(
    conn: &mut PgConnection,
    r: &Range,
    org_ids: &[String],
) -> ApiResult<Map<String, Value>> {
    let mut out: Map<String, Value> = Map::new();
    if org_ids.is_empty() {
        return Ok(out);
    }
    let sql = format!(
        "SELECT org_id::text AS o, source, count(DISTINCT user_id)::bigint AS users FROM user_sessions WHERE org_id::text = ANY($4) AND started_at < {END} AND COALESCE(ended_at, last_seen_at) >= {START} GROUP BY org_id, source"
    );
    for row in &sqlx::query(&sql)
        .bind(&r.from)
        .bind(&r.to)
        .bind(r.days)
        .bind(org_ids)
        .fetch_all(&mut *conn)
        .await?
    {
        let entry = out
            .entry(row.try_get::<String, _>("o")?)
            .or_insert_with(|| json!({}));
        entry[row.try_get::<String, _>("source")?] = json!(n(row, "users"));
    }
    Ok(out)
}

pub async fn platform_breakdown(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
) -> ApiResult<Vec<Value>> {
    let f = Filter::default().workspace(ws, "org_id");
    let sql = format!(
        "SELECT source, count(DISTINCT user_id)::bigint AS users, count(*)::bigint AS sessions, COALESCE(avg(NULLIF(active_ms, 0)), 0)::float8 AS avg_ms \
           FROM user_sessions WHERE started_at < {END} AND COALESCE(ended_at, last_seen_at) >= {START}{} GROUP BY source ORDER BY source",
        f.sql
    );
    let mut out: Vec<Value> = q(&sql, r, &f)
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|row| {
            let source: String = row.try_get("source").unwrap_or_default();
            let label = match source.as_str() {
                "web" => "Website".to_owned(),
                "desktop" => "Desktop application".to_owned(),
                other => other.to_owned(),
            };
            json!({"platform": label, "key": source, "users": n(row, "users"), "sessions": n(row, "sessions"), "avgSessionMinutes": minutes(fl(row, "avg_ms")), "available": true, "reason": null})
        })
        .collect();
    out.push(json!({"platform": "Android application", "key": "android", "users": null, "sessions": null, "avgSessionMinutes": null, "available": false, "reason": "Android sessions are not instrumented (telemetry source is web|desktop only)."}));
    Ok(out)
}

pub async fn browser_breakdown(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
) -> ApiResult<Vec<Value>> {
    let f = Filter::default().workspace(ws, "org_id");
    let sql = format!(
        "SELECT split_part(device_label, ' \u{b7} ', 1) AS label, count(*)::bigint AS sessions, count(DISTINCT user_id)::bigint AS users FROM user_sessions \
          WHERE source = 'web' AND started_at >= {START} AND started_at < {END}{} GROUP BY 1 ORDER BY sessions DESC",
        f.sql
    );
    Ok(q(&sql, r, &f)
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|row| {
            let label: Option<String> = row.try_get("label").ok().flatten();
            json!({"browser": label.filter(|l| !l.is_empty()).unwrap_or_else(|| "Unknown".to_owned()), "sessions": n(row, "sessions"), "users": n(row, "users")})
        })
        .collect())
}

pub async fn os_breakdown(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
) -> ApiResult<Value> {
    let f = Filter::default().workspace(ws, "org_id");
    let sql = format!(
        "SELECT source, split_part(device_label, ' \u{b7} ', 2) AS label, count(*)::bigint AS sessions FROM user_sessions WHERE started_at >= {START} AND started_at < {END}{} GROUP BY 1, 2 ORDER BY sessions DESC",
        f.sql
    );
    let mut out = json!({"desktop": [], "web": []});
    for row in &q(&sql, r, &f).fetch_all(&mut *conn).await? {
        let source: String = row.try_get("source")?;
        let label: Option<String> = row.try_get("label")?;
        let entry = json!({"os": label.filter(|l| !l.is_empty()).unwrap_or_else(|| "Unknown".to_owned()), "sessions": n(row, "sessions")});
        if let Some(list) = out.get_mut(&source).and_then(Value::as_array_mut) {
            list.push(entry);
        } else {
            out[&source] = json!([entry]);
        }
    }
    Ok(out)
}

pub async fn module_usage(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
    limit: i64,
) -> ApiResult<Value> {
    let f = Filter::default().workspace(ws, "d.org_id");
    let mut result = Map::new();
    for (key, column) in [("actions", "by_action"), ("surfaces", "by_surface")] {
        let sql = format!(
            "SELECT key AS name, COALESCE(SUM(value::bigint), 0)::bigint AS events, COUNT(DISTINCT (org_id, user_id))::bigint AS unique_actors, COUNT(DISTINCT org_id)::bigint AS unique_workspaces \
               FROM activity_daily d, LATERAL jsonb_each_text(d.{column}) WHERE d.day >= $1::date AND d.day <= $2::date{} GROUP BY key ORDER BY events DESC LIMIT {limit}",
            f.sql
        );
        let rows = q(&sql, r, &f).fetch_all(&mut *conn).await?;
        result.insert(
            key.to_owned(),
            Value::Array(rows.iter().map(|row| json!({"key": row.try_get::<String, _>("name").unwrap_or_default(), "name": row.try_get::<String, _>("name").unwrap_or_default(), "events": n(row, "events"), "uniqueUsers": n(row, "unique_actors"), "uniqueWorkspaces": n(row, "unique_workspaces")})).collect()),
        );
    }
    Ok(Value::Object(result))
}

pub async fn daily_activity(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
) -> ApiResult<Vec<Value>> {
    let f = Filter::default().workspace(ws, "org_id");
    let sql = format!(
        "SELECT to_char(day, 'YYYY-MM-DD') AS d, count(DISTINCT user_id)::bigint AS active_users, COALESCE(SUM(events_count), 0)::bigint AS events, COALESCE(SUM(active_ms), 0)::float8 AS active_ms \
           FROM activity_daily WHERE day >= $1::date AND day <= $2::date{} GROUP BY day ORDER BY day",
        f.sql
    );
    Ok(q(&sql, r, &f)
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|row| json!({"date": row.try_get::<String, _>("d").unwrap_or_default(), "activeUsers": n(row, "active_users"), "events": n(row, "events"), "activeMinutes": minutes(fl(row, "active_ms"))}))
        .collect())
}

/// Coarse network-prefix distribution, NOT a country breakdown (no GeoIP provider is configured).
pub async fn geo_prefixes(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
    limit: i64,
) -> ApiResult<Value> {
    let f = Filter::default().workspace(ws, "org_id");
    let sql = format!(
        "SELECT COALESCE(ip_prefix, 'unknown') AS prefix, count(*)::bigint AS sessions, count(DISTINCT user_id)::bigint AS users FROM user_sessions WHERE started_at >= {START} AND started_at < {END}{} GROUP BY 1 ORDER BY sessions DESC LIMIT {limit}",
        f.sql
    );
    let rows = q(&sql, r, &f).fetch_all(&mut *conn).await?;
    Ok(
        json!({"prefixes": rows.iter().map(|row| json!({"prefix": row.try_get::<String, _>("prefix").unwrap_or_default(), "sessions": n(row, "sessions"), "users": n(row, "users")})).collect::<Vec<_>>(), "countries": [], "cities": []}),
    )
}

// ── billing ──────────────────────────────────────────────────────────────────

/// `SUM` helpers over a credit table with the range windows.
async fn scalar_i64(conn: &mut PgConnection, r: &Range, sql: &str, f: &Filter) -> ApiResult<i64> {
    Ok(n(&q(sql, r, f).fetch_one(&mut *conn).await?, "v"))
}

pub async fn credit_summary(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
) -> ApiResult<Value> {
    let f = Filter::default().workspace(ws, "org_id");
    let w = &f.sql;
    let win = |col: &str, a: &str, b: &str| format!("{col} >= {a} AND {col} < {b}");
    let purchased = scalar_i64(conn, r, &format!("SELECT COALESCE(SUM(credits), 0)::bigint AS v FROM credit_purchases WHERE status = 'completed' AND {}{w}", win("completed_at", START, END)), &f).await?;
    let prev_purchased = scalar_i64(conn, r, &format!("SELECT COALESCE(SUM(credits), 0)::bigint AS v FROM credit_purchases WHERE status = 'completed' AND {}{w}", win("completed_at", PREV_START, PREV_END)), &f).await?;
    let consumed = scalar_i64(conn, r, &format!("SELECT COALESCE(SUM(-delta), 0)::bigint AS v FROM credit_ledger WHERE delta < 0 AND {}{w}", win("created_at", START, END)), &f).await?;
    let prev_consumed = scalar_i64(conn, r, &format!("SELECT COALESCE(SUM(-delta), 0)::bigint AS v FROM credit_ledger WHERE delta < 0 AND {}{w}", win("created_at", PREV_START, PREV_END)), &f).await?;
    let granted_free = scalar_i64(conn, r, &format!("SELECT COALESCE(SUM(delta), 0)::bigint AS v FROM credit_ledger WHERE delta > 0 AND reason <> 'credit_purchase' AND {}{w}", win("created_at", START, END)), &f).await?;
    let outstanding = scalar_i64(conn, r, &format!("SELECT COALESCE(SUM(org_balance), 0)::bigint AS v FROM (SELECT org_id, SUM(delta) AS org_balance FROM credit_ledger WHERE true{w} GROUP BY org_id) ledger_balances"), &f).await?;
    let daily = |rows: Vec<sqlx::postgres::PgRow>| {
        rows.iter().map(|row| json!({"date": row.try_get::<String, _>("d").unwrap_or_default(), "credits": n(row, "credits")})).collect::<Vec<_>>()
    };
    let daily_purchased = daily(q(&format!("SELECT to_char(completed_at::date, 'YYYY-MM-DD') AS d, COALESCE(SUM(credits), 0)::bigint AS credits FROM credit_purchases WHERE status = 'completed' AND {}{w} GROUP BY 1 ORDER BY 1", win("completed_at", START, END)), r, &f).fetch_all(&mut *conn).await?);
    let daily_consumed = daily(q(&format!("SELECT to_char(created_at::date, 'YYYY-MM-DD') AS d, COALESCE(SUM(-delta), 0)::bigint AS credits FROM credit_ledger WHERE delta < 0 AND {}{w} GROUP BY 1 ORDER BY 1", win("created_at", START, END)), r, &f).fetch_all(&mut *conn).await?);
    let by_workspace = q(
        &format!(
            "SELECT org_id::text AS o, COALESCE(SUM(CASE WHEN delta > 0 THEN delta ELSE 0 END), 0)::bigint AS granted, COALESCE(SUM(CASE WHEN delta < 0 THEN -delta ELSE 0 END), 0)::bigint AS consumed, \
                    ((array_agg(balance_after ORDER BY created_at DESC))[1])::bigint AS balance_after FROM credit_ledger WHERE {}{w} GROUP BY org_id ORDER BY consumed DESC LIMIT 50",
            win("created_at", START, END)
        ),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    let by_reference = q(
        &format!(
            "SELECT COALESCE(reference_type, 'unattributed') AS reference_type, COALESCE(reference_id, '') AS reference_id, COALESCE(SUM(-delta), 0)::bigint AS consumed FROM credit_ledger \
              WHERE delta < 0 AND {}{w} GROUP BY 1, 2 ORDER BY consumed DESC LIMIT 50",
            win("created_at", START, END)
        ),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(json!({
        "purchasedCredits": purchased, "prevPurchasedCredits": prev_purchased, "consumedCredits": consumed, "prevConsumedCredits": prev_consumed,
        "grantedFreeCredits": granted_free, "outstandingCredits": outstanding,
        "purchaseChangePct": pct_change(Some(purchased as f64), Some(prev_purchased as f64)), "consumptionChangePct": pct_change(Some(consumed as f64), Some(prev_consumed as f64)),
        "dailyPurchased": daily_purchased, "dailyConsumed": daily_consumed,
        "byWorkspace": by_workspace.iter().map(|row| json!({"workspaceId": row.try_get::<String, _>("o").unwrap_or_default(), "granted": n(row, "granted"), "consumed": n(row, "consumed"), "balanceAfter": n(row, "balance_after")})).collect::<Vec<_>>(),
        "byReference": by_reference.iter().map(|row| json!({"referenceType": row.try_get::<String, _>("reference_type").unwrap_or_default(), "referenceId": row.try_get::<String, _>("reference_id").unwrap_or_default(), "consumed": n(row, "consumed")})).collect::<Vec<_>>(),
    }))
}

pub async fn revenue_summary(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
    currency: Option<&str>,
) -> ApiResult<Value> {
    let mut f = Filter::default().workspace(ws, "org_id");
    if let Some(c) = currency {
        f.push(" AND currency = $N", c.to_lowercase());
    }
    let w = &f.sql;
    let rows = q(
        &format!(
            "SELECT currency, count(*)::bigint AS purchases, COALESCE(SUM(amount_cents), 0)::bigint AS amount_cents, COALESCE(AVG(amount_cents), 0)::float8 AS avg_cents, COALESCE(SUM(credits), 0)::bigint AS credits \
               FROM credit_purchases WHERE status = 'completed' AND completed_at >= {START} AND completed_at < {END}{w} GROUP BY currency ORDER BY amount_cents DESC"
        ),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    let all: Vec<Value> = rows
        .iter()
        .map(|row| json!({"currency": row.try_get::<String, _>("currency").unwrap_or_default().to_uppercase(), "purchases": n(row, "purchases"), "amountCents": n(row, "amount_cents"), "averageAmountCents": fl(row, "avg_cents").round() as i64, "credits": n(row, "credits")}))
        .collect();
    let previous = q(
        &format!("SELECT currency, COALESCE(SUM(amount_cents), 0)::bigint AS amount_cents FROM credit_purchases WHERE status = 'completed' AND completed_at >= {PREV_START} AND completed_at < {PREV_END}{w} GROUP BY currency"),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut previous_by: Map<String, Value> = Map::new();
    for row in &previous {
        previous_by.insert(
            row.try_get::<String, _>("currency")?.to_uppercase(),
            json!(n(row, "amount_cents")),
        );
    }
    let statuses = q(&format!("SELECT status, count(*)::bigint AS c FROM credit_purchases WHERE created_at >= {START} AND created_at < {END}{w} GROUP BY status"), r, &f).fetch_all(&mut *conn).await?;
    let mut status_counts: Map<String, Value> = Map::new();
    for row in &statuses {
        status_counts.insert(row.try_get::<String, _>("status")?, json!(n(row, "c")));
    }
    let providers = q(
        &format!("SELECT COALESCE(payment_provider, 'unknown') AS provider, count(*)::bigint AS c, COALESCE(SUM(amount_cents), 0)::bigint AS amount_cents FROM credit_purchases WHERE status = 'completed' AND completed_at >= {START} AND completed_at < {END}{w} GROUP BY 1 ORDER BY amount_cents DESC"),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    let fx = q(
        &format!(
            "SELECT currency, fx_rate_used::float8 AS fx_rate_used, fx_rate_source, {} AS quoted_at, base_inr_cents::bigint AS base_inr_cents, total_payable_inr_cents::bigint AS total_payable_inr_cents, count(*)::bigint AS c \
               FROM credit_purchases WHERE fx_rate_used IS NOT NULL AND completed_at >= {START} AND completed_at < {END}{w} GROUP BY 1, 2, 3, 4, 5, 6 ORDER BY fx_quoted_at DESC NULLS LAST LIMIT 50",
            crate::dbx::isoformat("fx_quoted_at")
        ),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    let can_total = all.len() <= 1;
    let (total_cents, total_currency) = all.first().map_or((0, Value::Null), |a| {
        (
            a["amountCents"].as_i64().unwrap_or(0),
            a["currency"].clone(),
        )
    });
    Ok(json!({
        "byCurrency": all, "canTotal": can_total, "totalAmountCents": total_cents, "totalCurrency": total_currency, "previousByCurrency": previous_by,
        "reasonIfNotTotalled": if can_total { Value::Null } else { json!("Purchases span multiple currencies; they are shown per currency and never summed without an explicitly recorded FX rate and timestamp.") },
        "statusCounts": status_counts,
        "providers": providers.iter().map(|row| json!({"provider": row.try_get::<String, _>("provider").unwrap_or_default(), "purchases": n(row, "c"), "amountCents": n(row, "amount_cents")})).collect::<Vec<_>>(),
        "fxRecords": fx.iter().map(|row| json!({
            "currency": row.try_get::<String, _>("currency").unwrap_or_default().to_uppercase(), "rate": row.try_get::<Option<f64>, _>("fx_rate_used").ok().flatten(),
            "source": row.try_get::<Option<String>, _>("fx_rate_source").ok().flatten(), "quotedAt": row.try_get::<Option<String>, _>("quoted_at").ok().flatten(),
            "baseInrCents": row.try_get::<Option<i64>, _>("base_inr_cents").ok().flatten(), "totalPayableInrCents": row.try_get::<Option<i64>, _>("total_payable_inr_cents").ok().flatten(), "count": n(row, "c"),
        })).collect::<Vec<_>>(),
        "available": true,
    }))
}

pub async fn ledger_entries(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
    page: i64,
    page_size: i64,
) -> ApiResult<(Vec<Value>, i64)> {
    let f = Filter::default().workspace(ws, "org_id");
    let where_sql = format!(
        " WHERE created_at >= {START} AND created_at < {END}{}",
        f.sql
    );
    let total = n(
        &q(
            &format!("SELECT count(*)::bigint AS v FROM credit_ledger{where_sql}"),
            r,
            &f,
        )
        .fetch_one(&mut *conn)
        .await?,
        "v",
    );
    let rows = q(
        &format!(
            "SELECT id::text AS id, org_id::text AS o, delta::bigint AS delta, balance_after::bigint AS balance_after, reason, reference_type, reference_id, idempotency_key, {} AS created_at \
               FROM credit_ledger{where_sql} ORDER BY created_at DESC LIMIT {page_size} OFFSET {}",
            crate::dbx::isoformat("created_at"),
            (page - 1) * page_size
        ),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    let items = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.try_get::<String, _>("id").unwrap_or_default(), "workspaceId": row.try_get::<String, _>("o").unwrap_or_default(), "delta": n(row, "delta"), "balanceAfter": n(row, "balance_after"),
                "reason": row.try_get::<Option<String>, _>("reason").ok().flatten(), "referenceType": row.try_get::<Option<String>, _>("reference_type").ok().flatten(),
                "referenceId": row.try_get::<Option<String>, _>("reference_id").ok().flatten(), "idempotencyKey": row.try_get::<Option<String>, _>("idempotency_key").ok().flatten(),
                "createdAt": row.try_get::<String, _>("created_at").unwrap_or_default(), "userId": null, "currency": null, "amountCents": null,
            })
        })
        .collect();
    Ok((items, total))
}

pub async fn trial_summary(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
) -> ApiResult<Value> {
    let f = Filter::default().workspace(ws, "org_id");
    let w = &f.sql;
    let row = q(
        &format!(
            "SELECT count(*) FILTER (WHERE cycle_status = 'trial' AND (trial_ends_at IS NULL OR trial_ends_at > now()))::bigint AS active_trials, \
                    count(*) FILTER (WHERE trial_started_at >= {START} AND trial_started_at < {END})::bigint AS started, \
                    count(*) FILTER (WHERE trial_ends_at >= {START} AND trial_ends_at < {END})::bigint AS ended, \
                    count(*) FILTER (WHERE cycle_status = 'trial' AND trial_ends_at IS NOT NULL AND trial_ends_at > now() AND trial_ends_at <= now() + interval '7 days')::bigint AS ending_soon \
               FROM org_membership_billing WHERE trial_started_at IS NOT NULL{w}"
        ),
        r,
        &f,
    )
    .fetch_one(&mut *conn)
    .await?;
    let trials = q(
        &format!(
            "SELECT org_id::text AS o, user_id::text AS u, {} AS started, {} AS ends, cycle_status, COALESCE(monthly_credits, 0)::bigint AS monthly_credits, {} AS renewal FROM org_membership_billing \
              WHERE trial_started_at IS NOT NULL{w} ORDER BY trial_started_at DESC LIMIT 100",
            crate::dbx::isoformat("trial_started_at"),
            crate::dbx::isoformat("trial_ends_at"),
            crate::dbx::isoformat("next_renewal_at")
        ),
        r,
        &f,
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(json!({
        "activeTrials": n(&row, "active_trials"), "startedTrials": n(&row, "started"), "endedTrials": n(&row, "ended"), "endingSoon": n(&row, "ending_soon"),
        "trials": trials.iter().map(|t| json!({
            "workspaceId": t.try_get::<String, _>("o").unwrap_or_default(), "userId": t.try_get::<String, _>("u").unwrap_or_default(), "startedAt": t.try_get::<Option<String>, _>("started").ok().flatten(),
            "endsAt": t.try_get::<Option<String>, _>("ends").ok().flatten(), "status": t.try_get::<Option<String>, _>("cycle_status").ok().flatten(), "monthlyCredits": n(t, "monthly_credits"),
            "nextRenewalAt": t.try_get::<Option<String>, _>("renewal").ok().flatten(),
        })).collect::<Vec<_>>(),
        "conversionAvailable": false,
        "conversionReason": "The billing schema records trial_started_at and the current cycle_status but not a trial-cancelled event, so a reliable trial-to-paid conversion rate cannot be derived without adding that event to the billing lifecycle.",
    }))
}

pub async fn workspace_billing_map(
    conn: &mut PgConnection,
    org_ids: &[String],
) -> ApiResult<Map<String, Value>> {
    let mut out = Map::new();
    if org_ids.is_empty() {
        return Ok(out);
    }
    for row in &sqlx::query("SELECT org_id::text AS o, COALESCE(SUM(delta), 0)::bigint AS balance FROM credit_ledger WHERE org_id::text = ANY($1) GROUP BY org_id").bind(org_ids).fetch_all(&mut *conn).await? {
        out.insert(row.try_get::<String, _>("o")?, json!({"balance": n(row, "balance")}));
    }
    Ok(out)
}

// ── authdb ───────────────────────────────────────────────────────────────────

const ACCOUNTS_CTE: &str = "WITH registered_accounts AS (SELECT COALESCE(u.identity_id, u.id) AS identity_id, MIN(u.created_at) AS created_at FROM users u JOIN orgs o ON o.id = u.org_id \
    WHERE u.removed_at IS NULL AND o.deleted_at IS NULL{USER_WS} GROUP BY COALESCE(u.identity_id, u.id)) ";

pub async fn account_summary(
    conn: &mut PgConnection,
    r: &Range,
    ws: Option<&str>,
) -> ApiResult<Value> {
    let user_f = Filter::default().workspace(ws, "u.org_id");
    let org_f = Filter::default().workspace(ws, "id");
    let cte = ACCOUNTS_CTE.replace("{USER_WS}", &user_f.sql);
    let scalar = |sql: String| sql;
    let total_users = n(
        &q(
            &scalar(format!(
                "{cte}SELECT count(*)::bigint AS v FROM registered_accounts"
            )),
            r,
            &user_f,
        )
        .fetch_one(&mut *conn)
        .await?,
        "v",
    );
    let users_at_start = n(&q(&format!("{cte}SELECT count(*)::bigint AS v FROM registered_accounts WHERE created_at < {START}"), r, &user_f).fetch_one(&mut *conn).await?, "v");
    let new_users = n(&q(&format!("{cte}SELECT count(*)::bigint AS v FROM registered_accounts WHERE created_at >= {START} AND created_at < {END}"), r, &user_f).fetch_one(&mut *conn).await?, "v");
    let prev_new = n(&q(&format!("{cte}SELECT count(*)::bigint AS v FROM registered_accounts WHERE created_at >= {PREV_START} AND created_at < {PREV_END}"), r, &user_f).fetch_one(&mut *conn).await?, "v");
    let ow = &org_f.sql;
    let total_ws = n(
        &q(
            &format!("SELECT count(*)::bigint AS v FROM orgs WHERE deleted_at IS NULL{ow}"),
            r,
            &org_f,
        )
        .fetch_one(&mut *conn)
        .await?,
        "v",
    );
    let ws_at_start = n(&q(&format!("SELECT count(*)::bigint AS v FROM orgs WHERE deleted_at IS NULL AND created_at < {START}{ow}"), r, &org_f).fetch_one(&mut *conn).await?, "v");
    let new_ws = n(&q(&format!("SELECT count(*)::bigint AS v FROM orgs WHERE deleted_at IS NULL AND created_at >= {START} AND created_at < {END}{ow}"), r, &org_f).fetch_one(&mut *conn).await?, "v");
    let user_series = q(&format!("{cte}SELECT to_char(created_at::date, 'YYYY-MM-DD') AS d, count(*)::bigint AS c FROM registered_accounts WHERE created_at >= {START} AND created_at < {END} GROUP BY 1 ORDER BY 1"), r, &user_f).fetch_all(&mut *conn).await?;
    let ws_series = q(&format!("SELECT to_char(created_at::date, 'YYYY-MM-DD') AS d, count(*)::bigint AS c FROM orgs WHERE deleted_at IS NULL AND created_at >= {START} AND created_at < {END}{ow} GROUP BY 1 ORDER BY 1"), r, &org_f).fetch_all(&mut *conn).await?;
    let plans = q(&format!("SELECT plan, count(*)::bigint AS c FROM orgs WHERE deleted_at IS NULL{ow} GROUP BY plan ORDER BY c DESC"), r, &org_f).fetch_all(&mut *conn).await?;
    let new_accounts = q(
        &format!(
            "{cte}SELECT DISTINCT u.id::text AS id, u.identity_id::text AS identity_id FROM users u JOIN orgs o ON o.id = u.org_id JOIN registered_accounts a ON a.identity_id = COALESCE(u.identity_id, u.id) \
              WHERE u.removed_at IS NULL AND o.deleted_at IS NULL AND a.created_at >= {START} AND a.created_at < {END}{}",
            user_f.sql
        ),
        r,
        &user_f,
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut ids = Vec::new();
    let mut by_membership = Map::new();
    for row in &new_accounts {
        let id: String = row.try_get("id")?;
        let identity: Option<String> = row.try_get("identity_id")?;
        by_membership.insert(id.clone(), json!(identity.unwrap_or_else(|| id.clone())));
        ids.push(id);
    }
    Ok(json!({
        "totalUsers": total_users, "usersAtRangeStart": users_at_start, "newUsers": new_users, "prevNewUsers": prev_new,
        "totalWorkspaces": total_ws, "workspacesAtRangeStart": ws_at_start, "newWorkspaces": new_ws,
        "newUserIds": ids, "newUserIdentityByMembership": by_membership,
        "userSeries": user_series.iter().map(|d| json!({"date": d.try_get::<String, _>("d").unwrap_or_default(), "newUsers": n(d, "c")})).collect::<Vec<_>>(),
        "workspaceSeries": ws_series.iter().map(|d| json!({"date": d.try_get::<String, _>("d").unwrap_or_default(), "newWorkspaces": n(d, "c")})).collect::<Vec<_>>(),
        "plans": plans.iter().map(|p| json!({"plan": p.try_get::<Option<String>, _>("plan").ok().flatten(), "count": n(p, "c")})).collect::<Vec<_>>(),
    }))
}

pub async fn list_users(
    state: &AppState,
    tx: &mut Tx,
    q_text: Option<&str>,
    workspace: Option<&str>,
    status: Option<&str>,
    page: i64,
    page_size: i64,
) -> ApiResult<(Vec<Value>, i64)> {
    let mut clauses = vec!["o.deleted_at IS NULL".to_owned()];
    let mut binds: Vec<String> = Vec::new();
    let mut bidx: Option<Vec<u8>> = None;
    if status != Some("removed") {
        clauses.push("u.removed_at IS NULL".to_owned());
    }
    if let Some(w) = workspace {
        binds.push(w.to_owned());
        clauses.push(format!("u.org_id = ${}::uuid", binds.len()));
    }
    if let Some(s) = status {
        binds.push(s.to_owned());
        clauses.push(format!("u.status = ${}", binds.len()));
    }
    let mut bidx_slot: Option<usize> = None;
    if let Some(text) = q_text {
        binds.push(format!("%{text}%"));
        let like = binds.len();
        bidx = Some(
            state
                .cryptor
                .blind_index(&text.trim().to_lowercase())
                .to_vec(),
        );
        bidx_slot = Some(like + 1);
        clauses.push(format!(
            "(u.username ILIKE ${like} OR u.email ILIKE ${like} OR u.email_bidx = ${})",
            like + 1
        ));
    }
    let where_sql = format!(" WHERE {}", clauses.join(" AND "));
    fn bind_all<'q>(
        mut query: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
        binds: &[String],
        bidx: &Option<Vec<u8>>,
        slot: Option<usize>,
    ) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
        for (i, b) in binds.iter().enumerate() {
            query = query.bind(b.clone());
            if slot == Some(i + 2) {
                query = query.bind(bidx.clone());
            }
        }
        query
    }
    let count_sql = format!(
        "SELECT count(*)::bigint AS v FROM users u JOIN orgs o ON o.id = u.org_id{where_sql}"
    );
    let total = n(
        &bind_all(sqlx::query(&count_sql), &binds, &bidx, bidx_slot)
            .fetch_one(tx.conn())
            .await?,
        "v",
    );
    let sql = format!(
        "SELECT u.id::text AS id, u.org_id::text AS org_id, u.username::text AS username, u.email::text AS email, u.email_enc, u.display_name, u.display_name_enc, u.status, {} AS created_at, u.email_verified, \
                o.name AS org_name, o.plan, COALESCE(array_agg(r.name) FILTER (WHERE r.name IS NOT NULL), '{{}}') AS roles \
           FROM users u JOIN orgs o ON o.id = u.org_id LEFT JOIN user_roles ur ON ur.user_id = u.id AND ur.org_id = u.org_id LEFT JOIN roles r ON r.id = ur.role_id{where_sql} \
          GROUP BY u.id, u.org_id, u.username, u.email, u.email_enc, u.display_name, u.display_name_enc, u.status, u.created_at, u.email_verified, o.name, o.plan \
          ORDER BY u.created_at DESC LIMIT {page_size} OFFSET {}",
        crate::dbx::isoformat("u.created_at"),
        (page - 1) * page_size
    );
    let rows = bind_all(sqlx::query(&sql), &binds, &bidx, bidx_slot)
        .fetch_all(tx.conn())
        .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let org: String = row.try_get("org_id")?;
        let mut email: Option<String> = row.try_get("email")?;
        let mut display: Option<String> = row.try_get("display_name")?;
        if email.as_deref().is_none_or(str::is_empty)
            && let Some(enc) = row.try_get::<Option<Vec<u8>>, _>("email_enc")?
        {
            email = state
                .cryptor
                .decrypt(tx, &org, Some(&enc))
                .await
                .ok()
                .flatten();
        }
        if display.as_deref().is_none_or(str::is_empty)
            && let Some(enc) = row.try_get::<Option<Vec<u8>>, _>("display_name_enc")?
        {
            display = state
                .cryptor
                .decrypt(tx, &org, Some(&enc))
                .await
                .ok()
                .flatten();
        }
        let username: String = row.try_get("username")?;
        items.push(json!({
            "id": row.try_get::<String, _>("id")?, "workspaceId": org, "workspaceName": row.try_get::<Option<String>, _>("org_name")?, "username": username,
            "displayName": display.filter(|d| !d.is_empty()).unwrap_or_else(|| username.clone()), "email": email,
            "roles": row.try_get::<Option<Vec<String>>, _>("roles")?.unwrap_or_default(), "status": row.try_get::<Option<String>, _>("status")?,
            "emailVerified": row.try_get::<Option<bool>, _>("email_verified")?.unwrap_or(false), "plan": row.try_get::<Option<String>, _>("plan")?,
            "createdAt": row.try_get::<String, _>("created_at")?,
        }));
    }
    Ok((items, total))
}

pub async fn list_workspaces(
    conn: &mut PgConnection,
    q_text: Option<&str>,
    page: i64,
    page_size: i64,
) -> ApiResult<(Vec<Value>, i64)> {
    let (where_sql, like) = match q_text {
        Some(t) => (
            " WHERE o.deleted_at IS NULL AND (o.name ILIKE $1 OR o.slug::text ILIKE $1)",
            Some(format!("%{t}%")),
        ),
        None => (" WHERE o.deleted_at IS NULL", None),
    };
    let count_sql = format!("SELECT count(*)::bigint AS v FROM orgs o{where_sql}");
    let mut count = sqlx::query(&count_sql);
    if let Some(l) = &like {
        count = count.bind(l);
    }
    let total = n(&count.fetch_one(&mut *conn).await?, "v");
    let sql = format!(
        "SELECT o.id::text AS id, o.name, o.slug::text AS slug, o.plan, {} AS created_at, o.created_by::text AS created_by, o.owner_user_id::text AS owner_user_id, \
                count(DISTINCT u.id) FILTER (WHERE u.removed_at IS NULL)::bigint AS members, count(DISTINCT u.id) FILTER (WHERE u.removed_at IS NULL AND u.status = 'active')::bigint AS active_members \
           FROM orgs o LEFT JOIN users u ON u.org_id = o.id{where_sql} GROUP BY o.id, o.name, o.slug, o.plan, o.created_at, o.created_by, o.owner_user_id ORDER BY o.created_at DESC LIMIT {page_size} OFFSET {}",
        crate::dbx::isoformat("o.created_at"),
        (page - 1) * page_size
    );
    let mut query = sqlx::query(&sql);
    if let Some(l) = &like {
        query = query.bind(l);
    }
    let rows = query.fetch_all(&mut *conn).await?;
    let items = rows
        .iter()
        .map(|row| {
            let owner: Option<String> = row.try_get::<Option<String>, _>("owner_user_id").ok().flatten().or_else(|| row.try_get::<Option<String>, _>("created_by").ok().flatten());
            json!({
                "id": row.try_get::<String, _>("id").unwrap_or_default(), "name": row.try_get::<String, _>("name").unwrap_or_default(), "slug": row.try_get::<Option<String>, _>("slug").ok().flatten(),
                "plan": row.try_get::<Option<String>, _>("plan").ok().flatten(), "members": n(row, "members"), "activeMembers": n(row, "active_members"), "ownerId": owner,
                "createdAt": row.try_get::<String, _>("created_at").unwrap_or_default(),
            })
        })
        .collect();
    Ok((items, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_number_their_binds_from_four() {
        let f = Filter::default()
            .source(Some("website"))
            .workspace(Some("11111111-1111-1111-1111-111111111111"), "org_id");
        assert_eq!(f.sql, " AND source = $4 AND org_id = $5::uuid");
        assert_eq!(
            f.binds,
            vec![
                "web".to_owned(),
                "11111111-1111-1111-1111-111111111111".to_owned()
            ]
        );
        assert_eq!(Filter::default().source(Some("android")).sql, "");
    }

    #[test]
    fn platform_normalisation() {
        assert_eq!(normalize_platform(" Website "), "web");
        assert_eq!(normalize_platform("Desktop"), "desktop");
        assert_eq!(normalize_platform("Android"), "android");
    }

    #[test]
    fn minutes_round_to_one_decimal() {
        assert_eq!(minutes(90_000.0), 1.5);
        assert_eq!(minutes(0.0), 0.0);
    }
}
