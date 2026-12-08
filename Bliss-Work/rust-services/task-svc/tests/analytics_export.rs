//! PostgreSQL-side date arithmetic of the analytics overview and the export query, against real
//! PostgreSQL (owner decision D-C1: this is the arithmetic that replaces a date-time crate). Run through
//! `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_db::{OrgId, Tenant};
use common::harness;
use sqlx::Row;
use task_svc::analytics::{ALL_TIME_RANGE_SQL, RANGE_SQL, lifetime_project_sql, open_projects_sql};
use task_svc::export::{Scope, export_sql};
use uuid::Uuid;

async fn range(
    h: &common::Harness,
    from: Option<&str>,
    to: Option<&str>,
) -> (String, String, String, String, String) {
    let mut tx = h
        .app
        .begin(Tenant::new(OrgId::new(Uuid::now_v7())))
        .await
        .unwrap();
    let row = sqlx::query(RANGE_SQL)
        .bind(from)
        .bind(to)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    let get = |name: &str| row.try_get::<String, _>(name).unwrap();
    (
        get("start_day"),
        get("end_day"),
        get("start_ts"),
        get("end_ts"),
        get("prev_start_ts"),
    )
}

#[tokio::test]
#[ignore = "needs the isolated PostgreSQL from run-postgres-tests.sh"]
async fn overview_range_defaults_swaps_caps_and_builds_the_previous_window() {
    let h = harness().await;
    // Explicit range: the end bound is the midnight AFTER the last day; the previous window is equally long.
    let (s, e, st, et, prev) = range(&h, Some("2026-11-01"), Some("2026-11-10")).await;
    assert_eq!((s.as_str(), e.as_str()), ("2026-11-01", "2026-11-10"));
    assert!(st.starts_with("2026-11-01 00:00:00") && et.starts_with("2026-11-11 00:00:00"));
    assert!(prev.starts_with("2026-10-22 00:00:00"), "{prev}");
    // Reversed pair is swapped.
    let (s, e, ..) = range(&h, Some("2026-11-10"), Some("2026-11-01")).await;
    assert_eq!((s.as_str(), e.as_str()), ("2026-11-01", "2026-11-10"));
    // Over 400 days keeps the last 400.
    let (s, e, ..) = range(&h, Some("2020-01-01"), Some("2026-11-10")).await;
    assert_eq!(e, "2026-11-10");
    assert_eq!(s, "2025-10-06");
    // Only `to`: 30 days ending there (start = end - 29). Only `from`: ends today (UTC), 30 days default
    // does not apply to the start.
    let (s, e, ..) = range(&h, None, Some("2026-11-30")).await;
    assert_eq!((s.as_str(), e.as_str()), ("2026-11-01", "2026-11-30"));
    // A leap day is a real date for PostgreSQL as it is for Python.
    let (s, ..) = range(&h, Some("2028-02-29"), Some("2028-03-01")).await;
    assert_eq!(s, "2028-02-29");
}

#[tokio::test]
#[ignore = "needs the isolated PostgreSQL from run-postgres-tests.sh"]
async fn export_sql_prepares_for_every_scope_and_bound_combination() {
    let h = harness().await;
    let org = Uuid::now_v7();
    let me = Uuid::now_v7();
    for scope in [Scope::Sent, Scope::Received, Scope::All] {
        for (from, to) in [(false, false), (true, false), (false, true), (true, true)] {
            let sql = export_sql(scope, from, to);
            let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
            let mut query = sqlx::query(&sql).bind(org).bind(me).bind(5000_i64);
            if from {
                query = query.bind("2026-11-01 00:00:00.000000+00:00");
            }
            if to {
                query = query.bind("2026-11-30 00:00:00.000000+00:00");
            }
            let rows = query.fetch_all(tx.conn()).await.unwrap();
            assert!(rows.is_empty());
        }
    }
}

/// `allTime=true`: with no task visible to the caller the range is the single day `to`, `from` is not a
/// parameter at all, and the previous window is empty (`prev_start_ts == start_ts`). The earliest-task branch
/// needs seeded tasks and is covered by the legacy integration tests this ports (see the migration doc).
#[tokio::test]
#[ignore = "needs the isolated PostgreSQL from run-postgres-tests.sh"]
async fn all_time_range_on_an_empty_scope_is_one_day_with_an_empty_baseline() {
    let h = harness().await;
    let org = Uuid::now_v7();
    let me = Uuid::now_v7();
    for (to, project, is_admin) in [
        (Some("2026-11-10"), None, true),
        (Some("2026-11-10"), Some(Uuid::now_v7()), false),
        (None, None, false),
    ] {
        let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        let row = sqlx::query(ALL_TIME_RANGE_SQL)
            .bind(org)
            .bind(to)
            .bind(me)
            .bind(project)
            .bind(is_admin)
            .fetch_one(tx.conn())
            .await
            .unwrap();
        let get = |name: &str| row.try_get::<String, _>(name).unwrap();
        assert_eq!(get("start_day"), get("end_day"));
        if let Some(to) = to {
            assert_eq!(get("end_day"), to);
            assert!(get("end_ts").starts_with("2026-11-11 00:00:00"));
        }
        assert_eq!(get("prev_start_ts"), get("start_ts"));
    }
}

/// The two extra project-performance statements prepare and return nothing for an empty org.
#[tokio::test]
#[ignore = "needs the isolated PostgreSQL from run-postgres-tests.sh"]
async fn project_performance_statements_prepare_against_the_schema() {
    let h = harness().await;
    let org = Uuid::now_v7();
    let me = Uuid::now_v7();
    for is_admin in [true, false] {
        let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        let open = sqlx::query(&open_projects_sql())
            .bind(org)
            .bind("2026-11-01 00:00:00+00")
            .bind("2026-11-08 00:00:00+00")
            .bind(me)
            .bind(None::<Uuid>)
            .bind(is_admin)
            .fetch_all(tx.conn())
            .await
            .unwrap();
        assert!(open.is_empty());
        let lifetime = sqlx::query(&lifetime_project_sql())
            .bind(org)
            .bind(&[Uuid::now_v7()][..])
            .bind(me)
            .bind(is_admin)
            .fetch_all(tx.conn())
            .await
            .unwrap();
        assert!(lifetime.is_empty());
    }
}

/// The whole-history per-task SQL (`lifetime_project_sql`, built on `lifecycle::PER_TASK_COUNTS_SQL`) against
/// real rows, classified by the shared rule: completed and ignored tasks are both closed and counted apart,
/// a task somebody Left stays open, and an ignored task put back to SENT (a reassignment) is active again.
#[tokio::test]
#[ignore = "needs the isolated PostgreSQL from run-postgres-tests.sh"]
async fn lifetime_per_task_counts_close_completed_and_ignored_tasks_and_reopen_a_reassigned_one() {
    use task_svc::lifecycle::{Tally, classify};

    let h = harness().await;
    let (org, sender, project) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    // (statuses of the task's assignee rows) — 5 completed, 3 ignored, 1 left-only, 1 active.
    let mut layout: Vec<Vec<&str>> = vec![vec!["COMPLETED"]; 5];
    layout.extend(vec![vec!["IGNORED"]; 3]);
    layout.push(vec!["LEFT", "IGNORED"]);
    layout.push(vec!["SENT"]);
    let mut tasks = Vec::new();
    {
        let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        sqlx::query(
            "INSERT INTO projects (id, org_id, name_enc, name_hash, channel_id, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(project)
        .bind(org)
        .bind(vec![1_u8])
        .bind(vec![7_u8; 32])
        .bind(Uuid::now_v7())
        .bind(sender)
        .execute(tx.conn())
        .await
        .unwrap();
        for statuses in &layout {
            let task = Uuid::now_v7();
            tasks.push(task);
            sqlx::query(
                "INSERT INTO tasks (id, org_id, sender_id, title_enc, project_id) VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(task)
            .bind(org)
            .bind(sender)
            .bind(vec![1_u8])
            .bind(project)
            .execute(tx.conn())
            .await
            .unwrap();
            for status in statuses {
                sqlx::query(
                    "INSERT INTO task_assignees (task_id, org_id, assignee_id, status) \
                     VALUES ($1, $2, $3, CAST($4 AS assignee_status))",
                )
                .bind(task)
                .bind(org)
                .bind(Uuid::now_v7())
                .bind(*status)
                .execute(tx.conn())
                .await
                .unwrap();
            }
        }
        tx.commit().await.unwrap();
    }

    async fn tally(h: &common::Harness, org: Uuid, me: Uuid, project: Uuid) -> Tally {
        let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        let rows = sqlx::query(&lifetime_project_sql())
            .bind(org)
            .bind(&[project][..])
            .bind(me)
            .bind(true)
            .fetch_all(tx.conn())
            .await
            .unwrap();
        let mut tally = Tally::default();
        for row in &rows {
            tally.record(classify(
                row.try_get("remaining").unwrap(),
                row.try_get("remaining_incomplete").unwrap(),
                row.try_get("left_count").unwrap(),
            ));
        }
        tally
    }

    let before = tally(&h, org, sender, project).await;
    assert_eq!(
        (before.total, before.completed, before.ignored, before.abandoned, before.in_progress),
        (10, 5, 3, 1, 1)
    );
    assert_eq!(before.lifecycle_rate(), 80.0);
    assert_eq!(before.work_rate(), 50.0);

    // Reassign one ignored task: its row goes back to SENT (what reassign.rs does), so it is active again.
    {
        let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        sqlx::query("UPDATE task_assignees SET status = 'SENT' WHERE task_id = $1")
            .bind(tasks[5])
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let after = tally(&h, org, sender, project).await;
    assert_eq!(
        (after.total, after.completed, after.ignored, after.abandoned, after.in_progress),
        (10, 5, 2, 1, 2)
    );
    assert_eq!(after.lifecycle_rate(), 70.0);
}
