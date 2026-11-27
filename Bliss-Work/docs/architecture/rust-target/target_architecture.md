# Target Architecture — Overview

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/current_state_architecture.md` | [Current-State Architecture](#merged-record-current-state-architecture) | `49988e564bf519c9` |
> | `docs/architecture/rust-target/architecture_decision_records.md` | [Architecture Decision Records](#merged-record-architecture-decision-records) | `825ff8d4dab450d0` |


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/rust_service_architecture.md` | [Rust Service Architecture — Per-Service Detail](#merged-record-rust-service-architecture--per-service-detail) | `8c5f90f75c266079` |
> | `docs/architecture/rust-target/service_boundary_design.md` | [Service Boundary Design](#merged-record-service-boundary-design) | `0f36cbb006a91f74` |
> | `docs/architecture/rust-target/cargo_workspace_design.md` | [Cargo Workspace Design](#merged-record-cargo-workspace-design) | `5e5da2b596894a05` |
> | `docs/architecture/rust-target/rust_technology_stack.md` | [Rust Technology Stack Selection](#merged-record-rust-technology-stack-selection) | `a83dede38c3d3350` |


This is the high-level design; per-service detail is in `target_architecture.md` (section below), workspace layout in `target_architecture.md` (section below), and the full decision log in `target_architecture.md` (section below). All items here are DESIGN-DECISION unless tagged otherwise.

## 1. Guiding principle

Preserve the existing system's service boundaries, database ownership, and language-independent database-enforced invariants (RLS, triggers) exactly. Replace Python/Go **application code** with Rust, service by service, behind unchanged external contracts. Do not consolidate databases, do not collapse service boundaries "because Rust makes it easy," and do not redesign the realtime core's invariants — port them.

This directly follows from the evidence: database-per-service is real and enforced at the strongest level found (physically separate Postgres instances, AUDIT-VERIFIED, Phase 2 §4); the realtime core's race-condition handling is deliberately engineered and documented in its own source comments (AUDIT-VERIFIED, Phase 1 §7); and six of nine databases already have a working, CI-enforced, language-independent tenant-isolation mechanism (RLS) that a Rust service inherits for free simply by connecting with the same restricted role the current services use (AUDIT-VERIFIED, Phase 5 §7).

## 2. What becomes Rust, what stays, what retires

| Disposition | Components |
|---|---|
| **Migrate to Rust** (justified per-component below and in `service_catalog_and_disposition.csv`) | auth-svc, billing-svc, integrations-svc, sticky-svc, task-svc, telemetry-svc, email-worker, messaging-svc, notification-svc, ws-gateway (+ its `delivery-svc`/`outbox-redrive` binaries), sticky-relay, doc-converter |
| **Retain in current language, pending a bounded decision** | region-bridge (migrate-or-retire decision, zero production risk either way — not currently deployed) |
| **Retain as Node/TS by default** | graph-gw — a thin, stateless read-composition BFF; see `mixed_fleet_and_rollback_strategy.md` (section "Merged record: GraphQL Gateway Disposition") for the full evaluation. Not excluded from a future Rust port, just not justified as part of this wave. |
| **Not part of this backend migration** | `apps/web`, `apps/desktop`, `apps/mobile`, `packages/shared`/`app`/`ui` — frontend compatibility is the constraint this migration must satisfy, not a migration target |
| **Consolidate during migration, not after** | The 4 duplicated Python/Go shared packages (`authz_version`/`authzver`, `internal_auth`/`internalauth`, `jwks_auth`/`jwtauth`, `kafka_security`/`kafkaauth`) collapse into one Rust crate each, used by every Rust service, closing BW-05 (duplicated security-critical logic) rather than adding a third parallel implementation |

Counts: 14 existing backend components (13 services + 1 shared-library tree) inventoried; 12 recommended for Rust migration; 1 recommended to remain Node/TS by default (graph-gw); 1 requires a migrate-or-retire owner decision before either applies (region-bridge).

## 3. Architectural style

**Decision: preserve the existing per-service, per-database boundaries as independent Rust service executables, sharing a common set of Rust library crates for cross-cutting concerns (auth, database access, Redis, Kafka, crypto, observability).** Not a modular monolith, not a service mesh, not a wholesale consolidation.

Rationale: the current system's 13 backend services each own a distinct business domain and (with 3 documented exceptions) a distinct, RLS-or-trigger-protected database. Services already communicate exclusively via Kafka events, documented internal HTTP APIs, or (for ws-gateway/delivery-svc) a push-based internal protocol — never shared database access. A modular monolith would require either sharing one Postgres connection pool across formerly-isolated RLS contexts (risking exactly the `app.org_id` session-variable leakage `database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design") identifies as the one operational risk of RLS) or recreating per-module isolation inside one process, which is strictly more complex than keeping the processes separate. See ADR-01.

Each Rust service remains **independently deployable**, matching today's per-service Docker images and the deploy pipeline's existing `DEPLOY_CORE_SERVICES` allowlist model (AUDIT-VERIFIED, Phase 2 §13) — a Rust port of one service does not require redeploying any other.

## 4. Domain boundaries and write ownership

| Domain | Owning service (current and target) | Entities |
|---|---|---|
| Identity and authentication | auth-svc | users, orgs, identities, roles, refresh tokens, MFA, audit log, authz-version |
| Organizations and authorization | auth-svc | org lifecycle, ownership, invites, admin console |
| Tasks and projects | task-svc | tasks, projects, channels, schedules |
| Messaging and collaboration | messaging-svc | channels, conversations, threads, mail, attachments |
| Realtime communication | ws-gateway (+ delivery-svc) | WebSocket fan-out, presence, WebRTC signaling relay |
| Notifications | notification-svc | push registration, notification feed |
| Integrations | integrations-svc | OAuth connections, app credentials, outbound provider messaging |
| Billing and credits | billing-svc | credit ledger, Razorpay purchases, renewals |
| Telemetry and activity | telemetry-svc | activity beacons, timelines, anomaly detection |
| Sticky notes | sticky-svc (CRUD) + sticky-relay (delivery timing) | sticky pins |
| Document conversion | doc-converter | Office→PDF/JSON sandboxed conversion |
| Email delivery | email-worker | invite/relay mail dispatch |

This table is unchanged from the current system (AUDIT-VERIFIED, Phase 1 §6/§8) — the target design does not move any entity's write ownership between services. Each service's own `org_keys` table (for the 5 services that encrypt data) remains independently owned per `authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management"); this is deliberate duplication (each service needs its own DEKs for crypto-shredding to work per-service), not a migration bug to fix.

## 5. How a request flows (target state, for a single already-ported Rust service)

1. Frontend → Caddy (WAF) → the owning service (unchanged edge).
2. The service's Rust HTTP framework verifies the JWT via the shared `bliss-auth` crate (EdDSA/JWKS, canonical contract — see `authentication_and_authorization_architecture.md`) and the authorization-version guard (shared `bliss-authz` crate, Redis-backed, fail-closed).
3. For the 6 RLS-protected databases, the service's database crate (`bliss-db`) opens a transaction and issues `SET LOCAL app.org_id = $1` before any query, exactly as current services do.
4. Business logic executes; database-enforced invariants (triggers, RLS, CHECK constraints) remain in Postgres unchanged — the Rust service does not reimplement them.
5. Any state change needing cross-service propagation is written to the service's own `outbox` table in the same transaction and published to Kafka by a `bliss-outbox` poller (optionally accelerated by `LISTEN/NOTIFY`, preserving `outbox_wake_after_insert`'s existing pattern).
6. Realtime-relevant events reach `ws-gateway`/`delivery-svc` via the existing Kafka topics, fan out to WebSocket connections unchanged.

See `target_system_architecture.mmd` for the full diagram.

## 6. What this migration deliberately does not change

- Database ownership, FK/cascade semantics, CHECK-constraint enum definitions, RLS policies, and trigger-enforced invariants (`database_architecture.md`, `database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation")).
- Redis key/channel namespaces for `authz:*`/`orgsusp:*` (`kafka_event_architecture.md` (section "Merged record: Redis Architecture (Target)")).
- Kafka topic names, partitioning, and consumer-group topology options (broadcast vs. routed) (`kafka_event_architecture.md`).
- WebSocket wire contract and backpressure/replay semantics (`kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture")).
- External HTTP/GraphQL/WebSocket contracts consumed by `packages/shared` (`mixed_fleet_and_rollback_strategy.md` (section "Merged record: API and Frontend Compatibility Architecture")).


---

## Merged record: Rust Service Architecture — Per-Service Detail

> **Former file:** `docs/architecture/rust-target/rust_service_architecture.md` (last modified 2026-11-13, SHA-256 `8c5f90f75c266079…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Expands `service_boundary_design.md` into the per-service fields the brief's §6.3 requires. DESIGN-DECISION unless tagged otherwise. "Acceptance criteria" cross-references `testing_and_acceptance_architecture.md`/`rust_acceptance_criteria.csv` rather than repeating it.

### auth-svc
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

### billing-svc
- **Rust target**: `rust/apps/billing-svc`, modules `ledger`, `purchases`, `razorpay`, `reconciliation`, `renewal`.
- **Database**: owns `billingdb`; **no RLS today (D-01)** — Rust port must not silently add or silently omit RLS; D-01 must be resolved first (`open_decisions_and_blockers.md`).
- **Redis**: none today (BW4-01) — same open question applies to rate limiting.
- **Kafka**: lazy producer to `billing.events.v1` (connects only when there's a row to publish — port this laziness, it's why billing-svc can run in the Kafka-less staging compose).
- **Background jobs**: `outbox_poller.py` → `bliss-outbox`.
- **Authentication/authorization**: JWT-verified; internal auth via `app/platform_authz.py` (not independently re-opened — port behavior as found, flag for contract-depth closure during the port per `service_migration_gate_template.md`).
- **Failure behavior**: webhook signature verification (Razorpay HMAC) must be ported byte-exact; idempotent purchase/retry flows are financial-correctness-critical — no new retries on non-idempotent paths (`error_handling_and_reliability.md`).
- **Migration strategy**: use `docker-compose.billing-staging.yml` as the verification harness, exactly as the existing compose file was built for.
- **Acceptance criteria**: `rust_acceptance_criteria.csv` row 9 + D-01 sign-off as a precondition.

### integrations-svc
- **Rust target**: `rust/apps/integrations-svc`, modules `oauth`, `credentials`, `outbound`, `webhooks`.
- **Database**: owns `integrationsdb` (RLS present, 4 FKs). `oauth_states`/`integration_connections.oauth_app_credential_id → provider_app_credentials` SET NULL-on-delete behavior must be preserved exactly, not silently changed to CASCADE/NO ACTION.
- **Shared crate dependencies**: `bliss-crypto` (has `org_keys`), `bliss-db` (RLS), `bliss-kafka`.
- **Migration strategy**: audit each third-party OAuth provider integration individually before porting (credential-handling sensitivity).

### sticky-svc
- **Rust target**: `rust/apps/sticky-svc`. Smallest schema (4 tables, RLS present). Early migration candidate.
- **Pairs with**: sticky-relay (separate binary, HTTP client to sticky-svc's internal API — preserve the split).

### task-svc
- **Rust target**: `rust/apps/task-svc`, modules `tasks`, `projects`, `schedules`, `analytics`.
- **Database**: owns `taskdb` (RLS present, 8 FKs — 5 CASCADE, 3 NO ACTION; preserve exactly).
- **Kafka**: producer+consumer on `task.events.v1`.
- **Standard port** — medium complexity, no unusual invariant beyond RLS + FK fidelity.

### telemetry-svc
- **Rust target**: `rust/apps/telemetry-svc`, modules `beacons`, `timeline`, `anomaly`, `meeting_sync`.
- **Database**: owns `telemetrydb` (RLS present, date-range-partitioned — forward-provisioned partitions, confirmed OBSERVED). The Rust data-access layer must either reproduce partition-aware querying or make a deliberate, documented decision to consolidate to logical tables with a migration-time data move (AUDIT-VERIFIED risk, Phase 2 §4d) — this architecture recommends reproducing partition-aware querying (lower risk, no data migration needed) unless a future phase finds a specific reason to simplify.
- **No outbox table found** — appears to be a pure consumer/sink; the Rust port should not invent a producer role it doesn't have today.

### email-worker
- **Rust target**: `rust/apps/email-worker`, two Tokio tasks (invite consumer, relay consumer) in one binary, matching today's single-process-two-consumers design.
- **Health**: today uses filesystem heartbeat files (not HTTP) — port the identical mechanism, or add an HTTP `/healthz` and join `DEPLOY_CORE_HEALTH_SERVICES`'s automated gate (a genuine improvement opportunity, DESIGN-DECISION, not required for parity).
- **Database**: owns `emaildb` — **no RLS today (D-02)**.

### messaging-svc
- **Rust target**: `rust/apps/messaging-svc`, internal modules `chat`, `calls`, `mail`, `maps` sharing one `PgPool` (see `service_boundary_design.md`).
- **Database**: owns `messagingdb` (40 logical/103 physical tables incl. partitions, RLS present, 11 FKs — majority CASCADE, `task_discussions.thread_id` SET NULL — preserve exactly).
- **Encryption**: already has its own Go crypto package (`internal/crypto`), confirmed byte-compatible with Python's via committed interop test vectors (`cryptography_and_key_management.md`) — the Rust port's `bliss-crypto` usage here has the lowest cross-language-compatibility risk of any service precisely because this proof already exists.
- **Background jobs**: `outbox_wake_after_insert` trigger (kept in Postgres, optional `LISTEN/NOTIFY` consumer in Rust for the latency win) + 4 standalone maintenance binaries (`backfill-threads`, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`) ported as separate small Rust binaries in the same `apps/messaging-svc` crate.
- **Realtime**: the `call_participants_stints` trigger stays in Postgres — the Rust call-handling code does not need to remember to write stint records on any of its ~20 write paths (`postgres_trigger_preservation.md`).
- **Known open bug (BW2-03)**: the intermittent-401 bug in this service's auth path should be root-caused before, not during, the port (`open_decisions_and_blockers.md`).
- **Migration strategy**: decompose by module during the port; do not lift-and-shift as one 114-route diff.

### notification-svc
- **Rust target**: `rust/apps/notification-svc`. Database owns `notificationdb` — **no RLS today (D-02)**. Smaller, mechanical; early-medium candidate.

### ws-gateway (+ delivery-svc + outbox-redrive)
- **Rust target**: `rust/apps/ws-gateway` (main gateway binary) + `rust/apps/delivery-svc` (routed-mode binary, same crate's alternate entrypoint, mirroring today's one-module-three-binaries structure) + `rust/apps/outbox-redrive` (maintenance tool).
- **No persistent storage** — Redis (presence/outbox/node-registry) + Kafka (consume) only.
- **The entire value of this service is in its invariants, not its routes** — see `websocket_realtime_architecture.md` for the exhaustive, non-negotiable list (64-slot buffer, shed-and-replay, teardown ordering, 20s ping-tick re-auth, WebRTC signaling bypass). Port with the existing 46-file Go test suite (including its race tests) translated alongside the code, not after.
- **Acceptance criteria**: `rust_acceptance_criteria.csv` rows 11-12; no criterion exists yet for routed mode specifically (zero existing test coverage to compare against — must be designed before it can be used as an acceptance bar).

### sticky-relay
- **Rust target**: `rust/apps/sticky-relay`. Stateless HTTP client to sticky-svc. Low complexity; early candidate.

### region-bridge
- **No target assigned yet** — OWNER-DECISION required (migrate-or-retire) before this row of `rust_service_architecture.md` can be completed. See `open_decisions_and_blockers.md`. Zero production risk either way since it is not currently deployed (AUDIT-VERIFIED, Phase 1 §3).

### doc-converter
- **Rust target**: `rust/apps/doc-converter`. Thin HTTP/process-management wrapper around the same sandboxed LibreOffice-headless invocation — LibreOffice itself is not replaced. Low complexity, low risk; good confidence-building first/early port given its small surface and absence of any database or RLS concern.

### graph-gw — see `graphql_gateway_disposition.md` for the full evaluation; not assigned a Rust target in this wave.


---

## Merged record: Service Boundary Design

> **Former file:** `docs/architecture/rust-target/service_boundary_design.md` (last modified 2026-11-13, SHA-256 `0f36cbb006a91f74…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

DESIGN-DECISION, building on `target_architecture.md` §3-4. This document covers architectural style (brief §6.1) and domain boundaries (brief §6.4) in depth.

### 1. Architectural style evaluation

| Style | Evaluation |
|---|---|
| **Independent Rust services per existing service boundary (CHOSEN)** | Matches the current, verified-strict database-per-service and Kafka/HTTP-only inter-service communication model exactly. Each service remains independently deployable, independently scalable (relevant for ws-gateway specifically — see `websocket_realtime_architecture.md`), and independently portable (one service can move to Rust while 12 others stay Python/Go, which is the entire premise of an incremental migration). |
| Modular monolith for tightly-coupled domains | Rejected as a default. The one place genuine coupling exists — messaging-svc's chat/calls/mail/maps sub-domains sharing one 40-table schema — is already flagged by the audits as a candidate for **internal** decomposition (Phase 1 §20 step 7: "decomposed if practical... rather than ported as one 36-table monolith"), but this is a question of how messaging-svc's own Rust crate is organized internally (modules, not separate deployables), not a case for merging it with other services. See `rust_service_architecture.md` §messaging-svc. |
| Dedicated workers | Kept exactly where they exist today: email-worker, sticky-relay, and the three messaging-svc/ws-gateway maintenance binaries (`backfill-threads`, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`, `outbox-redrive`) each become their own small Rust binary within the owning service's `apps/` entry, not folded into the main server binary. |
| API gateways | `graph-gw` remains the one gateway in this system; no new internal gateway is introduced. Service-to-service calls stay direct HTTP (`internal_service_communication.md`), matching today. |
| Event-driven communication | Kept exactly — Kafka remains the async backbone; no new event bus is introduced (`kafka_event_architecture.md`, §5.9/§10 compliance). |

**Which components remain independently deployable, and why**: all 12 components recommended for Rust migration remain independently deployable — each is its own `rust/apps/<name>` binary, its own Docker image (replacing, not merging with, its current `services/<name>/Dockerfile`), and is added to `DEPLOY_CORE_SERVICES`/`DEPLOY_CORE_HEALTH_SERVICES` in place of its predecessor at cutover (see `mixed_fleet_and_rollback_strategy.md`). This preserves the deploy pipeline's existing per-service allowlist model (AUDIT-VERIFIED, Phase 2 §13) without requiring it to be redesigned.

### 2. Domain boundaries (detail beyond `target_architecture.md` §4)

#### Identity and authentication — auth-svc
Owns: `users`, `orgs`, `identities`, `user_roles`/`roles`, `refresh_tokens`, `mfa_backup_codes`, `invites`/`invite_batches`, `org_keys`, `org_owner_assignments`, `audit_log`, `authz_version`. Blast radius: every other service trusts its JWKS and authorization-version signal (AUDIT-VERIFIED, Phase 1 §17) — this is a migration-**sequencing** fact (see `service_migration_sequence.csv`), not a domain-boundary one; auth-svc's domain ownership itself does not change.

#### Organizations and authorization — auth-svc (same service, distinct sub-domain)
Org lifecycle, ownership transfer, deletion/purge orchestration. Database-enforced invariants (owner guards, authz-version bump, audit chain) stay in Postgres per `postgres_trigger_preservation.md` — the Rust auth-svc does not reimplement them, it inherits them by connecting with the same restricted role.

#### Tasks and projects — task-svc
Owns `tasks`, `task_assignees`, `task_comments`, `task_schedules`, `projects`, `project_channels`/`task_channels`, `availability_hidden`. FK-protected (8 FKs, mixed CASCADE/NO ACTION — `database_architecture.md`).

#### Messaging and collaboration — messaging-svc
Owns the 40-table `messagingdb` schema: chat (channels/conversations/threads/reactions), calls (LiveKit-backed), internal mail, attachments, maps/geocoding. **Internal module boundary recommendation** (not a service split): structure the Rust crate as `messaging-svc/{chat, calls, mail, maps}` modules sharing one `sqlx::PgPool`, mirroring the audits' own observation that these sub-domains are "fairly separable by table ownership already" (AUDIT-VERIFIED, Phase 1 §20) — this makes a *future* split possible without committing to it now, and makes the initial port's code review tractable module-by-module instead of as one 114-route diff.

#### Realtime communication — ws-gateway (+ delivery-svc)
No persistent storage of its own (Redis + Kafka only). Domain boundary is the WebSocket connection lifecycle and fan-out routing — see `websocket_realtime_architecture.md` for the full invariant list that must be ported, not redesigned.

#### Notifications — notification-svc
Owns `notificationdb` (5 tables, 0 FKs, 0 triggers — see D-02 in `open_decisions_and_blockers.md`). Push device registration, notification feed/read-state, outbox-driven fan-in from other services.

#### Integrations — integrations-svc
Owns `integrationsdb` (RLS-protected). OAuth connections, app-level credentials, outbound provider messaging, webhook ingestion. Credential-handling sensitivity (AUDIT-VERIFIED, Phase 1 §17) means its `oauth_states`/`integration_connections` SET NULL-on-credential-delete FK behavior must be preserved exactly (`database_architecture.md`).

#### Billing and credits — billing-svc
Owns `billingdb` (2 FKs, 0 triggers, **no RLS** — D-01). Credit ledger, Razorpay purchase/webhook/reconciliation, donations, renewal runs. Financial-correctness-sensitive; see `service_migration_blueprints.md` for the staging-compose-based migration harness this service already has (`docker-compose.billing-staging.yml`).

#### Telemetry and activity — telemetry-svc
Owns `telemetrydb` (RLS-protected, date-range-partitioned). Activity beacons, timelines, anomaly detection, meeting-sync reconciliation.

#### Sticky notes — sticky-svc (CRUD, RLS-protected `stickydb`) + sticky-relay (delivery timing, stateless)
Domain boundary matches the current, deliberate CRUD/timing split — not merged in the target design.

#### Document conversion — doc-converter
No database. Explicitly a sandboxed, single-purpose LibreOffice-headless wrapper — "the ONLY place in BlissWork that opens an Office file" (AUDIT-VERIFIED, Phase 1 §2, Dockerfile comment). The Rust port is a thin HTTP/process-management wrapper around the same sandboxed LibreOffice-headless invocation; this migration does not attempt to replace LibreOffice itself with a Rust-native document library (no such library has the required format fidelity, and doing so would be an unjustified, out-of-scope redesign). The isolation boundary (a dedicated, minimally-privileged container with no other service's secrets) must be preserved exactly.

#### Email delivery — email-worker
No HTTP API; two Kafka consumers (invite, relay) in one process today, ported as two Tokio tasks (or two small binaries, consistent with "dedicated workers" above) in one Rust `apps/email-worker`.

### 3. What does NOT change in this design

- No database is merged or re-partitioned by service boundary; `database_architecture.md` §1 states this as a hard constraint.
- No service gains write access to another service's tables.
- No new internal gateway or service mesh is introduced between services that call each other directly today.


---

## Merged record: Cargo Workspace Design

> **Former file:** `docs/architecture/rust-target/cargo_workspace_design.md` (last modified 2026-11-13, SHA-256 `5e5da2b596894a05…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

DESIGN-DECISION throughout. This is a design proposal — no directory or file under it has been created on disk by this phase, per the architecture-only constraint.

### 1. Workspace root

A single Cargo workspace at a new top-level `rust/` directory (sibling to `services/`, `apps/`, `packages/`), so the eventual Rust services live alongside, not inside, the existing per-language service directories — avoiding any ambiguity with `services/<name>/Dockerfile` build contexts during mixed-fleet operation (`mixed_fleet_and_rollback_strategy.md`).

```
rust/
  Cargo.toml            # [workspace], workspace.dependencies
  apps/
    auth-svc/
    billing-svc/
    task-svc/
    telemetry-svc/
    sticky-svc/
    integrations-svc/
    email-worker/
    messaging-svc/
    notification-svc/
    ws-gateway/
    delivery-svc/
    outbox-redrive/
    sticky-relay/
    doc-converter/
  crates/
    bliss-auth/          # JWT/JWKS verification (replaces jwks_auth + jwtauth + ws-gateway's own verifier)
    bliss-authz/         # authorization-version guard (replaces authz_version + authzver)
    bliss-internal-auth/ # internal-service auth (replaces internal_auth + internalauth)
    bliss-kafka-auth/     # Kafka client auth (replaces kafka_security + kafkaauth)
    bliss-db/            # Postgres pool + per-request RLS transaction helper
    bliss-redis/          # fred wrapper, named-key-family constants
    bliss-kafka/          # rust-rdkafka wrapper, outbox producer + idempotent-consumer helper
    bliss-outbox/         # generic outbox poller (consumes bliss-db + bliss-kafka)
    bliss-crypto/         # AES-256-GCM envelope encryption, KEK providers (dev Argon2id + Vault Transit)
    bliss-audit/          # audit-log hash-chain client (write_audit + verify, byte-compatible with existing chain)
    bliss-contracts/      # shared request/response DTOs per documented endpoint, OpenAPI schema source
    bliss-error/          # canonical error enum + HTTP/WS error-response encoding
    bliss-observability/  # tracing/OTel/metrics setup, correlation-ID middleware
    bliss-config/         # typed env-var config loading, matching existing per-service config.py/config.go conventions
    bliss-test-support/   # fixture builders, cross-language test-vector loaders (JWT fixtures, crypto interop vectors)
  xtask/                  # workspace-level dev tooling (migration-aware test runner, parity-fixture generator)
```

### 2. Crate responsibilities, interfaces, dependencies, consumers

| Crate | Responsibility | Public interface (sketch) | Depends on | Consumers | Ownership |
|---|---|---|---|---|---|
| `bliss-auth` | Verify EdDSA JWTs against JWKS; single-flighted, cooldown-bounded `kid` cache | `verify_bearer(token: &str) -> Result<Claims, AuthError>` | `bliss-error`, `jsonwebtoken` | every HTTP/WS service | Platform/security |
| `bliss-authz` | Authorization-version Redis guard; read side only (write side stays in Postgres triggers) | `AuthzGuard::check(claims: &Claims, method: &str) -> Result<(), AuthError>` | `bliss-redis`, `bliss-error` | every service | Platform/security |
| `bliss-internal-auth` | Internal-service-to-service auth for `/internal/*` routes | `verify_internal(req) -> Result<(), AuthError>` | `bliss-error` | every service exposing `/internal/*` | Platform/security |
| `bliss-kafka-auth` | Kafka client TLS/SASL config loader | `kafka_client_config() -> ClientConfig` | `rust-rdkafka` | every Kafka producer/consumer | Platform |
| `bliss-db` | `PgPool` construction; `with_org_context(pool, org_id, \|tx\| ...)` helper that issues `SET LOCAL app.org_id` as the first statement of a transaction and never exposes the pool's raw connections to request handlers directly | `with_org_context<T>(pool, org_id, f: impl FnOnce(&mut Transaction) -> BoxFuture<Result<T>>) -> Result<T>` | `sqlx` | every database-backed service | Platform/data |
| `bliss-redis` | `fred` client wrapper; named constants for every key/channel family in `redis_architecture.md` | `AuthzKeys::version(user_id)`, etc. | `fred` | every service touching Redis | Platform |
| `bliss-kafka` | Producer/consumer wrapper; idempotent-consumer helper matching `consumed_events` | `Producer::publish(topic, key, payload)`, `Consumer::run(group, topics, handler)` | `rust-rdkafka`, `bliss-db` | every Kafka-touching service | Platform |
| `bliss-outbox` | Generic transactional-outbox poller + optional `LISTEN/NOTIFY` fast path | `OutboxPoller::run(pool, kafka, table: &str)` | `bliss-db`, `bliss-kafka` | every service with an `outbox` table | Platform |
| `bliss-crypto` | Envelope encryption; KEK providers | `Cryptor::encrypt/decrypt`, `DevKekProvider`, `VaultTransitKekProvider` | `aes-gcm`, `argon2`, `bliss-db` | auth-svc, integrations-svc, messaging-svc, task-svc, telemetry-svc (the 5 services with `org_keys`) | Platform/security |
| `bliss-audit` | `write_audit`/verify, byte-compatible hash computation | `write_audit(tx, entry) -> Result<()>`, `verify_chain(org_id) -> Result<VerifyReport>` | `bliss-db`, `sha2` | auth-svc only | Platform/security |
| `bliss-contracts` | DTOs for every endpoint brought to contract depth; OpenAPI generation source | per-route request/response structs | `serde` | every HTTP service | Per-domain, reviewed by platform |
| `bliss-error` | One closed error-code enum; HTTP/WS encoding | `AppError`, `impl IntoResponse for AppError` | `serde_json` | every service | Platform |
| `bliss-observability` | `tracing`/OTel/metrics init, correlation-ID middleware | `init_observability(service_name)` | `tracing`, `opentelemetry` | every service | Platform |
| `bliss-config` | Typed config loading from env | `Config::from_env() -> Result<Self>` (per-service config structs compose this) | `serde`, `envy`-equivalent | every service | Per-service |
| `bliss-test-support` | Fixture builders; loads the existing cross-language test vectors (JWT fixtures, `crypto_interop_vectors`) | `fixtures::jwt::valid()`, `fixtures::crypto::blob_v7()` | `bliss-auth`, `bliss-crypto` | every service's test suite | Platform |

### 3. Avoiding a "god `common` crate"

Each crate above has exactly one cross-cutting concern. `bliss-auth` does not depend on `bliss-db`; `bliss-crypto` depends on `bliss-db` only for the `org_keys` read, not the other direction. `bliss-contracts` (DTOs) has no runtime dependency on any infrastructure crate — it is pure data types plus `serde`, so a frontend-facing OpenAPI generator can consume it without pulling in Postgres/Redis/Kafka clients transitively. This mirrors the actual current-system separation (`services/shared/crypto` never imports `services/shared/jwtauth`, confirmed by this phase's own directory inspection) rather than inventing a new one.

### 4. Dependency graph (crates only, no cycles)

```
bliss-error, bliss-config, bliss-observability   (leaf — no internal deps)
        |
bliss-db, bliss-redis, bliss-kafka-auth          (depend on bliss-error)
        |
bliss-kafka (depends on bliss-db for idempotent-consumer bookkeeping)
        |
bliss-outbox (depends on bliss-db + bliss-kafka)
bliss-crypto (depends on bliss-db for org_keys)
bliss-audit  (depends on bliss-db)
bliss-auth, bliss-authz, bliss-internal-auth     (depend on bliss-redis + bliss-error, not bliss-db)
        |
bliss-contracts (depends only on serde — no infra crate)
bliss-test-support (depends on bliss-auth + bliss-crypto for fixture generation)
        |
apps/* (each app depends on the platform crates it needs; no app-to-app dependency)
```

No service-specific business logic lives in any `crates/` entry — every `crates/bliss-*` member is infrastructure or a cross-service contract, never a home for one service's domain logic that another is tempted to reach into.

### 5. Test support crates

`bliss-test-support` is the one place cross-language test fixtures are loaded into Rust test suites: it reads the literal fixture files this architecture recommends extracting from `services/shared/crypto/tests/test_crypto_interop_vectors.py` / `services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` into a language-neutral format (e.g. a small JSON fixture file both Python, Go, and Rust test suites load), per `testing_and_acceptance_architecture.md`'s cross-language parity requirement — rather than each language hand-copying the hex constants into its own source as happens today.


---

## Merged record: Rust Technology Stack Selection

> **Former file:** `docs/architecture/rust-target/rust_technology_stack.md` (last modified 2026-11-13, SHA-256 `a83dede38c3d3350…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

All selections are DESIGN-DECISION, evaluated against the requirements in `docs/audits/phase4/rust_migration_requirements.md` and the workload facts in `current_state_architecture.md` — not against popularity. Per-concern ADRs are in `architecture_decision_records.md` (ADR-02 through ADR-09); this document carries the comparison matrix and rationale.

### 1. Async runtime — **Tokio**

Requirements: long-lived WebSocket connections at the scale `ws-gateway`'s existing load-test profiled (0/500/1500/2400 connections, `loadtest/pprof_profiles/`, AUDIT-VERIFIED Phase 3 §9); Kafka consumer concurrency; graceful shutdown matching `hub.CloseAll()`'s existing drain behavior; structured cancellation for the RLS-session-scoped database work in `rls_and_tenant_isolation_design.md`.

| Candidate | Fit |
|---|---|
| **Tokio** | Only runtime with first-class, mature ecosystem support for every library this stack needs (axum, sqlx, redis-rs/fred, rdkafka/rust-rdkafka, tungstenite derivatives) simultaneously. Multi-threaded scheduler matches the current Go runtime's concurrency model closely enough that ws-gateway's existing invariants (per-connection goroutine → per-connection task) port conceptually, not just syntactically. |
| async-std / smol | Smaller ecosystems for Kafka/Postgres clients specifically; would force a secondary runtime bridge for at least one dependency. Rejected — adds risk with no offsetting benefit. |

**Decision: Tokio**, current stable, multi-threaded scheduler. Version policy: track the latest stable minor; pin exact patch in each service's `Cargo.toml` for reproducible builds, matching the existing Python `requirements-dev.txt`/Go `go.sum` pinning discipline already in use.

### 2. HTTP framework — **Axum**

Requirements: middleware composition equivalent to FastAPI's dependency-injection auth guards (`PrincipalDep`/`OrgAdminDep`, AUDIT-VERIFIED Phase 2 §3) and chi's middleware chain; WebSocket upgrade support (needed for `ws-gateway`); testability matching the existing 46-Go-file ws-gateway test suite's style; OpenAPI generation to formalize the ~315 currently-undocumented routes during each service's port.

| Concern | Axum | Actix Web |
|---|---|---|
| Middleware/extractor model | `tower::Layer` + typed extractors — maps directly onto FastAPI's dependency pattern (an extractor *is* a typed, composable guard) | Actor-model middleware, more ceremony for a direct FastAPI-dependency translation |
| WebSocket support | Native, via `axum::extract::ws`, used directly in `tower`-composed services | Native, via `actix-web-actors` — an additional actor abstraction layer `ws-gateway`'s port does not need |
| Ecosystem maturity | Maintained by the Tokio project itself; the most-used framework in the `tower` ecosystem this stack already needs for Tonic/gRPC-style internal calls if ever added | Mature, but a separate ecosystem from `tower` — would mean two different middleware idioms across this stack's HTTP and any future gRPC internal surface |
| OpenAPI generation | `utoipa`/`aide` integrate cleanly with Axum's typed extractors | Also supported, no material advantage |
| Performance | Comparable; neither is the bottleneck for this workload (I/O- and Postgres/Redis/Kafka-bound services, not CPU-bound HTTP parsing) | Comparable |

**Decision: Axum.** One standard HTTP framework for every Rust service, including `ws-gateway`'s WebSocket endpoints — no second framework for a special case.

### 3. Database access — **SQLx**

This is the single most consequential pick given §7.2's mandatory requirement: **reliable per-request transaction-scoped `SET LOCAL app.org_id`** for the 6 RLS-protected databases, with zero risk of a connection returning to the pool still carrying a previous request's session variable.

| Concern | SQLx | Diesel | SeaORM |
|---|---|---|---|
| Transaction control | Explicit `Transaction<'_, Postgres>` object; `SET LOCAL` is just another query issued on that transaction before the `COMMIT`/`ROLLBACK` that ends it — session state cannot leak because `SET LOCAL` is itself transaction-scoped by Postgres, and SQLx returns the connection to the pool only after that boundary | Transactions are explicit too, but Diesel's sync-first design (its async story, `diesel-async`, is a secondary layer) adds friction for this stack's otherwise fully-async services | Built on SQLx underneath, but its abstraction layer makes the "issue `SET LOCAL` as the very first statement in this transaction, unconditionally" pattern harder to enforce uniformly across every repository method it generates |
| Compile-time query checking | `query!`/`query_as!` macros check SQL against a live or cached schema at compile time — directly useful for porting ~315 under-documented routes correctly | Compile-time checking via its schema DSL (`diesel print-schema`), a different workflow from writing raw SQL, which this system's existing migrations already are | Compile-time checking is weaker than SQLx's; SeaORM favors runtime-generated queries |
| Explicit SQL / RLS fit | First-class — SQLx is "just SQL with a safety net," which matches this system's migration-file style exactly (every current trigger/RLS policy in `postgres_trigger_preservation.md` was written as raw SQL) | Possible but works against Diesel's query-builder-first design philosophy | Works against SeaORM's ORM-first design even more than Diesel |
| Multi-database (9 separate Postgres instances, one pool per service) | Trivial — one `PgPool` per service, exactly mirroring today's one-role-per-database model | Same | Same |
| Migration safety | SQLx's own `sqlx migrate` tooling is optional; this architecture recommends **keeping the existing SQL migration files and runner convention** (`scripts/check-migrations.mjs`'s CI gate) rather than adopting a new migration tool — see `database_migration_strategy.md` | n/a | n/a |

**Decision: SQLx**, `PgPool` per service, raw SQL via `query!`/`query_as!`. The per-request RLS pattern (ADR-11) is: acquire a transaction, `sqlx::query("SET LOCAL app.org_id = $1").bind(org_id).execute(&mut *tx)`, run the request's queries on `&mut *tx`, then `tx.commit()` or `tx.rollback()` — never issue `SET LOCAL` on the pool directly, and never reuse a transaction across requests. SQLx's `Transaction` type makes "forgot to scope this to one transaction" a compile error (the session-variable-setting query and the business queries must share the same `&mut Transaction` borrow), which is the single property Diesel's and SeaORM's higher-level abstractions make structurally harder to guarantee uniformly across every handler.

### 4. Redis — **fred**

Requirements: async, pooled, Lua `EVAL` support (for the `authz_publish.py`-equivalent conditional-set script and `captcha_service.py`'s Lua call), pub/sub (for `authz:changed`/`orgsusp:changed`), ZSET operations (for `ws-gateway`'s presence/outbox).

| Candidate | Fit |
|---|---|
| **fred** | Native async, built-in connection pooling and automatic reconnection, first-class pub/sub with its own task-based subscriber model (fits Tokio's task model directly), scripting support, actively maintained with Redis Cluster compatibility if `ws-gateway`'s `s.tag()` hash-tag convention (named, body never read, across all 5 audit phases — OPEN) turns out to matter for a future cluster migration |
| redis-rs (`redis` crate) + `bb8`/`deadpool` | Also viable, more manual pool wiring; `fred`'s built-in pooling and reconnection reduce custom code for the same guarantees |

**Decision: fred.** Key-string and channel-name reuse is a hard **compatibility**, not library, requirement — see `redis_architecture.md` for the literal strings that must not change regardless of client library.

### 5. Kafka — **rust-rdkafka**

Requirements: consumer groups (both the current per-pod broadcast groups and the dormant `delivery-svc` single-stable-group routed mode), manual offset commit for exactly the idempotent-consumer pattern already in use (`consumed_events` tables), partition-aware production matching the existing `outbox` + poller pattern, DLQ production matching existing `*-dlq` topics.

| Candidate | Fit |
|---|---|
| **rust-rdkafka** | A mature binding over `librdkafka` (the same C library many production Kafka deployments already trust), full consumer-group/rebalance/offset-commit control, broadly considered the production-grade choice in the Rust Kafka ecosystem |
| kafka-rust | Unmaintained; rejected outright |
| Pure-Rust alternatives (e.g. `rskafka`) | Less mature consumer-group/rebalance handling as of this evaluation; `rust-rdkafka`'s dependency on `librdkafka` (a C library, requiring it to be vendored/linked) is an accepted cost for the stronger correctness guarantees on rebalance behavior, which is exactly the untested interaction (`durable` package state vs. partition handoff) Phase 3 §9 flagged as needing validation before routed mode goes live |

**Decision: rust-rdkafka.**

### 6. WebSocket — **Axum's native WebSocket support (tokio-tungstenite underneath)**

No separate framework decision is needed beyond §2's Axum pick — `axum::extract::ws` is a thin, well-maintained wrapper over `tokio-tungstenite`. The hard requirements (64-slot non-blocking per-connection buffer, shed-and-replay, race-guarded teardown, 20s ping-tick re-authorization) are **application-level invariants to port, not framework features to acquire** — see `websocket_realtime_architecture.md` for the exact Rust-idiom translation of each one (bounded `tokio::sync::mpsc` channel in place of Go's buffered channel; `tokio::select!` with explicit drain phases in place of `writerStopWait`/`workerStopWait`).

### 7. Serialization — **Serde + serde_json**

External contracts (HTTP JSON bodies, Kafka event payloads, WebSocket frames) are JSON today and stay JSON — matching `api_compatibility_architecture.md`'s compatibility-first mandate. No binary protocol (protobuf/Cap'n Proto) is introduced; doing so would require the Python/Go services remaining in a mixed fleet to also speak it, which is strictly more migration risk for no requirement that justifies it.

### 8. Authentication and cryptography

| Concern | Crate | Notes |
|---|---|---|
| JWT (EdDSA/Ed25519) | `jsonwebtoken` (or `josekit` if EdDSA support maturity requires it at implementation time) | Must implement the **canonical** contract from `authentication_and_authorization_architecture.md`, not either existing language's current behavior |
| JWKS | hand-rolled thin wrapper over the chosen JWT crate's key-handling, with an explicit single-flight + cooldown cache matching Python's `JwksCache` (closing the unconfirmed Go-side gap, BW2-05) | |
| Argon2id (password hashing + dev KEK derivation) | `argon2` crate (RustCrypto project) | Must use the pinned parameters (`time_cost=3, memory=64MiB, parallelism=4, keyLen=32`) confirmed identical across Python/Go in `cryptography_and_key_management.md` |
| AES-256-GCM | `aes-gcm` crate (RustCrypto project, audited, used by several production KMS-adjacent Rust projects) | Must reproduce the exact framing `0x01 \|\| key_version(u16 BE) \|\| nonce(12) \|\| ciphertext \|\| tag`, AAD = org_id |
| Vault Transit client | Hand-rolled thin HTTP client (the existing Go implementation's `transit()` method is ~30 lines — not enough surface to justify a general-purpose Vault SDK dependency) | Must replicate the bulkhead pattern (small bounded connection pool, explicit timeout, `ErrUnavailable` vs. plain `ErrCrypto` distinction) from the existing Go/Python design |

No custom cryptographic primitive is implemented anywhere in this stack — every primitive above is a well-reviewed library implementation.

### 9. Background jobs — Kafka-driven + database outbox, no new job-queue system

The existing pattern (per-service `outbox` table + poller, `consumed_events`/idempotency tracking on the consume side) is kept exactly. A Rust `bliss-outbox` crate implements the poller once, shared by every service, instead of being reimplemented per service as it currently is (with Python and Go each having their own ad-hoc poller code). No new message-queue or job-scheduler system (no Sidekiq/Celery-equivalent) is introduced — Kafka and Postgres already provide every delivery guarantee this system uses. See `outbox_and_background_jobs.md`.

### 10. Observability and errors

| Concern | Choice |
|---|---|
| Structured logging | `tracing` + `tracing-subscriber` (JSON formatter), matching the existing `shared/logging_setup`/`shared/tracing` Python convention structurally |
| Distributed tracing | `tracing-opentelemetry`, exporting to the same `otel-collector` the current stack already defines (AUDIT-VERIFIED present in `docker-compose.prod.yml`, though currently not running in production — see `observability_architecture.md`'s own finding that this must be fixed independent of the Rust migration) |
| Metrics | `metrics` crate + a Prometheus exporter, matching the existing `pushgateway`/`prometheus` targets |
| Correlation IDs | `X-Request-Id` propagated through `tracing`'s span context, matching the existing cross-stack `authDiag`/`X-Request-Id` correlation convention already used to debug BW2-03 |
| Error classification | A shared `bliss-error` crate defining one closed `enum` of machine-readable error codes per the canonical contract in `error_handling_and_reliability.md` — never raw internal error text in a client-visible response (directly closes BW2-04) |

### 11. Dependency decision matrix (consolidated)

| Concern | Primary choice | Key alternative(s) considered | BlissWork fit | Decision |
|---|---|---|---|---|
| Async runtime | Tokio | async-std, smol | Only runtime with mature support across every other required library | ACCEPTED |
| HTTP framework | Axum | Actix Web | `tower` ecosystem fit, native WS support, FastAPI-dependency-shaped extractors | ACCEPTED |
| Database access | SQLx | Diesel, SeaORM | Explicit transaction-scoped `SET LOCAL`, compile-time query checking, raw-SQL fit with existing migrations | ACCEPTED |
| Redis client | fred | redis-rs + bb8/deadpool | Built-in pooling/reconnect/pub-sub/scripting | ACCEPTED |
| Kafka client | rust-rdkafka | rskafka, kafka-rust | Mature rebalance/offset-commit semantics | ACCEPTED |
| WebSocket | Axum native (tokio-tungstenite) | `ws`/standalone tungstenite server | No second framework needed | ACCEPTED |
| Serialization | Serde/serde_json | protobuf/Cap'n Proto | External contracts are JSON today; no requirement to change | ACCEPTED |
| JWT | `jsonwebtoken` | `josekit` | EdDSA support; swap to `josekit` if a maturity gap is found during implementation | ACCEPTED (contingent) |
| Password/KEK KDF | `argon2` (RustCrypto) | hand-rolled | Audited, matches pinned parameters | ACCEPTED |
| AEAD | `aes-gcm` (RustCrypto) | hand-rolled, `ring` | RustCrypto's pure-Rust implementation keeps the dependency graph consistent with `argon2`'s | ACCEPTED |
| Background jobs | Kafka + outbox (existing pattern, one shared crate) | New job-queue system | No new system justified | ACCEPTED |
| Observability | `tracing` + OTel + `metrics` | `log` crate, custom | Matches existing OTel-collector target already defined in compose | ACCEPTED |

Version policy for every crate above: pin an exact version per service's `Cargo.toml` (workspace-level `[workspace.dependencies]` for the shared crates, consistent with Cargo's standard workspace-inheritance mechanism), reviewed and bumped deliberately — matching this repository's existing per-language pinning discipline (`requirements-dev.txt`, `go.sum`) and its `dependabot.yml`/Trivy-scanning CI posture (AUDIT-VERIFIED, Phase 1 §1), which this architecture assumes extends to a new `cargo-audit`/`cargo-deny` CI job once Rust code exists (a cheap, specific addition — not evaluated further here since it is an implementation-phase CI concern, not a library selection).


---

## Merged record: Current-State Architecture

> **Former file:** `docs/architecture/rust-target/current_state_architecture.md` (last modified 2026-11-26, SHA-256 `49988e564bf519c9…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Evidence tags per the README legend. This document is the precise current-system model required before any target design — §4 of the design brief.

### 1. Repository and environment baseline

- Branch `Prod-Sid`, commit `63ecf26b` (AUDIT-VERIFIED, all five phases).
- Monorepo root (`/home/blisswork/projects/Bliss-Work`) holds two products: `Bliss-Website` (marketing site, out of scope) and `Bliss-Work` (this system).
- No Rust toolchain installed in this environment; no Go toolchain either (SOURCE-VERIFIED, this phase — `rustc`/`cargo`/`go` all absent). This matters for §16: no dynamic (executed) cryptographic or Rust-build verification is possible from this environment as-is.
- **Critical interpretive finding carried forward (AUDIT-VERIFIED, Phase 3 §1):** the Docker Compose stack every prior phase inspected (`task-board-prod`) is a disposable sandbox replica, not the system actually serving `blissworknetwork.com`/`communication.rnrtechs.com`. Every container in it restarted simultaneously ~90 minutes before Phase 3's inspection; every core business table was empty; Caddy could not complete a TLS handshake for the real domains; a direct `curl` to the real domain returned a different, actively-maintained nginx build. **Consequence for this architecture:** every performance/scale number in Phases 1-3 describes an idle sandbox, not production load. This architecture does not derive capacity targets from that data (see `testing_and_acceptance_architecture.md` (section "Merged record: Performance and Capacity Requirements")) and explicitly flags where a target is provisional pending real measurement.

### 2. Backend service inventory (14 components + 1 shared library tree)

| Component | Language | Type | Port | Own DB? |
|---|---|---|---|---|
| auth-svc | Python/FastAPI | HTTP API | 8001 | authdb |
| billing-svc | Python/FastAPI | HTTP API | 8010 | billingdb |
| integrations-svc | Python/FastAPI | HTTP API | 8005 | integrationsdb |
| sticky-svc | Python/FastAPI | HTTP API | 8008 | stickydb |
| task-svc | Python/FastAPI | HTTP API | 8002 | taskdb |
| telemetry-svc | Python/FastAPI | HTTP API | 8006 | telemetrydb |
| doc-converter | Python, plain `http.server` (no FastAPI) | HTTP worker (sandboxed LibreOffice wrapper) | 9000 | none |
| email-worker | Python | Kafka-consumer worker, no HTTP API | n/a | emaildb |
| messaging-svc | Go/chi | HTTP API | 8004 | messagingdb |
| notification-svc | Go/chi | HTTP API | 8003 | notificationdb |
| ws-gateway | Go | WebSocket gateway (+ `delivery-svc`/`outbox-redrive` binaries from the same module) | 8080 (client WS) / 8090 (internal) | none (Redis+Kafka only) |
| sticky-relay | Go | Background worker (HTTP client to sticky-svc) | n/a | none |
| region-bridge | Go | Kafka↔NATS bridge, **not deployed in production** | n/a | none |
| graph-gw | Node/TS (`graphql-yoga`) | Read-only GraphQL BFF | 8007 | none |
| `services/shared` | mixed Python+Go | Shared library tree, duplicated per language (see §4) | n/a | n/a |

Full per-service disposition, rationale, and evidence is in `service_catalog_and_disposition.csv`. This table reconciles the design brief's seed list of 15 names against the actual repository: **`delivery-svc` is not an independent component** — it is the same Go binary as `ws-gateway`, built from `services/ws-gateway/cmd/delivery-svc`, gated behind the `routed` Compose profile and never deployed (AUDIT-VERIFIED, Phase 1 §3).

### 3. Frontend and shared-package inventory

- `apps/web` (Vite/React SPA), `apps/desktop` (Electron), `apps/mobile` (React Native/Expo) — AUDIT-VERIFIED existence; call-site-level mapping was never performed in any audit phase for any of the three (OPEN, carried forward).
- `packages/shared` — the single cross-platform API/WebSocket/GraphQL client (`ApiClient`/`CoreTransport`, `ws-client/WsClient.ts`, `graphql/operations.ts`, `activity/`, `policy/`). AUDIT-VERIFIED as the sole client surface all three frontends use — this is the compatibility boundary (see `mixed_fleet_and_rollback_strategy.md` (section "Merged record: API and Frontend Compatibility Architecture")).
- `packages/app`, `packages/ui` — exist, never opened in any phase (OPEN).
- The Electron desktop app runs **two separate `ApiClient` instances in two OS processes** (renderer + a dedicated utility process, `apps/desktop/src/main/ws-process.ts`), bridged by `token-bridge.ts`'s IPC single-flight mechanism. AUDIT-VERIFIED (Phase 3 §3, Phase 4 §9e). The renderer's own `refreshSession()` was never located; this is the leading (not yet reproduced) explanation for the open intermittent-401 bug BW2-03/BW3-03 in messaging-svc's auth path (OPEN — see `final_architecture_readiness.md` (section "Merged record: Open Decisions and Blockers")).

### 4. Duplicated cross-cutting security/infra packages (`services/shared`)

SOURCE-VERIFIED this phase (directory listing + per-file-extension check), confirming and detailing Phase 1's BW-05 finding:

| Concept | Python package | Go package | Shared literal contract? |
|---|---|---|---|
| Authorization-version cache | `authz_version` | `authzver` | Yes — identical key/channel strings (`authz:v:`, `authz:ready`, `authz:changed`, `orgsusp:`, `orgsusp:changed`), AUDIT-VERIFIED |
| Internal-service auth | `internal_auth` | `internalauth` | Not independently verified (OPEN, all 5 phases) |
| JWKS/JWT verification | `jwks_auth` | `jwtauth` | Partially — several concrete divergences found, see `authentication_and_authorization_architecture.md` |
| Kafka auth | `kafka_security` | `kafkaauth` | Not independently verified (OPEN) |

Other `services/shared` members are single-language utilities, not duplicated pairs: `backoff` (Go), `client_ip` (Python), `crypto` (Python — **the Go side does not live here**, see §5 below), `db_pool_metrics`, `kafka_lazy_producer`, `kafka_stuck_metrics`, `logging_setup`, `org_purge_tables`, `outbox_dlq`, `prune_events`, `resilience`, `tracing` (all Python).

ws-gateway maintains its **own**, separate JWT verifier (not `jwtauth`), per its own package doc comment (AUDIT-VERIFIED, Phase 5 `service_auth_inventory.csv`).

### 5. New this phase: the Go cryptography implementation's real location

Every one of Phases 1-5 searched `services/shared/` for a Go equivalent of `services/shared/crypto/crypto.py` and did not find one, leaving cross-language ciphertext-format compatibility marked NOT VERIFIED. **SOURCE-VERIFIED, this phase**: the Go implementation exists, but is per-service rather than shared — `services/messaging-svc/internal/crypto/crypto.go` (834 lines), explicitly documented in its own package comment as "a faithful Go port of `services/auth-svc/app/crypto.py` so a row written by either service uses an interchangeable ciphertext format." It implements:
- The identical self-describing ciphertext framing: `0x01 || key_version(uint16 BE) || nonce(12) || AES-256-GCM(ct||tag)`, AAD = org_id.
- The identical Argon2id dev-KEK parameters (`time_cost=3, memory=64MiB, parallelism=4, keyLen=32`).
- A `KMSKEKProvider` implementing HashiCorp Vault Transit (not aws-kms/gcp-kms, which fail closed at construction) — matching Python's `KMSKEKProvider` design.
- The same per-org DEK cache, advisory-lock-guarded DEK generation/rotation (`pg_advisory_xact_lock(hashtextextended(...))`), and crypto-shredding-on-delete model as Python's `crypto.py`.

**Further SOURCE-VERIFIED finding**: `services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` is a committed (git-tracked, authored by a real engineer, commit `0747291e`, 2026-10-27) Go test file explicitly built as "the Go-side half of the Python ↔ Go at-rest-encryption interoperability contract," paired with `services/shared/crypto/tests/test_crypto_interop_vectors.py`. Both files assert against **identical fixed hex vectors** (ciphertext blob, Argon2id KEK digest, wrapped-DEK bytes) — confirmed by direct text comparison, not inference. This proves, by static evidence, that the two languages' AES-256-GCM framing, AAD binding, and Argon2id KDF parameters produce byte-identical output for the same input. **What remains unverified**: the Go test file's own comment states it was "written during a read-only-constrained audit pass in an environment with no `go` toolchain available" and "MUST be run with `go test ./...` ... before being trusted" — this phase confirms that constraint still holds (no `go` binary present) and has not executed either test suite. See `authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management") and `final_architecture_readiness.md` (section "Merged record: Open Decisions and Blockers").

One additional divergence the Python test file's own comments record as **already resolved by the current source** (not an open gap): an earlier asymmetry where `crypto.go`'s `Encrypt` rejected a `key_version` above `uint16` range with a typed `CryptoError`-equivalent while `crypto.py`'s `encrypt()` had no such guard (and would raise a bare `struct.error`) has been closed — Python's `Cryptor.encrypt()` now performs the identical `0 <= version <= 0xFFFF` check before any nonce generation, confirmed by the Python test suite's own `test_version_65536_rejected_with_crypto_error_not_struct_error` and `test_invalid_version_rejected_before_any_binary_packing_or_crypto_work`.

### 6. Database ownership (9 physically separate Postgres databases)

AUDIT-VERIFIED, Phase 2 §4 (live `information_schema` pull) and Phase 5 §7 (RLS discovery). Full detail in `database_architecture.md`; summary:

| Database | Owner | Logical tables | FKs | Triggers | RLS |
|---|---|---|---|---|---|
| authdb | auth-svc | 31 | 1 | 12 | YES |
| billingdb | billing-svc | 16 | 2 | 0 | **NO** |
| emaildb | email-worker | 3 | 0 | 0 | **NO** |
| integrationsdb | integrations-svc | 11 | 4 | 0 | YES |
| messagingdb | messaging-svc | 40 (103 incl. partitions) | 11 | 2 | YES |
| notificationdb | notification-svc | 5 | 0 | 0 | **NO** |
| stickydb | sticky-svc | 4 | 0 | 0 | YES |
| taskdb | task-svc | 14 | 8 | 0 | YES |
| telemetrydb | telemetry-svc | 18 (50 incl. partitions) | 0 | 0 | YES |

No cross-service database access was found in any phase — every service that needs another's data either owns its own Kafka-consumed projection or calls that service's internal HTTP API (AUDIT-VERIFIED, Phase 1 §8, re-verified Phase 2 at the strongest level: physically separate databases, not just schemas, each with its own narrowly-privileged role; superuser grants `CONNECT` only).

### 7. Redis, Kafka, WebSocket — summary

See the dedicated documents (`kafka_event_architecture.md` (section "Merged record: Redis Architecture (Target)"), `kafka_event_architecture.md`, `kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture")) for full detail. Headline facts:
- Redis: `authz:v:*`/`authz:ready`/`orgsusp:*` are an exact, live cross-language key/channel contract between Python and Go (AUDIT-VERIFIED). billing-svc has **no** Redis usage of any kind (AUDIT-VERIFIED, BW4-01).
- Kafka: 11 real topics exist; in the sandbox environment inspected, 10 of 11 have never carried a single message (AUDIT-VERIFIED, Phase 2 §11) — this is a property of the inspected sandbox, not evidence about real production traffic (Phase 3 §1).
- WebSocket (`ws-gateway`): 64-slot non-blocking per-connection send buffer with shed-and-replay; race-guarded teardown ordering; 20-second ping-tick authorization re-check, fail-closed; WebRTC signaling bypasses the replay outbox entirely. Currently deployed as a **singleton in broadcast mode**; a horizontally-scalable "routed" mode (`delivery-svc`) exists in code and has never been deployed or load-tested (AUDIT-VERIFIED, Phases 1-3).

### 8. Security contract — summary

See `authentication_and_authorization_architecture.md` and `authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management"). Headline: JWT is EdDSA/Ed25519, verified via JWKS (`auth-svc` is the sole issuer); authorization is version-stamped and revocation propagates to live WebSocket connections within ~20s; several concrete Python/Go verification divergences exist (missing `iat` requirement on Go, non-array `roles` handling, JSON-escaping bug in Go's error responses) — all AUDIT-VERIFIED, all catalogued in `jwt_jwks_parity.csv`.

### 9. What is explicitly NOT yet known (carried into `final_architecture_readiness.md` (section "Merged record: Open Decisions and Blockers"))

- ~315 of 325 total HTTP routes lack full contract-depth documentation.
- GraphQL operations (graph-gw) have never been enumerated by name.
- `apps/web` and `apps/mobile` call-site mapping was never performed.
- Whether billing-svc/notification-svc/email-worker's application code substitutes adequately for their absent database-level tenant isolation was never checked (D-01/D-02).
- Whether `scripts/provision-audit-roles.sql` has been run against any real environment (D-04).
- Which KEK backend production actually uses (D-03).
- The Electron token-refresh race's root cause (hypothesis only, not reproduced).


---

## Merged record: Architecture Decision Records

> **Former file:** `docs/architecture/rust-target/architecture_decision_records.md` (last modified 2026-11-26, SHA-256 `825ff8d4dab450d0…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

All ADRs below are **PROPOSED** unless marked otherwise — none is marked ACCEPTED where it depends on an owner decision not yet made. Evidence references point to the supporting document rather than repeating its content.

---

### ADR-01: Overall service architecture — independent Rust services per existing boundary

- **Status**: PROPOSED
- **Context**: 13 backend services, 9 physically separate databases, strict no-cross-service-DB-access pattern (AUDIT-VERIFIED, Phase 2 §4a).
- **Problem**: how should Rust services be organized relative to the existing service boundaries?
- **Requirements**: preserve database ownership; support incremental, service-by-service migration; avoid unnecessary microservices or consolidation.
- **Alternatives**: modular monolith; full consolidation; independent services (chosen).
- **Decision**: one independent, deployable Rust binary per existing service, sharing common library crates.
- **Reasons**: matches verified current topology exactly; enables incremental migration by construction.
- **Trade-offs**: more deployable units to operate than a monolith; mitigated by this already being today's operational model.
- **Security impact**: preserves RLS/trigger isolation per database.
- **Performance impact**: neutral — current topology's performance characteristics are inherited, not changed.
- **Compatibility impact**: none — external contracts unaffected by this internal decision.
- **Migration impact**: enables per-service migration sequencing (`service_migration_sequence.csv`).
- **Risks**: none beyond what the current architecture already carries.
- **Reversal cost**: low — no implementation exists yet to reverse.
- **Owner approval required**: no — this is an architecture-internal decision with no behavior-visible consequence.
- **Evidence**: `target_architecture.md` (section "Merged record: Service Boundary Design"), Phase 1 §8, Phase 2 §4a.

### ADR-02: Tokio as the async runtime

- **Status**: PROPOSED. See `target_architecture.md` (section "Merged record: Rust Technology Stack Selection") §1 for full comparison. Reasons: ecosystem breadth across every other required crate. Trade-offs: none material found. Security/performance/compatibility impact: none directly. Reversal cost: high once services exist (runtime choice is pervasive) — this is why it is decided now, at the architecture stage. Owner approval: no.

### ADR-03: Axum as the HTTP framework

- **Status**: PROPOSED. See `target_architecture.md` (section "Merged record: Rust Technology Stack Selection") §2. Reasons: `tower` ecosystem fit, native WebSocket support avoiding a second framework for ws-gateway. Alternatives: Actix Web (actor-model middleware, rejected for ceremony mismatch with FastAPI-dependency-shaped ports). Reversal cost: medium (per-service, not workspace-wide, since each service is its own crate) — lower risk than ADR-02.

### ADR-04: SQLx as the database access layer

- **Status**: PROPOSED. See `target_architecture.md` (section "Merged record: Rust Technology Stack Selection") §3. **Security impact: HIGH** — this is the decision that determines whether per-request RLS context (`database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design")) can be guaranteed. Alternatives: Diesel, SeaORM — both rejected specifically because their higher-level abstractions make uniform enforcement of "SET LOCAL as literally the transaction's first statement" structurally harder across every generated query path. Reversal cost: high per-service once query code exists. Owner approval: no, but this ADR's reasoning must be reviewed by whoever owns database-access-layer security review before the first RLS-protected service's Rust port begins.

### ADR-05: fred as the Redis client

- **Status**: PROPOSED. See `target_architecture.md` (section "Merged record: Rust Technology Stack Selection") §4. Compatibility impact: none — key/channel-string compatibility is a contract requirement independent of client library choice (`kafka_event_architecture.md` (section "Merged record: Redis Architecture (Target)") §1). Reversal cost: low-medium.

### ADR-06: rust-rdkafka as the Kafka client

- **Status**: IMPLEMENTED in shared `bliss-kafka` foundation. See `target_architecture.md` (section "Merged record: Rust Technology Stack Selection") §5. Trade-off: depends on `librdkafka` (a C library) rather than a pure-Rust implementation — accepted for stronger rebalance/consumer-group correctness guarantees, directly relevant to the untested routed-mode rebalance interaction (`kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture") §3). Sticky-relay real-broker parity must be rerun after the client replacement. Reversal cost: medium.

### ADR-07: Axum-native WebSocket (tokio-tungstenite) for ws-gateway

- **Status**: PROPOSED. See `target_architecture.md` (section "Merged record: Rust Technology Stack Selection") §6 and `kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture") for the invariants that are the actual risk (not the framework choice). Reasons: no second framework needed beyond ADR-03. Risks: the framework choice is low-risk; the invariant-porting is high-risk and is tracked separately, not by this ADR.

### ADR-08: Canonical authentication architecture (closing existing cross-language divergences, not replicating either side)

- **Status**: PROPOSED. See `authentication_and_authorization_architecture.md` §1. Security impact: HIGH — closes BW2-04 (JSON-escaping bug), BW2-05 (unconfirmed kid-flood parity, addressed by porting Python's confirmed design), the `iat`/`roles`-handling divergences. Compatibility impact: none for currently-valid tokens (tightening applies going forward only, §2 of that document). Owner approval required: **YES for the audience-validation decision specifically** (whether `aud` becomes required or stays intentionally unchecked) — see `final_architecture_readiness.md` (section "Merged record: Open Decisions and Blockers").

### ADR-09: Cryptographic abstraction — reproduce the existing, now-confirmed-compatible envelope format

- **Status**: PROPOSED. See `authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management"). Evidence: this phase's discovery of `services/messaging-svc/internal/crypto` and its committed interop-vector tests, providing static (not yet dynamic) proof of Python/Go byte compatibility. Decision: Rust reproduces the identical format via `aes-gcm`+`argon2` crates, verified against the same shared hex vectors as a third-language interop test. Risk: dynamic (executed) verification has not occurred in any environment this phase could reach (no Go/Rust toolchain present) — flagged as a bounded, cheap prerequisite, not an open design question.

### ADR-10: Shared Rust workspace with one crate per cross-cutting concern

- **Status**: PROPOSED. See `target_architecture.md` (section "Merged record: Cargo Workspace Design"). Reasons: directly closes BW-05 (duplicated Python/Go security packages) by consolidating to one implementation per concern instead of adding a third. Risk: a god-crate anti-pattern if boundaries aren't respected — mitigated by the explicit no-cycles dependency graph in that document.

### ADR-11: Database and RLS preservation — Postgres triggers/RLS stay in Postgres, unconditionally

- **Status**: PROPOSED. See `database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation"), `database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design"). **Security impact: the highest of any ADR in this set** — reversing this decision (reimplementing triggers/RLS in Rust application code) would require independently reproducing every invariant currently guaranteed by Postgres itself, with no corresponding benefit. Reversal cost: very high (would require a full security re-review per mechanism). Owner approval: no — this is the brief's own explicit, non-negotiable instruction, not a discretionary choice.

### ADR-12: API compatibility strategy — compatibility-first, verified against `packages/shared`

- **Status**: PROPOSED. See `mixed_fleet_and_rollback_strategy.md` (section "Merged record: API and Frontend Compatibility Architecture"), `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Frontend Compatibility Strategy"). No frontend rewrite required. Contract-closure is a per-route, per-service gate requirement, not a system-wide blocker.

### ADR-13: Event compatibility strategy — bidirectional mixed-fleet compatibility per topic, no schema registry

- **Status**: PROPOSED. See `kafka_event_architecture.md` §2/§4. Alternatives considered: schema registry (rejected — unjustified added infrastructure for 11 topics with no evidence of an evolution-tooling gap that justifies it).

### ADR-14: Realtime backpressure — port the existing 64-slot shed-and-replay design exactly

- **Status**: PROPOSED. See `kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture") §1/§4. **This is the ADR most likely to be silently violated by an implementation team "improving" the buffer size without re-running the load test that produced the original number** — flagged explicitly as a review checkpoint for `rust_architecture_risk_register.csv`.

### ADR-15: Migration strategy — strangler pattern, service-by-service, mixed-fleet operation, no big-bang cutover

- **Status**: PROPOSED. See `mixed_fleet_and_rollback_strategy.md`, `service_migration_sequence.csv`. Alternatives considered: shadow comparison (recommended as a **supplementary** technique for auth-svc/billing-svc specifically, not the primary strategy); traffic splitting at the application-routing boundary (used where the existing edge, Caddy, already supports it — not a new routing layer).

### ADR-16: GraphQL gateway disposition — retain as Node/TS, not migrated in this wave

- **Status**: PROPOSED. See `mixed_fleet_and_rollback_strategy.md` (section "Merged record: GraphQL Gateway Disposition"). Not a permanent exclusion.

### ADR-17: region-bridge disposition — owner decision required, migrate-or-retire

- **Status**: DEFERRED (requires OWNER-DECISION). See `final_architecture_readiness.md` (section "Merged record: Open Decisions and Blockers"). Zero production risk either way since not currently deployed (AUDIT-VERIFIED, Phase 1 §3).

### ADR-18: billing-svc tenant-isolation decision handling — D-01 is a precondition, not ported silently either direction

- **Status**: DEFERRED (requires OWNER-DECISION — D-01). See `database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design") §3, `final_architecture_readiness.md` (section "Merged record: Open Decisions and Blockers"). This ADR is explicitly not marked ACCEPTED precisely because accepting it would mean choosing option A, B, or C on the owner's behalf, which this phase is not authorized to do.

---

No ADR above is marked ACCEPTED where it depends on an owner decision (ADR-08's audience-validation sub-decision, ADR-17, ADR-18). Every other ADR is PROPOSED, reflecting that this phase is architecture design, not implementation authorization — per the brief's own instruction, a PROPOSED status here does not itself authorize writing the corresponding Rust code.
