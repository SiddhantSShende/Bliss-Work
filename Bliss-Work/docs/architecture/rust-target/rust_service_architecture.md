# Rust Service Architecture — Per-Service Detail

Expands `service_boundary_design.md` into the per-service fields the brief's §6.3 requires. DESIGN-DECISION unless tagged otherwise. "Acceptance criteria" cross-references `testing_and_acceptance_architecture.md`/`rust_acceptance_criteria.csv` rather than repeating it.

## auth-svc
- **Rust target**: `rust/apps/auth-svc`, modules `identity`, `orgs`, `authz`, `admin`, `billing_handover`.
- **Database**: owns `authdb` exclusively; connects via `bliss-db` as the existing narrowly-privileged, non-superuser role.
- **Redis**: writer for `authz:v:*`/`authz:ready`/`orgsusp:*` (via `bliss-redis`); `authrl:*`/`captcha:*` ported as-is.
- **Kafka**: producer for `auth.events`, `routing.events.v1`.
- **Background jobs**: `authz_publish.py`'s poll loop → a `bliss-outbox`-pattern Tokio task; `routing/reporter.py`'s periodic self-capacity report → a scheduled task (carrying forward BW2-06's single-site-with-no-consumer behavior unless D-xx-style product decision changes it).
- **Authentication**: issues tokens (sole minter); must preserve the authz-version-before-roles read order (`authentication_and_authorization_architecture.md` §3).
- **Authorization**: owner-invariant triggers, audit-chain, RLS all stay in Postgres (`postgres_trigger_preservation.md`).
- **Shared crate dependencies**: `bliss-auth`, `bliss-authz`, `bliss-audit`, `bliss-crypto`, `bliss-db`, `bliss-outbox`.
- **Failure behavior**: fail-closed on Redis unavailability (authz checks), fail-closed on RLS context absence (zero rows, never bypass).
- **Observability**: highest-priority service for full OTel coverage given blast radius.
- **Migration strategy**: last among "core" services; contract tests against current JWKS/authz-version/session-revocation behavior written before the first Rust line (see `service_migration_sequence.csv`).
- **Acceptance criteria**: `rust_acceptance_criteria.csv` rows 1-6.

## billing-svc
- **Rust target**: `rust/apps/billing-svc`, modules `ledger`, `purchases`, `razorpay`, `reconciliation`, `renewal`.
- **Database**: owns `billingdb`; **no RLS today (D-01)** — Rust port must not silently add or silently omit RLS; D-01 must be resolved first (`open_decisions_and_blockers.md`).
- **Redis**: none today (BW4-01) — same open question applies to rate limiting.
- **Kafka**: lazy producer to `billing.events.v1` (connects only when there's a row to publish — port this laziness, it's why billing-svc can run in the Kafka-less staging compose).
- **Background jobs**: `outbox_poller.py` → `bliss-outbox`.
- **Authentication/authorization**: JWT-verified; internal auth via `app/platform_authz.py` (not independently re-opened — port behavior as found, flag for contract-depth closure during the port per `service_migration_gate_template.md`).
- **Failure behavior**: webhook signature verification (Razorpay HMAC) must be ported byte-exact; idempotent purchase/retry flows are financial-correctness-critical — no new retries on non-idempotent paths (`error_handling_and_reliability.md`).
- **Migration strategy**: use `docker-compose.billing-staging.yml` as the verification harness, exactly as the existing compose file was built for.
- **Acceptance criteria**: `rust_acceptance_criteria.csv` row 9 + D-01 sign-off as a precondition.

## integrations-svc
- **Rust target**: `rust/apps/integrations-svc`, modules `oauth`, `credentials`, `outbound`, `webhooks`.
- **Database**: owns `integrationsdb` (RLS present, 4 FKs). `oauth_states`/`integration_connections.oauth_app_credential_id → provider_app_credentials` SET NULL-on-delete behavior must be preserved exactly, not silently changed to CASCADE/NO ACTION.
- **Shared crate dependencies**: `bliss-crypto` (has `org_keys`), `bliss-db` (RLS), `bliss-kafka`.
- **Migration strategy**: audit each third-party OAuth provider integration individually before porting (credential-handling sensitivity).

## sticky-svc
- **Rust target**: `rust/apps/sticky-svc`. Smallest schema (4 tables, RLS present). Early migration candidate.
- **Pairs with**: sticky-relay (separate binary, HTTP client to sticky-svc's internal API — preserve the split).

## task-svc
- **Rust target**: `rust/apps/task-svc`, modules `tasks`, `projects`, `schedules`, `analytics`.
- **Database**: owns `taskdb` (RLS present, 8 FKs — 5 CASCADE, 3 NO ACTION; preserve exactly).
- **Kafka**: producer+consumer on `task.events.v1`.
- **Standard port** — medium complexity, no unusual invariant beyond RLS + FK fidelity.

## telemetry-svc
- **Rust target**: `rust/apps/telemetry-svc`, modules `beacons`, `timeline`, `anomaly`, `meeting_sync`.
- **Database**: owns `telemetrydb` (RLS present, date-range-partitioned — forward-provisioned partitions, confirmed OBSERVED). The Rust data-access layer must either reproduce partition-aware querying or make a deliberate, documented decision to consolidate to logical tables with a migration-time data move (AUDIT-VERIFIED risk, Phase 2 §4d) — this architecture recommends reproducing partition-aware querying (lower risk, no data migration needed) unless a future phase finds a specific reason to simplify.
- **No outbox table found** — appears to be a pure consumer/sink; the Rust port should not invent a producer role it doesn't have today.

## email-worker
- **Rust target**: `rust/apps/email-worker`, two Tokio tasks (invite consumer, relay consumer) in one binary, matching today's single-process-two-consumers design.
- **Health**: today uses filesystem heartbeat files (not HTTP) — port the identical mechanism, or add an HTTP `/healthz` and join `DEPLOY_CORE_HEALTH_SERVICES`'s automated gate (a genuine improvement opportunity, DESIGN-DECISION, not required for parity).
- **Database**: owns `emaildb` — **no RLS today (D-02)**.

## messaging-svc
- **Rust target**: `rust/apps/messaging-svc`, internal modules `chat`, `calls`, `mail`, `maps` sharing one `PgPool` (see `service_boundary_design.md`).
- **Database**: owns `messagingdb` (40 logical/103 physical tables incl. partitions, RLS present, 11 FKs — majority CASCADE, `task_discussions.thread_id` SET NULL — preserve exactly).
- **Encryption**: already has its own Go crypto package (`internal/crypto`), confirmed byte-compatible with Python's via committed interop test vectors (`cryptography_and_key_management.md`) — the Rust port's `bliss-crypto` usage here has the lowest cross-language-compatibility risk of any service precisely because this proof already exists.
- **Background jobs**: `outbox_wake_after_insert` trigger (kept in Postgres, optional `LISTEN/NOTIFY` consumer in Rust for the latency win) + 4 standalone maintenance binaries (`backfill-threads`, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`) ported as separate small Rust binaries in the same `apps/messaging-svc` crate.
- **Realtime**: the `call_participants_stints` trigger stays in Postgres — the Rust call-handling code does not need to remember to write stint records on any of its ~20 write paths (`postgres_trigger_preservation.md`).
- **Known open bug (BW2-03)**: the intermittent-401 bug in this service's auth path should be root-caused before, not during, the port (`open_decisions_and_blockers.md`).
- **Migration strategy**: decompose by module during the port; do not lift-and-shift as one 114-route diff.

## notification-svc
- **Rust target**: `rust/apps/notification-svc`. Database owns `notificationdb` — **no RLS today (D-02)**. Smaller, mechanical; early-medium candidate.

## ws-gateway (+ delivery-svc + outbox-redrive)
- **Rust target**: `rust/apps/ws-gateway` (main gateway binary) + `rust/apps/delivery-svc` (routed-mode binary, same crate's alternate entrypoint, mirroring today's one-module-three-binaries structure) + `rust/apps/outbox-redrive` (maintenance tool).
- **No persistent storage** — Redis (presence/outbox/node-registry) + Kafka (consume) only.
- **The entire value of this service is in its invariants, not its routes** — see `websocket_realtime_architecture.md` for the exhaustive, non-negotiable list (64-slot buffer, shed-and-replay, teardown ordering, 20s ping-tick re-auth, WebRTC signaling bypass). Port with the existing 46-file Go test suite (including its race tests) translated alongside the code, not after.
- **Acceptance criteria**: `rust_acceptance_criteria.csv` rows 11-12; no criterion exists yet for routed mode specifically (zero existing test coverage to compare against — must be designed before it can be used as an acceptance bar).

## sticky-relay
- **Rust target**: `rust/apps/sticky-relay`. Stateless HTTP client to sticky-svc. Low complexity; early candidate.

## region-bridge
- **No target assigned yet** — OWNER-DECISION required (migrate-or-retire) before this row of `rust_service_architecture.md` can be completed. See `open_decisions_and_blockers.md`. Zero production risk either way since it is not currently deployed (AUDIT-VERIFIED, Phase 1 §3).

## doc-converter
- **Rust target**: `rust/apps/doc-converter`. Thin HTTP/process-management wrapper around the same sandboxed LibreOffice-headless invocation — LibreOffice itself is not replaced. Low complexity, low risk; good confidence-building first/early port given its small surface and absence of any database or RLS concern.

## graph-gw — see `graphql_gateway_disposition.md` for the full evaluation; not assigned a Rust target in this wave.
