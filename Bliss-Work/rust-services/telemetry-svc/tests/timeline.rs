//! Timeline, sessions and roster against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role) with the real
//! cryptor. Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use bliss_db::{OrgId, Tenant};
use chrono::{DateTime, Duration, Utc};
use common::{Harness, harness};
use telemetry_svc::activity::{ActivityRow, insert_events};
use telemetry_svc::api::WriteLimits;
use telemetry_svc::timeline::{decode_cursor, roster, sessions_for, timeline};
use uuid::Uuid;

fn limits() -> WriteLimits {
    WriteLimits {
        first_beat_max_credit_ms: 120_000,
        max_new_sessions_per_minute: 10,
        max_clock_skew_future_seconds: 300,
        max_clock_backdate_seconds: 86_400,
        partition_days_ahead: 30,
    }
}

fn row(
    org: Uuid,
    user: Uuid,
    at: DateTime<Utc>,
    category: &str,
    action: &str,
    target: Option<&str>,
    detail: &[(&str, &str)],
) -> ActivityRow {
    ActivityRow {
        org_id: org,
        user_id: user,
        occurred_at: at.fixed_offset(),
        source: "web".into(),
        category: category.into(),
        action: action.into(),
        session_id: None,
        surface: None,
        target_kind: target.map(|_| "app".to_owned()),
        target_id: target.map(str::to_owned),
        duration_ms: Some(10),
        detail: detail
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<BTreeMap<_, _>>(),
        client_event_id: None,
    }
}

async fn store(h: &Harness, org: Uuid, rows: Vec<ActivityRow>) {
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    insert_events(&mut tx, &h.cryptor, &limits(), &rows)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

const IN_APP: [&str; 1] = ["blisswork.exe"];

async fn page(
    h: &Harness,
    org: Uuid,
    user: Uuid,
    before: Option<(DateTime<chrono::FixedOffset>, Uuid)>,
    limit: i64,
    category: Option<&str>,
) -> telemetry_svc::timeline::TimelinePage {
    let in_app: Vec<String> = IN_APP.iter().map(|s| (*s).to_owned()).collect();
    timeline(
        &h.app,
        &h.cryptor,
        org,
        &user.to_string(),
        before,
        limit,
        category,
        &in_app,
        7,
        Utc::now(),
    )
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn the_timeline_is_newest_first_keyset_paginated_and_stable_while_events_arrive() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let now = Utc::now();
    let rows: Vec<ActivityRow> = (0..5)
        .map(|n| {
            row(
                org,
                user,
                now - Duration::minutes(50 - n * 10),
                "navigation",
                &format!("page.view.{n}"),
                None,
                &[("route", "/secret")],
            )
        })
        .collect();
    store(&h, org, rows).await;

    let first = page(&h, org, user, None, 2, None).await;
    let actions: Vec<&str> = first.entries.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["page.view.4", "page.view.3"], "newest first");
    assert_eq!(
        first.entries[0].detail.as_ref().unwrap()["route"],
        "/secret",
        "the detail is decrypted"
    );
    assert!(first.entries[0].occurred_at.ends_with('Z'));
    let cursor = first.next_cursor.clone().expect("more rows");

    // An event arriving at the head mid-scroll must not shift the next page.
    store(
        &h,
        org,
        vec![row(
            org,
            user,
            now,
            "navigation",
            "page.view.new",
            None,
            &[],
        )],
    )
    .await;
    let second = page(&h, org, user, decode_cursor(&cursor), 2, None).await;
    let actions: Vec<&str> = second.entries.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["page.view.2", "page.view.1"]);
    let third = page(
        &h,
        org,
        user,
        decode_cursor(&second.next_cursor.clone().unwrap()),
        2,
        None,
    )
    .await;
    assert_eq!(third.entries.len(), 1);
    assert_eq!(third.next_cursor, None, "the walk runs out of rows");
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn filters_hide_heartbeats_and_mirror_rows_and_the_outside_view_excludes_blissworks_own_window()
 {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let now = Utc::now();
    store(
        &h,
        org,
        vec![
            row(
                org,
                user,
                now - Duration::minutes(10),
                "engagement",
                "attachment.opened",
                None,
                &[("filename", "a.pdf")],
            ),
            row(
                org,
                user,
                now - Duration::minutes(9),
                "app",
                "app.focus",
                Some("EXCEL.EXE"),
                &[],
            ),
            row(
                org,
                user,
                now - Duration::minutes(8),
                "app",
                "app.focus",
                Some("BlissWork.exe"),
                &[],
            ),
            row(
                org,
                user,
                now - Duration::minutes(7),
                "engagement",
                "idle.start",
                None,
                &[],
            ),
            row(
                org,
                user,
                now - Duration::minutes(6),
                "navigation",
                "page.view",
                None,
                &[],
            ),
            row(
                org,
                user,
                now - Duration::minutes(5),
                "navigation",
                "heartbeat",
                None,
                &[],
            ),
        ],
    )
    .await;
    // A derived file security row exists in the stream (written by the beacon, stored here directly).
    let mirror = row(
        org,
        user,
        now - Duration::minutes(10),
        "security",
        "file.opened",
        None,
        &[("filename", "a.pdf")],
    );
    store(&h, org, vec![mirror]).await;

    let all = page(&h, org, user, None, 50, None).await;
    let actions: Vec<&str> = all.entries.iter().map(|e| e.action.as_str()).collect();
    assert!(
        !actions.contains(&"heartbeat"),
        "liveness beats are never listed (not stored, and excluded for old rows)"
    );
    assert!(
        !actions.contains(&"file.opened"),
        "the mirror would read as every file opened twice"
    );
    assert!(actions.contains(&"attachment.opened"));

    let security = page(&h, org, user, None, 50, Some("security")).await;
    assert_eq!(
        security
            .entries
            .iter()
            .map(|e| e.action.as_str())
            .collect::<Vec<_>>(),
        ["file.opened"]
    );

    let outside = page(&h, org, user, None, 50, Some("outside")).await;
    let outside_actions: Vec<&str> = outside.entries.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        outside_actions,
        ["idle.start", "app.focus"],
        "EXCEL focus and the idle verb; BlissWork's own window is in-app time"
    );
    assert_eq!(outside.entries[1].target_id.as_deref(), Some("EXCEL.EXE"));
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn the_visible_window_and_org_user_isolation_are_enforced_server_side() {
    let h = harness().await;
    let (org, other_org, user, other_user) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let now = Utc::now();
    // `occurred_at` is clamped to one day back at ingest, so an OLD event is placed directly.
    let mut tx = h
        .admin
        .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    // `ensure_activity_partitions()` only creates [yesterday, today + N]; production still has older day partitions
    // until retention drops them, a fresh test database does not. Create the one 30-day-old day this row needs
    // (a test-setup gap, not a service defect: ingest never writes that far back).
    sqlx::query(
        "DO $$ DECLARE d date := ((now() AT TIME ZONE 'UTC') - interval '30 days')::date; \
         BEGIN EXECUTE format('CREATE TABLE IF NOT EXISTS %I PARTITION OF activity_events FOR VALUES FROM (%L) TO (%L)', \
                'activity_events_' || to_char(d, 'YYYYMMDD'), d, d + 1); END $$",
    )
    .execute(tx.conn())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO activity_events (id, org_id, user_id, occurred_at, source, category, action) \
                 VALUES ($1, $2, $3, now() - interval '30 days', 'web', 'navigation', 'ancient')",
    )
    .bind(Uuid::now_v7())
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    store(
        &h,
        org,
        vec![row(org, user, now, "navigation", "recent", None, &[])],
    )
    .await;
    store(
        &h,
        org,
        vec![row(
            org,
            other_user,
            now,
            "navigation",
            "colleague",
            None,
            &[],
        )],
    )
    .await;
    store(
        &h,
        other_org,
        vec![row(
            other_org,
            user,
            now,
            "navigation",
            "other-org",
            None,
            &[],
        )],
    )
    .await;

    let mine = page(&h, org, user, None, 50, None).await;
    assert_eq!(
        mine.entries
            .iter()
            .map(|e| e.action.as_str())
            .collect::<Vec<_>>(),
        ["recent"],
        "older than the window, another member's and another org's rows are absent"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn sessions_paginate_newest_first_and_the_roster_reports_presence() {
    let h = harness().await;
    let (org, user, idle_user) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let now = Utc::now();
    let mut tx = h
        .admin
        .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    for (n, who, seen_secs) in [(0, user, 30), (1, user, 400), (2, idle_user, 150)] {
        sqlx::query("INSERT INTO user_sessions (id, org_id, user_id, source, device_label, started_at, last_seen_at, active_ms, idle_ms) \
                     VALUES ($1, $2, $3, 'web', 'Chrome', now() - make_interval(mins => $4), now() - make_interval(secs => $5), 1000, 100)")
            .bind(Uuid::now_v7()).bind(org).bind(who).bind(n * 10_i32).bind(seen_secs as f64)
            .execute(tx.conn()).await.unwrap();
    }
    tx.commit().await.unwrap();

    let first = sessions_for(&h.app, org, &user.to_string(), None, 1, 7, now)
        .await
        .unwrap();
    assert_eq!(first.sessions.len(), 1);
    let next = sessions_for(
        &h.app,
        org,
        &user.to_string(),
        decode_cursor(&first.next_cursor.clone().unwrap()),
        1,
        7,
        now,
    )
    .await
    .unwrap();
    assert_eq!(next.sessions.len(), 1);
    assert_ne!(first.sessions[0].id, next.sessions[0].id);
    assert!(
        first.sessions[0].started_at > next.sessions[0].started_at,
        "newest first"
    );
    assert_eq!(next.next_cursor, None);

    let members = roster(&h.app, org, now, 7, 180).await.unwrap();
    let state_of = |who: Uuid| {
        members
            .iter()
            .find(|m| m.user_id == who.to_string())
            .map(|m| m.state.clone())
    };
    assert_eq!(
        state_of(idle_user).as_deref(),
        Some("idle"),
        "open, last beat 150 s ago"
    );
    assert!(state_of(user).is_some());
    assert_eq!(members.len(), 2, "user ids only, one row per member");
}
