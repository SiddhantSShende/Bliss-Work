# Mixed-Fleet Operation and Rollback Strategy

Section 15.1 (migration strategy evaluation) and 12.4 (mixed-fleet compatibility) of the design brief.

## 1. Mixed-fleet is the default state, not an exception

For the entire duration of this migration (expected to span the full sequence in `service_migration_sequence.csv`), the production fleet contains a mix of: existing Python services, existing Go services, newly-ported Rust services, and the retained Node/TS `graph-gw`. **No step in this migration assumes a homogeneous fleet at any point before the last service cuts over.** This follows directly from the strangler-pattern/service-by-service decision in `service_migration_blueprints.md`.

## 2. How the same frontend talks to a mixed fleet

At the application-contract level (production infrastructure routing is explicitly out of scope per brief §3.4):
- `packages/shared`'s `ApiClient`/`WsClient`/GraphQL client already configure **per-service base URLs** (AUDIT-VERIFIED, `ApiConfig`'s existing per-platform optional-base-URL design, Phase 1 §11). A service's Rust cutover changes only what process answers requests at its existing base URL — the frontend requires no code change, because it was never aware of which language served a given base URL to begin with.
- Each service's Rust binary replaces its predecessor's container at the same `DEPLOY_CORE_SERVICES` entry (AUDIT-VERIFIED existing allowlist model, Phase 2 §13) — the edge (Caddy) routes to the same service name; only what's behind that name changes.
- No new routing layer or gateway is introduced to manage this — it is a property of the existing per-service, per-base-URL design, not something this migration needs to build.

## 3. Database compatibility during the mixed-fleet window

Because no service's database is shared with another service (AUDIT-VERIFIED, `database_architecture.md` §3), a service's own Rust cutover is a **self-contained** database-compatibility question: does the Rust implementation read/write its own database identically to its predecessor? It is never a question of "does the Rust auth-svc's database schema need to match the Python auth-svc's **and** some other service's expectations" — no other service ever touches auth-svc's database directly.

## 4. Event compatibility during the mixed-fleet window

Per `kafka_event_architecture.md` §2: for any topic where producer and consumer are on different cutover schedules (e.g. messaging-svc produces to `messaging.events.v1` and cuts over at sequence position 9, while ws-gateway consumes from it and cuts over at position 11), there is a window where a Python/Go producer's messages must be consumed correctly by the still-Go ws-gateway, and later a window where a Rust messaging-svc's messages must be consumed correctly by the still-Go ws-gateway, and finally a window where both are Rust. **Each of these three combinations must be tested**, not just the final all-Rust state — this is the specific content of the "bidirectional mixed-fleet compatibility test" required per topic before that topic's producer or consumer side ports (`testing_and_acceptance_architecture.md`).

## 5. Rollback strategy (brief §15.3 item 12, detailed here)

For every service in `service_migration_sequence.csv`:
1. **Before cutover**: the old (Python/Go) implementation's container image and deploy configuration remain available and un-deleted — `DEPLOY_CORE_SERVICES`/`DEPLOY_CORE_HEALTH_SERVICES` entries are updated to point at the new Rust image, but the old image is retained in the registry.
2. **Rollback trigger**: a failed health check, an elevated error rate, or a manually-observed regression during the shadow/canary period (for auth-svc/billing-svc specifically — `service_migration_blueprints.md`).
3. **Rollback action**: re-point the deploy config back to the old image and redeploy — exactly the existing deploy pipeline's own redeploy mechanism, not a new rollback tool. Because the database schema change policy (`database_migration_strategy.md` §1-2) is expand-and-contract, the old implementation can resume reading/writing the same schema without a destructive schema rollback, as long as no "contract" migration (column drop/rename) has been run yet — which `database_migration_strategy.md` §2 explicitly defers until after full cutover specifically to keep this rollback path open.
4. **Kafka consumer-group rollback**: if the Rust implementation introduced a new consumer-group name (it should not, by default — reuse the existing group name so a rollback resumes from the same committed offsets), confirm the old implementation's consumer group was not deleted during the Rust implementation's run; if it was, the rollback must re-create it and accept either a replay-from-earliest or a documented acceptable-loss window, decided per-topic at implementation time.
5. **Redis state rollback**: no rollback action needed for the key/channel-compatible contracts in `redis_architecture.md` §1 — both implementations read/write the identical keys, so a rollback is transparent to Redis state.

## 6. Shadow comparison, in detail (used for auth-svc and billing-svc specifically)

Run the Rust implementation as a non-serving shadow: receive the same requests (via traffic mirroring at the edge, an infrastructure detail out of this phase's scope to specify further) or the same database change-stream, compute its own response/effect, and compare against the real (serving) implementation's actual response/effect without ever returning the shadow's response to the client or committing the shadow's writes. This is the recommended extra step for auth-svc (blast radius) and billing-svc (financial correctness) before either goes fully live, per `service_migration_blueprints.md`.

## 7. What this document does not specify

Production traffic-splitting percentages, specific edge/Caddy configuration, or exact canary-duration numbers — these are implementation-phase and production-infrastructure decisions explicitly out of this architecture-design phase's scope (brief §3.4).
