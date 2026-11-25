# BlissWork Rust Migration Status Audit

**Audit date:** 2026-11-19
**Repository:** SiddhantSShende/Bliss-Work
**Branch / HEAD:** `Prod-Sid` / `63ecf26be2897d947b6158a7b44e474a956c0ac7`
**Repository root:** `/home/blisswork/projects/Bliss-Work`
**Audit scope:** `Bliss-Work/` backend, Rust workspace, deployment, CI/CD, and existing migration evidence

This is an independent audit of the current working tree. Existing migration reports were cross-checked against source, Docker/Compose wiring, tests, and Git state. No code, configuration, database, Docker, or deployment change was made.

## 1. Executive Summary

| Metric | Count |
|---|---:|
| Backend components discovered | 14 including GraphQL gateway |
| Migratable backend services/workers | 13 |
| Current Go implementations | 5 active workers/services: messaging-svc, notification-svc, ws-gateway, sticky-relay, region-bridge |
| Current Python implementations | 8: auth-svc, billing-svc, doc-converter, email-worker, integrations-svc, sticky-svc, task-svc, telemetry-svc |
| Node/TypeScript retained component | 1: graph-gw |
| Rust service implementations | 2: doc-converter, sticky-relay |
| Rust reusable infrastructure crates | 11 foundation crates plus tooling |
| Fully migrated (`MIGRATED`) | 0 |
| PARITY VALIDATED but deployment pending | 2 |
| Partially implemented service migrations | 0 additional service binaries |
| Not started migration implementations | 11 migratable components; region-bridge is also owner-decision-dependent |
| Blocked migrations | 4 service decisions: billing D-01; email/notification D-02; JWT/audience and Kafka consumer decisions; region migrate/retire |

The migration is an isolated, evidence-driven porting effort rather than an operational cutover. Two small components have strong local differential evidence, but no Rust service is fully migrated. The migration has not reached a mixed-fleet rollout or production cutover.

## 2. Complete Microservice Inventory

| Service | Original | Rust implementation | Current status | Functional parity | Deployment status | Evidence |
|---|---|---|---|---|---|---|
| doc-converter | Python stdlib | `rust-services/doc-converter` | PARITY VALIDATED, isolated | Strong: 62/62 scenarios, 15/15 original tests; 3 pinned differences | Overlay exists; Python remains in production Compose | [report](/home/blisswork/projects/Bliss-Work/Bliss-Work/docs/migration/rust/doc-converter-migration.md) |
| sticky-relay | Go | `rust-services/sticky-relay` | PARITY VALIDATED, isolated | Strong whole-system parity: 26/26 plain, 9/9 outage | Overlay exists; Go remains in production Compose | [report](/home/blisswork/projects/Bliss-Work/Bliss-Work/docs/migration/rust/sticky-relay-migration.md) |
| email-worker | Python | None | NOT STARTED | Not established | Python/Docker Compose active | `services/email-worker/Dockerfile`; D-02 |
| sticky-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | dependencies `bliss-db`, outbox, Kafka consumer |
| notification-svc | Go/chi | None | NOT STARTED | Not established | Go/Docker Compose active | D-02 |
| telemetry-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | partitioned DB plus consumer parity |
| integrations-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | OAuth/provider credentials and webhooks |
| task-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | ~40 routes, FKs, projects/channels/analytics |
| messaging-svc | Go/chi | None | NOT STARTED | Not established | Go/Docker Compose active | largest Go domain, LiveKit, 114 routes |
| billing-svc | Python/FastAPI | None | BLOCKED | Not established | Python staging/prod configuration | D-01: RLS/rate limiting/tenant isolation |
| ws-gateway | Go | None | NOT STARTED | Not established | Go/Docker Compose active | broadcast singleton; routed mode not deployed |
| auth-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | highest blast radius; JWT `aud` and D-04 unresolved |
| region-bridge | Go | None | OWNER DECISION / NOT STARTED | Not established | Not in production Compose | migrate or retire |
| graph-gw | Node/TypeScript | Retained | OUT OF MIGRATION | N/A | Node/Docker Compose active | documented as retain-by-default |

Auxiliary processes inside existing service images include Go binaries for messaging attachment cleanup, pruning and redrive, notification pruning, and ws outbox-redrive/delivery. They remain undispatched and count toward migration scope.

## 3. Completed Work

- Rust workspace and pinned toolchain at `Bliss-Work/rust-services/Cargo.toml`.
- 11 reusable foundation crates: `bliss-crypto`, `bliss-db`, `bliss-error`, `bliss-config`, `bliss-observability`, `bliss-kafka`, `bliss-internal-auth`, `bliss-redis`, `bliss-authz`, `bliss-auth`, and `bliss-outbox`.
- `bliss-outbox` is not implemented; this is an explicit Phase 0 blocker.
- doc-converter Rust binary, Dockerfile, parity harness, HTTP integration tests, and Docker Compose overlay.
- sticky-relay Rust binary, Dockerfile, parity harness, real-Kafka system-parity coverage, and Docker Compose overlay.
- Migration tooling: golden-capture, response-diff, parity-runner, and loadgen.
- Migration documentation, evidence captures, architecture audits, service disposition, migration sequence, and owner-decision register.
- A Rust-specific GitHub Actions workflow exists at `.github/workflows/rust-services.yml`, but it has never executed on GitHub.

Existing migration evidence claims strong local differential coverage. This audit re-ran the default workspace check/test/clippy gates successfully.

## 4. Partially Completed Work

### doc-converter
Implemented: HTTP routes, conversion pipeline, LibreOffice sandbox behavior, config, ZIP validation, sheet JSON output, metrics, health, and isolation checks.
Remaining: shadow/deployment/cutover, positive canary tests, large-file benchmarks, zip differential fuzzing, and GitHub CI verification.

### sticky-relay
Implemented: sweep planning, HTTP sticky-svc client, Kafka publication, configuration, metrics, health, graceful shutdown, and outage retention/replay behavior.
Remaining: shadow/canary, human-approved cutover, TLS/SASL_SSL real-broker verification and GitHub CI.

### Shared foundation
The `bliss-outbox` SQLx claim/publish-state foundation and `bliss-kafka` consumer primitives are implemented, but no production service has adopted them yet. No standalone Kafka/Redis contract checker exists.

## 5. Remaining Go Services

- `messaging-svc`: Go/chi, 114 routes, 40 logical database tables/103 physical tables, LiveKit, background cleanup/pruning/redrive binaries. No Rust implementation.
- `notification-svc`: Go/chi, 10 routes and outbox/Kafka push handling. No Rust implementation; D-02 is unresolved.
- `ws-gateway`: Go WebSocket hub, Redis presence/outbox, Kafka consumption, signaling, broadcast/routed delivery. No Rust implementation; routed mode is not deployed or load-tested.
- `sticky-relay`: parity-validated Rust implementation exists, but not cut over.
- `region-bridge`: Go Kafka/NATS bridge; source-only/not deployed. Owner decision required.

## 6. Remaining Python Services

- `auth-svc`: ~108 routes, identity/JWKS/audit/admin/billing handover. Migration is deliberately last.
- `billing-svc`: FastAPI billing, Razorpay, reconciliation, renewal. Blocked by D-01.
- `email-worker`: two Kafka consumers, SMTP relay and DLQ behavior. Blocked by D-02 tenant policy.
- `integrations-svc`: OAuth, credentials, provider messaging and webhook ingestion.
- `sticky-svc`: pins, organization purge, RLS and outbox patterns.
- `task-svc`: tasks, projects, channels, comments, schedules and analytics.
- `telemetry-svc`: activity, analytics, partitions and meeting reconciliation.
- `doc-converter`: parity-validated Rust implementation exists, but legacy remains active.

## 7. Functional Parity Gaps

- No complete endpoint-by-endpoint parity matrix exists for the 11 unimplemented migration targets.
- Sticky-svc RLS, outbox polling/DLQ, consumer-group behavior, rate limiting and org purge remain unported.
- Billing D-01 leaves application-level versus RLS tenant isolation and rate-limiting policy unresolved.
- Email and notification D-02 leaves tenant model and data-access semantics unresolved.
- Kafka consumer semantics are implemented in foundation primitives but not proven for rebalance/recovery in a real consumer service.
- Auth JWT `aud` behavior and D-04 audit-role provisioning remain open.
- ws-gateway routed mode has no deployment/load-test baseline.
- The full legacy test suites for remaining services have not been translated to Rust.
- Large-file doc-converter performance, positive sandbox canaries and zip fuzzing remain partial.

## 8. Infrastructure and Deployment Gaps

- Production and local Compose still build from `services/doc-converter/Dockerfile` and `services/sticky-relay/Dockerfile`.
- Rust deploy overlays exist but are not referenced by the standard Compose files or Make/Jenkins release flow.
- Rust release images are not the normal production images.
- `.github/workflows/rust-services.yml` is unexecuted on GitHub.
- CI's primary `ci.yml` and Jenkins continue to build/test legacy Go/Python images.
- No shadow/canary, cutover or rollback execution evidence exists for either Rust service.
- No Rust image is in the normal release SHA inventory.
- D-03 production KEK backend and D-04 audit-role provisioning remain deployment questions.

## 9. Shared Rust Architecture

Reusable Rust crates exist for configuration, error handling, logging/metrics, crypto, DB pooling/RLS/migrations, Redis, Kafka producers/security, internal auth, JWT/JWKS and authorization. `bliss-db` has tested RLS and migration behavior. The crates are evidence-backed rather than placeholders.

Missing shared work includes:
- `bliss-outbox`
- Consumer-capable Kafka client
- Standalone Kafka/Redis contract checkers
- Contract/audit/test-support reconciliation with the target architecture
- Tracing completion
- Tenant-policy decisions for D-01/D-02

## 10. Test and Build Results

| Check | Result | Evidence |
|---|---|---|
| `cargo metadata --no-deps --format-version 1` | PASS | executed via pinned toolchain |
| `cargo check --workspace --locked` | PASS | all workspace members checked |
| `cargo test --workspace --locked` | PASS | 303 passed, 0 failed, 19 ignored |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | PASS | pinned toolchain |
| Live Kafka suite | PASS | 9/9 tests through `run-broker-tests.sh` after `rust-rdkafka` migration |
| Real PostgreSQL suite | PASS | RLS/migration/crypto integration suites passed in throwaway Postgres |
| Redis/Auth live suites | NOT RE-RUN in this phase | existing evidence under `docs/migration/rust/evidence/phase0` |
| doc-converter differential suite | NOT RE-RUN in this audit; documented 62/62 | existing parity evidence |
| sticky-relay real-Kafka system parity | NOT RE-RUN in this audit; documented 26/26 plain and 9/9 outage | existing parity evidence |
| GitHub Actions Rust workflow | NOT RUN | workflow exists but no GitHub run verified |
| Database migrations/deployments | NOT RUN | prohibited by audit scope |

The 19 workspace-ignored tests require live dependencies and are covered by existing dedicated scripts/evidence, not by this audit's default workspace run.

## 11. Security Findings

### CRITICAL
- No production Rust cutover should occur until billing and notification/email tenant-isolation decisions are resolved. The remaining Go/Python implementations are still the active compatibility baseline.

### HIGH
- D-10: resolved by adopting `rust-rdkafka`; real consumer rebalance/DLQ service adoption remains to be proven.
- D-01: billing-svc has no RLS policies and no Redis-backed application rate limiter.
- D-02: email-worker and notification-svc lack RLS tenant isolation.
- JWT `aud` validation remains undecided for `bliss-auth` and auth-svc parity.
- Electron utility/renderer refresh-token race is a possible source of intermittent 401s and remains unconfirmed from live evidence.

### MEDIUM
- Rust sticky-relay real TLS/SASL_SSL broker validation is incomplete.
- doc-converter large-file and zip-fuzz/differential coverage is incomplete.
- Missing: standalone Kafka/Redis contract checkers.
- Go JWKS unknown-`kid` cache cooldown parity is unconfirmed.
- GitHub CI has not validated any Rust gate.

### LOW
- RUSTSEC-2026-0543 chrono advisory is explicitly scoped as an unmaintained dependency notice, not a proven vulnerability.
- BSL-1.0 license and supply-chain policy entries are owner decisions.

## 12. Dependency and Blocker Register

| Affected | Exact issue | Impact | Resolution | Dependencies |
|---|---|---|---|---|
| billing-svc | D-01 tenant/RLS/rate-limit choice open | data access and cutover unsafe to finalize | owner decision A/B/C, policy, role and limiter design | staging compose, webhook and reconciliation paths |
| email-worker, notification-svc | D-02 tenant model open | data access and cutover unsafe | owner decisions for email and notification | RLS/schema or application predicate design |
| sticky-svc and all consumers | Consumer foundation exists but no service has adopted and proven rebalance/recovery | consumer migration cannot be declared safe | implement first sticky-svc consumer and real rebalance/DLQ tests | ADR-06 implementation |
| sticky-svc | `bliss-outbox` primitives and Kafka consumer foundation exist, but no sticky-svc poller/consumer exists | core service cutover remains incomplete | implement poller/consumer with real Postgres/Kafka tests | D-10 resolved |
| auth-svc | JWT audience and claim contract open | cross-language auth compatibility risk | define `aud` and final claim handling | authz and JWKS parity |
| ws-gateway | routed mode never deployed/load-tested | realtime cutover topology blocked | validate broadcast and routed modes separately | Kafka, Redis, load-test harness |
| region-bridge | migrate-versus-retire undecided | effort may be wasted | owner decision | no production dependency |
| Rust CI | workflow has never run on GitHub | CI not proven | execute workflow and fix cold-cache/runner issues | GitHub Actions access |
| doc-converter | large-file/security residuals | cutover gate remains open | complete canaries, fuzzing and large corpus | suitable benchmark resources |

## 13. Remaining Migration Roadmap

### P0 — Architecture and critical decisions
1. Adopt and prove the shared Kafka consumer/outbox foundations on sticky-svc.
2. Resolve D-01 billing tenant isolation and limiter policy.
3. Resolve D-02 email and notification tenant policy.
4. Close JWT audience/claim and authz fail-fast decisions.
5. Decide region-bridge migrate versus retire.

### P1 — Remaining service migrations
1. Implement email-worker after D-02.
2. Implement sticky-svc after DB, outbox and Kafka consumer foundations.
3. Implement notification-svc after D-02.
4. Implement telemetry-svc.
5. Implement integrations-svc.
6. Implement task-svc.
7. Implement messaging-svc by module.
8. Implement billing-svc after D-01.
9. Implement ws-gateway broadcast mode, then routed mode.
10. Implement auth-svc last.
11. Execute owner decision for region-bridge.

### P2 — Functional parity and integration
- Capture and translate full route/contracts/tests for each target.
- Port DB operations, migrations, outbox/consumed events, Redis, Kafka, auth, FKs and scheduled work.
- Port external integrations and exact error bodies.
- Add cross-language differential suites before cutover.

### P3 — Infrastructure and deployment
- Wire Rust overlays into deployment and Make/Jenkins flows only after a service passes parity gates.
- Add shadow/canary/rollback automation.
- Replace legacy Docker builds only one service at a time.
- Add production KEK and audit-role provisioning.

### P4 — Testing and production readiness
- Run GitHub Actions successfully.
- Complete real TLS, large-file, load, race and failure testing.
- Enable live observability and database query diagnostics.
- Add performance baselines and alert coverage.

### P5 — Legacy retirement
- Keep Go/Python images for rollback until shadow and soak complete.
- Remove a legacy implementation only after owner-approved cutover and rollback expiry.

## 14. Migration Completion Score

This estimate is scope-based from 13 migratable components, not a generic percentage.

| Dimension | Estimate | Rationale |
|---|---:|---|
| Rust code implementation | 15% | 2 small components plus foundation crates; 11 migrations have no Rust binaries |
| Functional parity | 10% | Strong parity only for doc-converter/sticky-relay; 11 services lack parity evidence |
| Shared libraries | 75% | 11 foundation crates exist; Kafka/outbox are implemented at primitive level and await first real service adoption |
| Infrastructure migration | 5% | Rust overlays exist, but standard runtime/deployment still builds legacy images |
| CI/CD migration | 10% | Rust workflow exists but no run and release flow unchanged |
| Test coverage | 35% | strong local service/crate evidence, weak cross-service and live CI coverage |
| Production readiness | 5% | no cutover, no shadow/canary/rollback, several critical decisions unresolved |

Weighted overall estimate: **18%**. Weighting: Rust code 20%, functional parity 20%, shared libraries 15%, infrastructure 15%, CI/CD 10%, test coverage 10%, production readiness 10%. The evidence supports this as an implementation-stage estimate, not production migration completion.

## 15. Handover Instructions for GitHub Copilot

1. Read `docs/migration/rust/MIGRATION_STATUS.md` and `docs/migration/rust/owner-decisions.md`; treat open D-items as owner decisions, not implementation assumptions.
2. Do not alter or remove `services/doc-converter` or `services/sticky-relay`; preserve legacy rollback.
3. Reuse the implemented `rust-rdkafka` and `bliss-outbox` foundations; do not introduce another Kafka client.
4. Implement `bliss-outbox` and the consumer-capable Kafka foundation before sticky-svc migration.
5. Use doc-converter and sticky-relay as the established differential-test patterns, but do not invent parity evidence.
6. Resolve D-01/D-02 before billing, email-worker and notification-svc data-access implementation.
7. Start sticky-svc only after DB, outbox and Kafka foundations are complete.
8. Execute `cargo check --workspace --locked` and targeted tests with the pinned script; do not run database mutations or production deploys.
9. Add a GitHub Actions run result and production-shadow evidence before changing a service status from `PARITY VALIDATED`.
10. Wire only one Rust service into deployment at a time, retaining the exact legacy rollback command/image.

