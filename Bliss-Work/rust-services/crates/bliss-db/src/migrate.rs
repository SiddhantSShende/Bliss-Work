//! The startup migration runner, ported from the Python services' `run_migrations`
//! (`services/*/app/db.py`) so that Python and Rust replicas of the same service share
//! ONE ledger and cannot run a migration twice or race each other:
//!
//! * every `*.sql` file in the directory, in lexical order, in a single transaction;
//! * the transaction's first statement is
//!   `SELECT pg_advisory_xact_lock(hashtext($1)::bigint)` with the key
//!   `taskboard:migrations` (transaction-scoped: it also behaves under PgBouncer);
//! * a ledger `schema_migrations(filename, checksum, applied_at)`, created inside that
//!   same transaction; a file runs when its SHA-256 differs from the recorded one, and a
//!   CHANGED file re-runs with a warning (it never silently skips an edited file);
//! * the checksum is over the file's text as Python's `Path.read_text` yields it, i.e.
//!   with universal newlines (`\r\n` and `\r` become `\n`).
//!
//! A failure rolls the whole run back, so a half-applied set is never recorded.

use std::path::Path;

use sha2::{Digest, Sha256};
use sqlx::{Executor, PgConnection, Row};

use crate::error::DbError;
use crate::pool::Db;

/// Same string in every Python service, scoped to each service's own database.
pub const MIGRATION_LOCK_KEY: &str = "taskboard:migrations";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// Non-empty `.sql` files found.
    pub total: usize,
    /// Files that ran in this call, in order.
    pub applied: Vec<String>,
    /// The subset of `applied` that had already run with different content.
    pub changed_after_apply: Vec<String>,
}

/// Python's `Path.read_text(encoding="utf-8")`: strict UTF-8, universal newlines.
pub fn read_text(bytes: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(bytes).ok()?;
    Some(s.replace("\r\n", "\n").replace('\r', "\n"))
}

/// The ledger checksum for a file's text.
pub fn checksum(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(text.as_bytes()) {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn bad(file: &str, why: &'static str) -> DbError {
    DbError::Migration {
        file: file.to_owned(),
        why,
    }
}

// Each database step is boxed so the compiler proves `Send` for it at ONE concrete point.
// Without this, a caller that `tokio::spawn`s `run` hits the known higher-ranked-lifetime
// error "implementation of `Executor` is not general enough" (rust-lang/rust#102211).
type Step<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, sqlx::Error>> + Send + 'a>>;

fn step_lock<'a>(conn: &'a mut PgConnection, key: &'a str) -> Step<'a, ()> {
    Box::pin(async move {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
            .bind(key)
            .execute(conn)
            .await
            .map(|_| ())
    })
}

fn step_exec<'a>(conn: &'a mut PgConnection, sql: &'a str) -> Step<'a, ()> {
    // A `&str` with no bind arguments goes out over the simple-query protocol, so a file may
    // contain many statements and DO $$ blocks.
    Box::pin(async move { Executor::execute(conn, sql).await.map(|_| ()) })
}

fn step_ledger(conn: &mut PgConnection) -> Step<'_, Vec<(String, String)>> {
    Box::pin(async move {
        let rows = sqlx::query("SELECT filename, checksum FROM schema_migrations")
            .fetch_all(conn)
            .await?;
        rows.into_iter()
            .map(|r| {
                Ok((
                    r.try_get::<String, _>("filename")?,
                    r.try_get::<String, _>("checksum")?,
                ))
            })
            .collect()
    })
}

fn step_record<'a>(conn: &'a mut PgConnection, name: &'a str, sum: &'a str) -> Step<'a, ()> {
    Box::pin(async move {
        sqlx::query("INSERT INTO schema_migrations (filename, checksum) VALUES ($1, $2) ON CONFLICT (filename) DO UPDATE SET checksum = EXCLUDED.checksum, applied_at = now()")
            .bind(name)
            .bind(sum)
            .execute(conn)
            .await
            .map(|_| ())
    })
}

/// Apply every pending migration in `dir`.
pub async fn run(db: &Db, dir: &Path) -> Result<MigrationReport, DbError> {
    run_with_lock_key(db, dir, MIGRATION_LOCK_KEY).await
}

/// Apply every pending migration in `dir`, using the supplied service-specific
/// advisory lock key. This is required when sharing a database with a legacy
/// service whose migration runner already uses a distinct key.
pub async fn run_with_lock_key(
    db: &Db,
    dir: &Path,
    lock_key: &str,
) -> Result<MigrationReport, DbError> {
    let mut files: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(dir)
        .map_err(|_| bad("<directory>", "cannot read the migrations directory"))?
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "sql") && e.path().is_file())
        .filter_map(|e| e.file_name().to_str().map(|n| (n.to_owned(), e.path())))
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));

    // Read everything BEFORE taking the lock: a bad file must not hold it.
    let mut loaded = Vec::with_capacity(files.len());
    for (name, path) in &files {
        let bytes = std::fs::read(path).map_err(|_| bad(name, "unreadable"))?;
        let text = read_text(&bytes).ok_or_else(|| bad(name, "not valid UTF-8"))?;
        loaded.push((name.clone(), text));
    }

    let mut report = MigrationReport::default();
    let mut tx = db.pool_for_migrations().begin().await?;
    let conn: &mut PgConnection = &mut tx;
    // FIRST statement in the transaction, before any DDL is attempted.
    step_lock(conn, lock_key).await?;
    // Created inside the same lock and transaction as everything else, so two pods
    // racing a first boot cannot both make it.
    step_exec(conn, "CREATE TABLE IF NOT EXISTS schema_migrations (filename text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())").await?;
    let applied: std::collections::HashMap<String, String> =
        step_ledger(conn).await?.into_iter().collect();

    for (name, sql) in &loaded {
        if sql.trim().is_empty() {
            continue;
        }
        report.total += 1;
        let sum = checksum(sql);
        let previous = applied.get(name);
        if previous == Some(&sum) {
            continue;
        }
        if previous.is_some() {
            tracing::warn!(file = %name, "migration_file_changed_after_apply: prefer a new migration file; databases that already applied the old version will not receive the difference");
            report.changed_after_apply.push(name.clone());
        }
        tracing::info!(file = %name, "running_migration");
        // The simple-query protocol, so a file may hold many statements and DO $$ blocks.
        if let Err(e) = step_exec(conn, sql).await {
            let code = match &e {
                sqlx::Error::Database(d) => d.code().map(|c| c.into_owned()),
                _ => None,
            };
            tracing::error!(file = %name, sqlstate = ?code, "migration_failed");
            return Err(bad(name, "statement failed")); // `tx` drops: the whole run rolls back
        }
        step_record(conn, name, &sum).await?;
        report.applied.push(name.clone());
    }
    tx.commit().await?;
    tracing::info!(
        total = report.total,
        applied = report.applied.len(),
        "migrations_complete"
    );
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_is_sha256_hex_of_the_text() {
        assert_eq!(
            checksum("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            checksum(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn read_text_applies_universal_newlines_like_python() {
        assert_eq!(read_text(b"a\r\nb\rc\nd").unwrap(), "a\nb\nc\nd");
        assert_eq!(read_text(b"\r\n\r\n").unwrap(), "\n\n");
        // a CRLF file and its LF twin must therefore share a checksum, as they do in Python
        assert_eq!(
            checksum(&read_text(b"x\r\ny\r\n").unwrap()),
            checksum(&read_text(b"x\ny\n").unwrap())
        );
        // strict UTF-8; a BOM is kept (utf-8, not utf-8-sig)
        assert!(read_text(&[0xff, 0xfe]).is_none());
        assert_eq!(read_text("\u{feff}x".as_bytes()).unwrap(), "\u{feff}x");
    }
}
