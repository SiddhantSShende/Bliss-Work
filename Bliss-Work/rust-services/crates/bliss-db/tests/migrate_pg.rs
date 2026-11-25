//! The migration runner against a real Postgres. Requires `--features pg-tests`.
#![cfg(feature = "pg-tests")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use bliss_db::migrate::{self, checksum, read_text};
use bliss_db::{Db, DbError};
use common::new_db;

fn write(dir: &Path, name: &str, sql: &str) {
    std::fs::write(dir.join(name), sql).unwrap();
}

async fn ledger(t: &common::TestDb) -> BTreeMap<String, String> {
    sqlx::query_as::<_, (String, String)>("SELECT filename, checksum FROM schema_migrations")
        .fetch_all(&t.admin)
        .await
        .unwrap()
        .into_iter()
        .collect()
}

async fn connect(t: &common::TestDb) -> Db {
    Db::connect(&t.config()).await.unwrap()
}

#[tokio::test]
async fn applies_in_lexical_order_and_records_python_compatible_checksums() {
    let t = new_db().await;
    let dir = tempfile::tempdir().unwrap();
    // written out of order on purpose; "010" sorts after "002" lexically
    write(
        dir.path(),
        "010_c.sql",
        "INSERT INTO order_log (name) VALUES ('c');",
    );
    write(
        dir.path(),
        "001_a.sql",
        "CREATE TABLE order_log (n serial PRIMARY KEY, name text); INSERT INTO order_log (name) VALUES ('a');",
    );
    write(
        dir.path(),
        "002_b.sql",
        "INSERT INTO order_log (name) VALUES ('b');",
    );
    write(dir.path(), "notes.txt", "not a migration");
    std::fs::create_dir(dir.path().join("sub.sql")).unwrap(); // a directory named *.sql is ignored

    let db = connect(&t).await;
    let report = migrate::run(&db, dir.path()).await.unwrap();
    assert_eq!(report.applied, ["001_a.sql", "002_b.sql", "010_c.sql"]);
    assert_eq!((report.total, report.changed_after_apply.len()), (3, 0));
    let order: Vec<String> = sqlx::query_scalar("SELECT name FROM order_log ORDER BY n")
        .fetch_all(&t.admin)
        .await
        .unwrap();
    assert_eq!(order, ["a", "b", "c"]);
    let l = ledger(&t).await;
    for f in ["001_a.sql", "002_b.sql", "010_c.sql"] {
        let text = read_text(&std::fs::read(dir.path().join(f)).unwrap()).unwrap();
        assert_eq!(l[f], checksum(&text), "{f}");
    }
    assert_eq!(l.len(), 3);
}

#[tokio::test]
async fn a_second_run_applies_nothing_and_an_edited_file_reruns_with_a_report() {
    let t = new_db().await;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "001_a.sql",
        "CREATE TABLE IF NOT EXISTS hits (n int); INSERT INTO hits VALUES (1);",
    );
    let db = connect(&t).await;
    assert_eq!(
        migrate::run(&db, dir.path()).await.unwrap().applied.len(),
        1
    );
    let again = migrate::run(&db, dir.path()).await.unwrap();
    assert_eq!(
        (again.applied.len(), again.total),
        (0, 1),
        "steady state: nothing runs"
    );

    write(
        dir.path(),
        "001_a.sql",
        "CREATE TABLE IF NOT EXISTS hits (n int); INSERT INTO hits VALUES (2);",
    );
    let edited = migrate::run(&db, dir.path()).await.unwrap();
    assert_eq!(
        (
            edited.applied.as_slice(),
            edited.changed_after_apply.as_slice()
        ),
        (
            ["001_a.sql".to_owned()].as_slice(),
            ["001_a.sql".to_owned()].as_slice()
        )
    );
    let new_sum =
        checksum(&read_text(&std::fs::read(dir.path().join("001_a.sql")).unwrap()).unwrap());
    assert_eq!(
        ledger(&t).await["001_a.sql"],
        new_sum,
        "the ledger follows the edit"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM hits")
        .fetch_one(&t.admin)
        .await
        .unwrap();
    assert_eq!(n, 2, "it genuinely ran again, as the Python runner does");
}

#[tokio::test]
async fn blank_files_are_skipped_and_crlf_files_hash_like_their_lf_twins() {
    let t = new_db().await;
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "001_blank.sql", "  \n\t \n");
    write(
        dir.path(),
        "002_crlf.sql",
        "CREATE TABLE crlf (x int);\r\nINSERT INTO crlf VALUES (1);\r\n",
    );
    let db = connect(&t).await;
    let r = migrate::run(&db, dir.path()).await.unwrap();
    assert_eq!(
        (r.total, r.applied.as_slice()),
        (1, ["002_crlf.sql".to_owned()].as_slice()),
        "the blank file is neither counted nor recorded"
    );
    assert_eq!(
        ledger(&t).await["002_crlf.sql"],
        checksum("CREATE TABLE crlf (x int);\nINSERT INTO crlf VALUES (1);\n")
    );
}

#[tokio::test]
async fn a_failing_file_rolls_the_whole_run_back_and_hides_the_sql() {
    let t = new_db().await;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "001_ok.sql",
        "CREATE TABLE should_not_exist (x int);",
    );
    write(
        dir.path(),
        "002_bad.sql",
        "CREATE TABLE secret_table_name (x int); SELECT this_is_not_valid_sql_with_secret_value_42;",
    );
    let db = connect(&t).await;
    let e = migrate::run(&db, dir.path()).await.unwrap_err();
    assert_eq!(
        e,
        DbError::Migration {
            file: "002_bad.sql".into(),
            why: "statement failed"
        }
    );
    assert!(
        !format!("{e} {e:?}").contains("secret_value_42"),
        "no statement text in the error"
    );
    let gone: Option<String> = sqlx::query_scalar("SELECT to_regclass('should_not_exist')::text")
        .fetch_one(&t.admin)
        .await
        .unwrap();
    let ledger_gone: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('schema_migrations')::text")
            .fetch_one(&t.admin)
            .await
            .unwrap();
    assert_eq!(
        (gone, ledger_gone),
        (None, None),
        "nothing from the failed run, not even the ledger, was committed"
    );
}

#[tokio::test]
async fn unreadable_input_is_reported_before_any_lock_or_change() {
    let t = new_db().await;
    let db = connect(&t).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("001_bad.sql"), [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(
        migrate::run(&db, dir.path()).await.unwrap_err(),
        DbError::Migration {
            file: "001_bad.sql".into(),
            why: "not valid UTF-8"
        }
    );
    assert!(matches!(
        migrate::run(&db, &dir.path().join("missing"))
            .await
            .unwrap_err(),
        DbError::Migration { .. }
    ));
    let ledger_exists: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('schema_migrations')::text")
            .fetch_one(&t.admin)
            .await
            .unwrap();
    assert_eq!(ledger_exists, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_replicas_apply_each_migration_exactly_once() {
    let t = new_db().await;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "001_runs.sql",
        "CREATE TABLE runs (id serial PRIMARY KEY, who text); INSERT INTO runs (who) VALUES ('m1');",
    );
    write(
        dir.path(),
        "002_more.sql",
        "INSERT INTO runs (who) VALUES ('m2'); CREATE INDEX runs_who ON runs (who);",
    );
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let (url, path) = (t.config(), dir.path().to_owned());
        tasks.push(tokio::spawn(async move {
            let db = Db::connect(&url).await.unwrap(); // a separate pool per "replica"
            migrate::run(&db, &path).await.unwrap()
        }));
    }
    let mut applied_total = 0;
    for h in tasks {
        applied_total += h.await.unwrap().applied.len();
    }
    assert_eq!(applied_total, 2, "across all replicas each file ran once");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM runs")
        .fetch_one(&t.admin)
        .await
        .unwrap();
    assert_eq!(rows, 2);
    assert_eq!(ledger(&t).await.len(), 2);
}

/// The REAL migration sets of the Python services, applied by the Rust runner to an empty
/// database as the unprivileged service role: it must succeed, record exactly the
/// checksums Python computes, be a no-op the second time, and leave RLS forced on every
/// table that carries an `org_isolation` policy.
#[tokio::test]
async fn the_real_python_service_migrations_apply_and_match_pythons_ledger() {
    let reference: serde_json::Value =
        serde_json::from_str(include_str!("data/py_migration_checksums.json")).unwrap();
    let py = reference["checksums"].as_object().unwrap();
    let services = [
        "task-svc",
        "sticky-svc",
        "telemetry-svc",
        "integrations-svc",
        "billing-svc",
        "email-worker",
        "auth-svc",
    ];
    let root = [
        "/services".to_owned(),
        format!("{}/../../../services", env!("CARGO_MANIFEST_DIR")),
    ]
    .into_iter()
    .map(std::path::PathBuf::from)
    .find(|p| p.join("task-svc/migrations").is_dir())
    .expect("legacy services/ tree not visible (BLISS_MOUNT_SERVICES=1)");

    let mut failures = Vec::new();
    for svc in services {
        let t = new_db().await;
        let db = connect(&t).await;
        let dir = root.join(svc).join("migrations");
        match migrate::run(&db, &dir).await {
            Err(e) => {
                failures.push(format!("{svc}: {e}"));
                continue;
            }
            Ok(r) => assert!(
                r.applied.len() >= 3 && r.changed_after_apply.is_empty(),
                "{svc}: {r:?}"
            ),
        }
        let l = ledger(&t).await;
        for (file, sum) in &l {
            assert_eq!(
                py[&format!("{svc}/migrations/{file}")].as_str().unwrap(),
                sum,
                "{svc}/{file}: ledger checksum differs from Python's"
            );
        }
        assert_eq!(
            migrate::run(&db, &dir).await.unwrap().applied.len(),
            0,
            "{svc}: second run must be a no-op"
        );
        let not_forced: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT c.relname FROM pg_policy p JOIN pg_class c ON c.oid = p.polrelid WHERE NOT (c.relrowsecurity AND c.relforcerowsecurity) ORDER BY 1",
        )
        .fetch_all(&t.admin)
        .await
        .unwrap();
        assert!(
            not_forced.is_empty(),
            "{svc}: tables with a policy but without ENABLE+FORCE RLS: {not_forced:?}"
        );
        let policies: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_policy")
            .fetch_one(&t.admin)
            .await
            .unwrap();
        eprintln!(
            "{svc}: {} migrations applied, {policies} RLS policies, all forced",
            l.len()
        );
    }
    assert!(
        failures.is_empty(),
        "real migrations that failed under the Rust runner: {failures:#?}"
    );
}
