# BlissWork Code Cleanup Report

Audit date: 2026-11-30. Read-only audit. No files were deleted, moved or rewritten.

## Method

Cross-referenced 4,714 tracked files, all Cargo.toml (30), package.json (8), go.mod (10), requirements/pyproject manifests (41), dynamic route registrations, config-driven deploy lists, macros/`#[path]` modules, generated/build artifacts and duplicate blob groups. Symbol scans were supplemented with targeted reads to avoid classifying config-driven or dynamically loaded code as dead.

Result: there is **no confident set of unused Rust crate declarations or unused TypeScript modules** from the fast symbol scan. Most heuristic candidates were false positives (type-only imports, internal usage, dynamic routes). The actionable cleanup is concentrated in obsolete donation artifacts, backups/results, stale docs, duplicate migration numbering, dependency hygiene and complexity refactors.

## Classification

### Safe to remove

None was classified safe to remove without at least one verification step. Even empty tracked files can be intentionally used to suppress user config (`.npmrc`) or be referenced by external tooling.

### Safe after verification

| Item | Evidence | Verification before removal |
|---|---|---|
| Retired AEIV donation hand-over module | `services/auth-svc/app/billing/donation.py:1-11`; `LEGACY_EVENT_TYPES` has no runtime importer, only doc references at `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md:40,272` and `BLISSWORK_DONATION_AUTHSVC_NOTES.md:43` | Confirm no external consumer; update docs index at `docs/README.md:125` |
| Stale Compose/Caddy backups | `docker-compose.prod.yml.bak.20261113053126`; `infra/caddy/Caddyfile.waf.bak.20261113053126`; only noted at `docs/architecture/rust-target/README.md:88` | Confirm no rollback runbook still points at them |
| Empty tracked k6 token file | `loadtest/k6/tokens.json` is empty blob `e69de29…`; loaders use `../tokens.json` or `/tokens.json` (`loadtest/k6/phase11-msg-endpoints.js:64`, `phase12-open-channels.js:55`, `websockets.js:27`, `loadtest/ws-step.sh:50-51`); `.gitignore:124` protects `loadtest/tokens.json`, not this path | Confirm CI does not require the exact file path |
| Large local load-test results | `loadtest/results_prodlimits/*` has no script/doc references found and is not covered by `.gitignore:133-134` | Confirm results are not used by a report or external dashboard |
| Empty `.npmrc` | tracked empty blob, no references found | Confirm it is not intentionally suppressing user npm config |
| Blank line at EOF | `services/billing-svc/app/schemas.py:164` (from `git diff --check`) | Trivial formatting cleanup, no behavior change |

### Requires architectural decision

| Item | Evidence | Decision required |
|---|---|---|
| Rust AEIV hosted donation code | `rust-services/auth-svc/src/donation.rs:1-25`, `routes/billing.rs:376-543`; parity explicitly not claimed in `docs/operations/BLISSWORK_RUST_DONATION_PARITY_REPORT.md:7-10,47,58` | Port modern Razorpay state machine or retire old flow; this is also FUNC-01 |
| Duplicate donation contract helpers | `services/auth-svc/app/billing/donation_hints.py:1-12` duplicates `services/billing-svc/app/donation_contract.py:1-18`; active at `services/auth-svc/app/billing/events.py:33,145,164,174` | Intentional service isolation vs shared package extraction |
| Overlapping donation working papers | `docs/operations/BLISSWORK_DONATION_*.md` and `BLISSWORK_RUST_DONATION_PARITY_REPORT.md`; `docs/README.md:125` still indexes only outdated AEIV doc | Consolidate after owner sign-off |
| Stale migration/deploy docs | `docs/migration/rust/MIGRATION_STATUS.md:29-34` and `RUST_COMPLETE_MIGRATION_AUDIT.md:35,52` describe auth/billing/task/notification as Rust defaults; actual defaults are six at `Makefile:461-462`; parity report is internally stale about `0012` and eight defaults (`BLISSWORK_RUST_DONATION_PARITY_REPORT.md:64-66,82-88`) | Update docs after the active implementation is verified |
| Duplicate migration numbers | messaging `0014`, `0022`, `0029`, `0034`; task `003`, `014` | Verify runner/ledger semantics before renumbering |
| Duplicated assets/fixtures across language ports | `rust-services/auth-svc/assets/fonts/*` vs `services/auth-svc/app/assets/fonts/*`; `rust-services/messaging-svc/tests/fixtures/real_*` vs `services/messaging-svc/internal/livekit/testdata/real_*`; `internal/tracing/kafkacarrier.go` copied into messaging/notification/ws-gateway | Decide shared-asset/test-fixture policy; Dockerfiles may expect local copies |
| Complexity refactors | `services/auth-svc/app/admin/routes.py:206` (`overview`, cyclomatic 52); `services/task-svc/app/routes/tasks_analytics.py:554` (`workspace_overview`, 45); `services/telemetry-svc/app/routes/analytics_dto.py:47` (43); `services/billing-svc/app/donation_events.py:58` (39); `services/task-svc/app/schedule_worker.py:290` (33); `services/billing-svc/app/donation_service.py:312,389` (31,26) | Refactor only under test coverage; no behavior change intended |

### Must retain

| Item | Evidence for retention |
|---|---|
| Deliberate 410 donation compatibility shim | `services/auth-svc/app/routes/billing_donation.py:1-36`; included at `services/auth-svc/app/main.py:35,199` |
| Dynamic frontend routes | `packages/app/src/App.tsx:72-96` |
| `#[path]` and cfg-gated Rust tests | `rust-services/auth-svc/tests/postgres.rs:9-34`; `rust-services/messaging-svc/tests/meeting_pg.rs:15` |
| Config-driven deploy artifacts | `Makefile:461-462`, `scripts/ci/check-rust-first.sh:1-19`, `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt:1-12`, `docker-compose.rust.d/*.yml` |
| Desktop build scripts | `apps/desktop/build/**` intentionally excepted by `.gitignore:12-15` |
| Mobile restoration source and debug keystore | `apps/mobile/ios_backup/**` referenced at `apps/mobile/README.md:147`; `apps/mobile/android/app/debug.keystore` is an explicit `.gitignore` negation |
| ws-gateway pprof profiles | `loadtest/pprof_profiles/**` cited as genuine baseline at `docs/architecture/rust-target/mixed_fleet_and_rollback_strategy.md:404,412` and `target_architecture.md:352`; largest tracked file is `loadtest/pprof_profiles/forensic/loaded1500.goroutines.txt` (5,312,677 bytes) |
| Migration validation evidence | `docs/migration/rust/evidence/2026-11-25-validation/Cargo.lock.handedited-corrupt`, `changes-since-pre-validation-backup.diff`, `docs/migration/rust/analysis/AUDIT_SOURCE_MANIFEST.sha256`; referenced at `FINAL_REMEDIATION_REPORT.md:420,459` and `MASTER_MIGRATION_AUDIT.md:55` |
| Per-service `services/shared/**` copies | Dockerfiles and requirements install local path packages; examples `services/auth-svc/Dockerfile:36-49`, `services/task-svc/requirements.txt:36-103` |
| Duplicate dev requirements/test helpers | e.g. identical `requirements-dev.txt` and `tests/test_authz_guard.py` blobs across services; intentional build/test isolation unless a monorepo dependency refactor is approved |

## Duplicate and dead-code observations

- 32 duplicate blob groups were found. Most (29) are empty `__init__.py` files; the rest are dev requirements/test helpers, fixtures, icons and fonts.
- No unused dependency was proven from manifest-to-source scanning. `cargo deny check` showed no unused-crate finding; warnings were duplicate versions, not unused deps.
- No unused API endpoint was proven. Dynamic routing and external consumers make endpoint-level removal unsafe without deployment telemetry.
- Redundant compatibility layers exist (donation hand-over), but are tied to P1 parity work and must be treated as architectural decisions, not deletions.
- The Rust `bliss-crypto` `decrypt_batch_cached` helper at `crates/bliss-crypto/src/cryptor.rs:143-174` has no production caller found, only tests/docs/error references. This is a "safe after verification" candidate, but low impact.

## Dependency hygiene

| Finding | Evidence | Action |
|---|---|---|
| 23 `cargo deny` warnings | 22 duplicate-version warnings (`base64`, `foldhash`, `getrandom`, `hashbrown`, `nix`, `r-efi`, `rand`, `rand_chacha`, `rand_core`, `redox_syscall`, `syn`, `thiserror`, `thiserror-impl`, Windows crates) plus one `license-not-encountered` warning | Review whether duplicates are platform/target-specific; do not blanket-upgrade |
| One allowed RustSec warning | `cargo audit --no-fetch`: `ttf-parser` 0.25.1 unmaintained (RUSTSEC-2026-0192); no fixed upgrade | Track owner decision; no confirmed vulnerability |
| npm audit cannot run | `npm audit --omit=dev` fails: `Invalid comparator: npm:@stackline/deepmerge@^1.1.0` at `package.json:63` | Normalize override syntax, then re-run audit |
| Frontend tooling mismatch | `package.json:37-47` expects TypeScript 5.7, ESLint 9, Vitest 4; installed `node_modules` has no `tsc`/`vitest`/`jest` and ESLint 6.4.0 cannot read `eslint.config.mjs` | Restore deterministic install from lockfile in CI/local build env; no install performed in audit |
| `git diff --check` failure | `services/billing-svc/app/schemas.py:164` new blank line at EOF | Fix formatting |

## Cleanup order

1. Fix CI-blocking issues (FUNC-07, formatting, clippy test lints, workflow path filter).
2. Normalize dependency manifests/tooling so typecheck, lint, test and audit can run.
3. Update stale migration/deploy docs after verifying live implementation.
4. Remove verified obsolete artifacts (backups, empty tokens file, unreferenced results).
5. Decide donation parity vs retirement; only then remove or retain AEIV code.
6. Consider complexity refactors and deduplication under test coverage.
