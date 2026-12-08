//! Meeting lifecycle against a REAL PostgreSQL, with row-level security actually enforcing.
//!
//! These are the Rust counterpart of the Go store/API lifecycle tests, written as behavioural references NOT as proof the Rust SQL is
//! right: every statement under test here is the Rust one (`store/calls_sweep.rs`, `store/calls_write.rs`), run through the real
//! `bliss_db` system scope as a role that is neither superuser nor `BYPASSRLS`.
//!
//! Isolation: one migrated TEMPLATE database per run, one fresh COPY per test. The sweeps are cross-org by design (they look at every
//! call in the database), so tests sharing a database would end each other's calls; separate databases make them parallel-safe.
//!
//! Run with `tests/run-pg-tests.sh` (throwaway Postgres on a network with no route out). With `--features pg-tests` and no database
//! the tests FAIL; they never skip silently.
//!
//! Env: `MSG_PG_HOST`, `MSG_PG_ADMIN_PW` (superuser, seeding and ground truth only), `MSG_PG_APP_PW` (the service role `messaging_user`),
//! `MSG_PG_MIGRATIONS` (directory of `services/messaging-svc/migrations`).
#![cfg(feature = "pg-tests")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bliss_db::{Db, DbConfig};
use messaging_svc::calls_sweeper::reconcile_presence;
use messaging_svc::config::DataConfig;
use messaging_svc::livekit::{ParticipantLister, RoomParticipant};
use messaging_svc::store::Store;
use messaging_svc::store::calls::CallDto;
use messaging_svc::store::calls_sweep::{
    MEETING_RECONNECT_GRACE_SECONDS, OVERDUE_SWEEP_LIMIT, RoomFinishedOutcome,
    set_presence_reconcile,
};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::sync::OnceCell;
use uuid::Uuid;

const GRACE: i32 = MEETING_RECONNECT_GRACE_SECONDS;

fn var(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| {
        panic!("{key} is not set: run tests/run-pg-tests.sh (it starts an isolated Postgres)")
    })
}

fn opts(db: &str, user: &str, pw: &str) -> PgConnectOptions {
    PgConnectOptions::new()
        .host(&var("MSG_PG_HOST"))
        .username(user)
        .password(pw)
        .database(db)
}

fn app_url(db: &str) -> String {
    format!(
        "postgres://messaging_user:{}@{}/{db}",
        var("MSG_PG_APP_PW"),
        var("MSG_PG_HOST")
    )
}

async fn admin_pool(db: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(4)
        .connect_with(opts(db, "postgres", &var("MSG_PG_ADMIN_PW")))
        .await
        .expect("connect as the test superuser")
}

fn cryptor() -> Arc<messaging_svc::crypto_boundary::MessagingCryptor> {
    let data = DataConfig {
        kek_provider: "dev".into(),
        master_passphrase: "pg-test-passphrase".into(),
        master_salt: "0123456789abcdef".into(),
        kek_version: 1,
        dek_cache_ttl_seconds: 60.0,
        kms_backend: String::new(),
        kms_key_id: String::new(),
        vault_addr: String::new(),
        vault_token: String::new(),
    };
    Arc::new(messaging_svc::crypto_boundary::build(&data).expect("dev KEK"))
}

static TEMPLATE: OnceCell<String> = OnceCell::const_new();
static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Creates (once per run) a database with every messaging migration applied, as the service role.
async fn template() -> &'static str {
    TEMPLATE
        .get_or_init(|| async {
            let name = "msg_tpl".to_owned();
            let admin = admin_pool("postgres").await;
            sqlx::query(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")).execute(&admin).await.unwrap();
            sqlx::query(&format!("CREATE DATABASE {name} OWNER messaging_user")).execute(&admin).await.unwrap();
            // The service role (not a superuser, not BYPASSRLS) applies every migration, ONE TRANSACTION PER FILE with the bypass freshly on.
            // `bliss_db::migrate::run` cannot do this on an EMPTY database: it applies the files in one transaction, and
            // 0012_channel_roles.sql ends its backfill with a hard `set_config('app.bypass_rls', 'off')`, which leaves the bypass off for
            // 0020_hide_chat_inbox_items.sql later in that same transaction - which refuses to run without it. Deployed databases never meet
            // this (0012 is long in the ledger and does not re-run); a first boot against an empty database does. The Go harness
            // (internal/store/calls_lifecycle_db_test.go) works around the identical defect in `Store.Migrate`; both are real, both are out
            // of scope here, and both are recorded in the final report.
            let app = PgPoolOptions::new()
                .max_connections(1)
                .connect_with(opts(&name, "messaging_user", &var("MSG_PG_APP_PW")))
                .await
                .expect("connect as the service role (it must NOT bypass RLS)");
            let privileged: bool = sqlx::query_scalar("SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = current_user")
                .fetch_one(&app)
                .await
                .unwrap();
            assert!(!privileged, "the service role bypasses RLS; every assertion in this file would pass for the wrong reason");
            let dir = var("MSG_PG_MIGRATIONS");
            let mut files: Vec<_> = std::fs::read_dir(Path::new(&dir))
                .unwrap_or_else(|e| panic!("cannot read {dir}: {e}"))
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "sql"))
                .collect();
            files.sort();
            assert!(files.len() > 40, "only {} migration files found in {dir}", files.len());
            for file in &files {
                let sql = std::fs::read_to_string(file).unwrap();
                let mut tx = app.begin().await.unwrap();
                sqlx::query("SELECT set_config('app.bypass_rls', 'on', true)").execute(&mut *tx).await.unwrap();
                sqlx::raw_sql(&sql)
                    .execute(&mut *tx)
                    .await
                    .unwrap_or_else(|e| panic!("migration {} failed: {e}", file.file_name().unwrap().to_string_lossy()));
                tx.commit().await.unwrap();
            }
            app.close().await;
            // CREATE DATABASE ... TEMPLATE needs no other sessions on the template.
            sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1")
                .bind(&name)
                .execute(&admin)
                .await
                .unwrap();
            name
        })
        .await
}

struct Call {
    id: Uuid,
    org: Uuid,
    host: Uuid,
    guest: Uuid,
}

struct Fx {
    store: Store,
    admin: PgPool,
}

impl Fx {
    async fn new() -> Self {
        let tpl = template().await;
        let name = format!(
            "t_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        );
        let root = admin_pool("postgres").await;
        sqlx::query(&format!(
            "CREATE DATABASE {name} TEMPLATE {tpl} OWNER messaging_user"
        ))
        .execute(&root)
        .await
        .unwrap();
        let db = Db::connect(&DbConfig::new("messaging-svc", app_url(&name)))
            .await
            .expect("service role connection");
        Fx {
            store: Store::new(db, cryptor(), None),
            admin: admin_pool(&name).await,
        }
    }

    async fn exec(&self, sql: &str) {
        sqlx::query(sql)
            .execute(&self.admin)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(&self.admin)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    /// A LIVE MEETING with a host and a guest, both joined two hours ago and neither left; `ends_at` offset in SQL, or none.
    async fn meeting(&self, ends_at: Option<&str>) -> Call {
        let c = Call {
            id: Uuid::now_v7(),
            org: Uuid::now_v7(),
            host: Uuid::now_v7(),
            guest: Uuid::now_v7(),
        };
        let ends = ends_at.map_or("NULL".to_owned(), |o| format!("now() + interval '{o}'"));
        self.exec(&format!(
            "INSERT INTO calls (id, org_id, kind, title, created_by, started_at, ends_at, status) \
             VALUES ('{}', '{}', 'MEETING', 'pg test', '{}', now() - interval '2 hours', {ends}, 'LIVE')",
            c.id, c.org, c.host
        ))
        .await;
        self.seat(&c, c.host, "HOST").await;
        self.seat(&c, c.guest, "PARTICIPANT").await;
        c
    }

    async fn seat(&self, c: &Call, user: Uuid, role: &str) {
        self.exec(&format!(
            "INSERT INTO call_participants (call_id, user_id, org_id, role, joined_at) \
             VALUES ('{}', '{user}', '{}', '{role}', now() - interval '2 hours')",
            c.id, c.org
        ))
        .await;
    }

    /// An ad-hoc 1:1 (a DIRECT call nobody scheduled), both sides joined.
    async fn one_to_one(&self) -> Call {
        let c = Call {
            id: Uuid::now_v7(),
            org: Uuid::now_v7(),
            host: Uuid::now_v7(),
            guest: Uuid::now_v7(),
        };
        self.exec(&format!(
            "INSERT INTO calls (id, org_id, kind, title, created_by, started_at, status) \
             VALUES ('{}', '{}', 'DIRECT', '', '{}', now() - interval '1 hour', 'LIVE')",
            c.id, c.org, c.host
        ))
        .await;
        self.seat(&c, c.host, "HOST").await;
        self.seat(&c, c.guest, "PARTICIPANT").await;
        c
    }

    /// Gives both people an SFU-confirmed session, the state every real participant is in once their join webhook has landed.
    async fn with_sessions(&self, c: &Call) {
        for u in [c.host, c.guest] {
            self.store
                .mark_joined_from_sfu(c.id, u, &format!("PA_{}", &u.simple().to_string()[..8]))
                .await
                .unwrap();
        }
    }

    async fn status(&self, c: &Call) -> String {
        sqlx::query_scalar("SELECT status FROM calls WHERE id = $1")
            .bind(c.id)
            .fetch_one(&self.admin)
            .await
            .unwrap()
    }

    async fn open(&self, c: &Call) -> i64 {
        self.count(&format!("SELECT count(*) FROM call_participants WHERE call_id = '{}' AND joined_at IS NOT NULL AND left_at IS NULL", c.id)).await
    }

    async fn left_at_is_null(&self, c: &Call, user: Uuid) -> bool {
        self.count(&format!("SELECT count(*) FROM call_participants WHERE call_id = '{}' AND user_id = '{user}' AND left_at IS NULL", c.id)).await == 1
    }

    async fn backdate_departures(&self, c: &Call, secs: i32) {
        self.exec(&format!("UPDATE call_participants SET left_at = left_at - interval '{secs} seconds' WHERE call_id = '{}' AND left_at IS NOT NULL", c.id)).await;
    }

    async fn age_markers(&self, c: &Call, secs: i32) {
        self.exec(&format!("UPDATE call_participants SET sfu_missing_since = sfu_missing_since - interval '{secs} seconds' WHERE call_id = '{}' AND sfu_missing_since IS NOT NULL", c.id)).await;
    }

    async fn marker_set(&self, c: &Call, user: Uuid) -> bool {
        self.count(&format!("SELECT count(*) FROM call_participants WHERE call_id = '{}' AND user_id = '{user}' AND sfu_missing_since IS NOT NULL", c.id)).await == 1
    }
}

fn ended_has(ended: &[CallDto], c: &Call) -> bool {
    ended.iter().any(|e| e.id == c.id.to_string())
}

fn sfu(users: &[Uuid]) -> HashSet<String> {
    users.iter().map(|u| u.to_string()).collect()
}

async fn sweep_everything(fx: &Fx) -> Vec<CallDto> {
    let mut all = fx
        .store
        .expire_overdue_calls(OVERDUE_SWEEP_LIMIT)
        .await
        .unwrap();
    all.extend(
        fx.store
            .expire_hostless_calls(0, OVERDUE_SWEEP_LIMIT)
            .await
            .unwrap_or_default(),
    );
    all.extend(
        fx.store
            .expire_empty_calls(1, OVERDUE_SWEEP_LIMIT)
            .await
            .unwrap(),
    );
    all.extend(
        fx.store
            .expire_abandoned_calls(12 * 3600, OVERDUE_SWEEP_LIMIT)
            .await
            .unwrap(),
    );
    all
}

// ── the harness itself is honest ─────────────────────────────────────────────

#[tokio::test]
async fn the_service_role_does_not_bypass_row_level_security() {
    let fx = Fx::new().await;
    let privileged: bool = sqlx::query_scalar(
        "SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = 'messaging_user'",
    )
    .fetch_one(&fx.admin)
    .await
    .unwrap();
    assert!(
        !privileged,
        "RLS would be skipped for every assertion in this file"
    );
    // And the sweeps really do run through the system scope: they see rows of every org.
    let a = fx.meeting(None).await;
    let b = fx.meeting(None).await;
    assert_ne!(a.org, b.org);
    fx.store.mark_left_from_sfu(a.id, a.host, "").await.unwrap();
    assert!(
        !fx.left_at_is_null(&a, a.host).await,
        "a system-scope write did not land"
    );
}

// ── presence: token refresh, stale and duplicate webhooks ────────────────────

#[tokio::test]
async fn token_refresh_reconnect_keeps_the_host_present() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    fx.store
        .mark_left_from_sfu(c.id, c.guest, "")
        .await
        .unwrap(); // only the host is keeping the meeting from being empty

    fx.store
        .mark_joined_from_sfu(c.id, c.host, "PA_before")
        .await
        .unwrap();
    fx.store.mark_joined(c.org, c.host, c.id).await.unwrap(); // callToken(REFRESH): clears left_at BEFORE the old session is torn down
    fx.store
        .mark_left_from_sfu(c.id, c.host, "PA_before")
        .await
        .unwrap(); // room.disconnect()
    assert!(
        !fx.left_at_is_null(&c, c.host).await,
        "fixture: the old session's departure must close the row (the bug's precondition)"
    );
    let restored = fx
        .store
        .mark_joined_from_sfu_at(c.id, c.host, "PA_after", Some(now_unix()))
        .await
        .unwrap(); // room.connect()

    assert!(restored);
    assert!(
        fx.left_at_is_null(&c, c.host).await,
        "after a token refresh the host is still recorded as gone"
    );
    fx.backdate_departures(&c, 3600).await;
    assert!(
        !ended_has(&sweep_everything(&fx).await, &c),
        "the meeting was ended around a host who had just refreshed"
    );
    assert_eq!(fx.status(&c).await, "LIVE");
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn webhook_timestamp_orders_a_join_against_a_departure() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    fx.store
        .mark_joined_from_sfu(c.id, c.guest, "PA_old")
        .await
        .unwrap();
    fx.store
        .mark_left_from_sfu(c.id, c.guest, "PA_old")
        .await
        .unwrap();

    // A join stamped an HOUR before the departure we recorded is the stale half of an out-of-order pair: it must not revive anyone.
    let stale = fx
        .store
        .mark_joined_from_sfu_at(c.id, c.guest, "PA_ghost", Some(now_unix() - 3600))
        .await
        .unwrap();
    assert!(
        !stale && !fx.left_at_is_null(&c, c.guest).await,
        "a stale join resurrected a participant"
    );
    let session: Option<String> = sqlx::query_scalar(
        "SELECT session_id FROM call_participants WHERE call_id = $1 AND user_id = $2",
    )
    .bind(c.id)
    .bind(c.guest)
    .fetch_one(&fx.admin)
    .await
    .unwrap();
    assert_eq!(
        session.as_deref(),
        Some("PA_old"),
        "a stale join replaced the current session id"
    );

    // Missing event time is not proof that a closed participant rejoined.
    let untimed = fx
        .store
        .mark_joined_from_sfu_at(c.id, c.guest, "PA_untimed", None)
        .await
        .unwrap();
    assert!(
        !untimed && !fx.left_at_is_null(&c, c.guest).await,
        "an untimed join reopened a closed participant"
    );

    // Reopening via the client token request must not make a late departure for that stale SID authoritative.
    fx.store.mark_joined(c.org, c.guest, c.id).await.unwrap();
    let (recorded, _) = fx
        .store
        .mark_left_from_sfu(c.id, c.guest, "PA_ghost")
        .await
        .unwrap();
    assert!(
        !recorded && fx.left_at_is_null(&c, c.guest).await,
        "a stale SID departure closed the reconnected participant"
    );

    // A join stamped a couple of seconds before it (delivery latency) is the genuine reconnect. The token request above
    // already re-opened the row, so there is nothing to "restore": like Go's `MarkJoinedFromSFUAt` (which returns true only
    // when a CLOSED row is re-opened), the call reports false, but the new session id is recorded and the row stays open.
    let fresh = fx
        .store
        .mark_joined_from_sfu_at(c.id, c.guest, "PA_new", Some(now_unix() - 2))
        .await
        .unwrap();
    assert!(
        !fresh,
        "an already-open row was reported as re-opened (nothing was closed)"
    );
    assert!(
        fx.left_at_is_null(&c, c.guest).await,
        "a reconnect delivered after its predecessor's departure closed the participant"
    );
    let session: Option<String> = sqlx::query_scalar(
        "SELECT session_id FROM call_participants WHERE call_id = $1 AND user_id = $2",
    )
    .bind(c.id)
    .bind(c.guest)
    .fetch_one(&fx.admin)
    .await
    .unwrap();
    assert_eq!(
        session.as_deref(),
        Some("PA_new"),
        "the genuine reconnect's session id was not recorded"
    );
}

#[tokio::test]
async fn duplicate_webhooks_are_idempotent() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    assert!(
        !fx.store
            .mark_joined_from_sfu_at(c.id, c.guest, "PA_1", Some(now_unix()))
            .await
            .unwrap()
    );
    let (first, _) = fx
        .store
        .mark_left_from_sfu(c.id, c.guest, "PA_1")
        .await
        .unwrap();
    assert!(first);
    // The SAME join delivered again must not bring them back.
    assert!(
        !fx.store
            .mark_joined_from_sfu_at(c.id, c.guest, "PA_1", Some(now_unix()))
            .await
            .unwrap()
    );
    assert!(!fx.left_at_is_null(&c, c.guest).await);
    let (second, _) = fx
        .store
        .mark_left_from_sfu(c.id, c.guest, "PA_1")
        .await
        .unwrap();
    assert!(!second, "a duplicate departure was reported as new");
}

#[tokio::test]
async fn a_stale_departure_for_a_superseded_session_is_ignored() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    fx.store
        .mark_joined_from_sfu(c.id, c.guest, "PA_old")
        .await
        .unwrap();
    fx.store
        .mark_joined_from_sfu(c.id, c.guest, "PA_current")
        .await
        .unwrap();
    let (recorded, _) = fx
        .store
        .mark_left_from_sfu(c.id, c.guest, "PA_old")
        .await
        .unwrap();
    assert!(
        !recorded && fx.left_at_is_null(&c, c.guest).await,
        "an old session's echo closed the current one"
    );
}

// ── hostless group meetings, grace periods, empty-meeting expiry ─────────────

#[tokio::test]
async fn a_group_meeting_outlives_its_host_while_anyone_is_connected() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    fx.store.mark_left_from_sfu(c.id, c.host, "").await.unwrap();
    fx.backdate_departures(&c, 24 * 3600).await; // the host has been gone for a day
    assert!(
        !ended_has(&sweep_everything(&fx).await, &c),
        "a meeting with a connected participant ended because its host was gone"
    );
    assert_eq!(fx.status(&c).await, "LIVE");
    assert_eq!(fx.open(&c).await, 1);
}

#[tokio::test]
async fn host_reconnecting_keeps_their_seat() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    fx.store.mark_left_from_sfu(c.id, c.host, "").await.unwrap();
    fx.store.mark_joined(c.org, c.host, c.id).await.unwrap();
    assert!(fx.left_at_is_null(&c, c.host).await);
    assert!(!ended_has(&sweep_everything(&fx).await, &c));
}

#[tokio::test]
async fn an_empty_meeting_ends_only_after_the_reconnect_grace_and_only_once() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    for u in [c.host, c.guest] {
        fx.store.mark_left_from_sfu(c.id, u, "").await.unwrap();
    }
    // The host went long ago, the guest a moment ago: not empty yet (the grace runs from the LATEST departure).
    fx.exec(&format!("UPDATE call_participants SET left_at = now() - interval '1 hour' WHERE call_id = '{}' AND user_id = '{}'", c.id, c.host)).await;
    assert!(
        !ended_has(
            &fx.store
                .expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "ended inside the grace"
    );

    fx.backdate_departures(&c, GRACE + 1).await;
    assert!(
        ended_has(
            &fx.store
                .expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "not ended after the grace"
    );
    assert_eq!(fx.status(&c).await, "ENDED");
    assert!(
        !ended_has(
            &fx.store
                .expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "reported ended twice"
    );
}

#[tokio::test]
async fn one_to_one_keeps_its_ten_second_rule() {
    let fx = Fx::new().await;
    let c = fx.one_to_one().await;
    fx.store
        .mark_left_from_sfu(c.id, c.guest, "")
        .await
        .unwrap();
    assert!(
        !ended_has(
            &fx.store
                .expire_hostless_calls(3600, OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "ended inside the grace"
    );
    fx.backdate_departures(&c, 30).await;
    assert!(
        ended_has(
            &fx.store
                .expire_hostless_calls(10, OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "a 1:1 whose guest vanished must still end"
    );
}

#[tokio::test]
async fn the_hostless_rule_never_touches_a_group_call() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    fx.store.mark_left_from_sfu(c.id, c.host, "").await.unwrap();
    fx.backdate_departures(&c, 3600).await;
    assert!(!ended_has(
        &fx.store
            .expire_hostless_calls(1, OVERDUE_SWEEP_LIMIT)
            .await
            .unwrap(),
        &c
    ));
}

#[tokio::test]
async fn last_participant_leaving_does_not_end_it_immediately() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    fx.store.mark_left_from_sfu(c.id, c.host, "").await.unwrap();
    let (_, _, ended) = fx.store.leave_call(c.org, c.guest, c.id).await.unwrap(); // a PARTICIPANT's leave
    assert!(
        ended.is_none(),
        "a participant's leave ended the meeting synchronously"
    );
    assert_eq!(fx.status(&c).await, "LIVE");
    fx.backdate_departures(&c, GRACE + 1).await;
    assert!(ended_has(
        &fx.store
            .expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT)
            .await
            .unwrap(),
        &c
    ));
}

#[tokio::test]
async fn simultaneous_disconnects_are_counted_exactly() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    let (a, b) = tokio::join!(
        fx.store.mark_left_from_sfu(c.id, c.host, ""),
        fx.store.mark_left_from_sfu(c.id, c.guest, "")
    );
    assert!(
        a.unwrap().0 && b.unwrap().0,
        "both departures must be recorded"
    );
    assert_eq!(fx.open(&c).await, 0);
    assert_eq!(
        fx.status(&c).await,
        "LIVE",
        "ended straight after both dropped (grace not elapsed)"
    );
}

#[tokio::test]
async fn a_token_refresh_departure_and_join_racing_in_any_order_leave_the_host_present_on_the_new_session()
 {
    // The client swaps its SFU connection for a fresh room token: the token request re-opens the row, then the SFU emits a
    // departure for the OLD session and a join for the NEW one, which can arrive in either order or at the same moment.
    //   departure first: it closes the row (its session is still current), then the join re-opens it and records the new session;
    //   join first:      the new session replaces the old, and the old session's later departure is ignored as stale.
    // Either way the host must end present, on the new session, and the meeting must still be LIVE. Repeated so both orders occur.
    let fx = Fx::new().await;
    for round in 0..12 {
        let c = fx.meeting(None).await;
        fx.store
            .mark_joined_from_sfu(c.id, c.host, "PA_old")
            .await
            .unwrap();
        fx.store.mark_joined(c.org, c.host, c.id).await.unwrap();
        let (left, joined) = tokio::join!(
            fx.store.mark_left_from_sfu(c.id, c.host, "PA_old"),
            fx.store
                .mark_joined_from_sfu_at(c.id, c.host, "PA_new", Some(now_unix()))
        );
        left.unwrap();
        joined.unwrap();
        assert!(
            fx.left_at_is_null(&c, c.host).await,
            "round {round}: the refreshed host was left closed by the race"
        );
        let session: Option<String> = sqlx::query_scalar(
            "SELECT session_id FROM call_participants WHERE call_id = $1 AND user_id = $2",
        )
        .bind(c.id)
        .bind(c.host)
        .fetch_one(&fx.admin)
        .await
        .unwrap();
        assert_eq!(
            session.as_deref(),
            Some("PA_new"),
            "round {round}: the new session was not the one recorded"
        );
        assert_eq!(fx.status(&c).await, "LIVE", "round {round}");
    }
}

// ── explicit termination, connection loss, duplicates ────────────────────────

#[tokio::test]
async fn connection_lost_leave_never_ends_the_meeting_but_an_explicit_host_leave_does() {
    let fx = Fx::new().await;
    let lost = fx.meeting(None).await;
    let (recorded, _, ended) = fx
        .store
        .leave_call_connection_lost(lost.org, lost.host, lost.id)
        .await
        .unwrap();
    assert!(
        recorded && ended.is_none(),
        "a host whose network dropped ended the meeting for everyone"
    );
    assert_eq!(fx.status(&lost).await, "LIVE");
    assert!(
        !fx.left_at_is_null(&lost, lost.host).await,
        "the departure was not recorded"
    );

    let chose = fx.meeting(None).await;
    let (_, _, ended) = fx
        .store
        .leave_call(chose.org, chose.host, chose.id)
        .await
        .unwrap();
    assert!(
        ended.is_some(),
        "an explicit host Leave must still end the meeting"
    );
    assert_eq!(fx.status(&chose).await, "ENDED");
}

#[tokio::test]
async fn explicit_end_is_idempotent_across_every_other_route() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    assert!(
        fx.store
            .end_call(c.org, c.host, c.id)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        fx.store
            .end_call(c.org, c.host, c.id)
            .await
            .unwrap()
            .is_none(),
        "a duplicate End announced a second ending"
    );
    assert!(
        !ended_has(&sweep_everything(&fx).await, &c),
        "a sweep re-ended an ended call"
    );
    let (again, outcome) = fx.store.end_call_from_sfu(c.id, 1).await.unwrap();
    assert!(again.is_none() && outcome == RoomFinishedOutcome::AlreadyOver);
}

#[tokio::test]
async fn scheduled_end_still_ends_a_meeting_people_are_in() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("-1 minute")).await;
    assert!(
        ended_has(
            &fx.store
                .expire_overdue_calls(OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "maximum duration no longer ends a meeting"
    );
}

#[tokio::test]
async fn a_meeting_stays_active_while_participants_are_connected() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("3 hours")).await;
    for _ in 0..5 {
        assert!(!ended_has(&sweep_everything(&fx).await, &c));
    }
    assert_eq!(fx.open(&c).await, 2);
}

#[tokio::test]
async fn service_restart_mid_meeting_loses_nothing() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    // A brand-new Store over the same database: everything lives in Postgres.
    let name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&fx.admin)
        .await
        .unwrap();
    let db = Db::connect(&DbConfig::new("messaging-svc", app_url(&name)))
        .await
        .unwrap();
    let restarted = Fx {
        store: Store::new(db, cryptor(), None),
        admin: fx.admin.clone(),
    };
    assert!(!ended_has(&sweep_everything(&restarted).await, &c));
    assert_eq!(restarted.status(&c).await, "LIVE");
    assert_eq!(restarted.open(&c).await, 2);
}

// ── room_finished ────────────────────────────────────────────────────────────

#[tokio::test]
async fn room_finished_defers_while_people_are_or_were_just_there() {
    let fx = Fx::new().await;
    let present = fx.meeting(None).await;
    let (ended, outcome) = fx.store.end_call_from_sfu(present.id, GRACE).await.unwrap();
    assert!(ended.is_none() && outcome == RoomFinishedOutcome::Present);

    let blip = fx.meeting(None).await; // everyone dropped at once: an SFU restart, an edge blip
    for u in [blip.host, blip.guest] {
        fx.store.mark_left_from_sfu(blip.id, u, "").await.unwrap();
    }
    let (ended, outcome) = fx.store.end_call_from_sfu(blip.id, GRACE).await.unwrap();
    assert!(ended.is_none() && outcome == RoomFinishedOutcome::InGrace);
    fx.store
        .mark_joined(blip.org, blip.host, blip.id)
        .await
        .unwrap(); // and a rejoin afterwards finds it still there
    assert_eq!(fx.open(&blip).await, 1);

    fx.backdate_departures(&blip, 3600).await;
    fx.store
        .mark_left_from_sfu(blip.id, blip.host, "")
        .await
        .unwrap();
    fx.backdate_departures(&blip, 3600).await;
    let (ended, outcome) = fx.store.end_call_from_sfu(blip.id, GRACE).await.unwrap();
    assert!(
        ended.is_some() && outcome == RoomFinishedOutcome::Ended,
        "an empty call past the grace must end"
    );
    let (again, outcome) = fx.store.end_call_from_sfu(blip.id, GRACE).await.unwrap();
    assert!(
        again.is_none() && outcome == RoomFinishedOutcome::AlreadyOver,
        "second delivery re-ended it"
    );
}

// ── concurrency, transaction isolation and locking ───────────────────────────

#[tokio::test]
async fn two_replicas_end_an_empty_meeting_exactly_once() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    for u in [c.host, c.guest] {
        fx.store.mark_left_from_sfu(c.id, u, "").await.unwrap();
    }
    fx.backdate_departures(&c, 3600).await;
    let name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&fx.admin)
        .await
        .unwrap();
    let other = Store::new(
        Db::connect(&DbConfig::new("messaging-svc", app_url(&name)))
            .await
            .unwrap(),
        cryptor(),
        None,
    );

    let (a, b, c2, d) = tokio::join!(
        fx.store.expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT),
        other.expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT),
        fx.store.expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT),
        other.expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT),
    );
    let winners = [a, b, c2, d]
        .into_iter()
        .filter(|r| ended_has(r.as_ref().unwrap(), &c))
        .count();
    assert_eq!(
        winners, 1,
        "{winners} sweepers announced ending the same call"
    );
}

#[tokio::test]
async fn concurrent_sweeps_and_token_refreshes_never_end_an_active_meeting() {
    let fx = Arc::new(Fx::new().await);
    let c = Arc::new(fx.meeting(Some("1 hour")).await);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut sweepers = Vec::new();
    for _ in 0..2 {
        let (fx, c, stop) = (fx.clone(), c.clone(), stop.clone());
        sweepers.push(tokio::spawn(async move {
            let mut ended = 0;
            while !stop.load(Ordering::Relaxed) {
                for r in [
                    fx.store
                        .expire_hostless_calls(1, OVERDUE_SWEEP_LIMIT)
                        .await
                        .unwrap(),
                    fx.store
                        .expire_empty_calls(1, OVERDUE_SWEEP_LIMIT)
                        .await
                        .unwrap(),
                ] {
                    ended += usize::from(ended_has(&r, &c));
                }
            }
            ended
        }));
    }
    for i in 0..30 {
        fx.store.mark_left_from_sfu(c.id, c.host, "").await.unwrap();
        fx.store
            .mark_joined_from_sfu_at(c.id, c.host, &format!("PA_{i}"), Some(now_unix()))
            .await
            .unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    let mut total = 0;
    for s in sweepers {
        total += s.await.unwrap();
    }
    assert_eq!(
        total, 0,
        "a sweep ended the meeting {total} time(s) while a participant stayed connected"
    );
    assert_eq!(fx.status(&c).await, "LIVE");
}

/// SKIP LOCKED is what lets every replica run the same timers: a sweeper that finds a row locked by someone else must neither wait
/// for them nor end it.
#[tokio::test]
async fn a_sweep_skips_a_call_another_transaction_holds_instead_of_waiting() {
    let fx = Fx::new().await;
    let c = fx.meeting(None).await;
    for u in [c.host, c.guest] {
        fx.store.mark_left_from_sfu(c.id, u, "").await.unwrap();
    }
    fx.backdate_departures(&c, 3600).await;

    let mut holder = fx.admin.begin().await.unwrap();
    sqlx::query("SELECT id FROM calls WHERE id = $1 FOR UPDATE")
        .bind(c.id)
        .fetch_one(&mut *holder)
        .await
        .unwrap();

    let skipped = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fx.store.expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT),
    )
    .await
    .expect("the sweep BLOCKED on a locked row instead of skipping it")
    .unwrap();
    assert!(
        !ended_has(&skipped, &c),
        "a call locked by another transaction was ended"
    );
    assert_eq!(fx.status(&c).await, "LIVE");

    holder.rollback().await.unwrap();
    assert!(
        ended_has(
            &fx.store
                .expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "the next pass must pick it up"
    );
}

// ── lost-webhook reconciliation ──────────────────────────────────────────────

#[tokio::test]
async fn reconcile_remembers_an_absence_then_acts_only_after_the_grace_and_never_closes_the_call() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;

    let first = fx
        .store
        .reconcile_presence(c.id, &sfu(&[]), GRACE)
        .await
        .unwrap();
    assert_eq!(
        (first.marked, first.closed.len()),
        (2, 0),
        "the first absence must only be remembered"
    );
    assert_eq!(fx.open(&c).await, 2);
    let again = fx
        .store
        .reconcile_presence(c.id, &sfu(&[]), GRACE)
        .await
        .unwrap();
    assert_eq!(
        (again.marked, again.closed.len()),
        (0, 0),
        "an immediate second pass acted"
    );

    fx.age_markers(&c, GRACE + 1).await;
    let last = fx
        .store
        .reconcile_presence(c.id, &sfu(&[]), GRACE)
        .await
        .unwrap();
    assert_eq!(last.closed.len(), 2);
    assert_eq!(fx.open(&c).await, 0);
    assert_eq!(
        fx.status(&c).await,
        "LIVE",
        "reconciliation closes rows, never the call"
    );
}

#[tokio::test]
async fn reconciliation_enforces_at_least_ninety_seconds_even_when_caller_requests_less() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    fx.store
        .reconcile_presence(c.id, &sfu(&[]), 90)
        .await
        .unwrap();
    fx.age_markers(&c, 30).await;

    let result = fx
        .store
        .reconcile_presence(c.id, &sfu(&[]), 1)
        .await
        .unwrap();
    assert!(
        result.closed.is_empty(),
        "reconciliation closed participants before the full 90-second minimum grace"
    );
    assert_eq!(fx.open(&c).await, 2);
}

#[tokio::test]
async fn every_join_path_clears_a_pending_absence() {
    for path in ["token request", "new sfu session"] {
        let fx = Fx::new().await;
        let c = fx.meeting(Some("1 hour")).await;
        fx.with_sessions(&c).await;
        fx.store
            .reconcile_presence(c.id, &sfu(&[]), GRACE)
            .await
            .unwrap();
        assert!(
            fx.marker_set(&c, c.host).await,
            "fixture: the absence was not recorded"
        );
        match path {
            "token request" => fx.store.mark_joined(c.org, c.host, c.id).await.unwrap(),
            _ => {
                fx.store
                    .mark_joined_from_sfu_at(c.id, c.host, "PA_reconnected", Some(now_unix()))
                    .await
                    .unwrap();
            }
        }
        assert!(
            !fx.marker_set(&c, c.host).await,
            "{path} left the absence marker in place"
        );
        fx.age_markers(&c, 24 * 3600).await;
        let r = fx
            .store
            .reconcile_presence(c.id, &sfu(&[c.guest]), GRACE)
            .await
            .unwrap();
        assert!(
            r.closed.iter().all(|x| x.user != c.host),
            "closed a participant who had just rejoined via {path}"
        );
    }
}

#[tokio::test]
async fn reappearing_in_the_sfu_restarts_the_absence_clock() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    fx.store
        .reconcile_presence(c.id, &sfu(&[c.guest]), GRACE)
        .await
        .unwrap();
    assert!(fx.marker_set(&c, c.host).await);
    let r = fx
        .store
        .reconcile_presence(c.id, &sfu(&[c.host, c.guest]), GRACE)
        .await
        .unwrap();
    assert_eq!(r.confirmed, 1);
    assert!(!fx.marker_set(&c, c.host).await);
}

#[tokio::test]
async fn reconcile_never_acts_on_a_row_the_sfu_never_confirmed() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await; // joined, but no session_id
    assert!(
        !fx.store
            .reconcile_candidates(200)
            .await
            .unwrap()
            .contains(&c.id)
    );
    let r = fx
        .store
        .reconcile_presence(c.id, &sfu(&[]), GRACE)
        .await
        .unwrap();
    assert_eq!((r.marked, r.closed.len()), (0, 0));
}

#[tokio::test]
async fn reconcile_never_reopens_a_closed_row_and_skips_a_call_that_is_not_live() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    fx.store
        .leave_call_connection_lost(c.org, c.guest, c.id)
        .await
        .unwrap();
    fx.store
        .reconcile_presence(c.id, &sfu(&[c.host, c.guest]), GRACE)
        .await
        .unwrap(); // the SFU still lists the guest
    assert!(
        !fx.left_at_is_null(&c, c.guest).await,
        "the reconciler re-opened a row the participant had just closed"
    );

    fx.store.end_call(c.org, c.host, c.id).await.unwrap();
    assert!(
        fx.store
            .reconcile_presence(c.id, &sfu(&[]), GRACE)
            .await
            .unwrap()
            .skipped
    );
}

#[tokio::test]
async fn reconcile_is_idempotent_and_safe_across_replicas() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    fx.store
        .reconcile_presence(c.id, &sfu(&[]), GRACE)
        .await
        .unwrap();
    fx.age_markers(&c, GRACE + 1).await;
    let none = sfu(&[]);
    let (a, b, c3, d) = tokio::join!(
        fx.store.reconcile_presence(c.id, &none, GRACE),
        fx.store.reconcile_presence(c.id, &none, GRACE),
        fx.store.reconcile_presence(c.id, &none, GRACE),
        fx.store.reconcile_presence(c.id, &none, GRACE),
    );
    let closed: usize = [a, b, c3, d]
        .into_iter()
        .map(|r| r.unwrap().closed.len())
        .sum();
    assert_eq!(
        closed, 2,
        "four concurrent passes closed {closed} rows in total, want exactly 2 (each phantom once)"
    );
    assert!(
        fx.store
            .reconcile_presence(c.id, &none, GRACE)
            .await
            .unwrap()
            .closed
            .is_empty()
    );
}

/// A pass that finds the call row locked by another transaction (an ending, another replica's pass) must skip it, not block.
#[tokio::test]
async fn reconcile_skips_a_locked_call_instead_of_waiting() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    let mut holder = fx.admin.begin().await.unwrap();
    sqlx::query("SELECT id FROM calls WHERE id = $1 FOR UPDATE")
        .bind(c.id)
        .fetch_one(&mut *holder)
        .await
        .unwrap();
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fx.store.reconcile_presence(c.id, &sfu(&[]), GRACE),
    )
    .await
    .expect("reconcile BLOCKED on a locked call instead of skipping it")
    .unwrap();
    assert!(r.skipped);
    holder.rollback().await.unwrap();
}

#[tokio::test]
async fn a_phantom_only_meeting_ends_only_after_both_graces() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    fx.store
        .reconcile_presence(c.id, &sfu(&[]), GRACE)
        .await
        .unwrap();
    fx.age_markers(&c, GRACE + 1).await;
    assert_eq!(
        fx.store
            .reconcile_presence(c.id, &sfu(&[]), GRACE)
            .await
            .unwrap()
            .closed
            .len(),
        2
    );
    assert!(
        !ended_has(
            &fx.store
                .expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT)
                .await
                .unwrap(),
            &c
        ),
        "ended in the same breath as its phantoms were closed"
    );
    fx.backdate_departures(&c, GRACE + 1).await;
    assert!(ended_has(
        &fx.store
            .expire_empty_calls(GRACE, OVERDUE_SWEEP_LIMIT)
            .await
            .unwrap(),
        &c
    ));
}

async fn announced(fx: &Fx, c: &Call) -> i64 {
    let sql = format!(
        "SELECT count(*) FROM outbox WHERE payload->>'type' = 'call.participant_left' AND payload->>'callId' = '{}'",
        c.id
    );
    fx.count(&sql).await
}

// The driver, with an SFU the test controls — including one that says nothing.

struct FakeSfu {
    present: Vec<Uuid>,
    fail: bool,
    unknown_state: bool,
    asked: AtomicUsize,
}

impl ParticipantLister for FakeSfu {
    async fn list_participants(&self, _room: &str) -> Result<Vec<RoomParticipant>, String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err("livekit: ListParticipants: 502 Bad Gateway".into());
        }
        let mut participants: Vec<_> = self
            .present
            .iter()
            .map(|u| RoomParticipant {
                identity: u.to_string(),
                sid: String::new(),
                state: "ACTIVE".into(),
            })
            .collect();
        if self.unknown_state {
            participants.push(RoomParticipant {
                identity: Uuid::now_v7().to_string(),
                sid: String::new(),
                state: "FUTURE_STATE".into(),
            });
        }
        Ok(participants)
    }
}

#[tokio::test]
async fn a_failing_sfu_changes_nothing_not_even_a_marker() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    set_presence_reconcile(true);
    let sfu_down = FakeSfu {
        present: vec![],
        fail: true,
        unknown_state: false,
        asked: AtomicUsize::new(0),
    };
    for _ in 0..3 {
        reconcile_presence(&fx.store, &sfu_down).await;
    }
    assert!(
        sfu_down.asked.load(Ordering::SeqCst) > 0,
        "fixture: the SFU was never asked"
    );
    assert_eq!(fx.count(&format!("SELECT count(*) FROM call_participants WHERE call_id = '{}' AND sfu_missing_since IS NOT NULL", c.id)).await, 0, "an SFU outage was recorded as participants being absent");
    assert_eq!(fx.open(&c).await, 2, "an SFU outage removed people");
}

#[tokio::test]
async fn the_driver_closes_a_phantom_announces_it_once_and_spares_a_reconnecting_participant() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    set_presence_reconcile(true);
    let mut fake = FakeSfu {
        present: vec![],
        fail: false,
        unknown_state: false,
        asked: AtomicUsize::new(0),
    };

    reconcile_presence(&fx.store, &fake).await; // first absence: remembered only
    assert_eq!(fx.open(&c).await, 2);
    fake.present = vec![c.host]; // the host was only reconnecting
    reconcile_presence(&fx.store, &fake).await;
    fx.age_markers(&c, GRACE + 60).await;
    reconcile_presence(&fx.store, &fake).await;

    assert!(
        fx.left_at_is_null(&c, c.host).await,
        "a participant the SFU lists was removed"
    );
    assert!(
        !fx.left_at_is_null(&c, c.guest).await,
        "the participant absent for the whole grace was not closed"
    );
    assert_eq!(
        announced(&fx, &c).await,
        1,
        "participant_left must be announced exactly once"
    );
    reconcile_presence(&fx.store, &fake).await;
    reconcile_presence(&fx.store, &fake).await;
    assert_eq!(
        announced(&fx, &c).await,
        1,
        "repeating changed what was announced"
    );
    assert_eq!(fx.status(&c).await, "LIVE");
}

#[tokio::test]
async fn an_unknown_sfu_state_changes_nothing() {
    let fx = Fx::new().await;
    let c = fx.meeting(Some("1 hour")).await;
    fx.with_sessions(&c).await;
    set_presence_reconcile(true);
    let initially_absent = FakeSfu {
        present: vec![],
        fail: false,
        unknown_state: false,
        asked: AtomicUsize::new(0),
    };
    reconcile_presence(&fx.store, &initially_absent).await;
    let marked_before = fx.count(&format!("SELECT count(*) FROM call_participants WHERE call_id = '{}' AND sfu_missing_since IS NOT NULL", c.id)).await;
    assert_eq!(marked_before, 2, "fixture: both absences should be marked");

    let unknown = FakeSfu {
        present: vec![c.host],
        fail: false,
        unknown_state: true,
        asked: AtomicUsize::new(0),
    };

    reconcile_presence(&fx.store, &unknown).await;

    assert!(unknown.asked.load(Ordering::SeqCst) > 0);
    let marked_after = fx.count(&format!("SELECT count(*) FROM call_participants WHERE call_id = '{}' AND sfu_missing_since IS NOT NULL", c.id)).await;
    assert_eq!(
        marked_after, marked_before,
        "an unknown SFU state changed the absence marker"
    );
    assert_eq!(fx.open(&c).await, 2);
}

// ── migration 0049 against a production-like snapshot (opt-in; see docs/architecture/meeting-lifecycle.md (Rollout of migration 0049 section)) ──────────────

/// Go and Rust share ONE ledger (`schema_migrations(filename, checksum)`), so whichever runner meets 0049 first must leave a ledger the
/// other accepts. The Go runner hashes the file's raw bytes; the Rust one hashes the text after CRLF normalisation (Python parity); for
/// an LF-only file those are the same digest, which this test proves on the real file in the real ledger rather than assuming.
///
/// `MSG_PG_SNAPSHOT_URL` is a database at migration 0048 (a snapshot) connecting as the unprivileged service role. With
/// `MSG_PG_EXPECT_ALREADY_APPLIED=1` the database was already migrated by the Go runner and the Rust runner must find nothing to do.
#[tokio::test]
#[ignore = "needs a production-like snapshot: MSG_PG_SNAPSHOT_URL (docs/deployment/meeting-reconciliation-deploy.md section 2)"]
async fn migration_runner_agrees_with_the_go_ledger_on_a_production_snapshot() {
    let url = var("MSG_PG_SNAPSHOT_URL");
    let dir = var("MSG_PG_MIGRATIONS");
    let db = Db::connect(&DbConfig::new("messaging-svc", url))
        .await
        .expect("service role connection (must not bypass RLS)");
    let already = std::env::var("MSG_PG_EXPECT_ALREADY_APPLIED").is_ok_and(|v| v == "1");

    let first = bliss_db::migrate::run_with_lock_key(&db, Path::new(&dir), "taskboard:migrations")
        .await
        .expect("migrations");
    assert!(
        first.changed_after_apply.is_empty(),
        "the ledger disagrees with a file: {:?}",
        first.changed_after_apply
    );
    if already {
        assert!(
            first.applied.is_empty(),
            "the Go runner already applied 0049, yet Rust re-ran {:?}: checksum mismatch",
            first.applied
        );
    } else {
        assert_eq!(
            first.applied,
            vec!["0049_call_participant_sfu_missing.sql".to_owned()],
            "only 0049 may be new on a 0048 snapshot"
        );
    }
    let second = bliss_db::migrate::run_with_lock_key(&db, Path::new(&dir), "taskboard:migrations")
        .await
        .unwrap();
    assert!(
        second.applied.is_empty(),
        "a second run re-applied {:?}",
        second.applied
    );
    db.close().await;
}
