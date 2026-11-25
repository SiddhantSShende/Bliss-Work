//! Cross-site routing (`app/routing/{decision,policy,events,directory,placement}.py`).
//!
//! Org data is partitioned by site and never replicated: an organisation has one home site chosen at signup. This module holds
//! the pure decision/policy code, the `routing.events.v1` envelopes, and the SQL over `routing_directory` / `site_capacity`.
//!
//! * [`route_for`]: no entry -> RETRY; revoked -> GONE; expired -> GONE; home == local -> LOCAL; else REDIRECT.
//! * [`choose_site`]: only FRESH capacity reports count (`max_report_age`, 900 s); nearest candidate below 80% wins (`nearest` /
//!   `cascade`), else the emptiest site anywhere (`least-filled`) unless it is at its ceiling (`no-capacity`); no fresh report at all
//!   is `capacity-unknown`; a missing/zero ceiling reads as FULL.
//! * Events (topic `routing.events.v1`, key = the directory key value; NO `orgId` in the envelope): `routing.upserted`
//!   (`keyType keyValue homeSite [expiresAt]`), `routing.revoked`, `site.capacity.reported`.
//! * Invite keys are the lower-case hex of the invite token's SHA-256.
//!
//! Instants are epoch seconds (`f64`) in the pure parts; timestamps written to the directory are produced by PostgreSQL
//! (`now()` / `$n::timestamptz` of a string it rendered).
//!
//! NOT here (remaining): the routing CONSUMER (`routing/consumer.py`, `routing.events.v1` -> `apply_event`/`apply_capacity`),
//! the capacity REPORTER (`routing/reporter.py`), `routing/notify.py` (ops alerts) and `redirect.py` (the 307-style redirect helper).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::{Value, json};
use sqlx::Row;

use crate::error::ApiResult;
use crate::events::{build_event_raw, enqueue_event};

pub const TOPIC_ROUTING: &str = "routing.events.v1";
pub const TYPE_UPSERTED: &str = "routing.upserted";
pub const TYPE_REVOKED: &str = "routing.revoked";
pub const TYPE_CAPACITY: &str = "site.capacity.reported";
pub const KEY_ORG: &str = "org";
pub const KEY_INVITE: &str = "invite";

pub const WARN_PCT: f64 = 80.0;
pub const REASON_NEAREST: &str = "nearest";
pub const REASON_CASCADE: &str = "cascade";
pub const REASON_LEAST_FILLED: &str = "least-filled";
pub const REASON_NO_CAPACITY: &str = "no-capacity";
pub const REASON_UNKNOWN_CAPACITY: &str = "capacity-unknown";

/// `invite_key(token_hash)`.
pub fn invite_key(token_hash: &[u8]) -> String {
    crate::tokens::hex(token_hash)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Local,
    Redirect,
    Retry,
    Gone,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DirectoryEntry {
    pub key_type: String,
    pub key_value: String,
    pub home_site: String,
    pub expires_at: Option<f64>,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouteDecision {
    pub route: Route,
    pub home_site: Option<String>,
    pub reason: String,
}

pub fn route_for(entry: Option<&DirectoryEntry>, local_site: &str, now: f64) -> RouteDecision {
    let d = |route, home: Option<&str>, reason: &str| RouteDecision {
        route,
        home_site: home.map(str::to_owned),
        reason: reason.to_owned(),
    };
    let Some(e) = entry else {
        return d(Route::Retry, None, "not replicated to this site yet");
    };
    if e.revoked {
        return d(Route::Gone, Some(&e.home_site), "revoked");
    }
    if e.expires_at.is_some_and(|x| x <= now) {
        return d(Route::Gone, Some(&e.home_site), "expired");
    }
    if e.home_site == local_site {
        return d(Route::Local, Some(&e.home_site), "home site");
    }
    RouteDecision {
        route: Route::Redirect,
        home_site: Some(e.home_site.clone()),
        reason: format!("home site is {}", e.home_site),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SiteCapacity {
    pub site: String,
    pub used_bytes: i64,
    pub ceiling_bytes: i64,
    pub reported_at: f64,
}

impl SiteCapacity {
    pub fn pct(&self) -> f64 {
        if self.ceiling_bytes <= 0 {
            100.0
        } else {
            self.used_bytes as f64 / self.ceiling_bytes as f64 * 100.0
        }
    }
    pub fn at_ceiling(&self) -> bool {
        self.ceiling_bytes <= 0 || self.used_bytes >= self.ceiling_bytes
    }
    pub fn is_fresh(&self, now: f64, max_age: f64) -> bool {
        now - self.reported_at <= max_age
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub site: Option<String>,
    pub reason: &'static str,
    pub alerts: Vec<SiteCapacity>,
}

/// `choose_site`: pick a home site, or refuse (`site == None`).
pub fn choose_site(
    candidates: &[String],
    capacity: &[SiteCapacity],
    now: f64,
    max_report_age: f64,
    warn_pct: f64,
) -> Placement {
    let fresh: Vec<&SiteCapacity> = capacity
        .iter()
        .filter(|c| c.is_fresh(now, max_report_age))
        .collect();
    let mut alerts: Vec<SiteCapacity> = fresh
        .iter()
        .filter(|c| c.pct() >= warn_pct)
        .map(|c| (*c).clone())
        .collect();
    alerts.sort_by(|a, b| {
        b.pct()
            .partial_cmp(&a.pct())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if fresh.is_empty() {
        return Placement {
            site: None,
            reason: REASON_UNKNOWN_CAPACITY,
            alerts,
        };
    }
    for (index, site) in candidates.iter().enumerate() {
        let Some(cap) = fresh.iter().find(|c| &c.site == site) else {
            continue;
        };
        if cap.pct() >= warn_pct {
            continue;
        }
        return Placement {
            site: Some(site.clone()),
            reason: if index == 0 {
                REASON_NEAREST
            } else {
                REASON_CASCADE
            },
            alerts,
        };
    }
    let emptiest = fresh.iter().min_by(|a, b| {
        a.pct()
            .partial_cmp(&b.pct())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.site.cmp(&b.site))
    });
    match emptiest {
        Some(e) if e.at_ceiling() => Placement {
            site: None,
            reason: REASON_NO_CAPACITY,
            alerts,
        },
        Some(e) => Placement {
            site: Some(e.site.clone()),
            reason: REASON_LEAST_FILLED,
            alerts,
        },
        None => Placement {
            site: None,
            reason: REASON_UNKNOWN_CAPACITY,
            alerts,
        },
    }
}

pub fn alert_message(cap: &SiteCapacity) -> String {
    format!(
        "Site {} is at {:.1}% of its storage ceiling ({:.0} GB of {:.0} GB). New organisations are being routed to other sites.",
        cap.site,
        cap.pct(),
        cap.used_bytes as f64 / f64::from(1u32 << 30),
        cap.ceiling_bytes as f64 / f64::from(1u32 << 30)
    )
}

pub fn no_capacity_message(reason: &str, worst: Option<&SiteCapacity>) -> String {
    if reason == REASON_UNKNOWN_CAPACITY {
        return "No site is reporting storage capacity, so no organisation can be placed. Signups are being refused. Check the routing event bridge and the capacity reporters.".to_owned();
    }
    match worst {
        None => "Every site is at its storage ceiling. Signups are being refused.".to_owned(),
        Some(w) => format!(
            "Every site is at its storage ceiling \u{2014} the emptiest is {} at {:.1}%. Signups are being refused until capacity is added.",
            w.site,
            w.pct()
        ),
    }
}

/// A placement refusal (`NoCapacityError`).
#[derive(Debug)]
pub struct NoCapacity {
    pub reason: &'static str,
    pub worst: Option<SiteCapacity>,
}

// ── event envelopes (no orgId) ───────────────────────────────────────────────

pub fn routing_upserted(
    key_type: &str,
    key_value: &str,
    home_site: &str,
    expires_at_iso: Option<&str>,
) -> Value {
    let mut payload = vec![
        ("keyType", json!(key_type)),
        ("keyValue", json!(key_value)),
        ("homeSite", json!(home_site)),
    ];
    if let Some(e) = expires_at_iso {
        payload.push(("expiresAt", json!(e)));
    }
    build_event_raw(TYPE_UPSERTED, payload)
}

pub fn routing_revoked(key_value: &str, reason: &str) -> Value {
    build_event_raw(
        TYPE_REVOKED,
        vec![
            ("keyType", json!(KEY_INVITE)),
            ("keyValue", json!(key_value)),
            ("reason", json!(reason)),
        ],
    )
}

pub fn site_capacity_reported(site: &str, used_bytes: i64, ceiling_bytes: i64) -> Value {
    build_event_raw(
        TYPE_CAPACITY,
        vec![
            ("site", json!(site)),
            ("usedBytes", json!(used_bytes)),
            ("ceilingBytes", json!(ceiling_bytes)),
        ],
    )
}

// ── directory SQL ────────────────────────────────────────────────────────────

pub async fn lookup(
    tx: &mut Tx,
    key_type: &str,
    key_value: &str,
) -> ApiResult<Option<DirectoryEntry>> {
    let row = sqlx::query(
        "SELECT key_type, key_value, home_site, extract(epoch FROM expires_at)::float8 AS expires_at, (revoked_at IS NOT NULL) AS revoked \
           FROM routing_directory WHERE key_type = $1 AND key_value = $2",
    )
    .bind(key_type)
    .bind(key_value)
    .fetch_optional(tx.conn())
    .await?;
    row.map(|r| {
        Ok(DirectoryEntry {
            key_type: r.try_get("key_type")?,
            key_value: r.try_get("key_value")?,
            home_site: r.try_get("home_site")?,
            expires_at: r.try_get("expires_at")?,
            revoked: r.try_get("revoked")?,
        })
    })
    .transpose()
    .map_err(|e: sqlx::Error| e.into())
}

/// `_apply_upsert` with `occurred_at = now()`. `expires_at_iso` is a string PostgreSQL rendered (or `None`).
pub async fn upsert_local(
    tx: &mut Tx,
    key_type: &str,
    key_value: &str,
    home_site: &str,
    expires_at_iso: Option<&str>,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO routing_directory (key_type, key_value, home_site, expires_at, updated_at) VALUES ($1, $2, $3, $4::timestamptz, now()) \
         ON CONFLICT (key_type, key_value) DO UPDATE SET home_site = EXCLUDED.home_site, expires_at = EXCLUDED.expires_at, updated_at = EXCLUDED.updated_at \
         WHERE routing_directory.updated_at <= EXCLUDED.updated_at",
    )
    .bind(key_type)
    .bind(key_value)
    .bind(home_site)
    .bind(expires_at_iso)
    .execute(tx.conn())
    .await?;
    Ok(())
}

pub async fn load_capacity(tx: &mut Tx) -> ApiResult<Vec<SiteCapacity>> {
    let rows = sqlx::query("SELECT site, used_bytes, ceiling_bytes, extract(epoch FROM reported_at)::float8 AS reported_at FROM site_capacity")
        .fetch_all(tx.conn())
        .await?;
    rows.iter()
        .map(|r| {
            Ok(SiteCapacity {
                site: r.try_get("site")?,
                used_bytes: r.try_get("used_bytes")?,
                ceiling_bytes: r.try_get("ceiling_bytes")?,
                reported_at: r.try_get::<Option<f64>, _>("reported_at")?.unwrap_or(0.0),
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Into::into)
}

/// `place_org`: choose a home site, write the directory row and the `routing.upserted` event IN THE CALLER'S transaction.
pub async fn place_org(
    tx: &mut Tx,
    org_id: &str,
    local_site: &str,
    candidates: &[String],
    max_report_age_seconds: f64,
) -> ApiResult<Result<Placement, NoCapacity>> {
    let mut order: Vec<String> = candidates.to_vec();
    if !order.iter().any(|s| s == local_site) {
        order.push(local_site.to_owned());
    }
    let capacity = load_capacity(tx).await?;
    let now = crate::billing::db_now(tx).await?;
    let decision = choose_site(&order, &capacity, now, max_report_age_seconds, WARN_PCT);
    let Some(site) = decision.site.clone() else {
        let worst = capacity
            .iter()
            .min_by(|a, b| {
                a.pct()
                    .partial_cmp(&b.pct())
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.site.cmp(&b.site))
            })
            .cloned();
        return Ok(Err(NoCapacity {
            reason: decision.reason,
            worst,
        }));
    };
    upsert_local(tx, KEY_ORG, org_id, &site, None).await?;
    enqueue_event(
        tx,
        TOPIC_ROUTING,
        org_id,
        &routing_upserted(KEY_ORG, org_id, &site, None),
    )
    .await?;
    Ok(Ok(decision))
}

/// `record_invite_placement`: stamp an invite with the ORG's site (`expires_at_iso` as rendered by PostgreSQL, `isoformat` form).
pub async fn record_invite_placement(
    tx: &mut Tx,
    token_hash_key: &str,
    home_site: &str,
    expires_at_iso: &str,
) -> ApiResult<()> {
    upsert_local(
        tx,
        KEY_INVITE,
        token_hash_key,
        home_site,
        Some(expires_at_iso),
    )
    .await?;
    enqueue_event(
        tx,
        TOPIC_ROUTING,
        token_hash_key,
        &routing_upserted(KEY_INVITE, token_hash_key, home_site, Some(expires_at_iso)),
    )
    .await?;
    Ok(())
}

pub async fn home_site_of_org(tx: &mut Tx, org_id: &str) -> ApiResult<Option<String>> {
    Ok(lookup(tx, KEY_ORG, org_id).await?.map(|e| e.home_site))
}

/// `backfill_local_orgs`: give orgs that predate the directory a home and tell every peer (`ON CONFLICT DO NOTHING`).
pub async fn backfill_local_orgs(tx: &mut Tx, site: &str, limit: i64) -> ApiResult<usize> {
    let rows: Vec<String> = sqlx::query_scalar(
        "INSERT INTO routing_directory (key_type, key_value, home_site, updated_at) \
         SELECT 'org', o.id::text, $1, now() FROM orgs o LEFT JOIN routing_directory rd ON rd.key_type = 'org' AND rd.key_value = o.id::text \
         WHERE rd.key_value IS NULL LIMIT $2 ON CONFLICT (key_type, key_value) DO NOTHING RETURNING key_value",
    )
    .bind(site)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    for key in &rows {
        enqueue_event(
            tx,
            TOPIC_ROUTING,
            key,
            &routing_upserted(KEY_ORG, key, site, None),
        )
        .await?;
    }
    Ok(rows.len())
}

// ── redirect helper (`routing/redirect.py`) ──────────────────────────────────

pub const RETRY_AFTER_SECONDS: i64 = 2;

/// `redirect_target`: the peer's base URL + this request's path and query (fragment dropped).
pub fn redirect_target(base_url: &str, path_and_query: &str) -> String {
    let base = base_url.trim_end_matches('/');
    format!("{base}{path_and_query}")
}

/// `enforce`: `Ok(None)` for LOCAL; `Ok(Some(location))` for a REDIRECT (307); the 503/410 errors for RETRY / GONE / unknown peer.
pub fn enforce(
    decision: &RouteDecision,
    path_and_query: &str,
    endpoints: &std::collections::BTreeMap<String, String>,
    key_kind: &str,
) -> Result<Option<String>, crate::error::ApiErr> {
    use crate::error::ApiErr;
    match decision.route {
        Route::Local => Ok(None),
        Route::Retry => Err(ApiErr::new(
            503,
            format!("{key_kind} is not available at this site yet \u{2014} retry shortly"),
        )
        .with_header("Retry-After", RETRY_AFTER_SECONDS.to_string())),
        Route::Gone => Err(ApiErr::new(410, format!("{key_kind} is no longer valid"))),
        Route::Redirect => {
            let base = decision
                .home_site
                .as_deref()
                .and_then(|s| endpoints.get(s))
                .filter(|b| !b.is_empty());
            match base {
                Some(base) => Ok(Some(redirect_target(base, path_and_query))),
                None => Err(ApiErr::new(
                    503,
                    format!("{key_kind} lives at another site, which is not reachable from here"),
                )
                .with_header("Retry-After", RETRY_AFTER_SECONDS.to_string())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(site: &str, used: i64, ceiling: i64, at: f64) -> SiteCapacity {
        SiteCapacity {
            site: site.into(),
            used_bytes: used,
            ceiling_bytes: ceiling,
            reported_at: at,
        }
    }

    #[test]
    fn route_decisions() {
        let e = |home: &str, exp: Option<f64>, revoked: bool| DirectoryEntry {
            key_type: "org".into(),
            key_value: "k".into(),
            home_site: home.into(),
            expires_at: exp,
            revoked,
        };
        assert_eq!(route_for(None, "a", 0.0).route, Route::Retry);
        assert_eq!(
            route_for(Some(&e("a", None, true)), "a", 0.0).route,
            Route::Gone
        );
        assert_eq!(
            route_for(Some(&e("a", Some(5.0), false)), "a", 5.0).route,
            Route::Gone
        );
        assert_eq!(
            route_for(Some(&e("a", None, false)), "a", 0.0).route,
            Route::Local
        );
        assert_eq!(
            route_for(Some(&e("b", None, false)), "a", 0.0).route,
            Route::Redirect
        );
    }

    #[test]
    fn placement_policy() {
        let now = 1000.0;
        let caps = vec![
            cap("a", 10, 100, now),
            cap("b", 50, 100, now),
            cap("stale", 0, 100, 0.0),
        ];
        let p = choose_site(&["a".into(), "b".into()], &caps, now, 900.0, WARN_PCT);
        assert_eq!((p.site.as_deref(), p.reason), (Some("a"), REASON_NEAREST));
        let busy = vec![cap("a", 90, 100, now), cap("b", 50, 100, now)];
        let p = choose_site(&["a".into(), "b".into()], &busy, now, 900.0, WARN_PCT);
        assert_eq!((p.site.as_deref(), p.reason), (Some("b"), REASON_CASCADE));
        assert_eq!(p.alerts.len(), 1);
        let full = vec![cap("a", 100, 100, now)];
        assert_eq!(
            choose_site(&["a".into()], &full, now, 900.0, WARN_PCT).reason,
            REASON_NO_CAPACITY
        );
        assert_eq!(
            choose_site(
                &["a".into()],
                &[cap("a", 1, 100, 0.0)],
                now,
                900.0,
                WARN_PCT
            )
            .reason,
            REASON_UNKNOWN_CAPACITY
        );
        let all_busy = vec![cap("a", 85, 100, now), cap("b", 82, 100, now)];
        let p = choose_site(&["a".into()], &all_busy, now, 900.0, WARN_PCT);
        assert_eq!(
            (p.site.as_deref(), p.reason),
            (Some("b"), REASON_LEAST_FILLED)
        );
        assert_eq!(cap("x", 1, 0, 0.0).pct(), 100.0);
    }

    #[test]
    fn redirect_enforcement() {
        let mut endpoints = std::collections::BTreeMap::new();
        endpoints.insert("b".to_owned(), "https://b.example/".to_owned());
        let d = |route, home: Option<&str>| RouteDecision {
            route,
            home_site: home.map(str::to_owned),
            reason: String::new(),
        };
        assert_eq!(
            enforce(&d(Route::Local, None), "/x", &endpoints, "k").expect("ok"),
            None
        );
        assert_eq!(
            enforce(
                &d(Route::Redirect, Some("b")),
                "/auth/invites/verify?token=t",
                &endpoints,
                "k"
            )
            .expect("ok")
            .as_deref(),
            Some("https://b.example/auth/invites/verify?token=t")
        );
        assert_eq!(
            enforce(&d(Route::Redirect, Some("zz")), "/x", &endpoints, "k")
                .unwrap_err()
                .status,
            503
        );
        assert_eq!(
            enforce(&d(Route::Gone, None), "/x", &endpoints, "k")
                .unwrap_err()
                .status,
            410
        );
        assert_eq!(
            enforce(&d(Route::Retry, None), "/x", &endpoints, "k")
                .unwrap_err()
                .status,
            503
        );
    }

    #[test]
    fn invite_key_is_lower_hex() {
        assert_eq!(invite_key(&[0xab, 0x01]), "ab01");
    }
}
