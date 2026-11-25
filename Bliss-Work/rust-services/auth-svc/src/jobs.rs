//! Operational jobs / CLIs (`app/jobs/*`), run as `auth-svc <subcommand> [--dry-run]`:
//!
//! * `prune-refresh-tokens`: delete `refresh_tokens` rows 24 h past `expires_at` in batches of 10 000 (max 500 batches, 100 ms pause, one transaction per
//!   batch). Retention is EXPIRY, never "revoked": a revoked row is the evidence that identifies a replay.
//! * `prune-event-tables`: `outbox` rows that are PUBLISHED and older than 7 days (unpublished and dead-lettered rows are never touched); the shared
//!   `prune_events` mechanics (ctid batches, `FOR UPDATE SKIP LOCKED`, 10 000 per batch, 500 batches).
//! * `redact-expired-secrets`: null `resetUrl verifyUrl inviteUrl ownerEmail recipientEmail` in the outbox rows of the 7 secret event types whose own
//!   `expiresAt` has passed (one UPDATE; redaction, not deletion).
//! * `expire-pending-secrets-once`: ONE-TIME remediation (not recurring): pending reset/verify tokens -> `used`, pending invites -> `superseded`.
//! * `warn-expiring-org-deletions`: `routes::org::warn_expiring` (one `org.delete_expiring` per scheduled deletion within 48 h).
//!
//! * `purge-orgs`: warn, then purge every org past its grace period (each in its own transaction): crypto-shred `org_keys`, per-table deletes,
//!   `deleted_orgs` tombstone, `org.deleted` event. `audit-reconcile` lives in `archive.rs`; `billing-sync` is `billing_sync.rs` and `grant-complimentary` is `complimentary.rs`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;

use crate::events::SECRET_EVENT_TYPES;

pub const BATCH_SIZE: i64 = 10_000;
pub const GRACE_HOURS: i32 = 24;
pub const MAX_BATCHES: usize = 500;
pub const OUTBOX_RETENTION_SECONDS: i64 = 7 * 24 * 3600;

async fn tx(db: &Db) -> Result<bliss_db::Tx, String> {
    db.begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|e| e.to_string())
}

/// `prune_refresh_tokens.run`: returns the number of rows (would be) removed.
pub async fn prune_refresh_tokens(db: &Db, dry_run: bool) -> Result<i64, String> {
    if dry_run {
        let mut t = tx(db).await?;
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM refresh_tokens WHERE expires_at < now() - make_interval(hours => $1)")
            .bind(GRACE_HOURS)
            .fetch_one(t.conn())
            .await
            .map_err(|e| e.to_string())?;
        t.commit().await.map_err(|e| e.to_string())?;
        tracing::info!(
            rows = n,
            grace_hours = GRACE_HOURS,
            "refresh_prune_would_delete"
        );
        return Ok(n);
    }
    let mut deleted = 0i64;
    for batch in 0..MAX_BATCHES {
        let mut t = tx(db).await?;
        let n = sqlx::query(
            "DELETE FROM refresh_tokens WHERE ctid IN (SELECT ctid FROM refresh_tokens WHERE expires_at < now() - make_interval(hours => $1) LIMIT $2)",
        )
        .bind(GRACE_HOURS)
        .bind(BATCH_SIZE)
        .execute(t.conn())
        .await
        .map_err(|e| e.to_string())?
        .rows_affected() as i64;
        t.commit().await.map_err(|e| e.to_string())?;
        deleted += n;
        if n < BATCH_SIZE {
            tracing::info!(deleted, grace_hours = GRACE_HOURS, "refresh_prune_done");
            return Ok(deleted);
        }
        if batch + 1 < MAX_BATCHES {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    tracing::warn!(
        deleted,
        max_batches = MAX_BATCHES,
        detail = "backlog remains; the next run continues from here",
        "refresh_prune_hit_batch_ceiling"
    );
    Ok(deleted)
}

/// `prune_event_tables`: the `outbox` target.
pub async fn prune_event_tables(db: &Db, dry_run: bool) -> Result<(), String> {
    let eligible = "published_at IS NOT NULL AND published_at < now() - make_interval(secs => $1)";
    if dry_run {
        let mut t = tx(db).await?;
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM outbox WHERE {eligible}"))
            .bind(OUTBOX_RETENTION_SECONDS as f64)
            .fetch_one(t.conn())
            .await
            .map_err(|e| e.to_string())?;
        t.commit().await.map_err(|e| e.to_string())?;
        tracing::info!(
            table = "outbox",
            rows = n,
            retention_days = 7,
            why =
                "published rows are spent; Kafka's own retention is the replay mechanism from here",
            "prune_would_delete"
        );
        return Ok(());
    }
    let statement = format!(
        "WITH doomed AS (SELECT ctid FROM outbox WHERE {eligible} ORDER BY published_at LIMIT {BATCH_SIZE} FOR UPDATE SKIP LOCKED) \
         DELETE FROM outbox AS target USING doomed WHERE target.ctid = doomed.ctid"
    );
    let mut deleted = 0i64;
    for batch in 0..MAX_BATCHES {
        let mut t = tx(db).await?;
        let n = sqlx::query(&statement)
            .bind(OUTBOX_RETENTION_SECONDS as f64)
            .execute(t.conn())
            .await
            .map_err(|e| e.to_string())?
            .rows_affected() as i64;
        t.commit().await.map_err(|e| e.to_string())?;
        deleted += n;
        if n < BATCH_SIZE {
            tracing::info!(table = "outbox", deleted, retention_days = 7, "prune_done");
            return Ok(());
        }
        if batch + 1 < MAX_BATCHES {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    tracing::warn!(
        table = "outbox",
        deleted,
        max_batches = MAX_BATCHES,
        detail = "rows remain; run again or raise the ceiling",
        "prune_hit_batch_ceiling"
    );
    Ok(())
}

/// `redact_expired_secrets.run`.
pub async fn redact_expired_secrets(db: &Db, dry_run: bool) -> Result<i64, String> {
    let types: Vec<String> = SECRET_EVENT_TYPES.iter().map(|s| (*s).to_owned()).collect();
    let eligible = "payload ->> 'type' = ANY($1) AND (payload ->> 'expiresAt')::timestamptz < now() \
                    AND jsonb_exists_any(payload, array['resetUrl', 'verifyUrl', 'inviteUrl', 'ownerEmail', 'recipientEmail'])";
    let mut t = tx(db).await?;
    if dry_run {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM outbox WHERE {eligible}"))
            .bind(&types)
            .fetch_one(t.conn())
            .await
            .map_err(|e| e.to_string())?;
        t.commit().await.map_err(|e| e.to_string())?;
        tracing::info!(rows = n, "redact_expired_secrets_would_redact");
        return Ok(n);
    }
    let n = sqlx::query(&format!(
        "UPDATE outbox SET payload = payload - 'resetUrl' - 'verifyUrl' - 'inviteUrl' - 'ownerEmail' - 'recipientEmail' WHERE {eligible}"
    ))
    .bind(&types)
    .execute(t.conn())
    .await
    .map_err(|e| e.to_string())?
    .rows_affected() as i64;
    t.commit().await.map_err(|e| e.to_string())?;
    tracing::info!(redacted = n, "redact_expired_secrets_done");
    Ok(n)
}

/// `expire_pending_secrets_once.run`: (tokens, invites) touched.
pub async fn expire_pending_secrets_once(db: &Db, dry_run: bool) -> Result<(i64, i64), String> {
    let mut t = tx(db).await?;
    if dry_run {
        let tokens: i64 = sqlx::query_scalar("SELECT count(*) FROM user_tokens WHERE status = 'pending' AND purpose IN ('password_reset', 'email_verify')").fetch_one(t.conn()).await.map_err(|e| e.to_string())?;
        let invites: i64 =
            sqlx::query_scalar("SELECT count(*) FROM invites WHERE status = 'pending'")
                .fetch_one(t.conn())
                .await
                .map_err(|e| e.to_string())?;
        t.commit().await.map_err(|e| e.to_string())?;
        tracing::info!(tokens, invites, "expire_pending_secrets_would_touch");
        return Ok((tokens, invites));
    }
    let tokens = sqlx::query("UPDATE user_tokens SET status = 'used', used_at = now() WHERE status = 'pending' AND purpose IN ('password_reset', 'email_verify')")
        .execute(t.conn())
        .await
        .map_err(|e| e.to_string())?
        .rows_affected() as i64;
    let invites = sqlx::query("UPDATE invites SET status = 'superseded' WHERE status = 'pending'")
        .execute(t.conn())
        .await
        .map_err(|e| e.to_string())?
        .rows_affected() as i64;
    t.commit().await.map_err(|e| e.to_string())?;
    tracing::info!(tokens, invites, "expire_pending_secrets_done");
    Ok((tokens, invites))
}

// ── purge_orgs ───────────────────────────────────────────────────────────────

/// The per-org purge statements, in order (`PURGE_STATEMENTS`; `audit_purge_org` is the only audit_log delete path, 0031).
pub const PURGE_STATEMENTS: [&str; 8] = [
    "UPDATE identities SET last_user_id = NULL WHERE last_user_id IN (SELECT id FROM users WHERE org_id = $1::uuid)",
    "DELETE FROM refresh_tokens WHERE user_id IN (SELECT id FROM users WHERE org_id = $1::uuid)",
    "DELETE FROM user_tokens WHERE user_id IN (SELECT id FROM users WHERE org_id = $1::uuid)",
    "DELETE FROM mfa_backup_codes WHERE user_id IN (SELECT id FROM users WHERE org_id = $1::uuid)",
    "DELETE FROM user_roles WHERE org_id = $1::uuid",
    "DELETE FROM invites WHERE org_id = $1::uuid",
    "SELECT audit_purge_org($1::uuid)",
    "DELETE FROM users WHERE org_id = $1::uuid",
];

/// `purge_one`: destroy one org's auth-side data and announce it. Crypto-shred FIRST (`org_keys` row), then the `org.deleted` event, so a
/// crash between the two leaves unreadable data and a pending announcement. Returns false when the org is no longer due (cancelled).
async fn purge_one(
    tx: &mut bliss_db::Tx,
    org_id: &str,
    slug: Option<&str>,
    requested_by: Option<&str>,
) -> Result<bool, String> {
    use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
    let err = |e: sqlx::Error| e.to_string();
    let still_due = sqlx::query_scalar::<_, i32>(
        "SELECT 1 FROM orgs WHERE id = $1::uuid AND deleted_at IS NULL AND purge_after IS NOT NULL AND purge_after <= now() FOR UPDATE SKIP LOCKED",
    )
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(err)?;
    if still_due.is_none() {
        tracing::info!(org_id = org_id, "org_purge_skipped_cancelled");
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO deleted_orgs (org_id, slug, requested_by, requested_at) SELECT id, slug, delete_requested_by, delete_requested_at FROM orgs WHERE id = $1::uuid ON CONFLICT (org_id) DO NOTHING",
    )
    .bind(org_id)
    .execute(tx.conn())
    .await
    .map_err(err)?;
    sqlx::query("UPDATE orgs SET deleted_at = now(), name = '(deleted)', delete_requested_by = NULL WHERE id = $1::uuid").bind(org_id).execute(tx.conn()).await.map_err(err)?;
    sqlx::query("DELETE FROM org_keys WHERE org_id = $1::uuid")
        .bind(org_id)
        .execute(tx.conn())
        .await
        .map_err(err)?;
    for statement in PURGE_STATEMENTS {
        sqlx::query(statement)
            .bind(org_id)
            .execute(tx.conn())
            .await
            .map_err(err)?;
    }
    let event = build_event(
        "org.deleted",
        org_id,
        vec![("slug", serde_json::json!(slug))],
    );
    enqueue_event(tx, TOPIC_AUTH, org_id, &event)
        .await
        .map_err(|e| e.to_string())?;
    tracing::warn!(org_id = org_id, slug = ?slug, requested_by = ?requested_by, "org_purged");
    Ok(true)
}

/// `purge_orgs.run`: warn about deletions ending within 48 h, then purge every org past its grace period, EACH IN ITS OWN transaction
/// (one failing org must not roll back the others nor starve those behind it). Returns the number purged (or that would be).
pub async fn purge_orgs(state: &crate::state::AppState, dry_run: bool) -> Result<usize, String> {
    match crate::routes::org::warn_expiring(state, dry_run).await {
        Ok(n) if n > 0 => tracing::info!(orgs = n, dry_run = dry_run, "org_delete_expiring_warned"),
        Ok(_) => {}
        // A notice failure must not block erasure that is due.
        Err(e) => tracing::error!(error = %e, "org_delete_expiring_failed"),
    }
    let mut tx = tx(&state.db).await?;
    let rows = sqlx::query(
        "SELECT id::text AS id, slug, delete_requested_by::text AS requested_by FROM orgs WHERE deleted_at IS NULL AND purge_after IS NOT NULL AND purge_after <= now() \
         ORDER BY purge_after FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(tx.conn())
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    use sqlx::Row;
    let due: Vec<(String, Option<String>, Option<String>)> = rows
        .iter()
        .map(|r| {
            Ok((
                r.try_get("id")?,
                r.try_get("slug")?,
                r.try_get("requested_by")?,
            ))
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(|e| e.to_string())?;
    if due.is_empty() {
        tracing::info!("org_purge_nothing_due");
        return Ok(0);
    }
    if dry_run {
        for (org, slug, _) in &due {
            tracing::info!(org_id = %org, slug = ?slug, "org_purge_would_purge");
        }
        return Ok(due.len());
    }
    let mut purged = 0;
    for (org, slug, requested_by) in &due {
        let outcome: Result<bool, String> = async {
            let mut t = tx_for(&state.db).await?;
            let done = purge_one(&mut t, org, slug.as_deref(), requested_by.as_deref()).await?;
            t.commit().await.map_err(|e| e.to_string())?;
            Ok(done)
        }
        .await;
        match outcome {
            // The DEK cache entry of the purged org lives in the serving replicas' memory; it expires with the cache TTL (and the shred
            // already made the wrapped key unrecoverable).
            Ok(_) => purged += 1,
            Err(e) => tracing::error!(org_id = %org, slug = ?slug, error = %e, "org_purge_failed"),
        }
    }
    Ok(purged)
}

async fn tx_for(db: &Db) -> Result<bliss_db::Tx, String> {
    tx(db).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_legacy() {
        assert_eq!((BATCH_SIZE, GRACE_HOURS, MAX_BATCHES), (10_000, 24, 500));
        assert_eq!(OUTBOX_RETENTION_SECONDS, 604_800);
        assert_eq!(SECRET_EVENT_TYPES.len(), 7);
    }
}
