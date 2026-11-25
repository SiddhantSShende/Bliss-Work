//! Session lifecycle signals (`routes/session_events.py`) and the session-presentation helpers
//! (`routes/session_presentation.py`).
//!
//! Each signal is an `auth.events` outbox row (telemetry-svc builds the activity timeline from it; ws-gateway closes sockets
//! on `session.revoked`) AND a hash-chained audit row, both inside the caller's transaction. NOT emitted on refresh.
//! `ip` / `user agent` / `request id` / `session id` ride inside the audit `meta` (so the chain covers them); NEVER put a
//! password, raw token or JWT there.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::{Value, json};
use sqlx::Row;
use std::collections::HashMap;

use crate::audit::{context_meta, write_audit};
use crate::error::ApiResult;
use crate::events::emit_auth_event;
use crate::security::RequestCtx;

fn meta(ctx: &RequestCtx, session_id: Option<&str>, extra: Vec<(&str, Value)>) -> Value {
    context_meta(
        session_id,
        ctx.ip.as_deref(),
        ctx.user_agent.as_deref(),
        ctx.request_id.as_deref(),
        extra,
    )
}

pub async fn session_started(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    session_id: &str,
    ctx: &RequestCtx,
) -> ApiResult<()> {
    emit_auth_event(tx, org_id, user_id, "user.session.started", vec![]).await?;
    write_audit(
        tx,
        org_id,
        Some(user_id),
        "auth.login",
        Some(user_id),
        Some(&meta(ctx, Some(session_id), vec![])),
    )
    .await
}

/// `audit = false` emits the bus event only (the org switch writes ONE audit row for the org entered, so it never holds two
/// org audit locks at once).
pub async fn session_ended(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    audit: bool,
    session_id: Option<&str>,
    ctx: &RequestCtx,
) -> ApiResult<()> {
    emit_auth_event(tx, org_id, user_id, "user.session.ended", vec![]).await?;
    if audit {
        write_audit(
            tx,
            org_id,
            Some(user_id),
            "auth.logout",
            Some(user_id),
            Some(&meta(ctx, session_id, vec![])),
        )
        .await?;
    }
    Ok(())
}

/// A specific session was revoked outside logout (`by` = `self` | `admin`; `actor_id` is the admin for `admin`).
pub async fn session_revoked(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    session_id: &str,
    actor_id: &str,
    by: &str,
    ctx: &RequestCtx,
) -> ApiResult<()> {
    emit_auth_event(
        tx,
        org_id,
        user_id,
        "session.revoked",
        vec![("sessionId", json!(session_id)), ("by", json!(by))],
    )
    .await?;
    write_audit(
        tx,
        org_id,
        Some(actor_id),
        "auth.session_revoked",
        Some(user_id),
        Some(&meta(ctx, Some(session_id), vec![("by", json!(by))])),
    )
    .await
}

pub async fn org_switched(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    from_org_id: &str,
    session_id: &str,
    ctx: &RequestCtx,
) -> ApiResult<()> {
    emit_auth_event(
        tx,
        org_id,
        user_id,
        "user.org_switched",
        vec![("fromOrgId", json!(from_org_id))],
    )
    .await?;
    write_audit(
        tx,
        org_id,
        Some(user_id),
        "auth.org_switched",
        Some(user_id),
        Some(&meta(
            ctx,
            Some(session_id),
            vec![("from", json!(from_org_id))],
        )),
    )
    .await
}

/// Record a failed sign-in against the identity's home org; an identity with no membership is not recorded.
pub async fn login_failed(tx: &mut Tx, identity_id: &str, ctx: &RequestCtx) -> ApiResult<()> {
    let org: Option<String> = sqlx::query_scalar(
        "SELECT org_id::text FROM users WHERE identity_id = $1::uuid ORDER BY (status = 'active') DESC, created_at ASC LIMIT 1",
    )
    .bind(identity_id)
    .fetch_optional(tx.conn())
    .await?;
    let Some(org) = org else { return Ok(()) };
    write_audit(
        tx,
        &org,
        None,
        "auth.login_failed",
        None,
        Some(&meta(ctx, None, vec![("identityId", json!(identity_id))])),
    )
    .await
}

// ── presentation ─────────────────────────────────────────────────────────────

const BROWSERS: [(&str, &str); 5] = [
    ("Edg/", "Edge"),
    ("OPR/", "Opera"),
    ("Firefox/", "Firefox"),
    ("Chrome/", "Chrome"),
    ("Safari/", "Safari"),
];
// iPhone/iPad MUST precede Macintosh/"Mac OS X": iOS Safari's UA contains "like Mac OS X".
const PLATFORMS: [(&str, &str); 7] = [
    ("iPhone", "iOS"),
    ("iPad", "iPadOS"),
    ("Windows", "Windows"),
    ("Macintosh", "macOS"),
    ("Mac OS X", "macOS"),
    ("Android", "Android"),
    ("Linux", "Linux"),
];

/// `device_label`: short, non-identifying; never the raw user agent.
pub fn device_label(user_agent: Option<&str>) -> String {
    let Some(ua) = user_agent.filter(|u| !u.is_empty()) else {
        return "Unknown device".to_owned();
    };
    let base = if ua.contains("Electron") || ua.contains("taskboard-desktop") {
        "BlissWork Desktop"
    } else {
        BROWSERS
            .iter()
            .find(|(t, _)| ua.contains(t))
            .map_or("Browser", |(_, n)| n)
    };
    match PLATFORMS.iter().find(|(t, _)| ua.contains(t)) {
        Some((_, platform)) => format!("{base} \u{b7} {platform}"),
        None => base.to_owned(),
    }
}

/// `ip_prefix`: /24 (v4) or /48 (v6).
pub fn ip_prefix(ip: Option<&str>) -> Option<String> {
    let ip = ip.filter(|i| !i.is_empty())?;
    if ip.contains(':') {
        let parts: Vec<&str> = ip.split(':').filter(|p| !p.is_empty()).take(3).collect();
        return if parts.is_empty() {
            None
        } else {
            Some(format!("{}::/48", parts.join(":")))
        };
    }
    let octets: Vec<&str> = ip.split('.').collect();
    if octets.len() != 4 {
        return None;
    }
    Some(format!("{}.0/24", octets[..3].join(".")))
}

/// `session_origins`: family id -> (ip, userAgent) from the login / switch audit event that opened it.
pub async fn session_origins(
    tx: &mut Tx,
    org_id: &str,
    family_ids: &[String],
) -> ApiResult<HashMap<String, (Option<String>, Option<String>)>> {
    let mut out = HashMap::new();
    if family_ids.is_empty() {
        return Ok(out);
    }
    let rows = sqlx::query(
        "SELECT meta->>'sessionId' AS family_id, meta->>'ip' AS ip, meta->>'userAgent' AS user_agent FROM audit_log \
         WHERE org_id = $1::uuid AND action IN ('auth.login', 'auth.org_switched') AND meta->>'sessionId' = ANY($2)",
    )
    .bind(org_id)
    .bind(family_ids)
    .fetch_all(tx.conn())
    .await?;
    for row in rows {
        let family: Option<String> = row.try_get("family_id")?;
        if let Some(family) = family {
            out.insert(family, (row.try_get("ip")?, row.try_get("user_agent")?));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_labels() {
        assert_eq!(device_label(None), "Unknown device");
        assert_eq!(
            device_label(Some(
                "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) Safari/604.1"
            )),
            "Safari \u{b7} iOS"
        );
        assert_eq!(
            device_label(Some("Mozilla/5.0 (Windows NT 10.0) Chrome/120 Edg/120")),
            "Edge \u{b7} Windows"
        );
        assert_eq!(
            device_label(Some("taskboard-desktop/1 (Macintosh)")),
            "BlissWork Desktop \u{b7} macOS"
        );
        assert_eq!(device_label(Some("curl/8")), "Browser");
    }

    #[test]
    fn ip_prefixes() {
        assert_eq!(ip_prefix(Some("10.1.2.3")).as_deref(), Some("10.1.2.0/24"));
        assert_eq!(
            ip_prefix(Some("2001:db8:1:2::1")).as_deref(),
            Some("2001:db8:1::/48")
        );
        assert_eq!(ip_prefix(Some("nonsense")), None);
        assert_eq!(ip_prefix(None), None);
    }
}
