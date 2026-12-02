# auth-svc real-database integration tests

Status: written and RUN (2026-11-28) against a throwaway PostgreSQL 17: 141 tests, 141 pass. Nothing here touches production.

## How to run

```
rust-services/auth-svc/tests/run-postgres-tests.sh [name-filter ...]
# on the shared host: CARGO_RUNNER="flock -w 7200 /home/blisswork/.cache/bliss-cargo.lock tools/dev/cargo.sh" BLISS_RUST_CPUS=4 BLISS_RUST_MEM=6g ...
```

The runner builds the tests online (`--no-run`), then starts ONE `postgres:17-alpine` on its own `--internal` docker network (tmpfs data,
random passwords, containers/networks prefixed `auth-itest-`, removed on exit), creates the service role `auth_user`
(NOSUPERUSER NOBYPASSRLS) and runs `cargo test -p auth-svc --test postgres -- --ignored --test-threads=1` offline inside that network.
It refuses to start unless 12 GiB of memory is available (exit 75). `--test-threads=1` is required (per-test databases are dropped
at the start of the next test).

## Harness (`tests/postgres/common.rs`)

* The UNCHANGED legacy migrations (`services/auth-svc/migrations`, mounted read-only at `/services`) are applied once per process to a
  template database as `auth_user`, which therefore OWNS the tables: FORCE RLS binds it exactly as in production. Each test clones the
  template into its own database.
* A superuser pool is used for seeding and ground truth only; every service call goes through the `auth_user` pool.
* The real axum router + middleware is served on a loopback port and called over real HTTP; the JWKS URL points back at it, so bearer
  verification is the production path. Time-driven rules use the DATABASE clock, so "time passing" is simulated by shifting every stored
  instant of an org back (`complimentary::advance`).
* AEIV (signed pull API, event feed, donation snapshots) and billing-svc (internal donation contract) are in-process fakes on loopback
  (ports of `tests/aeiv_sim.py` and `FakeBillingSvc`). Kafka is replaced by a recording `Sink` for the outbox poller.
* No Redis: the authorization guard and the publisher are the explicitly-disabled development variants.

## Coverage (141 tests)

| module | tests | Python counterpart |
|---|---|---|
| `complimentary` | 18 | `test_complimentary.py` (grant/revoke/expiry/entitlement, CLI, RLS, audit, DB CHECKs, concurrency) |
| `billing` | 24 | `test_aeiv_billing.py` (webhook, inbox, hand-over, status, complimentary vs AEIV) |
| `sync_job` | 17 | `test_billing_sync_job.py`, `test_billing_lifecycle.py` (lifecycle tick, run ledger, lock, health) |
| `donations` | 20 | `test_donation_flow.py` (hand-over token, donation events, reconciliation) |
| `feed` | 8 | `test_aeiv_feed_recovery.py`, `_replay.py`, `_donation_events.py` (core) |
| `internal` | 8 | `test_internal_org_entitlement.py` (with a real DB), `test_internal_org_admins.py` |
| `isolation` | 7 | `test_rls_isolation.py`, `test_create_org_lockout.py` (rollback) |
| `migrations` | 3 | `test_migration_lock.py`, ledger compatibility with `app/db.py` |
| `outbox` | 9 | `test_outbox_single_drainer.py`, `test_outbox_oversize_quarantine.py` |
| `auth` | 19 | `test_refresh_reuse.py`, lockout, signup, password reset/change, sessions, PII encryption |
| `rbac` | 8 | `test_authz_version.py` (DB half), `test_invites.py`, `test_billing_seats.py`, owner rules |

## Findings

No SERVICE DEFECT was found. Every failure during development was a test defect (wrong fixture or assumption), each checked against the
Python source:

* seeding an "expired trial" 7 days back is DELETION_PENDING, not TRIAL_EXPIRED (Python fixture ends the trial "now");
* the Owner cannot be suspended / demoted even by a superuser's UPDATE (migration 0027 guards, proven by `rbac`);
* the login attempt that crosses the lockout threshold answers 429 immediately and the counter is reset to 0 (`routes/auth.py`,
  `service.register_failed_login`);
* a repeated `DELETE /auth/sessions/{id}` is 204 (Python `revoke_family_by_id` matches revoked rows too);
* `deleted_orgs` is a deliberate RLS-exempt tombstone and `org_owner_review` is a view;
* signup also enqueues a routing-directory event on its own topic.

One behaviour worth knowing, identical in Python and Rust: `refresh_tokens.issued_at` defaults to `now()` (transaction START), so under a
burst of concurrent refreshes with one token the "is latest in family" freshness check can pass more than the intended single time. The
burst ends with the whole family revoked in both implementations; `auth::concurrent_refreshes_...` asserts the guaranteed invariants.

## Not covered (Python integration tests with no Rust counterpart here)

MFA (`test_mfa*.py`, `test_ownership_mfa.py`, `test_org_mfa_policy.py`, `test_login_lockout_second_factor.py`); the audit-chain integrity
suite (`test_audit_integrity.py`, `test_audit_context.py`, `test_file_audit_events.py`, `test_org_setting_audit.py`,
`test_list_audit_end_to_end.py`); org lifecycle (`test_org_suspension.py`, `test_org_delete_notices.py`,
`test_org_lifecycle_purge_race.py`, `test_purge_orgs_batch_isolation.py`); the admin panel (`test_admin_*.py`, super-admin login);
owner invariants beyond the guards exercised in `rbac` (`test_owner_invariants_db.py`, `test_owner_migrations.py`,
`test_ownership_transfer.py`, `test_owner_governance_api.py`); invite batches and most of `test_invites.py`; `test_user_dto_batch_decrypt.py`,
`test_dek_cache_metrics.py`, `test_list_members_query_count.py`; `test_aeiv_observability.py`; feed page-budget / replay-resume / crash
tests and checkpoint pruning (`test_aeiv_feed_replay.py` remainder, `test_aeiv_feed_recovery.py` E/E2/E3); the monkeypatched
store-failure 503 path of the webhook; everything that needs Redis (authorization-version propagation, `orgsusp:` suspension flag and the
403 `ORG_SUSPENDED` gate, rate limits on Redis, suspension flags published by the sync job); CAPTCHA gate (CAPTCHA is disabled in the
harness; unit-tested in the crate).

Behaviour of `routes/orgs.rs`, `captcha.rs`, `security.rs` and `validate.rs` as in THIS worktree is what the signup/login tests exercise;
those files are being edited concurrently in the main tree.
