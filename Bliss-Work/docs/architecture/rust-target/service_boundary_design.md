# Service Boundary Design

DESIGN-DECISION, building on `target_architecture.md` §3-4. This document covers architectural style (brief §6.1) and domain boundaries (brief §6.4) in depth.

## 1. Architectural style evaluation

| Style | Evaluation |
|---|---|
| **Independent Rust services per existing service boundary (CHOSEN)** | Matches the current, verified-strict database-per-service and Kafka/HTTP-only inter-service communication model exactly. Each service remains independently deployable, independently scalable (relevant for ws-gateway specifically — see `websocket_realtime_architecture.md`), and independently portable (one service can move to Rust while 12 others stay Python/Go, which is the entire premise of an incremental migration). |
| Modular monolith for tightly-coupled domains | Rejected as a default. The one place genuine coupling exists — messaging-svc's chat/calls/mail/maps sub-domains sharing one 40-table schema — is already flagged by the audits as a candidate for **internal** decomposition (Phase 1 §20 step 7: "decomposed if practical... rather than ported as one 36-table monolith"), but this is a question of how messaging-svc's own Rust crate is organized internally (modules, not separate deployables), not a case for merging it with other services. See `rust_service_architecture.md` §messaging-svc. |
| Dedicated workers | Kept exactly where they exist today: email-worker, sticky-relay, and the three messaging-svc/ws-gateway maintenance binaries (`backfill-threads`, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`, `outbox-redrive`) each become their own small Rust binary within the owning service's `apps/` entry, not folded into the main server binary. |
| API gateways | `graph-gw` remains the one gateway in this system; no new internal gateway is introduced. Service-to-service calls stay direct HTTP (`internal_service_communication.md`), matching today. |
| Event-driven communication | Kept exactly — Kafka remains the async backbone; no new event bus is introduced (`kafka_event_architecture.md`, §5.9/§10 compliance). |

**Which components remain independently deployable, and why**: all 12 components recommended for Rust migration remain independently deployable — each is its own `rust/apps/<name>` binary, its own Docker image (replacing, not merging with, its current `services/<name>/Dockerfile`), and is added to `DEPLOY_CORE_SERVICES`/`DEPLOY_CORE_HEALTH_SERVICES` in place of its predecessor at cutover (see `mixed_fleet_and_rollback_strategy.md`). This preserves the deploy pipeline's existing per-service allowlist model (AUDIT-VERIFIED, Phase 2 §13) without requiring it to be redesigned.

## 2. Domain boundaries (detail beyond `target_architecture.md` §4)

### Identity and authentication — auth-svc
Owns: `users`, `orgs`, `identities`, `user_roles`/`roles`, `refresh_tokens`, `mfa_backup_codes`, `invites`/`invite_batches`, `org_keys`, `org_owner_assignments`, `audit_log`, `authz_version`. Blast radius: every other service trusts its JWKS and authorization-version signal (AUDIT-VERIFIED, Phase 1 §17) — this is a migration-**sequencing** fact (see `service_migration_sequence.csv`), not a domain-boundary one; auth-svc's domain ownership itself does not change.

### Organizations and authorization — auth-svc (same service, distinct sub-domain)
Org lifecycle, ownership transfer, deletion/purge orchestration. Database-enforced invariants (owner guards, authz-version bump, audit chain) stay in Postgres per `postgres_trigger_preservation.md` — the Rust auth-svc does not reimplement them, it inherits them by connecting with the same restricted role.

### Tasks and projects — task-svc
Owns `tasks`, `task_assignees`, `task_comments`, `task_schedules`, `projects`, `project_channels`/`task_channels`, `availability_hidden`. FK-protected (8 FKs, mixed CASCADE/NO ACTION — `database_architecture.md`).

### Messaging and collaboration — messaging-svc
Owns the 40-table `messagingdb` schema: chat (channels/conversations/threads/reactions), calls (LiveKit-backed), internal mail, attachments, maps/geocoding. **Internal module boundary recommendation** (not a service split): structure the Rust crate as `messaging-svc/{chat, calls, mail, maps}` modules sharing one `sqlx::PgPool`, mirroring the audits' own observation that these sub-domains are "fairly separable by table ownership already" (AUDIT-VERIFIED, Phase 1 §20) — this makes a *future* split possible without committing to it now, and makes the initial port's code review tractable module-by-module instead of as one 114-route diff.

### Realtime communication — ws-gateway (+ delivery-svc)
No persistent storage of its own (Redis + Kafka only). Domain boundary is the WebSocket connection lifecycle and fan-out routing — see `websocket_realtime_architecture.md` for the full invariant list that must be ported, not redesigned.

### Notifications — notification-svc
Owns `notificationdb` (5 tables, 0 FKs, 0 triggers — see D-02 in `open_decisions_and_blockers.md`). Push device registration, notification feed/read-state, outbox-driven fan-in from other services.

### Integrations — integrations-svc
Owns `integrationsdb` (RLS-protected). OAuth connections, app-level credentials, outbound provider messaging, webhook ingestion. Credential-handling sensitivity (AUDIT-VERIFIED, Phase 1 §17) means its `oauth_states`/`integration_connections` SET NULL-on-credential-delete FK behavior must be preserved exactly (`database_architecture.md`).

### Billing and credits — billing-svc
Owns `billingdb` (2 FKs, 0 triggers, **no RLS** — D-01). Credit ledger, Razorpay purchase/webhook/reconciliation, donations, renewal runs. Financial-correctness-sensitive; see `service_migration_blueprints.md` for the staging-compose-based migration harness this service already has (`docker-compose.billing-staging.yml`).

### Telemetry and activity — telemetry-svc
Owns `telemetrydb` (RLS-protected, date-range-partitioned). Activity beacons, timelines, anomaly detection, meeting-sync reconciliation.

### Sticky notes — sticky-svc (CRUD, RLS-protected `stickydb`) + sticky-relay (delivery timing, stateless)
Domain boundary matches the current, deliberate CRUD/timing split — not merged in the target design.

### Document conversion — doc-converter
No database. Explicitly a sandboxed, single-purpose LibreOffice-headless wrapper — "the ONLY place in BlissWork that opens an Office file" (AUDIT-VERIFIED, Phase 1 §2, Dockerfile comment). The Rust port is a thin HTTP/process-management wrapper around the same sandboxed LibreOffice-headless invocation; this migration does not attempt to replace LibreOffice itself with a Rust-native document library (no such library has the required format fidelity, and doing so would be an unjustified, out-of-scope redesign). The isolation boundary (a dedicated, minimally-privileged container with no other service's secrets) must be preserved exactly.

### Email delivery — email-worker
No HTTP API; two Kafka consumers (invite, relay) in one process today, ported as two Tokio tasks (or two small binaries, consistent with "dedicated workers" above) in one Rust `apps/email-worker`.

## 3. What does NOT change in this design

- No database is merged or re-partitioned by service boundary; `database_architecture.md` §1 states this as a hard constraint.
- No service gains write access to another service's tables.
- No new internal gateway or service mesh is introduced between services that call each other directly today.
