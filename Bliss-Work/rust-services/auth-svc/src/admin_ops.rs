//! Admin monitoring (`app/admin/monitoring.py`: Prometheus / Alertmanager reads) and the alert engine (`app/admin/alerts.py`).
//!
//! * Monitoring: every value comes from an actual query against Prometheus (`PROMETHEUS_URL`) or Alertmanager (`ALERTMANAGER_URL`), 5 s timeout (2 s connect),
//!   or is reported `available:false` with a reason; a service with no `http_requests_total` / `http_request_duration_seconds` series shows those fields as
//!   unavailable, never zero.
//! * Alerts: derived from measured conditions with a dedupe key so a scan is idempotent (a still-open condition bumps `last_seen_at`/`occurrences`; a
//!   resolved one that returns reopens the same row). Failed logins or one IP anomaly are volume signals, never labelled fraud. Checks: expiring exemptions,
//!   failed-login volume (15 min), integrations in error, failed payments (24 h), credit spike vs the 7-day baseline, day-over-day activity drop. A check whose
//!   source is unavailable is reported under `skipped`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Row};

use crate::adminsrc::metric;
use crate::error::ApiResult;
use crate::state::AppState;

const RANGES: [(&str, u64, u64); 4] = [
    ("15m", 15 * 60, 15),
    ("1h", 3600, 60),
    ("6h", 6 * 3600, 300),
    ("24h", 24 * 3600, 900),
];

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .connect_timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_default()
}

async fn prom_get(state: &AppState, path: &str, params: &[(&str, String)]) -> Option<Value> {
    let base = &state.settings.prometheus_url;
    if base.is_empty() {
        return None;
    }
    let response = match client()
        .get(format!("{base}{path}"))
        .query(params)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(path = path, error = %e, "prometheus_query_failed");
            return None;
        }
    };
    if response.status().as_u16() != 200 {
        tracing::warn!(
            path = path,
            status = response.status().as_u16(),
            "prometheus_query_bad_status"
        );
        return None;
    }
    let body: Value = response.json().await.ok()?;
    (body.get("status").and_then(Value::as_str) == Some("success"))
        .then(|| body.get("data").cloned().unwrap_or(Value::Null))
}

async fn alertmanager_get(
    state: &AppState,
    path: &str,
    params: &[(&str, String)],
) -> Option<Value> {
    let base = &state.settings.alertmanager_url;
    if base.is_empty() {
        return None;
    }
    let response = match client()
        .get(format!("{base}{path}"))
        .query(params)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(path = path, error = %e, "alertmanager_query_failed");
            return None;
        }
    };
    if response.status().as_u16() != 200 {
        tracing::warn!(
            path = path,
            status = response.status().as_u16(),
            "alertmanager_query_bad_status"
        );
        return None;
    }
    response.json().await.ok()
}

async fn instant_vector(state: &AppState, expr: &str) -> Option<Vec<Value>> {
    let data = prom_get(state, "/api/v1/query", &[("query", expr.to_owned())]).await?;
    Some(
        data.get("result")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    )
}

fn first_value(result: &Option<Vec<Value>>) -> Option<f64> {
    result
        .as_ref()?
        .first()?
        .get("value")?
        .get(1)?
        .as_str()?
        .parse()
        .ok()
}

async fn targets(state: &AppState) -> Value {
    let Some(data) = prom_get(state, "/api/v1/targets", &[("state", "any".to_owned())]).await
    else {
        return json!({"available": false, "reason": "prometheus unreachable", "jobs": []});
    };
    let mut jobs: Vec<(String, Vec<Value>)> = Vec::new();
    for t in data
        .get("activeTargets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let job = t
            .pointer("/labels/job")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let entry = json!({"instance": t.pointer("/labels/instance"), "health": t.get("health"), "lastScrape": t.get("lastScrape"), "lastError": t.get("lastError").filter(|e| e.as_str().is_some_and(|s| !s.is_empty()))});
        match jobs.iter_mut().find(|(j, _)| *j == job) {
            Some((_, list)) => list.push(entry),
            None => jobs.push((job, vec![entry])),
        }
    }
    json!({"available": true, "reason": null, "jobs": jobs.into_iter().map(|(job, targets)| json!({"job": job, "targets": targets})).collect::<Vec<_>>()})
}

async fn rate_error_latency(
    state: &AppState,
    selector: &str,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    let req = first_value(
        &instant_vector(
            state,
            &format!("sum(rate(http_requests_total{{{selector}}}[5m]))"),
        )
        .await,
    );
    let err = first_value(
        &instant_vector(
            state,
            &format!("sum(rate(http_requests_total{{{selector}, status=~\"5..\"}}[5m]))"),
        )
        .await,
    );
    let p99 = first_value(&instant_vector(state, &format!("histogram_quantile(0.99, sum(rate(http_request_duration_seconds_bucket{{{selector}}}[5m])) by (le))")).await);
    (req, err, p99)
}

fn error_pct(req: Option<f64>, err: Option<f64>) -> Option<f64> {
    match (req, err) {
        (Some(r), Some(e)) if r > 0.0 => Some((e / r * 10_000.0).round() / 100.0),
        _ => None,
    }
}

fn mv(value: Option<f64>, missing: &str, unit: &str) -> Value {
    metric(
        value,
        None,
        value.is_some(),
        if value.is_some() { None } else { Some(missing) },
        false,
        Some(unit),
    )
}

pub async fn overview(state: &AppState) -> Value {
    let t = targets(state).await;
    if t["available"] != json!(true) {
        return t;
    }
    let all: Vec<&Value> = t["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|j| j["targets"].as_array().into_iter().flatten())
        .collect();
    let healthy = all.iter().filter(|x| x["health"] == json!("up")).count();
    let (req, err, p99) = rate_error_latency(state, "job!=\"\"").await;
    let pct = error_pct(req, err);
    let cpu = first_value(
        &instant_vector(
            state,
            "sum(rate(container_cpu_usage_seconds_total{name!=\"\"}[5m]))",
        )
        .await,
    );
    let mem =
        first_value(&instant_vector(state, "sum(container_memory_usage_bytes{name!=\"\"})").await);
    json!({
        "available": true, "reason": null, "scrapeTargetsHealthy": healthy, "scrapeTargetsUnhealthy": all.len() - healthy, "scrapeTargetsTotal": all.len(),
        "requestRate": mv(req, "no instrumented services reporting", "req/s"), "errorRatePct": mv(pct, "no request metrics available", "%"),
        "p99LatencySeconds": mv(p99, "no latency histograms available", "s"), "cpuCoresUsed": mv(cpu, "cadvisor not reporting", "cores"), "memoryBytesUsed": mv(mem, "cadvisor not reporting", "bytes"),
    })
}

pub async fn service_table(state: &AppState) -> Value {
    let t = targets(state).await;
    if t["available"] != json!(true) {
        return t;
    }
    let mut rows: Vec<Value> = Vec::new();
    for job in t["jobs"].as_array().cloned().unwrap_or_default() {
        let name = job["job"].as_str().unwrap_or("unknown").to_owned();
        let targets = job["targets"].as_array().cloned().unwrap_or_default();
        let (up, down): (Vec<&Value>, Vec<&Value>) =
            targets.iter().partition(|x| x["health"] == json!("up"));
        let last_scrape = targets
            .iter()
            .filter_map(|x| x["lastScrape"].as_str())
            .max()
            .map(str::to_owned);
        let (req, err, p99) = rate_error_latency(state, &format!("job=\"{name}\"")).await;
        let pct = error_pct(req, err);
        let status = if targets.is_empty() {
            "unknown"
        } else if down.is_empty() {
            "healthy"
        } else if !up.is_empty() {
            "degraded"
        } else {
            "down"
        };
        rows.push(json!({
            "service": name, "status": status, "targetsUp": up.len(), "targetsTotal": targets.len(), "lastScrape": last_scrape,
            "lastError": down.iter().find_map(|x| x["lastError"].as_str()),
            "requestRate": mv(req, "no http_requests_total series for this job", "req/s"), "errorRatePct": mv(pct, "no http request metrics for this job", "%"),
            "p99LatencySeconds": mv(p99, "no latency histogram for this job", "s"),
        }));
    }
    rows.sort_by(|a, b| a["service"].as_str().cmp(&b["service"].as_str()));
    json!({"available": true, "reason": null, "services": rows})
}

const TIMESERIES: [(&str, &str); 6] = [
    ("requestRate", "sum(rate(http_requests_total[5m]))"),
    (
        "errorRate4xx",
        "sum(rate(http_requests_total{status=~\"4..\"}[5m]))",
    ),
    (
        "errorRate5xx",
        "sum(rate(http_requests_total{status=~\"5..\"}[5m]))",
    ),
    (
        "latencyP99Seconds",
        "histogram_quantile(0.99, sum(rate(http_request_duration_seconds_bucket[5m])) by (le))",
    ),
    (
        "cpuCoresUsed",
        "sum(rate(container_cpu_usage_seconds_total{name!=\"\"}[5m]))",
    ),
    (
        "memoryBytesUsed",
        "sum(container_memory_usage_bytes{name!=\"\"})",
    ),
];

pub async fn timeseries(state: &AppState, range_key: &str) -> Value {
    let Some((_, seconds, step)) = RANGES.iter().find(|(k, _, _)| *k == range_key).copied() else {
        return json!({"available": false, "reason": format!("unsupported range '{range_key}'"), "range": range_key, "series": {}});
    };
    let end = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let start = end - seconds as f64;
    let fetch = |expr: &'static str| async move {
        prom_get(
            state,
            "/api/v1/query_range",
            &[
                ("query", expr.to_owned()),
                ("start", start.to_string()),
                ("end", end.to_string()),
                ("step", step.to_string()),
            ],
        )
        .await
    };
    let (a, b, c, d, e, f) = tokio::join!(
        fetch(TIMESERIES[0].1),
        fetch(TIMESERIES[1].1),
        fetch(TIMESERIES[2].1),
        fetch(TIMESERIES[3].1),
        fetch(TIMESERIES[4].1),
        fetch(TIMESERIES[5].1)
    );
    let mut series = Map::new();
    for ((key, _), data) in TIMESERIES.iter().zip([a, b, c, d, e, f]) {
        let values = data
            .as_ref()
            .and_then(|d| d.get("result"))
            .and_then(Value::as_array)
            .and_then(|r| r.first())
            .and_then(|r| r.get("values"))
            .and_then(Value::as_array)
            .cloned();
        let entry = match values {
            Some(v)
                if data
                    .as_ref()
                    .and_then(|d| d.get("result"))
                    .and_then(Value::as_array)
                    .is_some_and(|r| !r.is_empty()) =>
            {
                json!({
                    "available": true, "reason": null,
                    "points": v.iter().filter_map(|p| Some(json!({"t": p.get(0)?.as_f64()? as i64, "value": p.get(1)?.as_str()?.parse::<f64>().ok()?}))).collect::<Vec<_>>(),
                })
            }
            _ => json!({"available": false, "reason": "no data for this range", "points": []}),
        };
        series.insert((*key).to_owned(), entry);
    }
    json!({"available": true, "reason": null, "range": range_key, "series": series})
}

pub async fn monitoring_alerts(state: &AppState) -> Value {
    let Some(data) =
        alertmanager_get(state, "/api/v2/alerts", &[("active", "true".to_owned())]).await
    else {
        return json!({"available": false, "reason": "alertmanager unreachable", "alerts": []});
    };
    let mut out: Vec<Value> = data
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|a| {
            let labels = |k: &str| a.pointer(&format!("/labels/{k}")).and_then(Value::as_str).filter(|s| !s.is_empty());
            let ann = |k: &str| a.pointer(&format!("/annotations/{k}")).and_then(Value::as_str).filter(|s| !s.is_empty());
            json!({
                "name": labels("alertname").unwrap_or("unknown"), "severity": labels("severity").unwrap_or("unknown"), "service": labels("job").or_else(|| labels("service")),
                "status": a.pointer("/status/state"), "startsAt": a.get("startsAt"), "summary": ann("summary").or_else(|| ann("description")),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b["startsAt"]
            .as_str()
            .unwrap_or("")
            .cmp(a["startsAt"].as_str().unwrap_or(""))
    });
    json!({"available": true, "reason": null, "alerts": out})
}

// ── alert engine ─────────────────────────────────────────────────────────────

pub const DEFAULT_SETTINGS: [(&str, f64); 6] = [
    ("credit_spike_pct", 100.0),
    ("failed_payment_count", 3.0),
    ("failed_login_count", 10.0),
    ("activity_drop_pct", 50.0),
    ("exemption_expiry_days", 7.0),
    ("download_failure_count", 10.0),
];

pub async fn get_settings(conn: &mut PgConnection) -> ApiResult<Map<String, Value>> {
    let rows = sqlx::query("SELECT key, value::text AS value FROM admin_alert_settings")
        .fetch_all(&mut *conn)
        .await?;
    let mut out: Map<String, Value> = DEFAULT_SETTINGS
        .iter()
        .map(|(k, v)| ((*k).to_owned(), json!(v)))
        .collect();
    for row in &rows {
        if let Ok(v) = row
            .try_get::<String, _>("value")
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .parse::<f64>()
        {
            out.insert(row.try_get::<String, _>("key")?, json!(v));
        }
    }
    Ok(out)
}

fn setting(settings: &Map<String, Value>, key: &str) -> f64 {
    settings.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

async fn upsert_alert(
    conn: &mut PgConnection,
    dedupe_key: &str,
    kind: &str,
    severity: &str,
    title: &str,
    detail: &str,
    meta: &Value,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO admin_alerts (id, dedupe_key, type, severity, title, detail, meta) VALUES ($1, $2, $3, $4, $5, $6, CAST($7 AS jsonb)) \
         ON CONFLICT (dedupe_key) DO UPDATE SET last_seen_at = now(), occurrences = admin_alerts.occurrences + 1, severity = EXCLUDED.severity, title = EXCLUDED.title, detail = EXCLUDED.detail, \
         meta = EXCLUDED.meta, status = CASE WHEN admin_alerts.status = 'resolved' THEN 'open' ELSE admin_alerts.status END",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(dedupe_key)
    .bind(kind)
    .bind(severity)
    .bind(title)
    .bind(detail)
    .bind(crate::pyjson::dumps_default(meta))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn scan_expiring_exemptions(conn: &mut PgConnection, days: f64) -> ApiResult<i64> {
    let sql = format!(
        "SELECT id::text AS id, scope, module_key, feature_key, {} AS expires_at, COALESCE(created_by_email, created_by::text) AS owner FROM admin_exemptions \
          WHERE revoked_at IS NULL AND expires_at IS NOT NULL AND (usage_limit IS NULL OR usage_count < usage_limit) AND expires_at > now() AND expires_at <= now() + ($1::int) * interval '1 day' \
          ORDER BY expires_at ASC LIMIT 100",
        crate::dbx::isoformat("expires_at")
    );
    let rows = sqlx::query(&sql)
        .bind((days as i32).max(1))
        .fetch_all(&mut *conn)
        .await?;
    for row in &rows {
        let (id, scope, expires): (String, String, String) = (
            row.try_get("id")?,
            row.try_get("scope")?,
            row.try_get("expires_at")?,
        );
        upsert_alert(
            conn,
            &format!("exemption_expiring:{id}"),
            "exemption_expiring",
            "warning",
            "Exemption expiring soon",
            &format!("{scope} exemption expires at {expires}."),
            &json!({"exemptionId": id, "scope": scope, "moduleKey": row.try_get::<Option<String>, _>("module_key")?, "featureKey": row.try_get::<Option<String>, _>("feature_key")?, "expiresAt": expires, "createdBy": row.try_get::<Option<String>, _>("owner")?}),
        )
        .await?;
    }
    Ok(rows.len() as i64)
}

async fn scan_failed_logins(conn: &mut PgConnection, threshold: f64) -> ApiResult<i64> {
    let count: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM audit_log WHERE action = 'auth.login_failed' AND at >= now() - interval '15 minutes'").fetch_one(&mut *conn).await?;
    if count as f64 >= threshold {
        upsert_alert(
            conn,
            "failed_logins_15m",
            "abnormal_login_activity",
            if count as f64 >= threshold * 3.0 { "critical" } else { "warning" },
            "Abnormal failed-login volume",
            &format!("{count} failed login attempts in the last 15 minutes (threshold {}). This is a volume signal, not a determination of fraud.", threshold as i64),
            &json!({"count": count, "windowMinutes": 15, "threshold": threshold}),
        )
        .await?;
        return Ok(1);
    }
    Ok(0)
}

async fn scan_integrations(conn: &mut PgConnection) -> ApiResult<i64> {
    let rows = sqlx::query("SELECT provider, last_sync_error FROM admin_integrations WHERE status = 'error' ORDER BY provider").fetch_all(&mut *conn).await?;
    for row in &rows {
        let provider: String = row.try_get("provider")?;
        let error: Option<String> = row.try_get("last_sync_error")?;
        upsert_alert(
            conn,
            &format!("integration_error:{provider}"),
            "integration_sync_failure",
            "warning",
            &format!("{provider} integration is in an error state"),
            error
                .as_deref()
                .filter(|e| !e.is_empty())
                .unwrap_or("The provider reported an error during the last sync."),
            &json!({"provider": provider}),
        )
        .await?;
    }
    Ok(rows.len() as i64)
}

/// `scan_all`: returns `{"generated", "skipped"}`.
pub async fn scan_all(
    auth: &mut PgConnection,
    settings: &Map<String, Value>,
    telemetry: Option<&mut PgConnection>,
    billing: Option<&mut PgConnection>,
    workspace: Option<&str>,
) -> ApiResult<Value> {
    let mut generated =
        scan_expiring_exemptions(auth, setting(settings, "exemption_expiry_days")).await?;
    generated += scan_failed_logins(auth, setting(settings, "failed_login_count")).await?;
    generated += scan_integrations(auth).await?;
    let mut skipped: Vec<Value> = Vec::new();
    let ws_clause = if workspace.is_some() {
        " AND org_id = $1::uuid"
    } else {
        ""
    };
    fn scalar<'a>(
        sql: &'a str,
        workspace: Option<&str>,
    ) -> sqlx::query::QueryScalar<'a, sqlx::Postgres, f64, sqlx::postgres::PgArguments> {
        let q = sqlx::query_scalar::<_, f64>(sql);
        match workspace {
            Some(w) => q.bind(w.to_owned()),
            None => q,
        }
    }
    let key = workspace.unwrap_or("all");
    match billing {
        None => {
            skipped
                .push(json!({"check": "failed_payments", "reason": "billingdb is not available"}));
            skipped.push(json!({"check": "credit_spike", "reason": "billingdb is not available"}));
        }
        Some(b) => {
            let failed = scalar(&format!("SELECT count(*)::float8 FROM credit_purchases WHERE status = 'failed' AND created_at >= now() - interval '24 hours'{ws_clause}"), workspace).fetch_one(&mut *b).await? as i64;
            let threshold = setting(settings, "failed_payment_count");
            if failed as f64 >= threshold {
                upsert_alert(
                    auth,
                    &format!("failed_payments_24h:{key}"),
                    "failed_payments",
                    "warning",
                    "Elevated failed-payment count",
                    &format!(
                        "{failed} failed purchases in the last 24 hours (threshold {}).",
                        threshold as i64
                    ),
                    &json!({"count": failed, "windowHours": 24, "threshold": threshold}),
                )
                .await?;
                generated += 1;
            }
            let last = scalar(&format!("SELECT COALESCE(SUM(-delta), 0)::float8 FROM credit_ledger WHERE delta < 0 AND created_at >= now() - interval '24 hours'{ws_clause}"), workspace).fetch_one(&mut *b).await?;
            let baseline = scalar(&format!("SELECT (COALESCE(SUM(-delta), 0) / 7.0)::float8 FROM credit_ledger WHERE delta < 0 AND created_at >= now() - interval '8 days' AND created_at < now() - interval '24 hours'{ws_clause}"), workspace)
                .fetch_one(&mut *b)
                .await?;
            let spike = setting(settings, "credit_spike_pct");
            if baseline > 0.0 && last >= baseline * (1.0 + spike / 100.0) {
                upsert_alert(
                    auth,
                    &format!("credit_spike:{key}"),
                    "unusual_credit_consumption",
                    "warning",
                    "Unusual credit consumption",
                    &format!("{} credits consumed in the last 24 hours vs a 7-day daily baseline of {:.0} (threshold +{}%).", last as i64, baseline, spike as i64),
                    &json!({"last24h": last as i64, "baselineDaily": baseline, "thresholdPct": spike}),
                )
                .await?;
                generated += 1;
            }
        }
    }
    match telemetry {
        None => skipped
            .push(json!({"check": "activity_drop", "reason": "telemetrydb is not available"})),
        Some(t) => {
            let rows = {
                let sql = format!(
                    "SELECT day::text AS day, count(DISTINCT user_id)::bigint AS users FROM activity_daily WHERE day >= current_date - 1 AND day <= current_date{ws_clause} GROUP BY day ORDER BY day"
                );
                let mut q = sqlx::query(&sql);
                if let Some(w) = workspace {
                    q = q.bind(w.to_owned());
                }
                q.fetch_all(&mut *t).await?
            };
            if rows.len() == 2 {
                let (previous, current) = (
                    rows[0].try_get::<i64, _>("users")?,
                    rows[1].try_get::<i64, _>("users")?,
                );
                let drop = setting(settings, "activity_drop_pct");
                if previous >= 10 && current as f64 <= previous as f64 * (1.0 - drop / 100.0) {
                    let pct =
                        ((previous - current) as f64 / previous as f64 * 1000.0).round() / 10.0;
                    upsert_alert(
                        auth,
                        &format!("activity_drop:{key}"),
                        "activity_drop",
                        "warning",
                        "Large drop in active users",
                        &format!(
                            "Active users fell {pct}% day over day ({previous} to {current})."
                        ),
                        &json!({"previous": previous, "current": current, "dropPct": pct}),
                    )
                    .await?;
                    generated += 1;
                }
            }
        }
    }
    Ok(json!({"generated": generated, "skipped": skipped}))
}

pub async fn list_alerts(
    conn: &mut PgConnection,
    status: Option<&str>,
    limit: i64,
) -> ApiResult<Vec<Value>> {
    let clause = if status.is_some() {
        " WHERE status = $1"
    } else {
        ""
    };
    let sql = format!(
        "SELECT id::text AS id, type, severity, title, detail, status, occurrences::bigint AS occurrences, {} AS first_seen_at, {} AS last_seen_at, acknowledged_by, {} AS acknowledged_at, resolved_by, {} AS resolved_at, meta::text AS meta \
           FROM admin_alerts{clause} ORDER BY CASE severity WHEN 'critical' THEN 0 WHEN 'warning' THEN 1 ELSE 2 END, last_seen_at DESC LIMIT {limit}",
        crate::dbx::isoformat("first_seen_at"),
        crate::dbx::isoformat("last_seen_at"),
        crate::dbx::isoformat("acknowledged_at"),
        crate::dbx::isoformat("resolved_at")
    );
    let mut q = sqlx::query(&sql);
    if let Some(s) = status {
        q = q.bind(s.to_owned());
    }
    q.fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|r| {
            Ok(json!({
                "id": r.try_get::<String, _>("id")?, "type": r.try_get::<String, _>("type")?, "severity": r.try_get::<String, _>("severity")?, "title": r.try_get::<String, _>("title")?,
                "detail": r.try_get::<Option<String>, _>("detail")?, "status": r.try_get::<String, _>("status")?, "occurrences": r.try_get::<i64, _>("occurrences")?,
                "firstSeenAt": r.try_get::<String, _>("first_seen_at")?, "lastSeenAt": r.try_get::<String, _>("last_seen_at")?, "acknowledgedBy": r.try_get::<Option<String>, _>("acknowledged_by")?,
                "acknowledgedAt": r.try_get::<Option<String>, _>("acknowledged_at")?, "resolvedBy": r.try_get::<Option<String>, _>("resolved_by")?, "resolvedAt": r.try_get::<Option<String>, _>("resolved_at")?,
                "meta": r.try_get::<Option<String>, _>("meta")?.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
            }))
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(Into::into)
}

pub async fn acknowledge(conn: &mut PgConnection, alert_id: &str, actor: &str) -> ApiResult<bool> {
    Ok(sqlx::query_scalar::<_, String>("UPDATE admin_alerts SET status = 'acknowledged', acknowledged_by = $2, acknowledged_at = now() WHERE id = $1::uuid AND status = 'open' RETURNING id::text")
        .bind(alert_id)
        .bind(actor)
        .fetch_optional(&mut *conn)
        .await?
        .is_some())
}

pub async fn resolve(conn: &mut PgConnection, alert_id: &str, actor: &str) -> ApiResult<bool> {
    Ok(sqlx::query_scalar::<_, String>("UPDATE admin_alerts SET status = 'resolved', resolved_by = $2, resolved_at = now() WHERE id = $1::uuid AND status <> 'resolved' RETURNING id::text")
        .bind(alert_id)
        .bind(actor)
        .fetch_optional(&mut *conn)
        .await?
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_percentage_needs_traffic() {
        assert_eq!(error_pct(Some(100.0), Some(2.5)), Some(2.5));
        assert_eq!(error_pct(Some(0.0), Some(1.0)), None);
        assert_eq!(error_pct(None, Some(1.0)), None);
    }

    #[test]
    fn first_value_reads_prometheus_vectors() {
        let v = Some(vec![json!({"value": [1700000000, "3.5"]})]);
        assert_eq!(first_value(&v), Some(3.5));
        assert_eq!(first_value(&Some(vec![])), None);
        assert_eq!(first_value(&None), None);
    }

    #[test]
    fn defaults_are_the_legacy_thresholds() {
        assert_eq!(DEFAULT_SETTINGS.len(), 6);
        assert!(DEFAULT_SETTINGS.contains(&("failed_login_count", 10.0)));
    }
}
