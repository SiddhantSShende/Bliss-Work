//! Tamper-evident audit chain (`service.write_audit` / `verify_audit_chain`, migrations 0004, 0018, 0031).
//!
//! `entry_hash = SHA256(prev_hash || "\x1f".join([org, actor or "", action, target or "", meta_json or "",
//! at.isoformat()] (+ [str(seq)] for sequenced v2 rows)))`. The first entry chains from 32 zero bytes.
//! `meta_json` is `json.dumps(meta, sort_keys=True, separators=(",", ":"))` ([`crate::pyjson`]).
//!
//! `at` must be hashed in exactly the form Python's `datetime.isoformat()` renders it AND stored as
//! the same instant, so the timestamp is taken from PostgreSQL (`clock_timestamp()`, microsecond
//! resolution) rendered by [`crate::dbx::isoformat`]; the stored `timestamptz` is the same string cast
//! back, which round-trips exactly. Verification re-reads `at` through the same rendering.
//!
//! The write goes through `audit_append(...)` (the single write path; an ordinary function until
//! `scripts/provision-audit-roles.sql` makes it SECURITY DEFINER, owner decision D-04). Writers are
//! serialised per org with `pg_advisory_xact_lock(hashtext('audit:<org>'))`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use crate::dbx;
use crate::error::ApiResult;
use crate::pyjson;

pub const GENESIS: [u8; 32] = [0u8; 32];

/// Canonical meta form used identically on write and verify.
pub fn canonical_meta(meta: Option<&Value>) -> Option<String> {
    meta.map(pyjson::dumps_canonical)
}

/// `_audit_entry_hash`.
pub fn entry_hash(
    prev_hash: &[u8],
    org_id: &str,
    actor_id: Option<&str>,
    action: &str,
    target: Option<&str>,
    meta_json: Option<&str>,
    at_iso: &str,
    seq: Option<i64>,
) -> [u8; 32] {
    let mut fields: Vec<String> = vec![
        org_id.to_owned(),
        actor_id.unwrap_or("").to_owned(),
        action.to_owned(),
        target.unwrap_or("").to_owned(),
        meta_json.unwrap_or("").to_owned(),
        at_iso.to_owned(),
    ];
    if let Some(seq) = seq {
        fields.push(seq.to_string());
    }
    let mut hasher = Sha256::new();
    hasher.update(prev_hash);
    hasher.update(fields.join("\u{1f}").as_bytes());
    hasher.finalize().into()
}

/// `context_meta(...)` of `routes/session_events.py`: only the fields the caller had.
pub fn context_meta(
    session_id: Option<&str>,
    ip: Option<&str>,
    user_agent: Option<&str>,
    request_id: Option<&str>,
    extra: Vec<(&str, Value)>,
) -> Value {
    let mut meta = serde_json::Map::new();
    for (k, v) in extra {
        meta.insert(k.to_owned(), v);
    }
    for (key, value) in [
        ("sessionId", session_id),
        ("ip", ip),
        ("userAgent", user_agent),
        ("requestId", request_id),
    ] {
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            meta.insert(key.to_owned(), json!(v));
        }
    }
    Value::Object(meta)
}

/// `service.write_audit`. The transaction must already be scoped to `org_id` (or bypass).
pub async fn write_audit(
    tx: &mut Tx,
    org_id: &str,
    actor_id: Option<&str>,
    action: &str,
    target: Option<&str>,
    meta: Option<&Value>,
) -> ApiResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(format!("audit:{org_id}"))
        .execute(tx.conn())
        .await?;
    let last = sqlx::query(
        "SELECT seq, entry_hash FROM audit_log WHERE org_id = $1::uuid \
         ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1",
    )
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await?;
    let (prev_hash, seq): (Vec<u8>, i64) = match &last {
        Some(row) => {
            let hash: Option<Vec<u8>> = row.try_get("entry_hash")?;
            let seq: Option<i64> = row.try_get("seq")?;
            (
                hash.unwrap_or_else(|| GENESIS.to_vec()),
                seq.unwrap_or(0) + 1,
            )
        }
        None => (GENESIS.to_vec(), 1),
    };
    let at_iso: String = sqlx::query_scalar(&format!(
        "SELECT {} FROM (SELECT clock_timestamp() AS t) AS c",
        dbx::isoformat("c.t")
    ))
    .fetch_one(tx.conn())
    .await?;
    let meta_json = canonical_meta(meta);
    let hash = entry_hash(
        &prev_hash,
        org_id,
        actor_id,
        action,
        target,
        meta_json.as_deref(),
        &at_iso,
        Some(seq),
    );
    sqlx::query(
        "SELECT audit_append($1::uuid, $2::uuid, $3::uuid, $4, $5, $6::jsonb, $7::timestamptz, $8::bigint, $9, $10)",
    )
    .bind(dbx::new_uuid())
    .bind(org_id)
    .bind(actor_id)
    .bind(action)
    .bind(target)
    .bind(meta_json)
    .bind(at_iso)
    .bind(seq)
    .bind(prev_hash)
    .bind(hash.to_vec())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Result of [`verify_audit_chain`].
#[derive(Clone, Debug, PartialEq)]
pub struct ChainReport {
    pub ok: bool,
    pub count: i64,
    pub broken_at: Option<String>,
    pub reason: Option<String>,
}

impl ChainReport {
    pub fn to_json(&self) -> Value {
        json!({"ok": self.ok, "count": self.count, "broken_at": self.broken_at, "reason": self.reason})
    }
}

/// `service.verify_audit_chain`: re-walk an org's chain.
pub async fn verify_audit_chain(tx: &mut Tx, org_id: &str) -> ApiResult<ChainReport> {
    let rows = sqlx::query(&format!(
        "SELECT id::text AS id, actor_id::text AS actor_id, action, target, meta::text AS meta, {} AS at_iso, \
                prev_hash, entry_hash, seq, hash_version \
           FROM audit_log WHERE org_id = $1::uuid ORDER BY seq ASC NULLS FIRST, id ASC",
        dbx::isoformat("at")
    ))
    .bind(org_id)
    .fetch_all(tx.conn())
    .await?;
    let count = rows.len() as i64;
    let mut expected_prev: Vec<u8> = GENESIS.to_vec();
    let mut expected_seq: i64 = 1;
    for row in &rows {
        let id: String = row.try_get("id")?;
        let bad = |reason: &str| ChainReport {
            ok: false,
            count,
            broken_at: Some(id.clone()),
            reason: Some(reason.to_owned()),
        };
        let hash_version: Option<i16> = row.try_get("hash_version")?;
        let seq: Option<i64> = row.try_get("seq")?;
        let sequenced = hash_version.unwrap_or(1) >= 2;
        if sequenced {
            if seq != Some(expected_seq) {
                return Ok(bad("sequence gap or reorder"));
            }
        } else if seq.is_some() {
            return Ok(bad("sequence on a legacy entry"));
        }
        let stored_prev: Option<Vec<u8>> = row.try_get("prev_hash")?;
        if stored_prev.as_deref() != Some(expected_prev.as_slice()) {
            return Ok(bad("prev_hash mismatch"));
        }
        let meta_text: Option<String> = row.try_get("meta")?;
        let meta_json = match meta_text {
            Some(text) => serde_json::from_str::<Value>(&text)
                .ok()
                .map(|v| pyjson::dumps_canonical(&v)),
            None => None,
        };
        let actor: Option<String> = row.try_get("actor_id")?;
        let action: String = row.try_get("action")?;
        let target: Option<String> = row.try_get("target")?;
        let at_iso: String = row.try_get("at_iso")?;
        let recomputed = entry_hash(
            &expected_prev,
            org_id,
            actor.as_deref(),
            &action,
            target.as_deref(),
            meta_json.as_deref(),
            &at_iso,
            if sequenced { seq } else { None },
        );
        let stored: Option<Vec<u8>> = row.try_get("entry_hash")?;
        if stored.as_deref() != Some(recomputed.as_slice()) {
            return Ok(bad("entry_hash mismatch"));
        }
        expected_prev = recomputed.to_vec();
        if sequenced {
            expected_seq += 1;
        }
    }
    Ok(ChainReport {
        ok: true,
        count,
        broken_at: None,
        reason: None,
    })
}

/// `Uuid` helper for callers holding ids as `Uuid`.
pub fn id_str(id: Uuid) -> String {
    dbx::s(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_joins_with_unit_separator_and_appends_seq() {
        let a = entry_hash(
            &GENESIS,
            "o",
            None,
            "act",
            None,
            None,
            "2026-01-01T00:00:00+00:00",
            None,
        );
        let b = entry_hash(
            &GENESIS,
            "o",
            None,
            "act",
            None,
            None,
            "2026-01-01T00:00:00+00:00",
            Some(1),
        );
        assert_ne!(a, b);
        let mut hasher = Sha256::new();
        hasher.update(GENESIS);
        hasher.update(
            "o\u{1f}\u{1f}act\u{1f}\u{1f}\u{1f}2026-01-01T00:00:00+00:00\u{1f}1".as_bytes(),
        );
        assert_eq!(b.to_vec(), hasher.finalize().to_vec());
    }

    #[test]
    fn canonical_meta_is_sorted_and_compact() {
        let meta = json!({"b": 1, "a": "x"});
        assert_eq!(
            canonical_meta(Some(&meta)).as_deref(),
            Some(r#"{"a":"x","b":1}"#)
        );
        assert_eq!(canonical_meta(None), None);
    }

    #[test]
    fn context_meta_omits_missing_fields() {
        let meta = context_meta(
            Some("f"),
            None,
            Some("ua"),
            None,
            vec![("by", json!("self"))],
        );
        assert_eq!(
            meta,
            json!({"by": "self", "sessionId": "f", "userAgent": "ua"})
        );
    }
}
