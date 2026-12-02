//! Migration execution and ledger compatibility: the Rust runner applies the UNCHANGED legacy auth-svc migrations to an empty database as the
//! unprivileged service role, writes the same `schema_migrations` ledger the Python runner (`app/db.py`) writes, and behaves like it on a
//! re-run, on an edited file and under concurrent starts (port of `test_migration_lock.py`; the Python-side ledger is
//! `(filename, checksum = sha256(read_text utf-8), applied_at)`).

use std::path::Path;

use bliss_db::migrate;
use sha2::{Digest, Sha256};

use crate::common::{Env, MIGRATIONS, admin_pool_for, empty_db};

fn legacy_files() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = std::fs::read_dir(MIGRATIONS)
        .expect("the legacy migrations are mounted read-only at /services")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "sql"))
        .map(|e| {
            let text = std::fs::read_to_string(e.path())
                .unwrap()
                .replace("\r\n", "\n");
            (e.file_name().to_string_lossy().into_owned(), text)
        })
        .filter(|(_, t)| !t.trim().is_empty())
        .collect();
    v.sort();
    v
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn all_legacy_migrations_apply_to_an_empty_database_and_the_ledger_matches_the_python_runner()
{
    let (name, db) = empty_db().await;
    let files = legacy_files();
    assert!(files.len() >= 38, "{}", files.len());
    let report = migrate::run(&db, Path::new(MIGRATIONS))
        .await
        .expect("apply the legacy migrations as the unprivileged role");
    assert_eq!(report.total, files.len());
    assert_eq!(report.applied.len(), files.len());
    assert!(report.changed_after_apply.is_empty());
    let admin = admin_pool_for(&name).await;
    let ledger: Vec<(String, String)> =
        sqlx::query_as("SELECT filename, checksum FROM schema_migrations ORDER BY filename")
            .fetch_all(&admin)
            .await
            .unwrap();
    assert_eq!(ledger.len(), files.len());
    for ((f, text), (lf, lsum)) in files.iter().zip(&ledger) {
        assert_eq!(f, lf);
        // Python: hashlib.sha256(sql.encode("utf-8")).hexdigest() over the universal-newline text
        let want: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            &want, lsum,
            "{f}: ledger checksum must be the Python runner's"
        );
    }
    // the unprivileged role really owns the schema objects (so FORCE RLS binds it, as in production)
    let owner: String =
        sqlx::query_scalar("SELECT tableowner FROM pg_tables WHERE tablename = 'users'")
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(owner, "auth_user");
    // seeded reference data
    let roles: Vec<String> = sqlx::query_scalar("SELECT name FROM roles ORDER BY name")
        .fetch_all(&admin)
        .await
        .unwrap();
    assert!(
        roles.contains(&"org_admin".to_owned()) && roles.contains(&"member".to_owned()),
        "{roles:?}"
    );
    db.require_forced_rls(&[
        "orgs",
        "users",
        "user_roles",
        "invites",
        "audit_log",
        "org_keys",
        "user_tokens",
        "invite_batches",
    ])
    .await
    .expect("the startup RLS check passes on a freshly migrated database");
    // a second run is a no-op
    let again = migrate::run(&db, Path::new(MIGRATIONS)).await.unwrap();
    assert!(again.applied.is_empty(), "{:?}", again.applied);
    db.close().await;
    admin.close().await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_edited_migration_is_rerun_and_reported_and_every_migration_is_idempotent() {
    let env = Env::new().await;
    // pretend every applied file was edited since: the Python runner re-runs them all (and warns); so must this one,
    // and since the SQL is written to be re-runnable, it must succeed on a populated database
    env.signup("Org A", "a@a.example.com").await;
    env.exec("UPDATE schema_migrations SET checksum = 'stale'")
        .await;
    let report = migrate::run(&env.db, Path::new(MIGRATIONS))
        .await
        .expect("re-running every migration on a populated database");
    let n = legacy_files().len();
    assert_eq!(report.applied.len(), n);
    assert_eq!(report.changed_after_apply.len(), n);
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM schema_migrations WHERE checksum = 'stale'")
            .await,
        0,
        "the ledger is refreshed"
    );
    // data survived the re-run
    assert_eq!(env.scalar_i64("SELECT count(*) FROM users").await, 1);
    assert_eq!(env.scalar_i64("SELECT count(*) FROM orgs").await, 1);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn concurrent_starts_are_serialised_by_the_migration_lock() {
    // 2026-11-25 regression: two replicas starting together both ran the same migration and one died with a catalog unique violation.
    let (name, db) = empty_db().await;
    let (a, b, c) = tokio::join!(
        migrate::run(&db, Path::new(MIGRATIONS)),
        migrate::run(&db, Path::new(MIGRATIONS)),
        migrate::run(&db, Path::new(MIGRATIONS))
    );
    let (a, b, c) = (
        a.expect("runner a"),
        b.expect("runner b"),
        c.expect("runner c"),
    );
    let n = legacy_files().len();
    assert_eq!(
        a.applied.len() + b.applied.len() + c.applied.len(),
        n,
        "each file runs exactly once across the racing runners"
    );
    let admin = admin_pool_for(&name).await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM schema_migrations")
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(rows as usize, n);
    db.close().await;
    admin.close().await;
}
