# region-bridge: Go -> Rust migration report (analysis only)

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/decisions/region-bridge-disposition.md` | [Region-bridge — migrate versus retire](#merged-record-region-bridge--migrate-versus-retire) | `db9030b2a014d2c5` |


STATUS: NOT_STARTED. This document is analysis only. No Rust code exists or was written for region-bridge, and none should be written until the owner decision in [Region-bridge — migrate versus retire](#merged-record-region-bridge--migrate-versus-retire) (migrate vs retire) is recorded. This document was written without running any build, test or infrastructure command; every claim below comes from reading the repository (files, `git log`/`git grep`-style searches) and is cited by path and line. Nothing here was verified against a running production host.

Last updated 2026-11-23. Legacy source: `services/region-bridge/` (Go, ~2,700 lines incl. tests), unchanged.

## 1. What the service is

A per-region sidecar that replicates a short, explicit list of Kafka topics between regions over NATS JetStream (instead of Kafka MirrorMaker2). One bridge process per region:

```
local Kafka --(export, group "region-bridge")--> JetStream EVENTS_OUT_<REGION> (subjects evt.<region>.<topic>)
                                                       | sourced by peers
local Kafka <--(import, durable "bridge-import-<region>")-- EVENTS_IN_<REGION> (no subjects; sources = peers' EVENTS_OUT_*)
```

Kafka stays the in-region bus and no other service knows the bridge exists ("one more consumer of the local log and one more producer into it", `cmd/bridge/main.go:1-16`, `README.md`, `docs/CROSS-REGION.md` section 1). The only topic bridged by default is `routing.events.v1`, the cross-site routing directory (org id / invite token hash -> home site; events `routing.upserted`, `routing.revoked`, `site.capacity.reported`, produced and consumed by auth-svc; `services/auth-svc/app/routing/events.py:36-42`, `docs/CROSS-REGION.md` section 9). Business topics (`messaging.events.v1`, `task.events.v1`, `notification.events.v1`, `auth.events`) are deliberately forbidden from the list (`internal/config/config.go:216-234`).

## 2. Legacy file map

| File | Lines | Content |
|---|---|---|
| `cmd/bridge/main.go` | 270 | wiring: config -> `kafkaauth.Validate` -> HTTP server -> NATS connect (unlimited reconnect, 2s wait, 500ms-2s jitter) -> `streams.Provision` (30s deadline, fatal on error) -> exporter and importer goroutines -> graceful stop (20s bound) |
| `internal/config/config.go` | 350 | env contract and fail-fast validation (section 4) |
| `internal/loop/guard.go` | 165 | pure cycle guard: `ExportDecision`, `ImportDecision`, `ParseHops`, `ValidRegion`, header names, `MaxHops = 1` |
| `internal/streams/provision.go` | 249 | stream/consumer provisioning, `AssertCannotLoop`, storage-error hint |
| `internal/bridge/export.go` | 434 | Kafka -> JetStream (one goroutine and one Kafka reader per topic) |
| `internal/bridge/import.go` | 342 | JetStream -> Kafka (one pull consumer, batch fetch) |
| `internal/bridge/headers.go` | 73 | case-insensitive Kafka header reads, NATS header provenance, trace-header allowlist |
| `internal/health/health.go` | 386 | state, readiness policy, `/healthz` `/readyz` `/status` `/metrics` |
| `internal/metrics/metrics.go` | 88 | 8 Prometheus collectors |
| `internal/bridge/import_test.go`, `internal/health/health_test.go` | 306 + 104 | import poison/ack/nak/term tests with fake JetStream and fake Kafka transport; health stall tests |
| `Dockerfile`, `README.md`, `go.mod` | | build context is the repo root; deps nats.go v1.53.1, segmentio/kafka-go v0.4.48, prometheus client, shared `backoff`, shared `kafkaauth` |

Note: README claims tests for "the cycle guard, the topology, readiness, config", and `docs/CROSS-REGION.md` section 10 claims `internal/streams` tests run against a real NATS server with `NATS_TEST_URL`. In the current tree there are only two `_test.go` files (import and health); there are no tests under `internal/loop`, `internal/streams`, `internal/config` or `internal/bridge/export`. The documented guard/topology tests are not in the worktree (not found by `find services/region-bridge -name '*_test.go'`). Treat the section 10 verification claims as unreproducible from the repository.

## 3. Behaviour in detail

### 3.1 Export (Kafka -> JetStream)

- One goroutine per bridged topic; each has its own `kafka.Reader` (group `BRIDGE_KAFKA_GROUP`, default `region-bridge`; `CommitInterval: 0` = explicit commits only; `MinBytes 1`, `MaxBytes 10 MiB`). Auth/TLS via `shared/kafkaauth` (`KAFKA_SECURITY_PROTOCOL`, `KAFKA_SASL_USERNAME/PASSWORD/MECHANISM`, `KAFKA_SSL_CA_LOCATION`).
- Batch collect: first fetch blocks on ctx; then fill up to `BatchSize` waiting at most 25 ms (`batchLinger`).
- Per record: `loop.ExportDecision(provenance, region)`:
  - no `X-Origin-Region` -> Forward (locally produced)
  - origin == local region -> Reject ("returned"; metric `rejected_total{export,returned}`, error log, dead-letter; if DLQ disabled the topic is parked in an infinite backoff loop logging "topic blocked", never committing)
  - foreign origin -> Skip (metric `skipped_total{export,"already bridged"|"foreign origin"}`)
- Forward builds a NATS message: subject `evt.<region>.<topic>` (the topic's dots are kept in the subject), payload = Kafka value byte for byte, headers `X-Origin-Region=<region>`, `X-Bridge-Hops=1`, `X-Kafka-Topic`, `X-Kafka-Key`, `Nats-Msg-Id=<topic>-<partition>-<offset>` (dedupe key; coordinates, NOT the platform `eventId`), and verbatim copies of `traceparent`, `tracestate`, `baggage`. Other Kafka headers are dropped.
- Publish: `PublishMsgAsync` with a bounded async window (`BRIDGE_PUBLISH_WINDOW`), then wait for every ack with a 30 s shared deadline (`ackTimeout`). Retry in place (the reader has already advanced) with `backoff.Default` (250 ms base, 30 s cap, full jitter) up to `maxPublishAttempts = 60` (about 20 min). Already-acked slots are nil-ed so a retry only resends the unacked. After 60 attempts: dead-letter stragglers if a DLQ is configured; otherwise keep retrying (blocks the topic by design).
- Commit: only after every record in the batch is published, skipped or dead-lettered (`CommitMessages` x3 with backoff; a failed commit is only a warning, because the dedupe window absorbs a re-bridge). Shutdown mid-batch leaves offsets uncommitted.
- DLQ record (`deadLetter`): same key/value, original headers plus `X-Bridge-Reject-Reason`, `X-Bridge-Source-Topic`, `X-Bridge-Region`; 10 s write timeout; a failed DLQ write only logs "event is lost" (best effort).

### 3.2 Import (JetStream -> Kafka)

- Only runs when `BRIDGE_PEER_REGIONS` is non-empty (otherwise `Provision` returns a nil consumer and the importer logs "import idle: no peer regions configured").
- Pull consumer `Fetch(BatchSize, FetchMaxWait 5s)`, loop with backoff on batch error. Every replica binds the same durable so replicas share work.
- Per message `classify`:
  1. `ImportDecision`: no origin -> reject "missing origin region"; origin == local -> reject "returned"; hops > 1 -> reject "hop limit exceeded"; metric `rejected_total{import, returned|no-origin|hop-limit}`.
  2. empty `X-Kafka-Topic` -> reject `no-topic` (destination is never guessed from the subject).
  3. topic not in `BRIDGE_TOPICS` -> reject `unknown-topic`.
  4. `NumDelivered > redeliveryLimit` (8 with a DLQ; 63 = MaxDeliver-1 without) -> dead-letter `redelivery-exhausted`.
  Rejects are `Term`-ed (never NAK-ed), with a DLQ copy when a DLQ is configured (headers `X-Bridge-Reject-Reason`, `X-Bridge-Subject`, `X-Origin-Region`, `X-Bridge-Region`).
- Accepted messages become Kafka records on the SAME topic name with key = `X-Kafka-Key`, value = payload, headers `X-Origin-Region`, `X-Bridge-Hops` (carried through, so the local exporter will skip them), `X-Event-Id` (= the `Nats-Msg-Id`, i.e. the Kafka coordinates string of the ORIGIN region, not the payload's `eventId`), plus `Traceparent`/`Tracestate`/`Baggage`.
- One `WriteMessages` per batch (30 s timeout). Writer: `acks=all`, `kafka.Hash` balancer (FNV-1a 32 on key, matches the origin's partitioner), `AllowAutoTopicCreation=false`, batch timeout 10 ms, batch bytes 1 MiB. On failure the whole batch is NAK-ed with delay `backoff.Default.Delay(1)` and `kafka` health is set false; on success each message is `Ack`-ed (an ack failure is only a warning).
- A goroutine refreshes `consumer.Info().NumPending` every 15 s into the `pending_messages` gauge and the readiness state.

### 3.3 Loop prevention (three layers)

1. Structural: outbound stream captures only `evt.<region>.>`; inbound stream has NO subjects and only sources peers' OUTBOUND streams (each with `FilterSubject evt.<peer>.>`); `streams.AssertCannotLoop` re-reads the stream after `CreateOrUpdateStream` and refuses to start if it has subjects, sources itself, or sources any `EVENTS_IN_*`.
2. Per message: `X-Origin-Region` stamped on export, preserved on the local record at import, read by the local exporter (skip foreign origin, reject own origin).
3. Hop counter `X-Bridge-Hops` with constant `MaxHops = 1`; malformed/negative counter is read as `MaxHops+1` (treated as a loop). Also the import consumer's `FilterSubjects` exclude the local region's subjects.

Config also refuses a region listed in its own `BRIDGE_PEER_REGIONS` (`config.go:148-162`) and a DLQ topic that is also in `BRIDGE_TOPICS`.

## 4. Configuration (every environment variable)

| Variable | Default | Notes |
|---|---|---|
| `BRIDGE_REGION` | (required) | `^[a-z0-9-]{1,32}$`, no leading/trailing dash; one token of every subject; origin stamp. Must equal auth-svc `SITE_ID` (`docs/CROSS-REGION.md` section 9). |
| `BRIDGE_PEER_REGIONS` | empty | comma list; empty = export only. |
| `KAFKA_BROKERS` | `kafka:9092` | comma list. |
| `BRIDGE_TOPICS` | `routing.events.v1` | explicit list; never discovered. |
| `BRIDGE_DLQ_TOPIC` | `region-bridge-dlq` | set-but-empty disables dead-lettering (distinct from unset). |
| `BRIDGE_KAFKA_GROUP` | `region-bridge` | exporter consumer group. |
| `NATS_URL` | `nats://nats:4222` | may be a comma list. |
| `NATS_CREDENTIALS` | empty | path to creds file (JWT/nkey). Empty = unauthenticated. |
| `NATS_TLS_CA`, `NATS_TLS_CERT`, `NATS_TLS_KEY` | empty | cert and key must be set together. |
| `BRIDGE_PEER_API_PREFIXES` | empty | `peer=prefix,...`; JetStream API prefix per peer (leaf-node/domain topology). Documented as unused for the gateway topology. Malformed entries are silently skipped. |
| `BRIDGE_EXPORT_ENABLED`, `BRIDGE_IMPORT_ENABLED` | `true` | Go `ParseBool`; unparseable value is a startup error. |
| `BRIDGE_BATCH_SIZE` | 256 | 1..10000. |
| `BRIDGE_MAX_ACK_PENDING` | 2048 | must be >= batch size. |
| `BRIDGE_PUBLISH_WINDOW` | 512 | >= 1. |
| `BRIDGE_STREAM_MAX_AGE` | 24h | positive Go duration. |
| `BRIDGE_STREAM_MAX_GB` | 32 | integer, must be >= 1 (0 = unbounded in JetStream, refused). |
| `BRIDGE_STREAM_REPLICAS` | 3 | 1..5. |
| `BRIDGE_DEDUPE_WINDOW` | 2h | positive. Outbound stream only. |
| `BRIDGE_STALL_AFTER` | 2m | readiness stall budget. |
| `BRIDGE_HTTP_ADDR` | `:8080` | |
| `LOG_LEVEL` | info | only `debug` is recognised. |
| `KAFKA_SECURITY_PROTOCOL`, `KAFKA_SASL_USERNAME`, `KAFKA_SASL_PASSWORD`, `KAFKA_SASL_MECHANISM`, `KAFKA_SSL_CA_LOCATION` | (shared kafkaauth) | already reproduced by `bliss-kafka::security`. |

Hard-coded (not configurable): `MaxHops=1`, `maxPublishAttempts=60`, `batchLinger=25ms`, `ackTimeout=30s`, `maxRedeliveries=8`, import `fetchWait=5s`, `pendingInterval=15s`, import Kafka write timeout 30 s, DLQ write timeout 10 s, provisioning timeout 30 s, shutdown bound 20 s, consumer `MaxDeliver=64`, `AckWait=2m`, server-side `BackOff [1s,5s,15s,1m]`, `DeliverAll`, `ReplayInstant`, `AckExplicit`, stream retention `Limits`, `FileStorage`, `DiscardOld`, `S2Compression`, `Placement.Cluster = <region>`, HTTP server timeouts 5/15/15/60 s.

## 5. JetStream / Kafka contracts to preserve (if migrated)

- Streams: `EVENTS_OUT_<UPPER(region)>` (hyphen -> underscore), subjects `evt.<region>.>`, Limits retention, file storage, R=`BRIDGE_STREAM_REPLICAS`, `Duplicates=BRIDGE_DEDUPE_WINDOW`, max age/bytes, S2 compression, `Placement{Cluster: region}`; `EVENTS_IN_<UPPER(region)>`: no subjects, one `StreamSource{Name: EVENTS_OUT_<PEER>, FilterSubject: evt.<peer>.>, optional External.APIPrefix}` per peer. Existing streams are updated in place (`CreateOrUpdateStream`), so a Rust port must produce an identical config or JetStream will reject/alter it.
- Durable consumer `bridge-import-<region>` (shared by replicas), filter subjects `evt.<peer>.>` per peer.
- Headers: `X-Origin-Region`, `X-Bridge-Hops`, `X-Kafka-Topic`, `X-Kafka-Key`, `Nats-Msg-Id` (`<topic>-<partition>-<offset>`), `X-Event-Id` on Kafka (import side), W3C trace headers. NATS canonicalises header keys; Kafka header reads are case-insensitive.
- Kafka: same topic name in every region; key preserved; key-hash partitioning (kafka-go `Hash` = FNV-1a 32); `acks=all`; no auto topic creation; DLQ topic `region-bridge-dlq` with reject-reason headers.
- Known discrepancy: `docs/CROSS-REGION.md` section 4 says the message id is the event's own `event_id` (UUIDv7). The code uses `<topic>-<partition>-<offset>` (`export.go:375`). A Rust port must match the code (what JetStream dedupe actually keyed on), and the owner should know the doc is wrong; the `X-Event-Id` Kafka header on imported records is therefore the origin coordinates, not the payload id. Consumers dedupe on the payload `eventId` (auth-svc `routing/events.py`: `occurredAt` version rule), which is unaffected.

## 6. Health, metrics, failure modes

Endpoints: `/healthz` always 200; `/readyz` 503 on NATS disconnected, Kafka unreachable (no report yet counts as unreachable; per-reporter), import stall (`ImportEnabled && (pending>0 || faulting) && sinceProgress > StallAfter`) or export stall (`ExportEnabled && faulting && since > StallAfter`; faults are per topic); `/status` JSON snapshot (`natsConnected`, `kafkaReachable`, `enabled`, `lastSuccess`, `lastError`, `pendingImport`, `uptimeSeconds`); `/metrics`.

Metrics (Prometheus, registry created in main, not the default): `region_bridge_bridged_total{direction,topic}`, `_skipped_total{direction,reason}`, `_rejected_total{direction,reason}`, `_failures_total{direction,stage}`, `_dlq_total{direction,reason}`, `_last_success_timestamp_seconds{direction}`, `_pending_messages`, `_enabled{direction}`. There are NO `region_bridge_*` alert rules or dashboards in `infra/observability` (grep over `infra/observability` finds none), contrary to `docs/CROSS-REGION.md` section 6 which only lists "alerts worth having".

Failure modes recorded in code:
- NATS unreachable at start: exit 1. Provisioning failure (incl. `insufficient storage`, loop topology): exit 1. HTTP listener failure: exit 1. NATS drop later: unlimited reconnect.
- Poison on export without DLQ: topic parked forever (alert-less; only log line "topic blocked"). Poison on import without DLQ: logged, counted, `Term`-ed (event dropped by design).
- DLQ write failure: event lost (logged).
- Peer down longer than `BRIDGE_STREAM_MAX_AGE` / `MAX_GB`: backlog discarded (`DiscardOld`), not recoverable via the bridge.
- Partial-batch retry on export can reorder a record relative to already-landed ones (documented; consumers sort by `seq`/`occurredAt`).
- Auth, TLS: NATS client TLS and creds are optional in the binary (`NATS_CREDENTIALS`, `NATS_TLS_*`); the production overlay supplies `NATS_TLS_*` and relies on server-side cluster/gateway password auth (`infra/nats/region-a.conf`). The bridge itself has no application-level peer authentication beyond what NATS provides.
- Known caveats worth owner attention: an exporter-with-DLQ-disabled and `Reject` loops forever; unbounded memory is avoided via the async window and `MaxAckPending`; `Placement.Cluster = region` means `BRIDGE_REGION` must equal the NATS cluster `name` (`infra/nats/region-a.conf:89`).

## 7. Deployment-reference evidence (is it used in production?)

Searched: all `docker-compose*.yml` (including the user-modified `docker-compose.prod.yml` and its `.bak`, read-only), `.env.prod.example`, `Jenkinsfile`, `.github/workflows/*` and `dependabot.yml`, `infra/` (caddy, nginx, systemd, kafka, host, nats, observability), `scripts/`, docs, and `git log`.

| Location | Finding | In production configuration? |
|---|---|---|
| `docker-compose.prod.yml` (and `.bak.20261113053126`) | No `region-bridge`, `nats`, `BRIDGE_*`, `crossregion`, `SITE_ID`, `SITE_ENDPOINT*` match at all (grep). `git log -S"region-bridge" -- docker-compose.prod.yml` returns nothing: it was never added to the prod compose in recorded history. | **No** |
| `docker-compose.yml:404-466` | `nats` (profile `crossregion`, line 414-416) and `region-bridge` (profile `crossregion`, line 434-436) for dev; loopback ports only (`127.0.0.1:${REGION_BRIDGE_PORT:-8009}`). | No (dev/opt-in profile) |
| `docker-compose.crossregion.yml` | Opt-in overlay: 3-node TLS+auth JetStream cluster `nats-a-1..3` (line 113 onward) + `region-bridge` (line 157), file header says "an OPT-IN OVERLAY, deliberately not part of the running production stack"; `BRIDGE_PEER_REGIONS` default empty (line 172); no published ports. Last touched 2026-09-10 (`6e2b324e`). | Not part of the prod stack; usable only with explicit `-f` |
| `docker-compose.crossregion-gateway.yml` | Referenced in the overlay header and in `docs/CROSS-REGION.md` as the explicit step that publishes gateway port 7222; **the file does not exist** in the worktree (`ls` confirms) and has no git history entry. | **Absent** (so peers cannot reach any NATS gateway from this repo's config) |
| `docker-compose.crossregion-b.yml` (region-b twin) | Described as "copy this file" in the overlay header; not present. | Absent |
| `infra/nats/region-a.conf`, `region-b.conf`, `nats.conf` | Server configs exist (mTLS, cluster, gateway to `$PEER_REGION_NAME` at `__PEER_REGION_GATEWAY_URL__`). Rendered by `scripts/render-nats-conf.sh`; `.rendered.conf` is gitignored. | Config exists; no evidence of rendering/use on prod |
| `infra/host/nats-gateway-allowlist.sh` | Host firewall helper for 7222; applies only when a peer IP is supplied. Shares one DOCKER-USER block with `db-allowlist.sh`. | Tooling exists; no evidence it was run |
| `.env.prod.example:580-597` | Cross-region block is entirely commented out ("OFF unless docker-compose.crossregion.yml is also given"). | No (example only; `.env.prod` itself was not read) |
| `infra/kafka/create-topics.sh:85-101,122-126` | Creates topic `routing.events.v1` (compacted) and `region-bridge-dlq` unconditionally; this script is the entrypoint of prod `kafka-init` (`docker-compose.prod.yml:787-798`). | **Yes (topic provisioning only)**: the Kafka objects exist in production, with no bridge to use them |
| auth-svc (`app/main.py:97-105`, `app/routing/*`) | In prod the routing consumer is NOT started (needs `SITE_ENDPOINT_MAP`); the capacity reporter always runs and produces `site.capacity.reported` events onto `routing.events.v1` locally. | Producer yes; consumer no |
| `infra/observability/prometheus/rules/saturation.yml:205-230` | Alert `KafkaConsumerLagHigh` excludes `auth-routing-*`, documented as "dormant ... single-site deployment ... leaves it unset ... capacity reporter keeps producing ~2.9k events/day onto routing.events.v1 (found 2026-11-05)". Test at `infra/observability/tests/rules/alert_rules.test.yml:470-475`. Direct evidence the prod deployment is single-site with no routing consumer and no bridge. | Evidence of single-site operation |
| `docs/PERFORMANCE_REMEDIATION_STATUS.md:122-131, 221` | "region-bridge does not exist in docker-compose.prod.yml ... no running container ... checked against `docker ps`" (2026-11 audit); "none of the three currently runs in production". | Prior live check says no container |
| `docs/architecture/SERVICE_ARCHITECTURE.md:10` | "`region-bridge` is not in `docker-compose.prod.yml`." | No |
| `docs/architecture/rust-target/service_catalog_and_disposition.csv:14`, `service_migration_sequence.csv:15` | "Zero (not deployed in production)"; owner decision required. | No |
| `Jenkinsfile:128-141, 503` | CI builds the image (`region-bridge` entry, comment: "NOT part of docker-compose.prod.yml's default service set ... only once a real peer region exists") and runs `go vet/test`. | CI only |
| `.github/workflows/ci.yml:649` | `govulncheck` matrix includes `region-bridge`. `.github/dependabot.yml:82,114` track its modules. | CI only |
| `.github/workflows/deploy-prod.yml`, `rust-services.yml` | No match for region-bridge/nats/crossregion. | No |
| `infra/caddy/*`, `infra/nginx/*`, `infra/systemd/*`, `infra/observability/prometheus.yml`, alertmanager, dashboards, `scripts/` (other than the two NATS scripts) | No region-bridge/NATS/routing references. No Caddy route, no scrape job, no dashboard, no alert for any `region_bridge_*` metric. | **No** |
| `docs/CROSS-REGION.md` section 10-11 | Test was done on "this host" (2026-08-24) with two simulated 3-node regions gatewayed on one machine and a shared Kafka; section 11 titled "Activating a real second region" lists provisioning the second host as step 1. Kafka was OOM-killed by the test (also documented). | Documented as not yet two-host |
| Git history | `services/region-bridge` first appears 2026-08-18/19 era (`0d44cc4e`, `58b64c09`), crossregion NATS in `a29c78fd` (2026-08), last substantive change `a28b8975` (export-stall readiness); latest touch is a dependabot bump and baseline checkpoints. Many "Agent host session ... baseline checkpoint" commits touch it only as snapshots. | Development activity, not deployment evidence |

Conclusion on evidence: every repository artefact says the bridge is an opt-in, undeployed capability with no peer: not in the prod compose, no gateway compose file, example env commented out, prod routing consumer dormant, a prior `docker ps` audit with no container. The only production touch is passive: the `routing.events.v1` topic and `region-bridge-dlq` are created by `kafka-init`, and auth-svc writes capacity events into the local topic. The repository still cannot prove the negative for any host other than the audited one (no deployment inventory, no running task state, no peer/gateway config, no topic traffic for any other region). The existing disposition packet's recommendation stands: verify, do not infer.

## 8. Migrate vs retire: evidence summary and what the owner must verify

For retire (supported by the repository):
- Not in `docker-compose.prod.yml` (never, per git history), no container at the 2026-11 `docker ps` audit, gateway-publishing compose file missing, CI is the only consumer.
- Prod auth-svc routing consumer is intentionally dormant; the single prod site is its own home for every org, so the directory has no remote reader.
- The Rust-migration inventory already rates it "Zero production risk either way" (`service_catalog_and_disposition.csv:14`).
- The documented verification set is thin in-tree (only two test files), and a Rust port needs a NATS client crate not in the workspace.

For migrate (or at least keep Go until verified):
- It is a complete, deliberately designed, documented capability (`docs/CROSS-REGION.md`, 549 lines; two NATS configs, cert/render/firewall scripts, runbook) and the product design (auth-svc placement, `SITE_ID`, `SITE_ENDPOINT_MAP`, redirects, invites across sites) depends on it for any multi-site deployment. Retiring it also requires a decision on the whole multi-site feature set (auth-svc routing package, `routing_directory` table, placement, capacity reporter), which is outside region-bridge itself.
- `routing.events.v1` and `region-bridge-dlq` exist in prod Kafka, and the capacity reporter is publishing; removal must clean these up deliberately.

Owner must verify (read-only, by an authorized deployment owner; nothing here was queried):
1. Every region/host: is any `region-bridge` or `nats-*` container (or task) running or scheduled; is `docker-compose.crossregion.yml` (or a `-b` twin / gateway file kept outside the repo) in use?
2. Is `BRIDGE_PEER_REGIONS` / `SITE_ENDPOINT_MAP` / `PLACEMENT_CANDIDATES` set on any auth-svc or bridge, in any `.env.prod` (not read here)?
3. Kafka: consumer group `region-bridge` and `auth-routing-*` offsets/members, `routing.events.v1` and `region-bridge-dlq` message counts and throughput, and whether any record carries `X-Origin-Region`.
4. Firewall: is port 7222 published or allow-listed anywhere (`nats-gateway-allowlist.sh` applied)?
5. Product intent: is a second site planned? If yes, owner confirms scope (routing directory only; no business topics).

Possible outcomes and effects are in [Region-bridge — migrate versus retire](#merged-record-region-bridge--migrate-versus-retire); the status in `OWNER_DECISIONS_REGISTER.md` (section "Merged record: Owner decisions the migration needs") and `MIGRATION_STATUS.md` (row 13) remains "open".

## 9. Implementation boundary note (if the owner chooses "migrate"; no code written)

What a Rust port would need and what already exists:

| Need | Available? |
|---|---|
| Kafka consumer with manual commit, batch receive, headers | `bliss-kafka::consumer` (`recv`, `recv_batch`, `commit_offset`, `ReceivedMessage` headers). One Kafka consumer group per topic matches the Go per-topic readers. |
| Kafka producer: acks=all, kafka-go Hash partitioning, headers | `bliss-kafka::producer` (`publish_with_headers`). It is constructed per topic (`Producer::new(brokers, topic, ...)`); the importer writes to a variable topic per record, so one lazily built producer per bridged topic (plus the DLQ) is needed. Verify `no auto topic creation` behaviour (librdkafka broker-side setting: the broker has `auto.create.topics.enable=false` in prod per `create-topics.sh`). |
| Kafka SASL/TLS contract | `bliss-kafka::security` (same contract as `shared/kafkaauth`). |
| Backoff with full jitter (250 ms base, 30 s cap) | `bliss-kafka::retry` is the closest; confirm identical formula before reuse. Else small local module. |
| Prometheus metrics, health endpoints, observability | `bliss-observability`, `bliss-http-metrics`, `bliss-config`, `bliss-error` exist; the eight `region_bridge_*` series and four endpoints would be new code. |
| **NATS JetStream client** | **Not available.** `rust-services/Cargo.lock` has no `async-nats` (or any `nats*`) package (grep). A port needs a new, reviewed dependency (for example `async-nats` with the `jetstream` feature and rustls TLS) added to the workspace and hand-maintained lock, plus `cargo-deny` review (`rust-services/deny.toml`). Required client features: async publish with ack futures and a bounded pending window, `Nats-Msg-Id` header dedupe, `CreateOrUpdateStream` with sources/placement/compression/duplicates, pull consumer with `FetchMaxWait`, explicit ack/nak-with-delay/term, `Info().NumPending`, credentials file, TLS with client cert, unlimited reconnect with jitter and connection-state callbacks, JetStream API prefix for external sources. Parity of each of these with nats.go v1.53.1 must be proven; the Go behaviours for async-window back-pressure and header canonicalisation are the riskiest. |

Not decided and not to be invented: whether Go and Rust bridges may run side by side. They cannot both be active in one region (same exporter group semantics aside, both would write duplicates into the same JetStream/Kafka), so cutover must be region-wide with Go kept for rollback.

Acceptance tests for a port (all future work, none done): the matrix in the disposition packet (two independent Kafka and JetStream clusters, TLS/auth, export/import, loop prevention incl. `returned` rejection, per-key ordering, duplicates and dedupe window, crash/restart, rebalance/offset recovery, peer outage/recovery, poison to DLQ, bounded backpressure, Go/Rust differential on the exact NATS message headers and on the Kafka records written), plus byte-for-byte equality of the provisioned stream/consumer configs. The existing Go tests give a starting corpus: `import_test.go` (poison paths, NAK/TERM/ACK settle, mixed batch) and `health_test.go` (per-topic stall, per-reporter Kafka reachability) are the only behavioural specs in-tree.

Note for the Go-side owner (not a migration task): the documented loop-guard/topology/config tests and the `NATS_TEST_URL` integration tests described in `README.md` and `docs/CROSS-REGION.md` section 10 are absent from the worktree.

## 10. Status (2026-11-23)

| Area | Status |
|---|---|
| Rust implementation | NOT_STARTED; `rust-services/region-bridge/` does not exist; intentionally nothing written |
| Analysis | Complete as of 2026-11-23 (this document): behaviour, config, contracts, failure modes, deployment evidence, implementation boundary |
| Validation | None. No tests were run or written; nothing was compiled; no infrastructure or production system was queried |
| Blocker | Owner decision "region-bridge: migrate or retire" ([Region-bridge — migrate versus retire](#merged-record-region-bridge--migrate-versus-retire), `OWNER_DECISIONS_REGISTER.md` (section "Merged record: Owner decisions the migration needs") row, `MIGRATION_STATUS.md` row 13). Only region-bridge is blocked; no other service depends on it |
| Required before any port | (1) Owner decision with deployment/traffic evidence (section 8); (2) approval of a NATS client dependency and lock entries; (3) a two-cluster Kafka+JetStream acceptance environment |


---

## Merged record: Region-bridge — migrate versus retire

> **Former file:** `docs/migration/rust/decisions/region-bridge-disposition.md` (last modified 2026-11-19, SHA-256 `db9030b2a014d2c5…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status:** disposition evidence prepared; live production use is unknown; owner decision remains open
**Scope:** Go `region-bridge`, Kafka routing directory, and NATS JetStream replication.
No deployment, peer, topic, or production traffic was changed or queried.

### Exact unresolved question

Does any current production region deploy `region-bridge` with peers configured or
consume/publish production `routing.events.v1` traffic? If yes, is the supported
cross-region routing-directory function still required and should it be migrated to
Rust? If no, who approves retirement of the bridge, NATS mesh, gateway exposure,
and associated topic/ACL/monitoring?

### Repository evidence

- The bridge implements bidirectional Kafka↔NATS JetStream replication with loop
  prevention, retry/failure handling, bounded work, and at-least-once behavior
  ([bridge export](../../../services/region-bridge/internal/bridge/export.go),
  [bridge import](../../../services/region-bridge/internal/bridge/import.go)).
- The configured default is `routing.events.v1` only. The docs explicitly prohibit
  adding business topics because organization data is site-partitioned and business
  consumers do not filter by site placement
  ([config.go](../../../services/region-bridge/internal/config/config.go),
  [CROSS-REGION.md](../../CROSS-REGION.md)).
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

### Recommendation and alternatives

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

### Migration/retirement risks and acceptance tests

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
