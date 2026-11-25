//! `PgStore` against a real, throwaway PostgreSQL with the UNCHANGED legacy migrations (D-02: no policies, no
//! org column). All tests are `#[ignore]`; run with `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler; never compiled or executed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use email_worker::pg_store::PgStore;
use email_worker::ports::{ClaimOutcome, EmailStore, TimeOps};

const MIGRATIONS: &str = "/services/email-worker/migrations";
const E1: &str = "11111111-1111-1111-1111-111111111111";
const R1: &str = "22222222-2222-2222-2222-222222222222";
const M1: &str = "33333333-3333-3333-3333-333333333333";

async fn store() -> PgStore {
    let url = std::env::var("BLISS_TEST_EMAIL_URL")
        .expect("BLISS_TEST_EMAIL_URL must target a throwaway Postgres");
    assert!(
        url.contains("email-test"),
        "test DSN must name the isolated test DB"
    );
    let mut cfg = DbConfig::new("email-worker-test", url);
    cfg.privileged_role = PrivilegedRolePolicy::Warn;
    let db = Db::connect(&cfg).await.expect("connect");
    bliss_db::migrate::run_with_lock_key(
        &db,
        Path::new(MIGRATIONS),
        email_worker::runtime::MIGRATION_LOCK_KEY,
    )
    .await
    .expect("legacy migrations apply unchanged");
    PgStore::new(db)
}

#[tokio::test]
#[ignore = "needs PostgreSQL: tests/run-postgres-tests.sh"]
async fn worker_claim_reclaims_pending_and_failed_but_never_sent() {
    let s = store().await;
    assert_eq!(
        s.worker_claim(E1.into(), R1.into()).await,
        ClaimOutcome::Claimed
    );
    assert_eq!(
        s.worker_claim(E1.into(), R1.into()).await,
        ClaimOutcome::Claimed,
        "a pending row is re-claimed"
    );
    s.record_notice_outcome(E1.into(), R1.into(), true, Some("boom".into()))
        .await
        .unwrap();
    assert_eq!(
        s.worker_claim(E1.into(), R1.into()).await,
        ClaimOutcome::Claimed,
        "a failed row is re-claimed"
    );
    s.worker_mark_sent(E1.into(), R1.into()).await.unwrap();
    assert_eq!(
        s.worker_claim(E1.into(), R1.into()).await,
        ClaimOutcome::Duplicate
    );
    assert_eq!(
        s.worker_claim("not-a-uuid".into(), R1.into()).await,
        ClaimOutcome::Error,
        "a non-uuid id is a DB error, as in legacy"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL: tests/run-postgres-tests.sh"]
async fn relay_claim_release_touch_and_reap_only_touch_relay_rows() {
    let s = store().await;
    let e = "44444444-4444-4444-4444-444444444444";
    assert!(s.relay_claim(e.into(), R1.into()).await);
    assert!(!s.relay_claim(e.into(), R1.into()).await);
    assert!(!s.is_sent(e.into(), R1.into()).await);
    s.touch_claim(e.into(), R1.into()).await.unwrap();
    assert!(
        s.reap_candidates(3600.0).await.unwrap().is_empty(),
        "fresh rows are not abandoned"
    );
    assert!(
        s.reap_candidates(-1.0)
            .await
            .unwrap()
            .contains(&(e.to_owned(), R1.to_owned()))
    );
    // An email_worker-owned pending row is never a candidate.
    assert_eq!(
        s.worker_claim("55555555-5555-5555-5555-555555555555".into(), R1.into())
            .await,
        ClaimOutcome::Claimed
    );
    assert!(
        !s.reap_candidates(-1.0)
            .await
            .unwrap()
            .iter()
            .any(|(ev, _)| ev.starts_with("5555"))
    );
    s.release_claim(e.into(), R1.into()).await.unwrap();
    assert!(s.relay_claim(e.into(), R1.into()).await);
    s.relay_mark_sent(e.into(), R1.into()).await.unwrap();
    assert!(s.is_sent(e.into(), R1.into()).await);
}

#[tokio::test]
#[ignore = "needs PostgreSQL: tests/run-postgres-tests.sh"]
async fn transport_first_decision_wins_and_covered_is_lowercased() {
    let s = store().await;
    assert!(s.read_transport(M1.into()).await.unwrap().is_none());
    s.record_transport(M1.into(), "provider".into(), vec!["A@X.com".into()])
        .await
        .unwrap();
    s.record_transport(M1.into(), "relay".into(), vec![])
        .await
        .unwrap();
    let rec = s.read_transport(M1.into()).await.unwrap().unwrap();
    assert_eq!(rec.transport, "provider");
    assert_eq!(rec.covered, Some(vec!["a@x.com".to_owned()]));
}

#[tokio::test]
#[ignore = "needs PostgreSQL: tests/run-postgres-tests.sh"]
async fn time_ops_format_like_the_legacy_templates() {
    let s = store().await;
    assert_eq!(
        s.format_when("2026-11-12T05:00:00.000Z".into())
            .await
            .unwrap()
            .as_deref(),
        Some("12 November 2026 at 05:00 UTC")
    );
    assert_eq!(s.format_when("garbage".into()).await.unwrap(), None);
    assert_eq!(
        s.format_assigned_at("2026-11-12T05:00:00Z".into())
            .await
            .unwrap()
            .as_deref(),
        Some("2026-11-12 05:00 UTC")
    );
    assert_eq!(
        s.format_assigned_at("2026-11-12T05:00:00".into())
            .await
            .unwrap(),
        None,
        "naive is malformed for the task mail"
    );
    let age = s
        .age_seconds("2000-01-01T00:00:00".into())
        .await
        .unwrap()
        .unwrap();
    assert!(age > 1e8, "a naive timestamp is taken as UTC");
}
