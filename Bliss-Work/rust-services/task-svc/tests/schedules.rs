//! Schedule list / cancel / reschedule against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role)
//! with the real cryptor. Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_db::{OrgId, Tenant};
use common::{Harness, harness, principal};
use serde_json::json;
use task_svc::schedules::{cancel_schedule, list_schedules, update_schedule};
use uuid::Uuid;

struct Seed<'a> {
    org: Uuid,
    sender: Uuid,
    title: &'a str,
    kind: &'a str,
    next_run: &'a str,
    deadline_at: Option<&'a str>,
    deadline_rule: bool,
    assignee: Option<Uuid>,
}

async fn schedule(h: &Harness, s: Seed<'_>) -> Uuid {
    let id = Uuid::now_v7();
    let org_text = s.org.to_string();
    let mut tx = h.app.begin(Tenant::new(OrgId::new(s.org))).await.unwrap();
    let title = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some(s.title))
        .await
        .unwrap();
    let description = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some("details"))
        .await
        .unwrap();
    let assignee = s.assignee.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO user_projection (user_id, org_id, username, display_name) \
         VALUES ($1, $2, 'worker', 'Worker One') ON CONFLICT DO NOTHING",
    )
    .bind(assignee)
    .bind(s.org)
    .execute(tx.conn())
    .await
    .unwrap();
    let recurring = s.kind == "RECURRING";
    sqlx::query(
        "INSERT INTO task_schedules \
           (id, org_id, sender_id, title_enc, description_enc, assignee_ids, kind, scheduled_for, \
            start_at, frequency, frequency_interval, weekdays, end_condition, next_run_at, \
            deadline_at, deadline_kind, deadline_amount, deadline_unit, deadline_tz) \
         VALUES ($1, $2, $3, $4, $5, ARRAY[$6]::uuid[], $7, \
                 CASE WHEN $8 THEN NULL ELSE CAST($9 AS timestamptz) END, CAST($9 AS timestamptz), \
                 CASE WHEN $8 THEN 'WEEKLY' END, CASE WHEN $8 THEN 1 END, \
                 CASE WHEN $8 THEN ARRAY[1,3]::smallint[] ELSE '{}'::smallint[] END, 'NO_END', \
                 CAST($9 AS timestamptz), CAST($10 AS timestamptz), \
                 CASE WHEN $11 THEN 'RELATIVE' END, CASE WHEN $11 THEN 2 END, \
                 CASE WHEN $11 THEN 'HOURS' END, CASE WHEN $11 THEN 'Europe/London' END)",
    )
    .bind(id)
    .bind(s.org)
    .bind(s.sender)
    .bind(title)
    .bind(description)
    .bind(assignee)
    .bind(s.kind)
    .bind(recurring)
    .bind(s.next_run)
    .bind(s.deadline_at)
    .bind(s.deadline_rule)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

fn seed<'a>(org: Uuid, sender: Uuid, title: &'a str, kind: &'a str, next_run: &'a str) -> Seed<'a> {
    Seed {
        org,
        sender,
        title,
        kind,
        next_run,
        deadline_at: None,
        deadline_rule: false,
        assignee: None,
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn list_returns_only_the_callers_active_schedules_soonest_first_decrypted() {
    let h = harness().await;
    let (org, me, other) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let later = schedule(
        &h,
        seed(org, me, "later", "SCHEDULED", "2037-06-02T09:00:00Z"),
    )
    .await;
    let mut recurring = seed(org, me, "weekly", "RECURRING", "2037-06-01T09:00:00Z");
    recurring.deadline_rule = true;
    let soon = schedule(&h, recurring).await;
    let cancelled = schedule(
        &h,
        seed(org, me, "cancelled", "SCHEDULED", "2037-06-03T09:00:00Z"),
    )
    .await;
    schedule(
        &h,
        seed(
            org,
            other,
            "someone else's",
            "SCHEDULED",
            "2037-06-01T08:00:00Z",
        ),
    )
    .await;
    schedule(
        &h,
        seed(
            Uuid::now_v7(),
            me,
            "other org, same user id",
            "SCHEDULED",
            "2037-06-01T07:00:00Z",
        ),
    )
    .await;
    cancel_schedule(&h.app, &principal(me, org, "me"), &cancelled.to_string())
        .await
        .unwrap();

    let list = list_schedules(&h.app, &h.cryptor, &principal(me, org, "me"))
        .await
        .unwrap();
    let ids: Vec<&str> = list.iter().map(|s| s.schedule_id.as_str()).collect();
    assert_eq!(ids, [soon.to_string().as_str(), later.to_string().as_str()]);
    assert_eq!(list[0].title, "weekly");
    assert_eq!(list[0].description, "details");
    assert_eq!(list[0].kind, "RECURRING");
    assert_eq!(list[0].frequency.as_deref(), Some("WEEKLY"));
    assert_eq!(list[0].weekdays, vec![1, 3]);
    assert_eq!(list[0].next_run_at, "2037-06-01T09:00:00+00:00");
    assert_eq!(list[0].scheduled_for, None);
    let rule = list[0]
        .deadline_rule
        .as_ref()
        .expect("rule is read back as stored");
    assert_eq!(
        (
            rule.kind.as_str(),
            rule.amount,
            rule.unit.as_deref(),
            rule.time.as_deref(),
            rule.time_zone.as_str()
        ),
        ("RELATIVE", Some(2), Some("HOURS"), None, "Europe/London")
    );
    assert_eq!(list[0].assignees[0]["username"], "worker");
    assert_eq!(list[0].assignees[0]["displayName"], "Worker One");
    assert_eq!(list[0].channel_ids, Vec::<String>::new());
    assert_eq!(list[0].channel_id, None);
    assert_eq!(
        list[1].scheduled_for.as_deref(),
        Some("2037-06-02T09:00:00+00:00")
    );
    assert_eq!(list[1].deadline_rule, None);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn cancel_is_404_for_other_senders_other_orgs_and_repeats() {
    let h = harness().await;
    let (org, me, other) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let id = schedule(
        &h,
        seed(org, me, "mine", "SCHEDULED", "2037-06-01T09:00:00Z"),
    )
    .await;
    let text = id.to_string();

    for who in [
        principal(other, org, "other"),
        principal(me, Uuid::now_v7(), "elsewhere"),
    ] {
        let error = cancel_schedule(&h.app, &who, &text).await.unwrap_err();
        assert_eq!(
            (
                error.status(),
                error.body("")["error"]["message"].as_str().unwrap()
            ),
            (404, "schedule not found")
        );
    }
    let ok = cancel_schedule(&h.app, &principal(me, org, "me"), &text)
        .await
        .unwrap();
    assert_eq!(ok, json!({"scheduleId": text, "status": "CANCELLED"}));
    assert_eq!(
        cancel_schedule(&h.app, &principal(me, org, "me"), &text)
            .await
            .unwrap_err()
            .status(),
        404,
        "an already cancelled schedule is not found"
    );
    assert_eq!(
        cancel_schedule(&h.app, &principal(me, org, "me"), "not-a-uuid")
            .await
            .unwrap_err()
            .status(),
        500,
        "an unparsable id reaches PostgreSQL in the legacy service (HTTP 500)"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn reschedule_moves_the_run_and_respects_the_one_off_deadline() {
    let h = harness().await;
    let (org, me) = (Uuid::now_v7(), Uuid::now_v7());
    let who = principal(me, org, "me");
    let mut one_off = seed(org, me, "one-off", "SCHEDULED", "2037-06-01T09:00:00Z");
    one_off.deadline_at = Some("2037-06-10T09:00:00Z");
    let id = schedule(&h, one_off).await;
    let text = id.to_string();

    let ok = update_schedule(&h.app, &who, &text, "2037-06-05T10:00:00.000000+00:00")
        .await
        .unwrap();
    assert_eq!(ok, json!({"scheduleId": text, "status": "UPDATED"}));
    let list = list_schedules(&h.app, &h.cryptor, &who).await.unwrap();
    assert_eq!(list[0].next_run_at, "2037-06-05T10:00:00+00:00");
    assert_eq!(
        list[0].scheduled_for.as_deref(),
        Some("2037-06-05T10:00:00+00:00"),
        "a one-off schedule's scheduledFor follows nextRunAt"
    );

    // After the task's deadline: a 409 (the schedule exists), not a 404.
    let late = update_schedule(&h.app, &who, &text, "2037-06-11T10:00:00.000000+00:00")
        .await
        .unwrap_err();
    assert_eq!(late.status(), 409);
    assert_eq!(
        late.body("")["error"]["message"],
        "the new time must be before the task's deadline"
    );
    // An offset is honoured by the comparison: 2037-06-10T09:30+01:00 is 08:30Z, before the deadline.
    update_schedule(&h.app, &who, &text, "2037-06-10T09:30:00.000000+01:00")
        .await
        .unwrap();

    // Not the caller's, another org's, or unknown: 404.
    for stranger in [
        principal(Uuid::now_v7(), org, "x"),
        principal(me, Uuid::now_v7(), "y"),
    ] {
        let error = update_schedule(&h.app, &stranger, &text, "2037-06-05T10:00:00.000000+00:00")
            .await
            .unwrap_err();
        assert_eq!(error.status(), 404);
    }
}
