# Service Migration Blueprints

Narrative companion to `service_migration_sequence.csv`. Each blueprint answers "how, specifically, does this service's migration proceed" beyond the CSV's structured fields.

## Migration strategy selection (brief §15.1)

| Approach | Evaluation | Used for |
|---|---|---|
| **Strangler pattern (PRIMARY strategy)** | Route-by-route or service-by-service replacement behind an unchanged edge, with the old implementation remaining available until the new one is proven | Every service in the sequence |
| Service-by-service replacement | A specific instance of the strangler pattern at the service granularity, chosen over route-by-route for most services because each service's database connection (not individual routes) is the natural cutover boundary — a service either connects to Postgres as the old role via the old language, or as the new Rust binary; splitting this mid-service would mean two processes sharing one database connection pool's worth of RLS-session-variable discipline simultaneously, which is more complex than cutting over the whole service at once | All services except possibly auth-svc (see below) |
| Shadow comparison | Run the Rust implementation alongside the existing one, comparing outputs without serving traffic from the new one yet | **Recommended specifically for auth-svc and billing-svc** — their blast radius (auth-svc) and financial sensitivity (billing-svc) justify the extra operational cost of a shadow period before any real cutover; not recommended as the default for every service, since it roughly doubles infrastructure cost during migration for comparatively lower-risk services like sticky-svc |
| Traffic splitting at the application-routing boundary | Using the existing Caddy edge's routing capability to send a percentage of traffic to the Rust implementation | Usable where the edge already supports it (not investigated in this phase — production infrastructure is out of scope per brief §3.4); not a new routing layer introduced for this purpose |
| Mixed-fleet operation | Rust and Python/Go services coexist, calling each other over the same Kafka/HTTP/Redis contracts | The default state for the entire migration's duration — see `mixed_fleet_and_rollback_strategy.md` |
| Big-bang cutover | Rejected outright, per the brief's explicit instruction | Not used anywhere |

## Per-service blueprint notes (beyond the CSV)

### doc-converter, sticky-relay, email-worker (early wave)
These three share a pattern: small surface, low blast radius, and (for email-worker) a bounded owner decision (D-02) that does not block the port itself — only whether the port preserves or closes the existing tenant-isolation gap. **Blueprint**: build the shared platform crates (`bliss-kafka`, `bliss-outbox`, `bliss-config`, `bliss-observability`) against these three services first, since their simplicity makes them the cheapest place to find crate-design mistakes before a more complex service depends on the same crates.

### sticky-svc, notification-svc, telemetry-svc (early-medium wave)
**Blueprint**: sticky-svc is the first service where `bliss-db`'s RLS-transaction pattern is exercised for real — deliberately chosen as the lowest-stakes RLS-protected service (smallest schema, lowest blast radius) specifically to validate the pattern before task-svc/integrations-svc/messaging-svc depend on it. Do not skip this validation step by porting a higher-stakes RLS service first "because it's next in some other ordering."

### integrations-svc, task-svc (medium wave)
**Blueprint**: integrations-svc's per-provider audit (§ "credential handling" in `service_boundary_design.md`) should happen provider-by-provider, with each provider's OAuth flow ported and verified independently rather than the whole service cut over at once internally — even though the service as a whole still cuts over as one deployable unit per the strangler-at-service-granularity decision above. task-svc's dependency on messaging-svc for `task_discussions` means the protocol-confirmation prerequisite (`internal_service_communication.md` §2) should be resolved before task-svc's port starts, even though messaging-svc itself ports later — this is a documentation/confirmation prerequisite, not a sequencing dependency requiring messaging-svc's Rust port to exist first.

### messaging-svc (high-cost wave)
**Blueprint**: decompose internally by module (chat/calls/mail/maps) during the port, each brought to contract depth and ported independently within the same crate, then integrated. This means messaging-svc's "one cutover" is actually a staged internal rollout — the crate exists and is deployable earlier than all four modules are complete, with the old Go service still serving the not-yet-ported modules' routes behind the same edge (requiring the edge or the crate itself to route by path prefix to whichever implementation currently owns a given module — a routing detail to resolve during implementation, not this architecture phase). The already-proven crypto interop (`cryptography_and_key_management.md`) significantly de-risks this service's encrypted-column handling specifically, even though the rest of its 40-table schema remains the largest unported surface in the system.

### billing-svc (high-risk, financial wave)
**Blueprint**: use `docker-compose.billing-staging.yml` exactly as it already exists — it is explicitly documented in its own header comment as an isolated Razorpay test-mode stack with its own Postgres, no Kafka, no shared network (AUDIT-VERIFIED, Phase 1 §1). Run the Rust implementation against this harness with real Razorpay test-mode credentials before any shadow-comparison period against production traffic. D-01 must be resolved (or explicitly signed off as accepted risk) before this service's migration gate can close — see `open_decisions_and_blockers.md`.

### ws-gateway (highest invariant-porting risk)
**Blueprint**: this is the one service where "port the code" and "prove the invariants" are explicitly treated as two separate, sequential milestones within the same migration-sequence slot — translate the 46-file Go test suite *alongside* the Rust code (not after), and do not consider the port complete until the full invariant checklist in `websocket_realtime_architecture.md` §1 has been individually verified, not merely "the code compiles and a manual smoke test connects."

### auth-svc (last, by design)
**Blueprint**: write the contract tests first — capture current JWKS/authz-version/session-revocation behavior as an executable test suite **before** the first Rust line for this service is written, exactly as the audits themselves recommend (AUDIT-VERIFIED, Phase 1 §17/§20 step 9). Use the shadow-comparison approach for at least the token-minting and audit-write paths specifically, given their blast radius and the security-critical read-order contract (`audit_integrity_architecture.md` §4) that a race-condition bug in this specific path could reintroduce invisibly under normal testing.

### region-bridge
**Blueprint**: no blueprint can be written until the owner decision (migrate-or-retire) resolves. If "migrate": treat as a low-risk early-wave service given its small surface and zero current production role. If "retire": remove from the service catalog entirely, with no Rust equivalent built.
