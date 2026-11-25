#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bliss_auth::authenticate::{Authenticator, Principal};
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, GuardOptions};
use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use bliss_redis::Redis;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use sqlx::Row;
use telemetry_svc::api::{ApiState, AuthFlow};
use telemetry_svc::config::Config;
use telemetry_svc::intervals::{
    AwayReason, Evidence, IntervalBatch, IntervalSource, IntervalState, Platform, WireInterval,
    ingest_batch,
};
use uuid::Uuid;

async fn databases() -> (Db, Db) {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_max_level(tracing::Level::ERROR)
        .try_init();
    let admin_url = std::env::var("BLISS_TEST_TELEMETRY_ADMIN_URL")
        .expect("BLISS_TEST_TELEMETRY_ADMIN_URL must name throwaway PostgreSQL");
    let app_url = std::env::var("BLISS_TEST_TELEMETRY_APP_URL")
        .expect("BLISS_TEST_TELEMETRY_APP_URL must name throwaway PostgreSQL");
    assert!(
        admin_url.contains("telemetry-test"),
        "isolated admin DSN required"
    );
    assert!(
        app_url.contains("telemetry-test"),
        "isolated app DSN required"
    );

    let mut admin_config = DbConfig::new("telemetry-svc-test-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config)
        .await
        .expect("admin database connection");
    bliss_db::migrate::run(&admin, Path::new("/services/telemetry-svc/migrations"))
        .await
        .expect("legacy telemetry-svc migrations");
    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        sqlx::query("GRANT USAGE ON SCHEMA public TO telemetry_app_test")
            .execute(tx.conn())
            .await
            .unwrap();
        sqlx::query(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO telemetry_app_test",
        )
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    let app = Db::connect(&DbConfig::new("telemetry-svc-test-app", app_url))
        .await
        .expect("non-BYPASSRLS application role");
    (admin, app)
}

fn app_state(db: Db, max_intervals: usize, max_devices: usize) -> ApiState {
    let config =
        Config::from_env(&Env::from_pairs([("TB_ENV", "development")])).expect("test config");
    let guard = AuthzGuard::<Redis>::disabled(GuardOptions::new("telemetry-svc-test"));
    let jwks = JwksCache::new(
        HttpJwksFetcher::new("http://127.0.0.1:1/jwks", Duration::from_secs(1)),
        JwksConfig::default(),
    );
    let auth: AuthFlow = Authenticator::new(jwks, guard, "task-board");
    let mut state = ApiState::from_config(db, Arc::new(auth), reqwest::Client::new(), &config);
    state.max_intervals_per_user_day = max_intervals;
    state.max_devices_per_user = max_devices;
    state
}

fn principal(org_id: Uuid, user_id: Uuid) -> Principal {
    Principal {
        user_id: user_id.to_string(),
        org_id: org_id.to_string(),
        roles: vec!["member".to_owned()],
        username: "telemetry-test-user".to_owned(),
        session_id: Some(Uuid::from_u128(0x55).to_string()),
    }
}

fn interval(
    id: Uuid,
    state: IntervalState,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> WireInterval {
    WireInterval {
        id,
        state,
        source: IntervalSource::CursorPrimary,
        started_at: start,
        ended_at: end,
        confidence: 90,
        evidence: vec![Evidence::Key, Evidence::Meeting],
        task_id: None,
        reason: (state == IntervalState::Away).then_some(AwayReason::Lock),
    }
}

fn batch(device_id: Uuid, now: DateTime<Utc>, intervals: Vec<WireInterval>) -> IntervalBatch {
    IntervalBatch {
        device_id,
        batch_id: Uuid::now_v7(),
        client_now: now,
        platform: Platform::Windows,
        intervals,
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn real_postgres_interval_ingest_is_idempotent_tenant_scoped_and_session_linked() {
    let (admin, app) = databases().await;
    let org_id = Uuid::now_v7();
    let other_org = Uuid::now_v7();
    let user_id = Uuid::now_v7();
    let device_id = Uuid::now_v7();
    let task_id = Uuid::now_v7();
    let now = Utc::now();
    let start = now - ChronoDuration::minutes(20);
    let intervals = vec![
        interval(
            Uuid::now_v7(),
            IntervalState::Active,
            start,
            start + ChronoDuration::minutes(5),
        ),
        interval(
            Uuid::now_v7(),
            IntervalState::Idle,
            start + ChronoDuration::minutes(5),
            start + ChronoDuration::minutes(10),
        ),
        {
            let mut focused = interval(
                Uuid::now_v7(),
                IntervalState::Focus,
                start + ChronoDuration::minutes(10),
                start + ChronoDuration::minutes(15),
            );
            focused.task_id = Some(task_id);
            focused
        },
    ];
    let body = batch(device_id, now, intervals);
    let principal = principal(org_id, user_id);
    let state = app_state(app.clone(), 10_000, 20);

    let first = ingest_batch(&state, org_id, user_id, &principal, body.clone(), now)
        .await
        .unwrap();
    assert_eq!(
        (first.accepted, first.duplicates, first.rejected.len()),
        (3, 0, 0)
    );
    assert_eq!(first.unattributed, vec![body.intervals[2].id.to_string()]);

    let second = ingest_batch(&state, org_id, user_id, &principal, body, now)
        .await
        .unwrap();
    assert_eq!((second.accepted, second.duplicates), (0, 3));

    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let rows = sqlx::query(
        "SELECT state, task_id, auth_session_id FROM activity_intervals \
         WHERE org_id = $1 AND user_id = $2 ORDER BY started_at",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].try_get::<String, _>("state").unwrap(), "ACTIVE");
    assert_eq!(rows[1].try_get::<String, _>("state").unwrap(), "IDLE");
    assert_eq!(rows[2].try_get::<String, _>("state").unwrap(), "ACTIVE");
    assert!(
        rows[2]
            .try_get::<Option<Uuid>, _>("task_id")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        rows[0]
            .try_get::<Option<Uuid>, _>("auth_session_id")
            .unwrap(),
        principal
            .session_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .unwrap()
    );

    let counters = sqlx::query(
        "SELECT accepted, rejected, quota_hits FROM activity_ingest_counters \
         WHERE org_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(counters.try_get::<i32, _>("accepted").unwrap(), 6);
    assert_eq!(counters.try_get::<i32, _>("rejected").unwrap(), 0);
    assert_eq!(counters.try_get::<i32, _>("quota_hits").unwrap(), 0);
    tx.commit().await.unwrap();

    let mut other_tenant = app.begin(Tenant::new(OrgId::new(other_org))).await.unwrap();
    let hidden: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM activity_intervals WHERE org_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_one(other_tenant.conn())
    .await
    .unwrap();
    assert_eq!(hidden, 0, "RLS must hide another org's intervals");
    other_tenant.commit().await.unwrap();

    admin.close().await;
    app.close().await;
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn real_postgres_interval_limits_refuse_device_and_quota_overages() {
    let (admin, app) = databases().await;
    let org_id = Uuid::now_v7();
    let user_id = Uuid::now_v7();
    let first_device = Uuid::now_v7();
    let now = Utc::now();
    let start = now - ChronoDuration::minutes(20);
    let state = app_state(app.clone(), 1, 1);
    let principal = principal(org_id, user_id);

    let first = ingest_batch(
        &state,
        org_id,
        user_id,
        &principal,
        batch(
            first_device,
            now,
            vec![
                interval(
                    Uuid::now_v7(),
                    IntervalState::Active,
                    start,
                    start + ChronoDuration::minutes(1),
                ),
                interval(
                    Uuid::now_v7(),
                    IntervalState::Idle,
                    start + ChronoDuration::minutes(1),
                    start + ChronoDuration::minutes(2),
                ),
            ],
        ),
        now,
    )
    .await
    .unwrap();
    assert_eq!(first.accepted, 1);
    assert_eq!(
        first
            .rejected
            .iter()
            .map(|rejection| rejection.reason)
            .collect::<Vec<_>>(),
        vec!["daily_quota"]
    );

    let second = ingest_batch(
        &state,
        org_id,
        user_id,
        &principal,
        batch(
            Uuid::now_v7(),
            now,
            vec![interval(
                Uuid::now_v7(),
                IntervalState::Active,
                start + ChronoDuration::minutes(2),
                start + ChronoDuration::minutes(3),
            )],
        ),
        now,
    )
    .await
    .unwrap();
    assert_eq!(second.accepted, 0);
    assert_eq!(second.rejected[0].reason, "device_limit");

    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let counters = sqlx::query(
        "SELECT accepted, rejected, quota_hits FROM activity_ingest_counters \
         WHERE org_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(counters.try_get::<i32, _>("accepted").unwrap(), 1);
    assert_eq!(counters.try_get::<i32, _>("rejected").unwrap(), 2);
    assert_eq!(counters.try_get::<i32, _>("quota_hits").unwrap(), 1);
    tx.commit().await.unwrap();
    admin.close().await;
    app.close().await;
}
