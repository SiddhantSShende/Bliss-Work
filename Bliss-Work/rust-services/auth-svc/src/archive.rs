//! Independent, append-only copy of the sequenced audit log (`app/audit_archive.py`, `jobs/audit_reconcile.py`).
//!
//! Every sequenced entry (`seq IS NOT NULL`) is copied into a SEPARATE database (`AUDIT_ARCHIVE_DATABASE_URL`, separate credentials: INSERT and
//! SELECT only) so rewriting history in authdb is detectable. [`export_once`] is idempotent (`ON CONFLICT (org_id, seq) DO NOTHING`), resumable
//! (it asks the archive where it stopped) and REFUSES to paper over a hole (authdb's next entry must be the archive's last + 1, and the batch must
//! be contiguous with matching `prev_hash`). [`reconcile`] reports `missing_in_authdb`, `mismatch`, `archive_chain_broken`, `authdb_chain_broken`
//! (via [`crate::audit::verify_audit_chain`]); entries authdb has that the archive lacks are LAG, never a failure. `--anchor` prints the newest
//! archived hash per org for storage the database operators cannot write to.
//!
//! Metrics: `audit_archive_enabled`, `audit_archive_lag_entries`, `audit_archive_last_success_timestamp_seconds`,
//! `audit_archive_export_failures_total`, `audit_archive_authdb_gaps_total`. Loop every 30 s; batch 500. Instants are rendered by PostgreSQL
//! ([`crate::dbx::isoformat`]) so the hashed `at` string is identical on both sides.
//!
//! CLI: `auth-svc audit-reconcile [--org <uuid>] [--anchor]` prints JSON `{"ok","orgs","lagEntries","discrepancies":[{kind,org_id,seq,detail}],["anchors"]}`;
//! exit 0 consistent, 1 tampering/corruption evidence, 2 not configured.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use bliss_db::Db;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::Row;
use tokio::sync::watch;

use crate::audit::{GENESIS, entry_hash, verify_audit_chain};
use crate::dbx;
use crate::pyjson;

pub const BATCH: i64 = 500;
pub const LOOP_SECONDS: u64 = 30;

#[derive(Clone, Debug, PartialEq)]
pub struct Discrepancy {
    pub kind: &'static str,
    pub org_id: String,
    pub seq: Option<i64>,
    pub detail: String,
}

impl Discrepancy {
    fn new(kind: &'static str, org: &str, seq: Option<i64>, detail: impl Into<String>) -> Self {
        Self {
            kind,
            org_id: org.to_owned(),
            seq,
            detail: detail.into(),
        }
    }
    pub fn to_json(&self) -> Value {
        json!({"kind": self.kind, "org_id": self.org_id, "seq": self.seq, "detail": self.detail})
    }
}

#[derive(Default)]
pub struct Report {
    pub discrepancies: Vec<Discrepancy>,
    pub lag: i64,
    pub orgs: usize,
    pub anchors: BTreeMap<String, String>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.discrepancies.is_empty()
    }
}

#[derive(Debug)]
pub struct ArchiveError(pub String);

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn e(x: impl std::fmt::Display) -> ArchiveError {
    ArchiveError(x.to_string())
}

pub async fn connect(url: &str) -> Result<PgPool, ArchiveError> {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url)
        .await
        .map_err(e)
}

struct AuthRow {
    id: String,
    actor: Option<String>,
    action: String,
    target: Option<String>,
    meta: Option<String>,
    at_iso: String,
    prev_hash: Vec<u8>,
    entry_hash: Vec<u8>,
    seq: i64,
}

async fn authdb_rows(
    db: &Db,
    org: &str,
    after_seq: i64,
    limit: Option<i64>,
) -> Result<Vec<AuthRow>, ArchiveError> {
    let mut tx = dbx::begin_bypass(db).await.map_err(e)?;
    let sql = format!(
        "SELECT id::text AS id, actor_id::text AS actor_id, action, target, meta::text AS meta, {} AS at_iso, prev_hash, entry_hash, seq FROM audit_log \
         WHERE org_id = $1::uuid AND seq IS NOT NULL AND seq > $2 ORDER BY seq LIMIT $3",
        dbx::isoformat("at")
    );
    let rows = sqlx::query(&sql)
        .bind(org)
        .bind(after_seq)
        .bind(limit)
        .fetch_all(tx.conn())
        .await
        .map_err(e)?;
    tx.commit().await.map_err(e)?;
    rows.iter()
        .map(|r| {
            Ok(AuthRow {
                id: r.try_get("id")?,
                actor: r.try_get("actor_id")?,
                action: r.try_get("action")?,
                target: r.try_get("target")?,
                meta: r.try_get("meta")?,
                at_iso: r.try_get("at_iso")?,
                prev_hash: r.try_get("prev_hash")?,
                entry_hash: r.try_get("entry_hash")?,
                seq: r.try_get("seq")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(e)
}

async fn authdb_heads(db: &Db) -> Result<BTreeMap<String, i64>, ArchiveError> {
    let mut tx = dbx::begin_bypass(db).await.map_err(e)?;
    let rows = sqlx::query("SELECT org_id::text AS org_id, max(seq) AS m FROM audit_log WHERE seq IS NOT NULL GROUP BY org_id").fetch_all(tx.conn()).await.map_err(e)?;
    tx.commit().await.map_err(e)?;
    rows.iter()
        .map(|r| Ok((r.try_get::<String, _>("org_id")?, r.try_get::<i64, _>("m")?)))
        .collect::<Result<_, sqlx::Error>>()
        .map_err(e)
}

async fn archive_heads(arc: &PgPool) -> Result<BTreeMap<String, i64>, ArchiveError> {
    let rows = sqlx::query(
        "SELECT org_id::text AS org_id, max(seq) AS m FROM audit_archive GROUP BY org_id",
    )
    .fetch_all(arc)
    .await
    .map_err(e)?;
    rows.iter()
        .map(|r| Ok((r.try_get::<String, _>("org_id")?, r.try_get::<i64, _>("m")?)))
        .collect::<Result<_, sqlx::Error>>()
        .map_err(e)
}

fn canonical(meta: &Option<String>) -> Option<String> {
    meta.as_ref()
        .and_then(|m| serde_json::from_str::<Value>(m).ok())
        .map(|v| pyjson::dumps_canonical(&v))
}

/// Copy everything the archive lacks; returns the number of entries copied. Errors on any failure (the loop counts and retries).
pub async fn export_once(db: &Db, arc: &PgPool) -> Result<usize, ArchiveError> {
    let mut copied = 0usize;
    let (auth_heads, arc_heads) = (authdb_heads(db).await?, archive_heads(arc).await?);
    let mut lag = 0i64;
    for (org, head) in &auth_heads {
        let mut done = arc_heads.get(org).copied().unwrap_or(0);
        while done < *head {
            let rows = authdb_rows(db, org, done, Some(BATCH)).await?;
            let Some(first) = rows.first() else { break };
            if first.seq != done + 1 {
                metrics::counter!("audit_archive_authdb_gaps_total").increment(1);
                tracing::error!(org_id = %org, archived_up_to = done, authdb_next = first.seq, "audit_archive_authdb_gap");
                return Err(e(format!(
                    "authdb is missing audit entries {}..{} for org {org}",
                    done + 1,
                    first.seq - 1
                )));
            }
            for pair in rows.windows(2) {
                if pair[1].seq != pair[0].seq + 1 || pair[1].prev_hash != pair[0].entry_hash {
                    metrics::counter!("audit_archive_authdb_gaps_total").increment(1);
                    tracing::error!(org_id = %org, after_seq = pair[0].seq, authdb_next = pair[1].seq, "audit_archive_authdb_gap");
                    return Err(e(format!(
                        "authdb is missing audit entries after {} for org {org}",
                        pair[0].seq
                    )));
                }
            }
            let mut tx = arc.begin().await.map_err(e)?;
            for r in &rows {
                sqlx::query(
                    "INSERT INTO audit_archive (org_id, seq, entry_id, actor_id, action, target, meta, at, prev_hash, entry_hash) \
                     VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5, $6, $7::jsonb, $8::timestamptz, $9, $10) ON CONFLICT (org_id, seq) DO NOTHING",
                )
                .bind(org)
                .bind(r.seq)
                .bind(&r.id)
                .bind(&r.actor)
                .bind(&r.action)
                .bind(&r.target)
                .bind(canonical(&r.meta))
                .bind(&r.at_iso)
                .bind(&r.prev_hash)
                .bind(&r.entry_hash)
                .execute(&mut *tx)
                .await
                .map_err(e)?;
            }
            tx.commit().await.map_err(e)?;
            copied += rows.len();
            done = rows.last().map_or(done, |r| r.seq);
        }
        lag += (head - done).max(0);
    }
    metrics::gauge!("audit_archive_lag_entries").set(lag as f64);
    Ok(copied)
}

struct ArcRow {
    seq: i64,
    entry_id: String,
    actor: Option<String>,
    action: String,
    target: Option<String>,
    meta: Option<String>,
    at_iso: String,
    prev_hash: Vec<u8>,
    entry_hash: Vec<u8>,
}

/// `_chain_problems`: recompute an archived chain from the archive's own rows.
fn chain_problems(org: &str, rows: &[ArcRow]) -> Vec<Discrepancy> {
    let mut out = Vec::new();
    let mut prev: Option<Vec<u8>> = None;
    let mut expected = 1i64;
    for r in rows {
        if r.seq != expected {
            out.push(Discrepancy::new(
                "archive_chain_broken",
                org,
                Some(r.seq),
                format!("sequence hole before {}", r.seq),
            ));
        }
        if let Some(p) = &prev
            && &r.prev_hash != p
        {
            out.push(Discrepancy::new(
                "archive_chain_broken",
                org,
                Some(r.seq),
                "prev_hash does not match previous entry",
            ));
        }
        let recomputed = entry_hash(
            &r.prev_hash,
            org,
            r.actor.as_deref(),
            &r.action,
            r.target.as_deref(),
            canonical(&r.meta).as_deref(),
            &r.at_iso,
            Some(r.seq),
        );
        if recomputed.to_vec() != r.entry_hash {
            out.push(Discrepancy::new(
                "archive_chain_broken",
                org,
                Some(r.seq),
                "entry_hash does not match content",
            ));
        }
        prev = Some(r.entry_hash.clone());
        expected = r.seq + 1;
    }
    let _ = GENESIS;
    out
}

pub async fn reconcile(
    db: &Db,
    arc: &PgPool,
    org_filter: Option<&str>,
) -> Result<Report, ArchiveError> {
    let mut rep = Report::default();
    let auth_heads = authdb_heads(db).await?;
    let arc_heads = archive_heads(arc).await?;
    let orgs: Vec<String> = match org_filter {
        Some(o) => vec![o.to_owned()],
        None => auth_heads
            .keys()
            .chain(arc_heads.keys())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    };
    rep.orgs = orgs.len();
    for org in &orgs {
        let sql = format!(
            "SELECT seq, entry_id::text AS entry_id, actor_id::text AS actor_id, action, target, meta::text AS meta, {} AS at_iso, prev_hash, entry_hash \
               FROM audit_archive WHERE org_id = $1::uuid ORDER BY seq",
            dbx::isoformat("at")
        );
        let rows = sqlx::query(&sql)
            .bind(org)
            .fetch_all(arc)
            .await
            .map_err(e)?;
        let arc_rows: Vec<ArcRow> = rows
            .iter()
            .map(|r| {
                Ok(ArcRow {
                    seq: r.try_get("seq")?,
                    entry_id: r.try_get("entry_id")?,
                    actor: r.try_get("actor_id")?,
                    action: r.try_get("action")?,
                    target: r.try_get("target")?,
                    meta: r.try_get("meta")?,
                    at_iso: r.try_get("at_iso")?,
                    prev_hash: r.try_get("prev_hash")?,
                    entry_hash: r.try_get("entry_hash")?,
                })
            })
            .collect::<Result<_, sqlx::Error>>()
            .map_err(e)?;
        rep.discrepancies.extend(chain_problems(org, &arc_rows));
        let auth_rows: BTreeMap<i64, AuthRow> = authdb_rows(db, org, 0, None)
            .await?
            .into_iter()
            .map(|r| (r.seq, r))
            .collect();
        {
            let mut tx = dbx::begin_bypass(db).await.map_err(e)?;
            let own = verify_audit_chain(&mut tx, org).await.map_err(e)?;
            tx.commit().await.map_err(e)?;
            if !own.ok {
                rep.discrepancies.push(Discrepancy::new(
                    "authdb_chain_broken",
                    org,
                    None,
                    format!(
                        "{} at {}",
                        own.reason.unwrap_or_default(),
                        own.broken_at.unwrap_or_default()
                    ),
                ));
            }
        }
        for r in &arc_rows {
            match auth_rows.get(&r.seq) {
                None => rep.discrepancies.push(Discrepancy::new(
                    "missing_in_authdb",
                    org,
                    Some(r.seq),
                    "archived entry no longer exists in authdb",
                )),
                Some(a) => {
                    let same = a.id == r.entry_id
                        && a.entry_hash == r.entry_hash
                        && a.prev_hash == r.prev_hash
                        && a.action == r.action
                        && a.target == r.target
                        && a.actor == r.actor
                        && a.at_iso == r.at_iso;
                    if !same {
                        rep.discrepancies.push(Discrepancy::new(
                            "mismatch",
                            org,
                            Some(r.seq),
                            "authdb and archive disagree about this entry",
                        ));
                    }
                }
            }
        }
        let archived: BTreeSet<i64> = arc_rows.iter().map(|r| r.seq).collect();
        rep.lag += auth_rows.keys().filter(|s| !archived.contains(s)).count() as i64;
        if let Some(last) = arc_rows.last() {
            rep.anchors
                .insert(org.clone(), crate::tokens::hex(&last.entry_hash));
        }
    }
    Ok(rep)
}

/// Background loop; never fails the process: failures are counted, logged and retried.
pub async fn run(db: Db, url: String, mut stop: watch::Receiver<bool>) {
    metrics::gauge!("audit_archive_enabled").set(if url.is_empty() { 0.0 } else { 1.0 });
    if url.is_empty() {
        tracing::warn!(
            detail = "AUDIT_ARCHIVE_DATABASE_URL is unset: audit entries have no independent copy",
            "audit_archive_not_configured"
        );
        return;
    }
    while !*stop.borrow() {
        let pass = async {
            let arc = connect(&url).await?;
            let n = export_once(&db, &arc).await;
            arc.close().await;
            n
        }
        .await;
        match pass {
            Ok(n) => {
                metrics::gauge!("audit_archive_last_success_timestamp_seconds").set(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0.0, |d| d.as_secs_f64()),
                );
                if n > 0 {
                    tracing::info!(entries = n, "audit_archive_exported");
                }
            }
            Err(error) => {
                metrics::counter!("audit_archive_export_failures_total").increment(1);
                tracing::error!(error = %error.0.chars().take(200).collect::<String>(), "audit_archive_export_failed");
            }
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(LOOP_SECONDS)) => {}
            _ = stop.changed() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(seq: i64, prev: &[u8], at: &str) -> ArcRow {
        let hash = entry_hash(prev, "o", None, "a", None, None, at, Some(seq));
        ArcRow {
            seq,
            entry_id: "i".into(),
            actor: None,
            action: "a".into(),
            target: None,
            meta: None,
            at_iso: at.into(),
            prev_hash: prev.to_vec(),
            entry_hash: hash.to_vec(),
        }
    }

    #[test]
    fn a_clean_chain_has_no_problems_and_tampering_is_reported() {
        let r1 = row(1, &GENESIS, "2026-01-01T00:00:00+00:00");
        let r2 = row(2, &r1.entry_hash, "2026-01-01T00:00:01+00:00");
        assert!(
            chain_problems(
                "o",
                &[
                    row(1, &GENESIS, "2026-01-01T00:00:00+00:00"),
                    r2.clone_for_test()
                ]
            )
            .is_empty()
        );
        let mut bad = r2.clone_for_test();
        bad.action = "tampered".into();
        let problems = chain_problems("o", &[r1, bad]);
        assert!(problems.iter().any(|p| p.detail.contains("entry_hash")));
    }

    impl ArcRow {
        fn clone_for_test(&self) -> ArcRow {
            ArcRow {
                seq: self.seq,
                entry_id: self.entry_id.clone(),
                actor: self.actor.clone(),
                action: self.action.clone(),
                target: self.target.clone(),
                meta: self.meta.clone(),
                at_iso: self.at_iso.clone(),
                prev_hash: self.prev_hash.clone(),
                entry_hash: self.entry_hash.clone(),
            }
        }
    }
}
