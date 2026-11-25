# Target Architecture — Overview

This is the high-level design; per-service detail is in `rust_service_architecture.md`, workspace layout in `cargo_workspace_design.md`, and the full decision log in `architecture_decision_records.md`. All items here are DESIGN-DECISION unless tagged otherwise.

## 1. Guiding principle

Preserve the existing system's service boundaries, database ownership, and language-independent database-enforced invariants (RLS, triggers) exactly. Replace Python/Go **application code** with Rust, service by service, behind unchanged external contracts. Do not consolidate databases, do not collapse service boundaries "because Rust makes it easy," and do not redesign the realtime core's invariants — port them.

This directly follows from the evidence: database-per-service is real and enforced at the strongest level found (physically separate Postgres instances, AUDIT-VERIFIED, Phase 2 §4); the realtime core's race-condition handling is deliberately engineered and documented in its own source comments (AUDIT-VERIFIED, Phase 1 §7); and six of nine databases already have a working, CI-enforced, language-independent tenant-isolation mechanism (RLS) that a Rust service inherits for free simply by connecting with the same restricted role the current services use (AUDIT-VERIFIED, Phase 5 §7).

## 2. What becomes Rust, what stays, what retires

| Disposition | Components |
|---|---|
| **Migrate to Rust** (justified per-component below and in `service_catalog_and_disposition.csv`) | auth-svc, billing-svc, integrations-svc, sticky-svc, task-svc, telemetry-svc, email-worker, messaging-svc, notification-svc, ws-gateway (+ its `delivery-svc`/`outbox-redrive` binaries), sticky-relay, doc-converter |
| **Retain in current language, pending a bounded decision** | region-bridge (migrate-or-retire decision, zero production risk either way — not currently deployed) |
| **Retain as Node/TS by default** | graph-gw — a thin, stateless read-composition BFF; see `graphql_gateway_disposition.md` for the full evaluation. Not excluded from a future Rust port, just not justified as part of this wave. |
| **Not part of this backend migration** | `apps/web`, `apps/desktop`, `apps/mobile`, `packages/shared`/`app`/`ui` — frontend compatibility is the constraint this migration must satisfy, not a migration target |
| **Consolidate during migration, not after** | The 4 duplicated Python/Go shared packages (`authz_version`/`authzver`, `internal_auth`/`internalauth`, `jwks_auth`/`jwtauth`, `kafka_security`/`kafkaauth`) collapse into one Rust crate each, used by every Rust service, closing BW-05 (duplicated security-critical logic) rather than adding a third parallel implementation |

Counts: 14 existing backend components (13 services + 1 shared-library tree) inventoried; 12 recommended for Rust migration; 1 recommended to remain Node/TS by default (graph-gw); 1 requires a migrate-or-retire owner decision before either applies (region-bridge).

## 3. Architectural style

**Decision: preserve the existing per-service, per-database boundaries as independent Rust service executables, sharing a common set of Rust library crates for cross-cutting concerns (auth, database access, Redis, Kafka, crypto, observability).** Not a modular monolith, not a service mesh, not a wholesale consolidation.

Rationale: the current system's 13 backend services each own a distinct business domain and (with 3 documented exceptions) a distinct, RLS-or-trigger-protected database. Services already communicate exclusively via Kafka events, documented internal HTTP APIs, or (for ws-gateway/delivery-svc) a push-based internal protocol — never shared database access. A modular monolith would require either sharing one Postgres connection pool across formerly-isolated RLS contexts (risking exactly the `app.org_id` session-variable leakage `rls_and_tenant_isolation_design.md` identifies as the one operational risk of RLS) or recreating per-module isolation inside one process, which is strictly more complex than keeping the processes separate. See ADR-01.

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

This table is unchanged from the current system (AUDIT-VERIFIED, Phase 1 §6/§8) — the target design does not move any entity's write ownership between services. Each service's own `org_keys` table (for the 5 services that encrypt data) remains independently owned per `cryptography_and_key_management.md`; this is deliberate duplication (each service needs its own DEKs for crypto-shredding to work per-service), not a migration bug to fix.

## 5. How a request flows (target state, for a single already-ported Rust service)

1. Frontend → Caddy (WAF) → the owning service (unchanged edge).
2. The service's Rust HTTP framework verifies the JWT via the shared `bliss-auth` crate (EdDSA/JWKS, canonical contract — see `authentication_and_authorization_architecture.md`) and the authorization-version guard (shared `bliss-authz` crate, Redis-backed, fail-closed).
3. For the 6 RLS-protected databases, the service's database crate (`bliss-db`) opens a transaction and issues `SET LOCAL app.org_id = $1` before any query, exactly as current services do.
4. Business logic executes; database-enforced invariants (triggers, RLS, CHECK constraints) remain in Postgres unchanged — the Rust service does not reimplement them.
5. Any state change needing cross-service propagation is written to the service's own `outbox` table in the same transaction and published to Kafka by a `bliss-outbox` poller (optionally accelerated by `LISTEN/NOTIFY`, preserving `outbox_wake_after_insert`'s existing pattern).
6. Realtime-relevant events reach `ws-gateway`/`delivery-svc` via the existing Kafka topics, fan out to WebSocket connections unchanged.

See `target_system_architecture.mmd` for the full diagram.

## 6. What this migration deliberately does not change

- Database ownership, FK/cascade semantics, CHECK-constraint enum definitions, RLS policies, and trigger-enforced invariants (`database_architecture.md`, `postgres_trigger_preservation.md`).
- Redis key/channel namespaces for `authz:*`/`orgsusp:*` (`redis_architecture.md`).
- Kafka topic names, partitioning, and consumer-group topology options (broadcast vs. routed) (`kafka_event_architecture.md`).
- WebSocket wire contract and backpressure/replay semantics (`websocket_realtime_architecture.md`).
- External HTTP/GraphQL/WebSocket contracts consumed by `packages/shared` (`api_compatibility_architecture.md`).
