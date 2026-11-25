# Region-bridge — migrate versus retire

**Status:** disposition evidence prepared; live production use is unknown; owner decision remains open
**Scope:** Go `region-bridge`, Kafka routing directory, and NATS JetStream replication.
No deployment, peer, topic, or production traffic was changed or queried.

## Exact unresolved question

Does any current production region deploy `region-bridge` with peers configured or
consume/publish production `routing.events.v1` traffic? If yes, is the supported
cross-region routing-directory function still required and should it be migrated to
Rust? If no, who approves retirement of the bridge, NATS mesh, gateway exposure,
and associated topic/ACL/monitoring?

## Repository evidence

- The bridge implements bidirectional Kafka↔NATS JetStream replication with loop
  prevention, retry/failure handling, bounded work, and at-least-once behavior
  ([bridge export](../../../../services/region-bridge/internal/bridge/export.go),
  [bridge import](../../../../services/region-bridge/internal/bridge/import.go)).
- The configured default is `routing.events.v1` only. The docs explicitly prohibit
  adding business topics because organization data is site-partitioned and business
  consumers do not filter by site placement
  ([config.go](../../../../services/region-bridge/internal/config/config.go),
  [CROSS-REGION.md](../../../../docs/CROSS-REGION.md)).
- The normal `docker-compose.yml` puts `region-bridge` behind the opt-in
  `crossregion` profile. The base `docker-compose.prod.yml` has no bridge service.
  `docker-compose.crossregion.yml` is an explicit overlay that adds a three-node
  NATS JetStream cluster and bridge; its documented peer default is empty.
- `BRIDGE_PEER_REGIONS` is therefore a deployment-time decision, not evidence that
  production is or is not currently peered. The repository has no production
  deployment inventory, running task state, peer configuration, or live topic
  traffic evidence.
- The cross-region Compose documentation references a separate
  `docker-compose.crossregion-gateway.yml` for exposing NATS gateways, but that
  file is absent from the current worktree. This makes the checked-in repository
  insufficient to prove a complete peer-reachable production deployment.
- The source and overlay establish a supported deployment path and operational
  responsibilities, not actual production use. Production status must be verified
  by an authorized read-only deployment/traffic owner; no production systems were
  queried for this decision packet.

## Recommendation and alternatives

**Do not retire or begin a Rust port until the owner verifies active usage.**
Request a read-only deployment inventory for all regions, peer/gateway configuration,
bridge task counts, Kafka consumer-group offsets and `routing.events.v1` throughput.
Then decide:

| Evidence/choice | Recommendation | Consequence / security impact |
|---|---|---|
| A peer mesh is active and `routing.events.v1` is required | **Migrate**, after capturing exact stream, ordering, loop, retry, DLQ, TLS, and offset contracts. | Requires a Rust NATS JetStream client and real two-region Kafka+NATS validation; `bliss-kafka` alone does not replace the NATS leg. Wrong overlap/cutover can duplicate or stall routing updates. |
| No production bridge, peers, or required traffic; owner confirms no planned use | **Retire** only through an approved change removing the profile/overlay, NATS gateway exposure, credentials/ACLs, monitoring, and topic ownership. | Shrinks cross-region attack surface and operational burden, but irreversible retirement before verifying consumers could strand routing-directory updates. |
| Evidence is incomplete or conflicting | **Keep Go path and owner gate open.** Do not infer retirement from absent base Compose service. | Preserves rollback and avoids breaking an undocumented mesh; no Rust migration status change. |

The bridge must remain restricted to routing-directory data; do not expand it to
tenant business events as a shortcut. Keep TLS peer authentication, topic
allowlisting, loop markers, and bounded resource use in either disposition.

## Migration/retirement risks and acceptance tests

If migrating, preserve the current at-least-once guarantee; do not claim exactly-once.
Test two independent Kafka clusters and JetStream clusters, real TLS/auth, export
and import, loop prevention, ordering within the existing key/stream contract,
duplicates, crash/restart, rebalance/offset recovery, peer outage/recovery,
poison-event DLQ, bounded backpressure, and Go/Rust differential records before
any shadow/cutover. Keep Go deployable for rollback until owner-approved cutover.

If retiring, require owner evidence of zero active replicas/peers, no required
consumer offsets or traffic, and a bounded observation period with no routing
events depending on the bridge. Validate that routing ownership and recovery
procedures are documented before disabling any component. These are future
acceptance steps, not work performed here.

**Owner approval required:** explicit migrate/retire decision based on current
deployment and traffic evidence.
**Service unblocked by approval:** region-bridge only.
