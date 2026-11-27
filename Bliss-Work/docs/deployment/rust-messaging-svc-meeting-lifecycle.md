# Rust messaging-svc: deployment and rollback plan (NOT executed, NOT automatic)

Audience: whoever decides whether Rust `messaging-svc` ever serves production.
Status: **plan only. Nothing here has been run against production, and nothing in the repo deploys it.**
The meeting-lifecycle fix is implemented in both Go and Rust, but that does **not** make the Rust service deployable. Read §1 first.

## 1. It is blocked, independently of the lifecycle work

| Blocker | Evidence |
|---|---|
| **External mail is not implemented in Rust, and the service refuses to start with it on.** | `config.rs` test `enabling_ext_mail_is_refused_and_the_variable_is_named`: `EXTMAIL_ENABLED=true` fails with "EXTMAIL_ENABLED is not implemented". Production runs with external mail **on** (`external mail enabled workers=true` in the messaging-svc log) and it is a paid-plan feature. |
| No compose override. | `docker-compose.rust.d/` has no `messaging-svc.yml`; `RUST_DEFAULT_SERVICES` excludes it (docs/deployment/rust-first.md §1, §4). |
| Parity audit predates the Go service's later changes. | See memory/`rust-first-deploy`: legacy source moved after the Rust port's snapshot (external mail, meeting limits). |

Until external mail is ported and the parity audit is redone, **Rust messaging-svc cannot replace the Go service**, whatever the
lifecycle tests say. The rest of this document is what to do *after* that is resolved.

## 2. Gates, in order (every one must be green; none is skippable)

| # | Gate | How it is checked |
|---|---|---|
| G1 | External mail ported, `EXTMAIL_ENABLED` accepted, its own tests green | out of scope here |
| G2 | Parity audit against the **current** Go service (not the 2026-11-23 snapshot) | `docs/migration/rust/` method; diff the API surface and event schemas |
| G3 | Lifecycle contract holds | `python3 scripts/check-meeting-lifecycle-contract.py` → OK |
| G4 | Rust unit tests | `rust-services/tools/dev/cargo.sh test -p messaging-svc` → all pass |
| G5 | **Rust PostgreSQL integration tests** | `rust-services/messaging-svc/tests/run-pg-tests.sh` → all pass (throwaway Postgres, RLS enforcing, no route out) |
| G6 | Go and Rust against the **same real-LiveKit payloads** | fixtures are byte-identical (checked by G3) and both parse them |
| G7 | Migration 0049 applied by the Go service first | `select 1 from information_schema.columns where table_name='call_participants' and column_name='sfu_missing_since'` |
| G8 | Image builds | `docker build -f rust-services/messaging-svc/Dockerfile .` from the repo root, tag `task-board/messaging-svc-rust:<sha>`; never reuse the Go tag |
| G9 | Disk and memory headroom, no concurrent deploy | `df -h /` ≥ 20 % free; `make prod-rust-status`; the deploy lock is free |

## 3. Rollout (when G1–G9 are green)

1. **Shadow, off the traffic path.** Start the Rust image as a *separate* compose project on a non-routed port against a **restored
   copy** of `messagingdb` (not production). Run `docs/operations/meeting-lifecycle-validation.md` scenarios S1–S8 against it with
   the testers. Compare the metric label sets with Go's (`/metrics` of both): identical names, identical labels.
2. **Add the override** `docker-compose.rust.d/messaging-svc.yml` (image `…-rust`, build, healthcheck; env inherited) *in a reviewed
   commit*. Do not edit `RUST_DEFAULT_SERVICES` yet.
3. **One replica.** `RUST_SERVICES=messaging-svc make prod-deploy` rolls both replicas; to canary one, recreate only
   `task-board-prod-messaging-svc-2` from the Rust override and leave `-1` on Go. Both implementations share the database and the
   lifecycle contract, so mixed replicas are valid *for lifecycle*; confirm nothing else (external mail workers: Rust has none) is
   split across them first.
4. **Watch 30 minutes** on the *Meeting lifecycle* dashboard: `messaging_meeting_lifecycle_transition_failures_total` flat,
   `messaging_meetings_terminated_unexpectedly_total{reason!="empty"}` ≈ 0, `…cleanup_operations_total{rule="reconcile",outcome="sfu_error"}`
   flat, no `call sweep failed` lines. One real meeting through S2/S3/S7 with the testers.
5. Second replica, then add `messaging-svc` to `RUST_DEFAULT_SERVICES` only after a week of clean metrics.

Abort and roll back immediately on any of: a meeting ending that no rule explains; `sfu_error` or transition failures sustained for
5 minutes; a Rust container unhealthy; the testers' evidence disagreeing with the database evidence.

## 4. Rollback

* **Per service, fast (seconds):** `make prod-fallback service=messaging-svc` — the Go image is built/started under the same compose
  service name (the mechanism `docs/deployment/rust-first.md` §2 describes; it exists only once step 2's override does).
* **Explicit tag:** `make prod-up service=messaging-svc IMAGE_TAG=<last-good Go tag>`; today that is `3d28c0ce` (pre-fix) or
  `3d28c0ce-meetfix1` (lifecycle fix without reconciliation).
* **Reconciliation only:** set `CALL_PRESENCE_RECONCILE=false` on messaging-svc and recreate it; the lifecycle fix itself stays.
* **Data:** nothing to undo. Migration 0049 is one nullable column that no older binary reads or writes; there is no down-migration
  and none is needed. Rolling back leaves `sfu_missing_since` populated for any rows the reconciler had marked; they are ignored by
  the old binary and cleared by the next join. No Redis state exists to clean.
* **After a rollback:** run the §3 step 4 checks against the Go image, and record why in the deploy log.

## 5. What this plan deliberately does not do

It does not deploy Rust, enable it by default, edit `RUST_DEFAULT_SERVICES`, touch the shared Makefile (other sessions are editing
it), or take a production backup (needs `BACKUP_ENCRYPTION_KEY` from the owner — see memory/`rust-first-deploy`).
