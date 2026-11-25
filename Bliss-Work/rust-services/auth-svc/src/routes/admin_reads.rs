//! The read-model half of `/admin/v1` (`app/admin/routes.py`): monitoring, overview, users, workspaces, platforms, credits, ledger, modules, geo, visitors, downloads,
//! trials, currency, social, the alert engine, integrations, settings and the CSV exports. All routes require `super_admin` (the one role holds all ten permissions).
//!
//! Contract kept from legacy: a number is measured from a source that was actually queried, or `available:false` with a reason - a missing/unmigrated/unreachable
//! telemetrydb or billingdb renders as "not deployed" through `adminsrc::AdminSources::status`, never as a zero; credits and money are never mixed; platform filters apply only to
//! session metrics (the rollups, billing and exemptions carry no platform); no GeoIP provider means no country/region/city; full IPs are never exposed; visitors and
//! downloads are explicitly un-instrumented. Every mutation and every export is written to the platform admin audit chain (`routes::admin::write_admin_audit`).
//!
//! CSV exports: formula-injection guard (a cell starting with `=`, `+`, `-` or `@` gets a leading `'`), `Content-Disposition: attachment`, `X-Total-Count` and
//! `X-Export-Truncated` (cap 5000 rows). The CSV writer is hand-rolled (Python `csv.writer` quoting: quote cells containing `,`, `"`, CR or LF; `\r\n` line ends).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use bliss_db::Tx;
use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::admin_ops;
use crate::admin_reads::{self as reads, normalize_platform};
use crate::adminsrc::{Range, Source, clamp_page, m, metric, resolve_range, unavailable};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::routes::admin::{
    actor_email, exemption_stats, list_exemptions_core, page_params, write_admin_audit,
};
use crate::routes::auth::query_pairs;
use crate::security::SuperAdmin;
use crate::state::AppState;
use crate::validate::Fields;

fn get(pairs: &[(String, String)], name: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

fn non_empty(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.is_empty())
}

fn workspace_param(v: Option<String>) -> ApiResult<Option<String>> {
    match non_empty(v) {
        None => Ok(None),
        Some(w) => uuid::Uuid::parse_str(&w)
            .map(|u| Some(u.hyphenated().to_string()))
            .map_err(|_| ApiErr::bad_request("workspace must be a UUID")),
    }
}

fn platform_param(v: Option<String>) -> ApiResult<Option<String>> {
    match non_empty(v) {
        None => Ok(None),
        Some(p) => {
            let n = normalize_platform(&p);
            if ["web", "desktop", "android"].contains(&n.as_str()) {
                Ok(Some(n))
            } else {
                Err(ApiErr::bad_request("unknown platform"))
            }
        }
    }
}

fn currency_param(v: Option<String>) -> ApiResult<Option<String>> {
    match non_empty(v) {
        None => Ok(None),
        Some(c) => {
            let c = c.trim().to_uppercase();
            if c.len() == 3 && c.chars().all(|x| x.is_ascii_alphabetic()) {
                Ok(Some(c))
            } else {
                Err(ApiErr::bad_request("currency must be a 3-letter code"))
            }
        }
    }
}

async fn range_of(tx: &mut Tx, pairs: &[(String, String)]) -> ApiResult<Range> {
    resolve_range(
        tx.conn(),
        get(pairs, "from").as_deref(),
        get(pairs, "to").as_deref(),
    )
    .await
}

async fn finish(tx: Option<sqlx::Transaction<'static, sqlx::Postgres>>) {
    if let Some(t) = tx {
        let _ = t.commit().await;
    }
}

// ── monitoring ───────────────────────────────────────────────────────────────

pub async fn monitoring_overview(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> Json<Value> {
    Json(admin_ops::overview(&state).await)
}

pub async fn monitoring_services(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> Json<Value> {
    Json(admin_ops::service_table(&state).await)
}

pub async fn monitoring_timeseries(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let range = get(&pairs, "range").unwrap_or_else(|| "1h".to_owned());
    if !["15m", "1h", "6h", "24h"].contains(&range.as_str()) {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "string_pattern_mismatch",
            &["query", "range"],
            "String should match pattern '^(15m|1h|6h|24h)$'",
        )]));
    }
    Ok(Json(admin_ops::timeseries(&state, &range).await))
}

pub async fn monitoring_alerts(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> Json<Value> {
    Json(admin_ops::monitoring_alerts(&state).await)
}

pub async fn monitoring_links(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> Json<Value> {
    Json(json!({"grafanaUrl": state.settings.grafana_public_url}))
}

// ── overview ─────────────────────────────────────────────────────────────────

#[allow(clippy::too_many_lines)]
pub async fn overview(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let platform = platform_param(get(&pairs, "platform"))?;
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let currency = currency_param(get(&pairs, "currency"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    let avail = state.admin.snapshot().await;
    let mut notes: Vec<String> = Vec::new();
    let platform_filtered = platform.is_some();
    let accounts = reads::account_summary(tx.conn(), &rng, workspace.as_deref()).await?;
    let ex_stats = exemption_stats(&mut tx).await?;
    let open_alerts: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM admin_alerts WHERE status <> 'resolved'")
            .fetch_one(tx.conn())
            .await?;
    let generated_at: String = sqlx::query_scalar(&format!(
        "SELECT {} FROM (SELECT now() AS t) c",
        dbx::isoformat("c.t")
    ))
    .fetch_one(tx.conn())
    .await?;
    tx.commit().await?;

    let mut telemetry_data: Option<Value> = None;
    let mut modules: Option<Value> = None;
    if avail["telemetry"]["available"] == json!(true)
        && platform.as_deref() != Some("android")
        && let Some(mut t) = state.admin.read_tx(Source::Telemetry).await?
    {
        let conn = &mut *t;
        let mut active =
            reads::active_summary(conn, &rng, workspace.as_deref(), platform.as_deref()).await?;
        let daily = if platform.is_none() {
            reads::daily_activity(conn, &rng, workspace.as_deref()).await?
        } else {
            Vec::new()
        };
        let mut platforms = reads::platform_breakdown(conn, &rng, workspace.as_deref()).await?;
        if let Some(p) = &platform {
            platforms.retain(|row| row["key"] == json!(p) || row["key"] == json!("android"));
        } else {
            modules = Some(reads::module_usage(conn, &rng, workspace.as_deref(), 8).await?);
        }
        let new_ids: Vec<String> = accounts["newUserIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let active_new = reads::active_user_ids(
            conn,
            &rng,
            &new_ids,
            workspace.as_deref(),
            platform.as_deref(),
        )
        .await?;
        let identities: std::collections::HashSet<String> = active_new
            .iter()
            .filter_map(|u| {
                accounts["newUserIdentityByMembership"][u]
                    .as_str()
                    .map(str::to_owned)
            })
            .collect();
        if let Value::Object(o) = &mut active {
            o.insert("daily".into(), json!(daily));
            o.insert("platforms".into(), json!(platforms));
            o.insert("newActiveUsers".into(), json!(identities.len()));
        }
        telemetry_data = Some(active);
        finish(Some(t)).await;
    }
    let (mut billing_data, mut revenue, mut trials): (Option<Value>, Option<Value>, Option<Value>) =
        (None, None, None);
    if avail["billing"]["available"] == json!(true)
        && let Some(mut b) = state.admin.read_tx(Source::Billing).await?
    {
        let conn = &mut *b;
        billing_data = Some(reads::credit_summary(conn, &rng, workspace.as_deref()).await?);
        revenue = Some(
            reads::revenue_summary(conn, &rng, workspace.as_deref(), currency.as_deref()).await?,
        );
        trials = Some(reads::trial_summary(conn, &rng, workspace.as_deref()).await?);
        finish(Some(b)).await;
    }
    let billing_reason =
        "billingdb is not deployed/configured; credit, revenue and trial metrics are unavailable.";
    let telemetry_reason = "telemetrydb is not available; activity metrics are unavailable.";
    let platform_reason = "Platform cannot be attributed to a registered account; use Platform Analytics for platform-scoped activity.";
    let i = |v: &Value, k: &str| v[k].as_i64().unwrap_or(0);
    let total_users = if platform_filtered {
        unavailable(platform_reason, true, None)
    } else {
        metric(
            Some(i(&accounts, "totalUsers") as f64),
            Some(i(&accounts, "usersAtRangeStart") as f64),
            true,
            None,
            true,
            None,
        )
    };
    let total_ws = if platform_filtered {
        unavailable(platform_reason, true, None)
    } else {
        metric(
            Some(i(&accounts, "totalWorkspaces") as f64),
            Some(i(&accounts, "workspacesAtRangeStart") as f64),
            true,
            None,
            true,
            None,
        )
    };
    let (dau, mau) = match &telemetry_data {
        Some(t) if t["available"] == json!(true) => (
            m(i(t, "dau"), Some(i(t, "prevDau"))),
            m(i(t, "mau"), Some(i(t, "prevMau"))),
        ),
        _ => {
            let reason = if platform.as_deref() == Some("android") {
                "Android app sessions are not instrumented."
            } else {
                telemetry_reason
            };
            (
                unavailable(reason, false, None),
                unavailable(reason, false, None),
            )
        }
    };
    let credit_platform_reason = "Credit purchases and ledger debits do not record platform; platform-filtered totals would be misleading.";
    let (purchased, consumed, outstanding) = match (&billing_data, &platform) {
        (Some(b), None) => (
            m(i(b, "purchasedCredits"), Some(i(b, "prevPurchasedCredits"))),
            m(i(b, "consumedCredits"), Some(i(b, "prevConsumedCredits"))),
            metric(
                Some(i(b, "outstandingCredits") as f64),
                None,
                true,
                None,
                true,
                None,
            ),
        ),
        (Some(_), Some(_)) => (
            unavailable(credit_platform_reason, false, None),
            unavailable(credit_platform_reason, false, None),
            unavailable(credit_platform_reason, true, None),
        ),
        _ => (
            unavailable(billing_reason, false, None),
            unavailable(billing_reason, false, None),
            unavailable(billing_reason, true, None),
        ),
    };
    let revenue_metric = if platform.is_some() {
        unavailable(
            "Purchases do not record platform; platform-filtered revenue cannot be attributed.",
            false,
            None,
        )
    } else if let Some(rv) = revenue
        .as_ref()
        .filter(|r| r["canTotal"] == json!(true) && !r["totalAmountCents"].is_null())
    {
        let cur = rv["totalCurrency"].clone();
        let previous = cur
            .as_str()
            .and_then(|c| rv["previousByCurrency"][c].as_i64());
        let mut mm = metric(
            rv["totalAmountCents"].as_i64().map(|v| v as f64),
            previous.map(|v| v as f64),
            true,
            None,
            false,
            if cur.is_null() { None } else { Some("cents") },
        );
        mm["currency"] = cur;
        mm
    } else if let Some(rv) = &revenue {
        let mut mm = unavailable(
            rv["reasonIfNotTotalled"].as_str().unwrap_or("None"),
            false,
            None,
        );
        mm["currencies"] = rv["byCurrency"].clone();
        mm
    } else {
        unavailable(billing_reason, false, None)
    };
    let trial_metric = match (&trials, &platform) {
        (Some(t), None) => m(i(t, "activeTrials"), None),
        (_, Some(_)) => unavailable(
            "Trial records do not include platform attribution.",
            false,
            None,
        ),
        _ => unavailable(billing_reason, false, None),
    };
    let exemption_metric = if platform.is_none() {
        m(i(&ex_stats, "active"), None)
    } else {
        unavailable(
            "Exemptions are not associated with a platform.",
            false,
            None,
        )
    };
    if avail["telemetry"]["available"] == json!(true) && telemetry_data.is_none() {
        notes.push(telemetry_reason.to_owned());
    }
    if avail["billing"]["available"] != json!(true) {
        notes.push(billing_reason.to_owned());
    }
    if platform.as_deref() == Some("android") {
        notes.push("Android app telemetry is not instrumented yet.".to_owned());
    }
    if platform.is_some() {
        notes.push("The platform filter applies only to session metrics. Activity rollups, module usage, billing, trials and exemptions do not store platform attribution.".to_owned());
    }
    notes.push("Platform is derived from telemetry session source (web|desktop) and a coarse, non-identifying device label; it is not a registration attribute.".to_owned());
    notes.push("Registered-user totals deduplicate shared identities. Activity is counted from workspace membership IDs because telemetry does not store the cross-workspace identity key.".to_owned());
    let metrics = json!({
        "totalUsers": total_users, "dau": dau, "mau": mau, "totalWorkspaces": total_ws, "creditsPurchased": purchased, "creditsConsumed": consumed, "creditsOutstanding": outstanding,
        "totalRevenue": revenue_metric, "activeTrials": trial_metric, "activeExemptions": exemption_metric,
        "websiteVisitors": unavailable("No consent-gated first-party visitor beacon is deployed for the public website.", false, None),
        "appDownloads": unavailable("No signed-installer download endpoint emits attempt/success events yet.", false, None),
    });
    let tel_ok = avail["telemetry"]["available"] == json!(true);
    let activity_reason = if platform.as_deref() == Some("android") {
        json!("Android app sessions are not instrumented.")
    } else if platform.is_some() {
        json!("Daily activity rollups do not retain platform source.")
    } else if !tel_ok {
        json!(telemetry_reason)
    } else {
        Value::Null
    };
    let modules_reason = if platform.as_deref() == Some("android") {
        json!("Android app sessions are not instrumented.")
    } else if platform.is_some() {
        json!("Module rollups do not retain platform source.")
    } else if !tel_ok {
        json!(telemetry_reason)
    } else {
        Value::Null
    };
    let platforms_out = telemetry_data.as_ref().map(|t| t["platforms"].clone()).unwrap_or_else(|| {
        json!([
            {"platform": "Website", "key": "web", "users": null, "sessions": null, "available": false, "reason": telemetry_reason},
            {"platform": "Desktop application", "key": "desktop", "users": null, "sessions": null, "available": false, "reason": telemetry_reason},
            {"platform": "Android application", "key": "android", "users": null, "sessions": null, "available": false, "reason": "Android sessions are not instrumented."},
        ])
    });
    let top_modules: Vec<Value> = modules
        .as_ref()
        .and_then(|m| m["surfaces"].as_array())
        .map(|s| s.iter().take(8).cloned().collect())
        .unwrap_or_default();
    Ok(Json(json!({
        "generatedAt": generated_at, "range": rng.as_json(), "filters": {"platform": platform, "workspace": workspace, "currency": currency}, "metrics": metrics,
        "newUsers": if platform.is_none() { m(i(&accounts, "newUsers"), Some(i(&accounts, "prevNewUsers"))) } else { unavailable("Account registrations do not include platform attribution.", false, None) },
        "newWorkspaces": if platform.is_none() { m(i(&accounts, "newWorkspaces"), None) } else { unavailable("Workspace registrations do not include platform attribution.", false, None) },
        "newActiveUsers": telemetry_data.as_ref().map_or_else(|| unavailable(telemetry_reason, false, None), |t| m(i(t, "newActiveUsers"), None)),
        "timeseries": {
            "users": accounts["userSeries"], "workspaces": accounts["workspaceSeries"], "activity": telemetry_data.as_ref().map_or(json!([]), |t| t["daily"].clone()),
            "purchasedCredits": billing_data.as_ref().map_or(json!([]), |b| b["dailyPurchased"].clone()), "consumedCredits": billing_data.as_ref().map_or(json!([]), |b| b["dailyConsumed"].clone()),
        },
        "activityUnavailableReason": activity_reason, "topModulesUnavailableReason": modules_reason, "platforms": platforms_out, "topModules": top_modules,
        "exemptions": ex_stats, "alerts": {"open": open_alerts}, "availability": avail, "notes": notes,
    })))
}

// ── users / workspaces ───────────────────────────────────────────────────────

pub async fn users(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let mut errors = Vec::new();
    let (page, page_size) = page_params(&pairs, 25, &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let status = non_empty(get(&pairs, "status"));
    if status
        .as_deref()
        .is_some_and(|s| !["active", "suspended", "removed"].contains(&s))
    {
        return Err(ApiErr::bad_request("unknown user status"));
    }
    let (page, page_size) = clamp_page(page, page_size);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    let (mut items, total) = reads::list_users(
        &state,
        &mut tx,
        non_empty(get(&pairs, "q")).as_deref(),
        workspace.as_deref(),
        status.as_deref(),
        page,
        page_size,
    )
    .await?;
    tx.commit().await?;
    let mut activity = Map::new();
    if !items.is_empty()
        && let Some(mut t) = state.admin.read_tx(Source::Telemetry).await?
    {
        let ids: Vec<String> = items
            .iter()
            .filter_map(|i| i["id"].as_str().map(str::to_owned))
            .collect();
        activity = reads::user_activity_map(&mut t, &rng, &ids).await?;
        finish(Some(t)).await;
    }
    for item in &mut items {
        let a = item["id"]
            .as_str()
            .and_then(|id| activity.get(id))
            .cloned()
            .unwrap_or(Value::Null);
        item["activity"] = a;
    }
    Ok(Json(
        json!({"items": items, "total": total, "page": page, "pageSize": page_size, "range": rng.as_json(), "searchScope": "username, email; display names are encrypted at rest and are not searched server-side"}),
    ))
}

pub async fn workspaces(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let mut errors = Vec::new();
    let (page, page_size) = page_params(&pairs, 25, &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let (page, page_size) = clamp_page(page, page_size);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    let (mut items, total) = reads::list_workspaces(
        tx.conn(),
        non_empty(get(&pairs, "q")).as_deref(),
        page,
        page_size,
    )
    .await?;
    tx.commit().await?;
    let ids: Vec<String> = items
        .iter()
        .filter_map(|i| i["id"].as_str().map(str::to_owned))
        .collect();
    let (mut activity, mut platforms) = (Map::new(), Map::new());
    if !ids.is_empty()
        && let Some(mut t) = state.admin.read_tx(Source::Telemetry).await?
    {
        activity = reads::workspace_activity_map(&mut t, &rng, &ids).await?;
        platforms = reads::workspace_platform_map(&mut t, &rng, &ids).await?;
        finish(Some(t)).await;
    }
    let billing_available = state.admin.status(Source::Billing).await.available;
    let mut balances = Map::new();
    if !ids.is_empty()
        && billing_available
        && let Some(mut b) = state.admin.read_tx(Source::Billing).await?
    {
        balances = reads::workspace_billing_map(&mut b, &ids).await?;
        finish(Some(b)).await;
    }
    for item in &mut items {
        let id = item["id"].as_str().unwrap_or("").to_owned();
        item["activity"] = activity.get(&id).cloned().unwrap_or(Value::Null);
        item["platforms"] = platforms.get(&id).cloned().unwrap_or_else(|| json!({}));
        item["credits"] = if billing_available {
            json!({"available": true, "balance": balances.get(&id).and_then(|b| b["balance"].as_i64()).unwrap_or(0)})
        } else {
            json!({"available": false, "balance": null, "reason": "billingdb is not deployed"})
        };
    }
    Ok(Json(
        json!({"items": items, "total": total, "page": page, "pageSize": page_size, "range": rng.as_json(), "availability": state.admin.snapshot().await}),
    ))
}

pub async fn workspace_detail(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    Path(workspace_id): Path<String>,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace_id = workspace_param(Some(workspace_id))?.unwrap_or_default();
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    let org = sqlx::query(&format!(
        "SELECT id::text AS id, name, slug::text AS slug, plan, {} AS created_at, created_by::text AS created_by, owner_user_id::text AS owner FROM orgs WHERE id = $1::uuid AND deleted_at IS NULL",
        dbx::isoformat("created_at")
    ))
    .bind(&workspace_id)
    .fetch_optional(tx.conn())
    .await?;
    let Some(org) = org else {
        return Err(ApiErr::not_found("workspace not found"));
    };
    let (members, member_total) =
        reads::list_users(&state, &mut tx, None, Some(&workspace_id), None, 1, 200).await?;
    let (exemption_rows, _) =
        list_exemptions_core(&mut tx, None, None, Some(workspace_id.clone()), 1, 100).await?;
    tx.commit().await?;
    let mut activity = json!({});
    let mut modules = json!({"actions": [], "surfaces": []});
    if let Some(mut t) = state.admin.read_tx(Source::Telemetry).await? {
        activity = reads::workspace_activity_map(&mut t, &rng, std::slice::from_ref(&workspace_id))
            .await?
            .get(&workspace_id)
            .cloned()
            .unwrap_or_else(|| json!({}));
        modules = reads::module_usage(&mut t, &rng, Some(&workspace_id), 20).await?;
        finish(Some(t)).await;
    }
    let mut credits = json!({"available": false, "reason": "billingdb is not deployed"});
    if let Some(mut b) = state.admin.read_tx(Source::Billing).await? {
        let summary = reads::credit_summary(&mut b, &rng, Some(&workspace_id)).await?;
        let mut c = json!({"available": true});
        if let (Value::Object(o), Value::Object(s)) = (&mut c, summary) {
            o.extend(s);
        }
        credits = c;
        finish(Some(b)).await;
    }
    let owner = org
        .try_get::<Option<String>, _>("owner")?
        .or(org.try_get::<Option<String>, _>("created_by")?);
    Ok(Json(json!({
        "workspace": {"id": org.try_get::<String, _>("id")?, "name": org.try_get::<String, _>("name")?, "slug": org.try_get::<Option<String>, _>("slug")?, "plan": org.try_get::<Option<String>, _>("plan")?, "createdAt": org.try_get::<String, _>("created_at")?, "ownerId": owner},
        "members": {"items": members, "total": member_total}, "activity": activity, "modules": modules, "credits": credits, "exemptions": exemption_rows, "range": rng.as_json(),
    })))
}

// ── platforms / credits / ledger / modules / geo ─────────────────────────────

pub async fn platforms(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let platform = platform_param(get(&pairs, "platform"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    tx.commit().await?;
    let status = state.admin.status(Source::Telemetry).await;
    let reason = status.reason.clone();
    let Some(mut t) = (if status.available {
        state.admin.read_tx(Source::Telemetry).await?
    } else {
        None
    }) else {
        return Ok(Json(json!({
            "available": false, "reason": reason, "range": rng.as_json(), "platforms": [], "browsers": [], "browsersAvailable": false, "browsersReason": reason,
            "operatingSystems": {}, "operatingSystemsAvailable": false, "operatingSystemsReason": reason, "series": [], "seriesAvailable": false, "seriesReason": reason,
        })));
    };
    let conn = &mut *t;
    let mut data = reads::platform_breakdown(conn, &rng, workspace.as_deref()).await?;
    if let Some(p) = &platform {
        data.retain(|row| row["key"] == json!(p) || row["key"] == json!("android"));
    }
    let series_available = platform.is_none();
    let browsers_available = matches!(platform.as_deref(), None | Some("web"));
    let os_available = platform.is_none();
    let browsers = if browsers_available {
        reads::browser_breakdown(conn, &rng, workspace.as_deref()).await?
    } else {
        Vec::new()
    };
    let os = if os_available {
        reads::os_breakdown(conn, &rng, workspace.as_deref()).await?
    } else {
        json!({})
    };
    let series = if series_available {
        reads::daily_activity(conn, &rng, workspace.as_deref()).await?
    } else {
        Vec::new()
    };
    finish(Some(t)).await;
    Ok(Json(json!({
        "available": true, "reason": null, "range": rng.as_json(), "platforms": data, "browsers": browsers, "browsersAvailable": browsers_available,
        "browsersReason": if browsers_available { Value::Null } else { json!("Browser labels are only available for website sessions.") },
        "operatingSystems": os, "operatingSystemsAvailable": os_available, "operatingSystemsReason": if os_available { Value::Null } else { json!("The operating-system rollup is not platform-filtered.") },
        "series": series, "seriesAvailable": series_available, "seriesReason": if series_available { Value::Null } else { json!("Daily activity rollups do not retain platform source.") },
        "creditsByPlatform": {"available": false, "reason": "credit_ledger has no platform column; attributing credits or revenue to a platform would require recording platform on each usage debit. It is not guessed."},
        "downloadsByPlatform": {"available": false, "reason": "Download/install events are not instrumented."},
    })))
}

pub async fn credits(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    let ex_stats = exemption_stats(&mut tx).await?;
    tx.commit().await?;
    let status = state.admin.status(Source::Billing).await;
    let notes = json!([
        "Credits are a separate unit from money and are never summed with a currency.",
        "Ledger rows carry reference_type/reference_id but not user/module/currency; those fields are reported as not recorded rather than inferred."
    ]);
    let Some(mut b) = (if status.available {
        state.admin.read_tx(Source::Billing).await?
    } else {
        None
    }) else {
        return Ok(Json(json!({
            "available": false, "reason": status.reason.unwrap_or_else(|| "billingdb is not available".to_owned()), "range": rng.as_json(),
            "summary": {"purchasedCredits": null, "consumedCredits": null, "grantedFreeCredits": null, "outstandingCredits": null},
            "byWorkspace": [], "byReference": [], "exemptions": ex_stats, "notes": notes,
        })));
    };
    let summary = reads::credit_summary(&mut b, &rng, workspace.as_deref()).await?;
    finish(Some(b)).await;
    Ok(Json(json!({
        "available": true, "reason": null, "range": rng.as_json(), "summary": summary, "exemptions": ex_stats,
        "notes": [notes[0], notes[1], "Expired credits are not part of the current billing schema."],
    })))
}

pub async fn ledger(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let mut errors = Vec::new();
    let (page, page_size) = page_params(&pairs, 50, &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let (page, page_size) = clamp_page(page, page_size);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    tx.commit().await?;
    let status = state.admin.status(Source::Billing).await;
    let Some(mut b) = (if status.available {
        state.admin.read_tx(Source::Billing).await?
    } else {
        None
    }) else {
        return Ok(Json(
            json!({"available": false, "reason": status.reason, "items": [], "total": 0, "page": page, "pageSize": page_size, "range": rng.as_json()}),
        ));
    };
    let (items, total) =
        reads::ledger_entries(&mut b, &rng, workspace.as_deref(), page, page_size).await?;
    finish(Some(b)).await;
    Ok(Json(
        json!({"available": true, "reason": null, "items": items, "total": total, "page": page, "pageSize": page_size, "range": rng.as_json()}),
    ))
}

pub async fn modules(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let rank = get(&pairs, "rankBy").unwrap_or_else(|| "events".to_owned());
    if rank != "events" && rank != "uniqueUsers" {
        return Err(ApiErr::bad_request("rankBy must be events or uniqueUsers"));
    }
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    tx.commit().await?;
    let status = state.admin.status(Source::Telemetry).await;
    let Some(mut t) = (if status.available {
        state.admin.read_tx(Source::Telemetry).await?
    } else {
        None
    }) else {
        return Ok(Json(json!({
            "available": false, "reason": status.reason, "range": rng.as_json(), "actions": [], "surfaces": [], "rankBy": rank,
            "unavailableMetrics": [
                {"metric": "creditsConsumed", "reason": "credit_ledger is not available."}, {"metric": "exemptedUsage", "reason": "Telemetry is not available."},
                {"metric": "errorRate", "reason": "Telemetry is not available."}, {"metric": "platformUsage", "reason": "Telemetry is not available."},
            ],
        })));
    };
    let mut usage = reads::module_usage(&mut t, &rng, workspace.as_deref(), 200).await?;
    finish(Some(t)).await;
    for key in ["actions", "surfaces"] {
        if let Some(list) = usage[key].as_array_mut() {
            list.sort_by(|a, b| {
                b[&rank]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&a[&rank].as_i64().unwrap_or(0))
            });
        }
    }
    let mut out = json!({
        "available": true, "reason": null, "range": rng.as_json(), "rankBy": rank, "rankingLabel": "Rendered with the selected metric; this is not a priority score.",
        "unavailableMetrics": [
            {"metric": "creditsConsumed", "reason": "credit_ledger does not record a module/feature on each usage debit."},
            {"metric": "exemptedUsage", "reason": "Exemption consumption is counted per exemption but not joined to action/surface events."},
            {"metric": "errorRate", "reason": "No action outcome/failure field exists in activity_daily or activity_events."},
            {"metric": "platformUsage", "reason": "activity_daily rollups do not retain the telemetry session source, so module usage cannot be attributed to a platform."},
        ],
    });
    if let (Value::Object(o), Value::Object(u)) = (&mut out, usage) {
        o.extend(u);
    }
    Ok(Json(out))
}

pub async fn geo(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    let sql = format!(
        "SELECT status, {} AS last_sync_at, last_sync_error, setup_hint FROM admin_integrations WHERE provider = 'geoip'",
        dbx::isoformat("last_sync_at")
    );
    let geoip = sqlx::query(&sql).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    let mut prefixes = json!({"prefixes": []});
    if let Some(mut t) = state.admin.read_tx(Source::Telemetry).await? {
        prefixes = reads::geo_prefixes(&mut t, &rng, workspace.as_deref(), 100).await?;
        finish(Some(t)).await;
    }
    let geoip_json = match &geoip {
        Some(g) => {
            json!({"status": g.try_get::<String, _>("status")?, "lastSyncAt": g.try_get::<Option<String>, _>("last_sync_at")?, "lastSyncError": g.try_get::<Option<String>, _>("last_sync_error")?, "setupHint": g.try_get::<Option<String>, _>("setup_hint")?})
        }
        None => {
            json!({"status": "not_connected", "lastSyncAt": null, "lastSyncError": null, "setupHint": "Configure a licensed IP-to-country database."})
        }
    };
    Ok(Json(json!({
        "available": false,
        "reason": "No GeoIP provider is configured. Country/region/city analytics are unavailable; only coarse /24 (IPv4) or /48 (IPv6) network prefixes already stored in plaintext are shown.",
        "approx": true, "geoip": geoip_json, "countries": [], "cities": [], "regions": [], "prefixes": prefixes["prefixes"],
        "fullIpAccess": {"available": false, "reason": "Full IP addresses are encrypted at rest and are not exposed by this admin API. General analytics use the coarse prefix only."},
        "range": rng.as_json(),
    })))
}

pub async fn visitors(SuperAdmin(_p): SuperAdmin) -> Json<Value> {
    let na = || {
        unavailable(
            "website visitor instrumentation is not deployed",
            false,
            None,
        )
    };
    Json(json!({
        "available": false,
        "reason": "The public website does not currently emit a consent-gated first-party visitor event. Raw HTTP request counts are not substituted for unique visitors.",
        "instrumentationNeeded": ["A consent-aware page-view/session beacon on the public website.", "A first-party visitor/session table with retention and a hashed identifier.", "A registration attribution link from first visit to signup."],
        "metrics": {
            "totalVisitors": na(), "uniqueVisitors": na(), "sessions": na(), "pageViews": na(),
            "visitorToSignup": unavailable("registration attribution is not recorded", false, None), "visitorToTrial": unavailable("trial attribution is not recorded", false, None),
            "trialToPaid": unavailable("no trial-cancellation event in the billing lifecycle", false, None),
        },
        "referrers": [], "landingPages": [], "trafficSources": [], "countries": [],
    }))
}

pub async fn downloads(SuperAdmin(_p): SuperAdmin) -> Json<Value> {
    Json(json!({
        "available": false,
        "reason": "No signed-installer download endpoint emits download attempt/success events. A download is also not an installation, so neither is inferred from link clicks.",
        "instrumentationNeeded": ["Instrument each installer download route with an idempotent attempt event.", "Emit a first-launch installation event after the app's disclosed opt-in.", "Record version, OS, package type and source on the event."],
        "platforms": [
            {"platform": "Windows desktop", "downloads": null, "installations": null, "available": false},
            {"platform": "macOS desktop", "downloads": null, "installations": null, "available": false},
            {"platform": "Android", "downloads": null, "installations": null, "available": false},
        ],
        "versions": [], "sources": [],
    }))
}

pub async fn trials(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    tx.commit().await?;
    let status = state.admin.status(Source::Billing).await;
    let Some(mut b) = (if status.available {
        state.admin.read_tx(Source::Billing).await?
    } else {
        None
    }) else {
        let r = status
            .reason
            .clone()
            .unwrap_or_else(|| "billingdb unavailable".to_owned());
        return Ok(Json(json!({
            "available": false, "reason": status.reason, "range": rng.as_json(),
            "metrics": {"activeTrials": unavailable(&r, false, None), "startedTrials": unavailable(&r, false, None), "endedTrials": unavailable(&r, false, None), "endingSoon": unavailable(&r, false, None)}, "trials": [],
        })));
    };
    let s = reads::trial_summary(&mut b, &rng, workspace.as_deref()).await?;
    finish(Some(b)).await;
    let i = |k: &str| s[k].as_i64().unwrap_or(0);
    Ok(Json(json!({
        "available": true, "reason": null, "range": rng.as_json(),
        "metrics": {"activeTrials": m(i("activeTrials"), None), "startedTrials": m(i("startedTrials"), None), "endedTrials": m(i("endedTrials"), None), "endingSoon": m(i("endingSoon"), None)},
        "trials": s["trials"], "conversionAvailable": s["conversionAvailable"], "conversionReason": s["conversionReason"],
    })))
}

pub async fn currency(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let currency = currency_param(get(&pairs, "currency"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    tx.commit().await?;
    let status = state.admin.status(Source::Billing).await;
    let Some(mut b) = (if status.available {
        state.admin.read_tx(Source::Billing).await?
    } else {
        None
    }) else {
        return Ok(Json(
            json!({"available": false, "reason": status.reason, "range": rng.as_json(), "byCurrency": [], "statusCounts": {}, "providers": [], "fxRecords": []}),
        ));
    };
    let summary =
        reads::revenue_summary(&mut b, &rng, workspace.as_deref(), currency.as_deref()).await?;
    finish(Some(b)).await;
    let mut out = json!({"range": rng.as_json()});
    if let (Value::Object(o), Value::Object(s)) = (&mut out, summary) {
        o.extend(s);
    }
    Ok(Json(out))
}

pub async fn social(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> ApiResult<Json<Value>> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let sql = format!(
        "SELECT provider, status, account_label, {} AS last_sync_at, last_sync_error, setup_hint FROM admin_integrations WHERE category = 'social' ORDER BY provider",
        dbx::isoformat("last_sync_at")
    );
    let rows = sqlx::query(&sql).fetch_all(tx.conn()).await?;
    tx.commit().await?;
    let accounts = rows
        .iter()
        .map(|r| {
            Ok(json!({
                "provider": r.try_get::<String, _>("provider")?, "status": r.try_get::<String, _>("status")?, "accountLabel": r.try_get::<Option<String>, _>("account_label")?,
                "lastSyncAt": r.try_get::<Option<String>, _>("last_sync_at")?, "lastSyncError": r.try_get::<Option<String>, _>("last_sync_error")?, "setupHint": r.try_get::<Option<String>, _>("setup_hint")?, "metrics": null,
            }))
        })
        .collect::<Result<Vec<Value>, sqlx::Error>>()?;
    Ok(Json(json!({
        "available": false, "reason": "No official social-platform API credentials are connected. Follower counts, impressions, engagements and sentiment are not scraped or fabricated.",
        "methodology": null, "sampleSize": null, "confidence": null, "accounts": accounts,
        "sentiment": {"available": false, "reason": "Sentiment classification requires an authorized mention feed and a documented model.", "positive": null, "neutral": null, "negative": null},
    })))
}

// ── alerts ───────────────────────────────────────────────────────────────────

pub async fn list_alerts(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let status = non_empty(get(&pairs, "status"));
    if status
        .as_deref()
        .is_some_and(|s| !["open", "acknowledged", "resolved"].contains(&s))
    {
        return Err(ApiErr::bad_request("unknown alert status"));
    }
    let limit = match get(&pairs, "limit") {
        None => 100,
        Some(v) => match v.trim().parse::<i64>() {
            Ok(n) if (1..=500).contains(&n) => n,
            _ => {
                return Err(ApiErr::validation(vec![FieldIssue::new(
                    "int_parsing",
                    &["query", "limit"],
                    "Input should be a valid integer, unable to parse string as an integer",
                )]));
            }
        },
    };
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let items = admin_ops::list_alerts(tx.conn(), status.as_deref(), limit).await?;
    let settings = admin_ops::get_settings(tx.conn()).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"count": items.len(), "items": items, "settings": settings}),
    ))
}

pub async fn scan_alerts(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let mut tele = state.admin.read_tx(Source::Telemetry).await?;
    let mut bill = state.admin.read_tx(Source::Billing).await?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let settings = admin_ops::get_settings(tx.conn()).await?;
    let result = admin_ops::scan_all(
        tx.conn(),
        &settings,
        tele.as_deref_mut(),
        bill.as_deref_mut(),
        workspace.as_deref(),
    )
    .await?;
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "alerts.scan",
        Some("alerts"),
        None,
        "success",
        &result,
    )
    .await?;
    let items = admin_ops::list_alerts(tx.conn(), None, 200).await?;
    tx.commit().await?;
    finish(tele).await;
    finish(bill).await;
    Ok(Json(
        json!({"scan": result, "items": items, "settings": settings}),
    ))
}

pub async fn update_alert_settings(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let mut f = Fields::parse(&body)?;
    let mut values: Map<String, Value> = Map::new();
    match f.raw("values").cloned() {
        None => f.push(FieldIssue::body_missing("values")),
        Some(Value::Object(o)) if (1..=30).contains(&o.len()) => {
            for (k, v) in o {
                match v.as_f64() {
                    Some(_) if v.is_number() => {
                        values.insert(k, v);
                    }
                    _ => f.push(FieldIssue::at(
                        "float_parsing",
                        vec!["body".into(), "values".into(), k.into()],
                        "Input should be a valid number",
                    )),
                }
            }
        }
        Some(Value::Object(o)) if o.is_empty() => f.push(FieldIssue::new(
            "too_short",
            &["body", "values"],
            "Dictionary should have at least 1 item after validation, not 0",
        )),
        Some(Value::Object(_)) => f.push(FieldIssue::new(
            "too_long",
            &["body", "values"],
            "Dictionary should have at most 30 items after validation",
        )),
        Some(_) => f.push(FieldIssue::new(
            "dict_type",
            &["body", "values"],
            "Input should be a valid dictionary",
        )),
    }
    f.finish()?;
    let mut unknown: Vec<&String> = values
        .keys()
        .filter(|k| !admin_ops::DEFAULT_SETTINGS.iter().any(|(d, _)| d == k))
        .collect();
    if !unknown.is_empty() {
        unknown.sort();
        return Err(ApiErr::bad_request(format!(
            "unknown alert setting(s): [{}]",
            unknown
                .iter()
                .map(|k| format!("'{k}'"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    for (k, v) in &values {
        if v.as_f64().unwrap_or(0.0) < 0.0 {
            return Err(ApiErr::bad_request(format!("{k} cannot be negative")));
        }
    }
    let mut tx = dbx::begin_bypass(&state.db).await?;
    for (k, v) in &values {
        sqlx::query(
            "INSERT INTO admin_alert_settings (key, value, updated_by, updated_at) VALUES ($1, CAST($2 AS jsonb), $3, now()) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_by = EXCLUDED.updated_by, updated_at = now()",
        )
        .bind(k)
        .bind(crate::pyjson::dumps_default(v))
        .bind(&p.user_id)
        .execute(tx.conn())
        .await?;
    }
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "alerts.settings_updated",
        Some("alert_settings"),
        None,
        "success",
        &json!({"values": values}),
    )
    .await?;
    let settings = admin_ops::get_settings(tx.conn()).await?;
    tx.commit().await?;
    Ok(Json(json!({"settings": settings})))
}

fn note_of(body: &Bytes) -> ApiResult<Option<String>> {
    let Some(object) = crate::validate::parse_optional(body)? else {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["body"],
            "Field required",
        )]));
    };
    let mut f = Fields::from_object(object);
    let note = f.str_opt("note", 0, 2000);
    f.finish()?;
    Ok(note)
}

pub async fn acknowledge_alert(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    Path(alert_id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let note = note_of(&body)?;
    let email = actor_email(&state, &p);
    dbx::parse_uuid(&alert_id)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    if !admin_ops::acknowledge(tx.conn(), &alert_id, &email).await? {
        return Err(ApiErr::not_found("open alert not found"));
    }
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &email,
        "alert.acknowledged",
        Some("alert"),
        Some(&alert_id),
        "success",
        &json!({"note": note}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

pub async fn resolve_alert(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    Path(alert_id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let note = note_of(&body)?;
    let email = actor_email(&state, &p);
    dbx::parse_uuid(&alert_id)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    if !admin_ops::resolve(tx.conn(), &alert_id, &email).await? {
        return Err(ApiErr::not_found("alert not found or already resolved"));
    }
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &email,
        "alert.resolved",
        Some("alert"),
        Some(&alert_id),
        "success",
        &json!({"note": note}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

// ── integrations / settings ──────────────────────────────────────────────────

pub async fn integrations(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> ApiResult<Json<Value>> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let sql = format!(
        "SELECT provider, category, status, account_label, {} AS last_sync_at, last_sync_error, setup_hint, {} AS updated_at FROM admin_integrations ORDER BY category, provider",
        dbx::isoformat("last_sync_at"),
        dbx::isoformat("updated_at")
    );
    let rows = sqlx::query(&sql).fetch_all(tx.conn()).await?;
    tx.commit().await?;
    let items = rows
        .iter()
        .map(|r| {
            Ok(json!({
                "provider": r.try_get::<String, _>("provider")?, "category": r.try_get::<String, _>("category")?, "status": r.try_get::<String, _>("status")?,
                "accountLabel": r.try_get::<Option<String>, _>("account_label")?, "lastSyncAt": r.try_get::<Option<String>, _>("last_sync_at")?,
                "lastSyncError": r.try_get::<Option<String>, _>("last_sync_error")?, "setupHint": r.try_get::<Option<String>, _>("setup_hint")?, "updatedAt": r.try_get::<String, _>("updated_at")?,
            }))
        })
        .collect::<Result<Vec<Value>, sqlx::Error>>()?;
    Ok(Json(
        json!({"items": items, "note": "Connection state is operator-recorded. No provider metrics are fetched until official credentials and permissions are configured."}),
    ))
}

pub async fn update_integration(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    Path(provider): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let mut f = Fields::parse(&body)?;
    let status = match f.raw("status").cloned() {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if ["not_connected", "connected", "error"].contains(&s.as_str()) => {
            Some(s)
        }
        Some(_) => {
            f.push(FieldIssue::new(
                "literal_error",
                &["body", "status"],
                "Input should be 'not_connected', 'connected' or 'error'",
            ));
            None
        }
    };
    let label = f.str_opt("accountLabel", 0, 200);
    let error = f.str_opt("lastSyncError", 0, 2000);
    let hint = f.str_opt("setupHint", 0, 2000);
    f.finish()?;
    let mut fields: Vec<String> = Vec::new();
    let mut binds: Vec<String> = vec![provider.clone()];
    let mut meta = Map::new();
    if let Some(s) = &status {
        binds.push(s.clone());
        fields.push(format!("status = ${}", binds.len()));
        if s == "connected" {
            fields.push("last_sync_at = now()".to_owned());
            fields.push("last_sync_error = NULL".to_owned());
        }
        meta.insert("status".into(), json!(s));
    }
    for (value, column, key) in [
        (&label, "account_label", "accountLabel"),
        (&error, "last_sync_error", "lastSyncError"),
        (&hint, "setup_hint", "setupHint"),
    ] {
        if let Some(v) = value {
            binds.push(v.clone());
            fields.push(format!("{column} = ${}", binds.len()));
            meta.insert(key.into(), json!(v));
        }
    }
    if fields.is_empty() {
        return Err(ApiErr::bad_request("no fields to update"));
    }
    fields.push("updated_at = now()".to_owned());
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let sql = format!(
        "UPDATE admin_integrations SET {} WHERE provider = $1 RETURNING provider, status",
        fields.join(", ")
    );
    let mut query = sqlx::query(&sql);
    for b in &binds {
        query = query.bind(b);
    }
    let Some(row) = query.fetch_optional(tx.conn()).await? else {
        return Err(ApiErr::not_found("integration not found"));
    };
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "integration.updated",
        Some("integration"),
        Some(&provider),
        "success",
        &Value::Object(meta),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(
        json!({"provider": row.try_get::<String, _>("provider")?, "status": row.try_get::<String, _>("status")?}),
    ))
}

pub async fn get_admin_settings(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> ApiResult<Json<Value>> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let sql = format!(
        "SELECT key, value::text AS value, updated_by, {} AS updated_at FROM admin_settings ORDER BY key",
        dbx::isoformat("updated_at")
    );
    let rows = sqlx::query(&sql).fetch_all(tx.conn()).await?;
    let alert_settings = admin_ops::get_settings(tx.conn()).await?;
    tx.commit().await?;
    let mut settings = Map::new();
    let mut updated = Vec::new();
    for r in &rows {
        let key: String = r.try_get("key")?;
        settings.insert(
            key.clone(),
            r.try_get::<Option<String>, _>("value")?
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or(Value::Null),
        );
        updated.push(json!({"key": key, "updatedBy": r.try_get::<Option<String>, _>("updated_by")?, "updatedAt": r.try_get::<String, _>("updated_at")?}));
    }
    Ok(Json(
        json!({"settings": settings, "alertSettings": alert_settings, "updated": updated}),
    ))
}

pub async fn update_admin_settings(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let mut f = Fields::parse(&body)?;
    let mut values: Map<String, Value> = Map::new();
    match f.raw("values").cloned() {
        None => f.push(FieldIssue::body_missing("values")),
        Some(Value::Object(o)) if (1..=30).contains(&o.len()) => values = o,
        Some(Value::Object(o)) if o.is_empty() => f.push(FieldIssue::new(
            "too_short",
            &["body", "values"],
            "Dictionary should have at least 1 item after validation, not 0",
        )),
        Some(Value::Object(_)) => f.push(FieldIssue::new(
            "too_long",
            &["body", "values"],
            "Dictionary should have at most 30 items after validation",
        )),
        Some(_) => f.push(FieldIssue::new(
            "dict_type",
            &["body", "values"],
            "Input should be a valid dictionary",
        )),
    }
    f.finish()?;
    let mut unknown: Vec<&String> = values
        .keys()
        .filter(|k| *k != "retention_days" && *k != "attribution_note")
        .collect();
    if !unknown.is_empty() {
        unknown.sort();
        return Err(ApiErr::bad_request(format!(
            "unknown setting(s): [{}]",
            unknown
                .iter()
                .map(|k| format!("'{k}'"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    if let Some(v) = values.get("retention_days").cloned() {
        let days = match &v {
            Value::Number(n) if n.is_i64() => n.as_i64(),
            Value::Number(n) => n.as_f64().map(|f| f.trunc() as i64),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            Value::Bool(b) => Some(i64::from(*b)),
            _ => None,
        }
        .ok_or_else(|| ApiErr::bad_request("retention_days must be an integer"))?;
        if !(30..=3650).contains(&days) {
            return Err(ApiErr::bad_request(
                "retention_days must be between 30 and 3650",
            ));
        }
        values.insert("retention_days".into(), json!(days));
    }
    if let Some(note) = values.get("attribution_note") {
        let Some(text) = note.as_str() else {
            return Err(ApiErr::bad_request("attribution_note must be a string"));
        };
        if text.chars().count() > 4000 {
            return Err(ApiErr::bad_request(
                "attribution_note must be at most 4000 characters",
            ));
        }
    }
    let mut tx = dbx::begin_bypass(&state.db).await?;
    for (k, v) in &values {
        sqlx::query(
            "INSERT INTO admin_settings (key, value, updated_by, updated_at) VALUES ($1, CAST($2 AS jsonb), $3, now()) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_by = EXCLUDED.updated_by, updated_at = now()",
        )
        .bind(k)
        .bind(crate::pyjson::dumps_default(v))
        .bind(&p.user_id)
        .execute(tx.conn())
        .await?;
    }
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "settings.updated",
        Some("admin_settings"),
        None,
        "success",
        &json!({"values": values}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

// ── CSV exports ──────────────────────────────────────────────────────────────

fn csv_safe(value: &Value) -> String {
    let text = match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if text.starts_with(['=', '+', '-', '@']) {
        format!("'{text}")
    } else {
        text
    }
}

fn csv_cell(cell: &str) -> String {
    if cell.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_owned()
    }
}

/// `_csv_response`.
pub fn csv_response(
    filename: &str,
    header: &[&str],
    rows: &[Vec<Value>],
    total: Option<i64>,
) -> Response {
    let mut body = String::new();
    body.push_str(
        &header
            .iter()
            .map(|h| csv_cell(h))
            .collect::<Vec<_>>()
            .join(","),
    );
    body.push_str("\r\n");
    for row in rows {
        body.push_str(
            &row.iter()
                .map(|v| csv_cell(&csv_safe(v)))
                .collect::<Vec<_>>()
                .join(","),
        );
        body.push_str("\r\n");
    }
    let mut response = (StatusCode::OK, body).into_response();
    let h = response.headers_mut();
    h.insert(
        "content-type",
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        h.insert("content-disposition", v);
    }
    if let Some(t) = total {
        if let Ok(v) = HeaderValue::from_str(&t.to_string()) {
            h.insert("x-total-count", v);
        }
        h.insert(
            "x-export-truncated",
            HeaderValue::from_static(if t > rows.len() as i64 {
                "true"
            } else {
                "false"
            }),
        );
    }
    response
}

pub async fn export_users(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Response> {
    let pairs = query_pairs(&uri);
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let (items, total) = reads::list_users(
        &state,
        &mut tx,
        non_empty(get(&pairs, "q")).as_deref(),
        workspace.as_deref(),
        None,
        1,
        5000,
    )
    .await?;
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "export.users",
        Some("export"),
        None,
        "success",
        &json!({"rows": items.len(), "total": total, "workspace": workspace, "format": "csv"}),
    )
    .await?;
    tx.commit().await?;
    let rows: Vec<Vec<Value>> = items
        .iter()
        .map(|i| {
            vec![
                i["id"].clone(),
                i["workspaceId"].clone(),
                i["workspaceName"].clone(),
                i["username"].clone(),
                i["displayName"].clone(),
                i["email"].clone(),
                json!(
                    i["roles"]
                        .as_array()
                        .map(|r| r
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(";"))
                        .unwrap_or_default()
                ),
                i["status"].clone(),
                i["plan"].clone(),
                i["createdAt"].clone(),
            ]
        })
        .collect();
    Ok(csv_response(
        "blisswork-users.csv",
        &[
            "id",
            "workspace_id",
            "workspace_name",
            "username",
            "display_name",
            "email",
            "roles",
            "status",
            "plan",
            "created_at",
        ],
        &rows,
        Some(total),
    ))
}

pub async fn export_workspaces(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
) -> ApiResult<Response> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let (items, total) = reads::list_workspaces(tx.conn(), None, 1, 5000).await?;
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "export.workspaces",
        Some("export"),
        None,
        "success",
        &json!({"rows": items.len(), "total": total, "format": "csv"}),
    )
    .await?;
    tx.commit().await?;
    let rows: Vec<Vec<Value>> = items
        .iter()
        .map(|i| {
            vec![
                i["id"].clone(),
                i["name"].clone(),
                i["slug"].clone(),
                i["plan"].clone(),
                i["members"].clone(),
                i["activeMembers"].clone(),
                i["ownerId"].clone(),
                i["createdAt"].clone(),
            ]
        })
        .collect();
    Ok(csv_response(
        "blisswork-workspaces.csv",
        &[
            "id",
            "name",
            "slug",
            "plan",
            "members",
            "active_members",
            "owner_id",
            "created_at",
        ],
        &rows,
        Some(total),
    ))
}

pub async fn export_ledger(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Response> {
    let pairs = query_pairs(&uri);
    let status = state.admin.status(Source::Billing).await;
    if !status.available {
        return Err(ApiErr::new(
            503,
            status
                .reason
                .unwrap_or_else(|| "billingdb unavailable".to_owned()),
        ));
    }
    let workspace = workspace_param(get(&pairs, "workspace"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    tx.commit().await?;
    let Some(mut b) = state.admin.read_tx(Source::Billing).await? else {
        return Err(ApiErr::new(503, "billingdb unavailable"));
    };
    let (items, total) = reads::ledger_entries(&mut b, &rng, workspace.as_deref(), 1, 5000).await?;
    finish(Some(b)).await;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "export.credit_ledger",
        Some("export"),
        None,
        "success",
        &json!({"rows": items.len(), "total": total, "format": "csv"}),
    )
    .await?;
    tx.commit().await?;
    let rows: Vec<Vec<Value>> = items
        .iter()
        .map(|i| {
            vec![
                i["id"].clone(),
                i["workspaceId"].clone(),
                i["delta"].clone(),
                i["balanceAfter"].clone(),
                i["reason"].clone(),
                i["referenceType"].clone(),
                i["referenceId"].clone(),
                i["createdAt"].clone(),
            ]
        })
        .collect();
    Ok(csv_response(
        "blisswork-credit-ledger.csv",
        &[
            "id",
            "workspace_id",
            "delta",
            "balance_after",
            "reason",
            "reference_type",
            "reference_id",
            "created_at",
        ],
        &rows,
        Some(total),
    ))
}

pub async fn export_audit(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Response> {
    let pairs = query_pairs(&uri);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rng = range_of(&mut tx, &pairs).await?;
    let total: i64 = sqlx::query_scalar(&format!(
        "SELECT count(*)::bigint FROM admin_audit_log WHERE at >= {} AND at < {}",
        crate::adminsrc::START,
        crate::adminsrc::END
    ))
    .bind(&rng.from)
    .bind(&rng.to)
    .bind(rng.days)
    .fetch_one(tx.conn())
    .await?;
    let sql = format!(
        "SELECT id::text AS id, actor_email, action, target_type, target_id, outcome, {} AS at FROM admin_audit_log WHERE at >= {} AND at < {} ORDER BY at DESC LIMIT 5000",
        dbx::isoformat("at"),
        crate::adminsrc::START,
        crate::adminsrc::END
    );
    let rows = sqlx::query(&sql)
        .bind(&rng.from)
        .bind(&rng.to)
        .bind(rng.days)
        .fetch_all(tx.conn())
        .await?;
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &actor_email(&state, &p),
        "export.admin_audit",
        Some("export"),
        None,
        "success",
        &json!({"rows": rows.len(), "total": total, "format": "csv"}),
    )
    .await?;
    tx.commit().await?;
    let out: Vec<Vec<Value>> = rows
        .iter()
        .map(|r| {
            Ok(vec![
                json!(r.try_get::<String, _>("id")?),
                json!(r.try_get::<Option<String>, _>("actor_email")?),
                json!(r.try_get::<String, _>("action")?),
                json!(r.try_get::<Option<String>, _>("target_type")?),
                json!(r.try_get::<Option<String>, _>("target_id")?),
                json!(r.try_get::<String, _>("outcome")?),
                json!(r.try_get::<String, _>("at")?),
            ])
        })
        .collect::<Result<_, sqlx::Error>>()?;
    Ok(csv_response(
        "blisswork-admin-audit.csv",
        &[
            "id",
            "actor_email",
            "action",
            "target_type",
            "target_id",
            "outcome",
            "at",
        ],
        &out,
        Some(total),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_guard_and_quoting() {
        assert_eq!(csv_safe(&json!("=SUM(A1)")), "'=SUM(A1)");
        assert_eq!(csv_safe(&json!("+1")), "'+1");
        assert_eq!(csv_safe(&Value::Null), "");
        assert_eq!(csv_safe(&json!(5)), "5");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("he said \"x\""), "\"he said \"\"x\"\"\"");
        assert_eq!(csv_cell("plain"), "plain");
    }

    #[test]
    fn csv_response_marks_truncation() {
        let r = csv_response("f.csv", &["a"], &[vec![json!("x")]], Some(3));
        assert_eq!(r.headers()["x-export-truncated"], "true");
        assert_eq!(r.headers()["x-total-count"], "3");
        let r = csv_response("f.csv", &["a"], &[vec![json!("x")]], Some(1));
        assert_eq!(r.headers()["x-export-truncated"], "false");
    }

    #[test]
    fn parameter_validators() {
        assert_eq!(
            platform_param(Some("Website".into()))
                .expect("ok")
                .as_deref(),
            Some("web")
        );
        assert!(platform_param(Some("ios".into())).is_err());
        assert_eq!(
            currency_param(Some(" inr ".into())).expect("ok").as_deref(),
            Some("INR")
        );
        assert!(currency_param(Some("rupee".into())).is_err());
        assert!(workspace_param(Some("x".into())).is_err());
        assert_eq!(workspace_param(Some(String::new())).expect("ok"), None);
    }
}
