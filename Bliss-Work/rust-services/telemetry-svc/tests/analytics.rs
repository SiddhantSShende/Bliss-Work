//! Analytics routes' data layer against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role).
//! Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_db::system::SystemPurpose;
use chrono::NaiveDate;
use common::{Harness, harness};
use telemetry_svc::analytics::{export_rows, member_summary_for, org_summary_for};
use telemetry_svc::reconcile::UtcZone;
use telemetry_svc::reconcile_store::{StoreSettings, rollup_reconciled};
use uuid::Uuid;

const STORE: StoreSettings = StoreSettings {
    meeting_stint_max_hours: 8,
    late_keep_days: 29,
};

fn d(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
}

/// One stored daily row: legacy counters, or (reconciled = true) the rec_* figures as well.
async fn daily(h: &Harness, org: Uuid, user: Uuid, day: &str, active: i64, reconciled: bool) {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO activity_daily (org_id, user_id, day, active_ms, idle_ms, online_ms, sessions_count, \
             events_count, by_surface, by_action, by_hour, first_seen_at, last_seen_at, \
             rec_active_ms, rec_idle_ms, rec_away_ms, rec_meeting_ms, rec_task_active_ms, rec_unknown_ms, \
             rec_online_ms, rec_by_source, rec_by_hour, rec_by_task, rec_anomalies, reconciled_at) \
         VALUES ($1, $2, CAST($3 AS date), $4, 10, $4 + 10, 2, 5, '{\"chat\": 3, \"tasks\": 8}', '{}', '{\"9\": 100}', \
                 now() - interval '1 day', now(), \
                 CASE WHEN $5 THEN $4 END, CASE WHEN $5 THEN 20 END, CASE WHEN $5 THEN 30 END, \
                 CASE WHEN $5 THEN 40 END, CASE WHEN $5 THEN 50 END, CASE WHEN $5 THEN 60 END, \
                 CASE WHEN $5 THEN $4 + 110 END, \
                 CASE WHEN $5 THEN '{\"cursor_primary\": {\"ACTIVE\": 1}}'::jsonb END, \
                 CASE WHEN $5 THEN '{\"14\": 1}'::jsonb END, CASE WHEN $5 THEN '{}'::jsonb END, \
                 CASE WHEN $5 THEN '[]'::jsonb END, CASE WHEN $5 THEN now() END)",
    )
    .bind(org)
    .bind(user)
    .bind(day)
    .bind(active)
    .bind(reconciled)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_member_summary_reads_only_that_members_rows_in_the_callers_org() {
    let h = harness().await;
    let (org, other_org, me, colleague) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    daily(&h, org, me, "2026-01-05", 1000, false).await;
    daily(&h, org, me, "2026-01-06", 2000, true).await;
    daily(&h, org, colleague, "2026-01-05", 9999, false).await;
    daily(&h, other_org, me, "2026-01-05", 7777, false).await; // same user id, other org

    let summary = member_summary_for(
        &h.app,
        &UtcZone,
        &STORE,
        &[],
        org,
        &me.to_string(),
        d("2026-01-01"),
        d("2026-01-31"),
        d("2026-02-20"),
    )
    .await
    .unwrap();
    assert_eq!(summary.user_id, me.to_string());
    assert_eq!(summary.days.len(), 2);
    assert_eq!(
        (summary.total_active_ms, summary.measurement.as_str()),
        (3000, "mixed"),
        "no other member's or org's rows"
    );
    assert_eq!(summary.days[0].measurement, "legacy");
    assert_eq!(summary.days[1].measurement, "reconciled");

    // A range with no stored rows is a valid, empty summary (not an error).
    let empty = member_summary_for(
        &h.app,
        &UtcZone,
        &STORE,
        &[],
        org,
        &me.to_string(),
        d("2025-01-01"),
        d("2025-01-31"),
        d("2026-02-20"),
    )
    .await
    .unwrap();
    assert!(empty.days.is_empty());
    assert_eq!(
        (empty.total_active_ms, empty.measurement.as_str()),
        (0, "legacy")
    );

    // An id that is not a UUID is an unhandled database error in the legacy service (HTTP 500).
    let error = member_summary_for(
        &h.app,
        &UtcZone,
        &STORE,
        &[],
        org,
        "nope",
        d("2026-01-01"),
        d("2026-01-31"),
        d("2026-02-20"),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status(), 500);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn the_org_grid_lists_every_member_once_and_never_another_org() {
    let h = harness().await;
    let (org, other_org, a, b) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    daily(&h, org, a, "2026-01-05", 100, false).await;
    daily(&h, org, a, "2026-01-06", 100, true).await;
    daily(&h, org, b, "2026-01-05", 300, false).await;
    daily(&h, other_org, Uuid::now_v7(), "2026-01-05", 5000, false).await;

    let (members, days) = org_summary_for(
        &h.app,
        &UtcZone,
        org,
        d("2026-01-01"),
        d("2026-01-31"),
        d("2026-02-20"),
    )
    .await
    .unwrap();
    let mut ids: Vec<String> = members.iter().map(|m| m.user_id.clone()).collect();
    ids.sort();
    let mut expected = vec![a.to_string(), b.to_string()];
    expected.sort();
    assert_eq!(ids, expected);
    assert_eq!(days.len(), 2);
    assert_eq!(days[0].day, "2026-01-05");
    assert_eq!(days[0].active_ms, 400, "summed across members, org-only");
    assert_eq!(days[0].measurement, "legacy");
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn the_export_is_flat_newest_first_scoped_and_labels_the_measurement() {
    let h = harness().await;
    let (org, other_org, me, colleague) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    daily(&h, org, me, "2026-01-05", 1000, false).await;
    daily(&h, org, me, "2026-01-06", 2000, true).await;
    daily(&h, org, colleague, "2026-01-06", 500, false).await;
    daily(&h, other_org, me, "2026-01-06", 8888, false).await;

    let mine = export_rows(&h.app, org, Some(me), d("2026-01-01"), d("2026-01-31"))
        .await
        .unwrap();
    assert_eq!(
        mine.iter().map(|r| r.day.as_str()).collect::<Vec<_>>(),
        ["2026-01-06", "2026-01-05"]
    );
    assert_eq!(
        (
            mine[0].measurement.as_str(),
            mine[0].active_ms,
            mine[0].away_ms,
            mine[0].meeting_ms
        ),
        ("reconciled", 2000, 30, 40)
    );
    assert_eq!(
        (
            mine[1].measurement.as_str(),
            mine[1].active_ms,
            mine[1].away_ms
        ),
        ("legacy", 1000, 0),
        "a legacy day exports 0 for the reconciled-only columns"
    );
    assert_eq!(mine[1].top_surface.as_deref(), Some("tasks"));
    assert!(mine[1].first_seen_at.as_deref().unwrap().ends_with('Z'));

    let all = export_rows(&h.app, org, None, d("2026-01-01"), d("2026-01-31"))
        .await
        .unwrap();
    assert_eq!(all.len(), 3, "the whole org, never another org's rows");
}

/// One stored raw interval (what the desktop uploads), inserted as the system worker would see it.
async fn interval(
    h: &Harness,
    org: Uuid,
    user: Uuid,
    device: Uuid,
    source: &str,
    state: &str,
    from: &str,
    to: &str,
) {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO activity_intervals (id, org_id, user_id, device_id, source, state, started_at, ended_at, \
             confidence, platform) \
         VALUES ($1, $2, $3, $4, $5, $6, CAST($7 AS timestamptz), CAST($8 AS timestamptz), 90, 'windows')",
    )
    .bind(Uuid::now_v7())
    .bind(org)
    .bind(user)
    .bind(device)
    .bind(source)
    .bind(state)
    .bind(from)
    .bind(to)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn roll(h: &Harness, day: &str) {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    rollup_reconciled(&mut tx, &UtcZone, &STORE, d(day))
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn rollup_stores_half_hour_slots_that_reconcile_with_active_and_survive_a_rerun() {
    let h = harness().await;
    let (org, user, device) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    // 09:00-10:00 seen by the cursor engine, 09:30-10:30 by the legacy OS sampler on the same device (so 09:00-10:30
    // is ACTIVE once, not 90 + 60), plus a stretch that crosses UTC midnight.
    interval(
        &h,
        org,
        user,
        device,
        "cursor_primary",
        "ACTIVE",
        "2026-12-01T09:00:00Z",
        "2026-12-01T10:00:00Z",
    )
    .await;
    interval(
        &h,
        org,
        user,
        device,
        "legacy_os",
        "ACTIVE",
        "2026-12-01T09:30:00Z",
        "2026-12-01T10:30:00Z",
    )
    .await;
    interval(
        &h,
        org,
        user,
        device,
        "cursor_primary",
        "ACTIVE",
        "2026-12-01T23:45:00Z",
        "2026-12-02T00:15:00Z",
    )
    .await;

    // Rolling a day up twice must give the same rows, not doubled ones.
    roll(&h, "2026-12-01").await;
    roll(&h, "2026-12-01").await;
    roll(&h, "2026-12-02").await;

    let summary = member_summary_for(
        &h.app,
        &UtcZone,
        &STORE,
        &[],
        org,
        &user.to_string(),
        d("2026-12-01"),
        d("2026-12-02"),
        d("2026-12-20"),
    )
    .await
    .unwrap();
    const MIN: i64 = 60_000;
    assert_eq!(
        (summary.time_zone.as_str(), summary.bucket_size_minutes),
        ("UTC", 30)
    );
    assert_eq!(
        summary.days[0].active_ms,
        105 * MIN,
        "90 minutes once, plus the 15 before midnight"
    );
    let first = summary.daily_slots[0].active_slots.as_ref().unwrap();
    assert_eq!(first.len(), 48);
    assert_eq!(
        (first[18], first[19], first[20], first[47]),
        (30 * MIN, 30 * MIN, 30 * MIN, 15 * MIN)
    );
    assert_eq!(
        first.iter().sum::<i64>(),
        summary.days[0].active_ms,
        "slots reconcile with the reconciled total"
    );
    let second = summary.daily_slots[1].active_slots.as_ref().unwrap();
    assert_eq!(
        (second[0], second.iter().sum::<i64>()),
        (15 * MIN, summary.days[1].active_ms)
    );
    assert_eq!(summary.daily_slots[0].starts_at, "2026-12-01T00:00:00.000Z");
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_reconciled_day_without_stored_slots_reads_as_not_measured() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    daily(&h, org, user, "2026-11-20", 3_600_000, true).await; // reconciled, rec_by_slot NULL (pre-0015)
    daily(&h, org, user, "2026-11-21", 1_000, false).await; // legacy
    let summary = member_summary_for(
        &h.app,
        &UtcZone,
        &STORE,
        &[],
        org,
        &user.to_string(),
        d("2026-11-20"),
        d("2026-11-21"),
        d("2026-12-20"),
    )
    .await
    .unwrap();
    let kinds: Vec<(bool, &str)> = summary
        .daily_slots
        .iter()
        .map(|day| (day.active_slots.is_some(), day.measurement.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [(false, "reconciled"), (false, "legacy")],
        "NULL stays NULL: nothing is invented from rec_by_hour"
    );
}
