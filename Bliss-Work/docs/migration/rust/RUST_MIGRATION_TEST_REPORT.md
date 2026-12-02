# Rust migration: test report

Status date 2026-11-27 11:30 UTC. Tracker: `RUST_COMPLETE_MIGRATION_AUDIT.md`. Only executed results are listed. Everything ran locally with debug builds
(`cargo check/clippy/test` through `tools/dev/cargo.sh` in the pinned toolchain image `bliss-rust-toolchain:1.100.0`) or in throwaway containers on `--internal`
networks. Nothing was built for deployment, committed, pushed or deployed.

## 1. Workspace gates (working tree = Prod-Sid 59570c3c + uncommitted changes)

| Gate | Result |
|---|---|
| `cargo fmt --all --check` | failed first on messaging-svc (formatting from commit 59570c3c); fixed with `cargo fmt -p messaging-svc`; clean afterwards |
| `cargo check --workspace --locked --all-targets` | pass (includes the new `ws-gateway healthcheck`) |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | pass |
| `cargo test --workspace --locked` | 1423 passed, 142 ignored (need infrastructure), 1 failed: the `bliss-db` migration-checksum reference lacked `messaging-svc/0049_call_participant_sfu_missing.sql`; regenerated (170 files vs 169; none removed, no existing checksum changed) |

Not re-run on the final tree: the full workspace gates after the later test fixes and after another session's uncommitted edits to `auth-svc/src/{captcha,security,validate}.rs`
and `routes/orgs.rs`. The messaging-svc recheck of the `mark_joined_from_sfu` change (fmt, clippy, real-Postgres) was started at 11:25 and is recorded in the tracker when it finishes.

## 2. Migration ledger on a real Postgres 17

`bliss-db` + `bliss-crypto` with throwaway Postgres: migrate_pg 7/7 (all 170 legacy migration files apply in order; Rust checksums equal Python's ledger; racing replicas apply each
migration once), migration_checksums 2/2, rls 13/13, bliss-crypto pg_dek_store 8/8 and python_interop 5/5. Scope: a throwaway database, not the production ledger.

## 3. Real-infrastructure integration runs (isolated Postgres / Redis / Kafka)

All 16 repo runners were executed. Final state: all pass. First-run failures were all **test defects**; no service code was changed to make any test pass.

| Runner | Final | Test defects fixed (uncommitted) |
|---|---|---|
| bliss-redis, bliss-kafka (9/9 incl. SASL SCRAM-256/512), bliss-auth, bliss-authz | pass | none |
| bliss-crypto interop with the production Python `Cryptor` (image `task-board/auth-svc:3d28c0ce`) | pass: image `crypto.py` byte-identical to the repo's; Python verified 1,746 Rust-produced items, 0 mismatches | runner needed `LEGACY_IMAGE` (default tag pruned) |
| notification-svc, email-worker, integrations-svc (PG) | pass | none |
| telemetry-svc (PG, Redis) | pass | a 30-day-old row had no day partition (`ensure_activity_partitions()` only creates yesterday..+N) |
| sticky-svc (PG, Redis, Kafka), ws-gateway (Redis) | pass | none |
| billing-svc (PG) | 13/13 | 4 tests shared one hard-coded UNIQUE AEIV order id; 1 renewal test depended on the calendar day |
| messaging-svc (PG) | 33/33 | one step over-asserted `restored=true` for an already-open row |
| task-svc (PG) | 36/36 | `assignee_status='DONE'` is not an enum value; fixtures omitted `status_version`; a test reused users across two orgs; runner now `--no-fail-fast` |

## 4. Differential parity

See `RUST_MIGRATION_PARITY_REPORT.md`: sticky-relay 26/26; integrations-svc 215 steps, 0 unexpected (mock providers); sticky-svc 17 pass + 1 documented legacy-defect difference;
graph-gw 265 requests x 5 configs, 41 differences classified, 0 unexpected (before its unrun follow-up edits). **No differential result exists** for auth, billing, task, notification,
messaging, ws-gateway, telemetry, email-worker, doc-converter.

## 5. Agent worktree results (local, uncommitted, not in the main tree)

* graph-gw: 117 tests, fmt, clippy, cargo deny pass; legacy vitest 12/12; follow-up code uncompiled.
* messaging-svc external mail slices 1-2: bliss-crypto 59 + interop, messaging lib 246, extmail real-Postgres 29/29; clippy clean after slice 1 only; slices 3-6 not started.
* auth-svc real-DB tests: **superseded** by the 2026-11-28 result: 141 tests, 141 pass (agent worktree, twice) and **141/141 in the main tree** (05:39 UTC, 170 s, one throwaway Postgres 17, unprivileged NOBYPASSRLS role; integrated as uncommitted files `auth-svc/tests/{postgres.rs,postgres/*.rs,run-postgres-tests.sh}` + `auth-svc-integration-tests.md`). Areas: complimentary 18, AEIV webhook/status/hand-over 24, billing sync job 17, donations 20, AEIV feed 8, internal endpoints 8, tenant isolation/rollback 7, migrations 3, outbox concurrency 9, auth flows 19, RBAC 8. **First main-tree run: 98 passed / 43 failed**, all at signup with `special-use or reserved name`: the fixtures used `@acme.test`-style addresses and the main tree's uncommitted email validation (another session) now rejects reserved TLDs; Python's `email-validator 2.2.0` rejects them too (checked in the legacy image), so the OLDER Rust accepted addresses Python refuses (parity difference, closed in the main tree). Fixtures moved to `@*.example.com` (89 occurrences) and the suite then passed. Not covered: MFA, org suspension gate / authz-version propagation / Redis rate limits (need Redis), audit-integrity, org lifecycle and purge, admin panel, most invite and owner-governance Python tests; CAPTCHA off; AEIV and billing-svc are fakes.
* task-svc / billing / notification / telemetry / email-worker differential harnesses: inventories written, harnesses partial, **nothing compared**.

## 6. Not run

Load and concurrency/performance tests, rollback rehearsal, OTLP export to a collector, real Postgres/Redis/Kafka TLS and SASL variants beyond the shared Kafka SASL test,
real provider parity (Google, Microsoft, Slack, Razorpay, AEIV, SMTP/IMAP), GitHub-runner execution of the CI workflow, container startup of Rust images for auth, billing, task,
notification and ws-gateway (service-image builds are not allowed in this task and were denied by the permission layer earlier).

## 2b. Meeting-presence alignment (owner decision 1), executed 2026-11-28

| Side | Command / environment | Result |
|---|---|---|
| Go, local alignment of `services/messaging-svc` (4 files from the reviewed branch, uncommitted) plus a new race test | `go test -count=1 -v -run 'TestReconcile\|TestMeetingContinuity\|TestCallLifecycle\|TestPresenceReconciliation' ./internal/store/ ./internal/config/` in the existing `golang:1.26-alpine` image, throwaway Postgres 17 on an `--internal` network, role `messaging_user` NOSUPERUSER NOBYPASSRLS, modules downloaded first then run with `GOPROXY=off`; containers and network removed afterwards | 54 PASS, 0 FAIL, 0 SKIP (was 53 before the new race test; the first run had 0 skipped, so the database tests really ran). Whole-module Go suite NOT run |
| Rust `messaging-svc` real-Postgres suite (`run-pg-tests.sh`) | throwaway Postgres 17, offline | 34 passed, 0 failed, 1 ignored (33 existing + the new race test) |
