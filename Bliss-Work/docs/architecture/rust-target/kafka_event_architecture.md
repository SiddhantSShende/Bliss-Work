# Kafka and Event-Driven Architecture (Target)

Section 10 of the design brief. Client selection: `rust-rdkafka` (`rust_technology_stack.md` §5).

## 1. Existing topic contracts (AUDIT-VERIFIED, `docs/audits/phase5/kafka_contracts_complete.csv`)

| Topic | Producer | Known consumer groups | Partitions | Notes |
|---|---|---|---|---|
| `auth.events` | auth-svc | `ws-gateway-prod` (broadcast) | not individually counted | Zero messages ever observed in the inspected sandbox |
| `task.events.v1` | task-svc | `ws-gateway-prod`, `task-svc` | not individually counted | Zero messages ever observed |
| `messaging.events.v1` | messaging-svc | `ws-gateway-prod`, `messaging-svc`, `messaging-svc-inbox-tasks` | not individually counted | Zero messages ever observed |
| `notification.events.v1` (+ `.dlq`) | notification-svc | `notification-svc` | not individually counted | Zero messages ever observed |
| `integration.events.v1` | integrations-svc | `integrations-svc` | not individually counted | Topic exists; traffic not re-checked past Phase 2 |
| `routing.events.v1` | auth-svc (`reporter.py`, 60s cadence) | `auth-routing-site-a` (zero active members — consumer deliberately not started, no `site_endpoint_map` configured in this single-site deployment) | 12 (1 active, by design — producer key is a fixed `site_id`) | The one topic with real, sustained traffic in the inspected sandbox; fully root-caused (Phase 3 §7) as an intentional, harmless single-site no-op, not a bug |
| `ws.fanout.parked.v1` | ws-gateway (`durable/park.go`) | not individually confirmed | not individually counted | DLQ-adjacent parking topic |
| `email-worker-dlq` | email-worker | email-worker (or its relay consumer) | not individually counted | Zero messages ever observed |
| `region-bridge-dlq` | region-bridge (not deployed) | none | not individually counted | Pre-provisioned, zero messages; region-bridge itself not running |
| `billing.events.v1` | billing-svc (lazy producer — connects only on first outbox row) | none observed | n/a | Topic does not exist at all in the inspected sandbox — never produced to |

**Caveat carried forward unchanged**: every traffic figure above describes the disposable sandbox Phase 3 identified, not real production load (`current_state_architecture.md` §1). Do not use these zero-traffic observations as evidence that a topic is unused in reality.

## 2. Event compatibility (mixed-fleet requirement)

Per brief §10.1: a Rust producer for any topic above must remain consumable by the existing Python/Go consumer(s) still running during that topic's migration window, and vice versa. **This cannot be fully specified today** — event payload schemas were never exhaustively documented in any audit phase (OPEN, `api_contract_gaps.md`/`cross_language_test_requirements.md`). Required before any Rust producer/consumer for a given topic ships:
1. Read every existing producer's and consumer's payload-construction/parsing code for that topic.
2. Document the schema (even informally — a JSON Schema or a Rust/Python/Go struct triplet) in `bliss-contracts`.
3. Build the bidirectional mixed-fleet test named in `testing_and_acceptance_architecture.md` (`cross_language_test_requirements.md`'s "Old and new Kafka event consumers" proposal): a Rust consumer joining the same group as an existing consumer must handle a message from the existing producer without error, and vice versa.

This is a per-topic, per-service migration-gate item (`service_migration_gate_template.md`), not solved once for the whole system.

## 3. Outbox pattern — see `outbox_and_background_jobs.md` for full detail

Summary: kept exactly. Every service with an `outbox` table keeps writing to it in the same transaction as its business write; a `bliss-outbox` poller (optionally `LISTEN/NOTIFY`-accelerated per `postgres_trigger_preservation.md`'s `outbox_wake_after_insert` row) publishes to Kafka; `consumed_events`/idempotency-key tables on the consume side are preserved per-service. **A database commit is never treated as proof of Kafka delivery** — the outbox table remains authoritative, matching the existing design's own stated philosophy (AUDIT-VERIFIED, Phase 5 §11, `outbox_wake_after_insert`'s own comment: "never the record").

## 4. Event versioning

**Decision**: adopt an explicit `v1`/`v2`-style topic suffix convention for any **new** event shape introduced during the Rust migration (several topics already follow this, e.g. `task.events.v1`, `messaging.events.v1` — DESIGN-DECISION: formalize this as the house convention rather than introduce a schema registry). A Rust consumer for an existing topic must tolerate unknown fields in a message (forward compatibility — `serde`'s default behavior for structs without `#[serde(deny_unknown_fields)]`, which `bliss-contracts` DTOs must not set for Kafka payload types). Deprecating an old event version follows the same expand-and-contract discipline as `database_migration_strategy.md`: a new version is added alongside the old one; the old version is only removed once every consumer group has migrated.

**No schema registry is introduced.** The existing system has operated without one across 11 topics; introducing one now would add a new piece of infrastructure every remaining Python/Go service would also need to adopt during the mixed-fleet window, for a benefit (centralized schema evolution tooling) that is not required by anything in this migration's actual constraints. This follows the brief's explicit instruction not to add unjustified new event-platform complexity.

## 5. Broadcast vs. routed consumer-group topology — a Rust client must support both

`ws-gateway`'s Kafka client must be able to run either as `ws-gateway-<nodeId>` (one group per pod, broadcast mode, currently deployed) or as the single stable group `delivery-svc` (routed mode, built, never deployed) — because the production topology may change between when the Rust port starts and finishes (AUDIT-VERIFIED risk, Phase 4 §11's own note). `rust-rdkafka`'s consumer-group configuration supports both without any code-path branching beyond which `group.id` is configured — this is a configuration decision, not a design fork. See `websocket_realtime_architecture.md` §5 for the full broadcast/routed comparison.
