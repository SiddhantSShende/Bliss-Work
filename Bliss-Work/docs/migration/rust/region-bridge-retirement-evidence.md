# region-bridge: dependency verification (retirement NOT approved)

Prepared 2026-11-27 for owner decision 2 ("investigate, prepare a retirement plan if genuinely unused, do not delete until
verification is complete"). **Nothing was deleted or changed.** Verdict: **unused by this production VM, but verification is
NOT complete**, so retirement is not yet safe to execute (see section 3, items V1-V3).

## 1. Evidence that it is unused (this VM, 2026-11-27)

| Check | Result |
|---|---|
| In `docker-compose.prod.yml` | No. No `region-bridge` or `nats` service. |
| Running / stopped containers (`docker ps -a`) | None named region-bridge or nats; no `nats` docker volume. |
| `.env.prod` | Zero `BRIDGE_*` / `NATS_*` keys (only key names were checked, no values read). |
| Default dev stack (`docker-compose.yml`) | Defined, but behind `profiles: ["crossregion"]`; not started by default. |
| Overlay `docker-compose.crossregion.yml` | Opt-in, header says "deliberately not part of the running production stack"; needs a rendered NATS config, certs and passwords that are not present; no peer region configured (`BRIDGE_PEER_REGIONS` empty = export-only). |
| Other services calling it | None. It is "one more consumer of the local log and one more producer into it"; no HTTP/RPC dependency in either direction. |
| Code references from other services | Comments only: `services/messaging-svc/cmd/server/main.go:239` and `ws-gateway/cmd/delivery-svc/main.go:167` cite it as a style reference; `services/shared/backoff/backoff.go` is a shared library it imports. `services/auth-svc/tests/test_routing_events.py:31` keeps a topic list "in step with region-bridge defaultTopics" (a test fixture, not a runtime dependency). |
| Kafka | `infra/kafka/create-topics.sh:132` creates topic `region-bridge-dlq`. Creating it is harmless; deleting an existing topic on prod Kafka is NOT part of this plan. |
| Prior documentation | `docs/PERFORMANCE_REMEDIATION_STATUS.md:122` ("does not exist in docker-compose.prod.yml at all") and `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md:179` ("not deployed, no deployed baseline") agree. |

## 2. Where it is still referenced (all must change on retirement)

| Area | File | Reference |
|---|---|---|
| CI image build | `Jenkinsfile:167-171` | builds the `region-bridge` image on relevant commits (comment: "so it isn't stale the day it is needed") |
| CI tests | `Jenkinsfile:496` | `go vet` + `go test` loop includes `region-bridge` |
| Release tooling | `scripts/ci/release-manifest.test.mjs:136,142` | fixture only; asserts the override never invents the service. No runtime dependency |
| Compose | `docker-compose.yml:416-470` (nats + region-bridge, profile `crossregion`), `docker-compose.crossregion.yml` (whole file), `docker-compose.crossregion-gateway.yml` if present | overlay and dev profile |
| Infra | `infra/nats/*`, `scripts/gen-nats-certs.sh`, `scripts/render-nats-conf.sh`, `infra/host/nats-gateway-allowlist.sh` | NATS cluster config and certs tooling |
| Kafka | `infra/kafka/create-topics.sh:92,128-132` | topic creation + comments |
| Tests | `services/auth-svc/tests/test_routing_events.py:31` | topic list synced with `defaultTopics` |
| Docs | `docs/CROSS-REGION.md`, `docs/architecture/**`, `docs/README.md`, `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`, `docs/PERFORMANCE_REMEDIATION_STATUS.md`, `docs/external-mail/ARCHITECTURE.md` | descriptions |
| Source | `services/region-bridge/` (Go, ~2.4k lines + tests), `services/shared/backoff` and `kafkaauth` are shared and **stay** | |

## 3. Verification still open (blocks execution)

* **V1 - the other production host.** `communication.rnrtechs.com` is an IPv6-only VPS that is unreachable from this VM
  (see the two-domain note). It might run the crossregion overlay. Someone with access must run `docker ps -a | grep -E
  'region-bridge|nats'` there and check for an `nats_data` volume. The repo's own docs describe that host as the "base stack
  that must keep behaving exactly as it does now for a deployment that isn't part of a mesh", which suggests it is not in a mesh, but that is
  not proof.
* **V2 - intent.** `docs/CROSS-REGION.md` presents multi-region replication as a planned capability, and `app.blissworknetwork.com`
  plus `communication.rnrtechs.com` are two domains. Confirm with the owner that no second region is planned. If one is, **migrate**
  (port to Rust with `async-nats`) instead of retiring; the port is small (about 2.4k Go lines) but needs a real NATS JetStream to test.
* **V3 - data.** Confirm no JetStream stream (`EVENTS_OUT_*`, `EVENTS_IN_*`) exists anywhere with data worth keeping, and that
  topic `region-bridge-dlq` is empty on the production Kafka (read-only check: consumer offsets or `kafka-run-class GetOffsetShell`).

## 4. Retirement plan (execute only after V1-V3 are signed off)

1. Record the signed decision in `OWNER_DECISIONS_REGISTER.md` (row "Region-bridge", currently `_open_`).
2. One commit: remove the Jenkins build entry and the `go vet/test` loop entry; remove `nats` + `region-bridge` from `docker-compose.yml`;
   archive `docker-compose.crossregion*.yml`, `infra/nats/`, the NATS scripts under `docs/archive/cross-region/` (do not hard-delete in the
   same change); update `test_routing_events.py` comment; update docs and the service inventory.
3. Keep `services/region-bridge/` in git history only after one release cycle in which nothing referenced it; until then leave the
   directory and add a `RETIRED.md` pointer. Keep `region-bridge-dlq` in `create-topics.sh` (harmless) until the topic is verified empty,
   then drop it; **never delete a topic on the production broker as part of this change**.
4. Rollback: revert the commit. No production state changes in steps 1-3, so nothing else to undo.

If V2 says "migrate": port into `rust-services/region-bridge` (async-nats, rdkafka via `bliss-kafka`), keep the cycle guard, hop header and
`MaxHops=1` semantics, and verify against a three-node throwaway NATS cluster; deploy nothing until a peer region exists.

## 5. Update 2026-11-28: owner decision 3 (do not retire; investigate; claim no approval)

**Status: region-bridge is NOT retired and no retirement approval exists or is claimed.** The plan in section 4 stays a draft. Nothing was deleted, stopped or changed.

What was checked now, and what is still blocked:

| Item | Result | Status |
|---|---|---|
| This VM (app.blissworknetwork.com): containers, volumes, networks, listeners (4222/6222/7222/8222/8009), systemd units/timers, cron, firewall, processes | `scripts/ops/region-bridge-dependency-check.sh` found nothing; the checker was validated with a positive control (a fake `nats-server` process produced `FOUND 1 ... Do NOT retire`) | done, **this host only** |
| Compose/Jenkins/CI references | unchanged from section 2: Jenkins still builds and Go-tests the image; compose profile `crossregion` and overlay `docker-compose.crossregion.yml` exist; the overlay is opt-in | done |
| `communication.rnrtechs.com` | **corrects an earlier note**: DNS now returns an IPv4 address (51.68.220.117), TCP port 443 accepts connections, and the TLS handshake ends with `tlsv1 alert internal error`. So the host is reachable at the network level, but its web server does not complete a TLS handshake for a plain client. SSH was **not** attempted: this VM has a `known_hosts` entry for that address and a private key, but no ssh alias, no documented username and no instruction to log in, and guessing usernames against a production server could trigger lockouts | **blocked: needs the owner to provide `user@host` (or to run the checker there)** |
| Services and processes on that VPS | unknown | blocked on the item above |
| Kafka consumers/producers (consumer group `region-bridge`, default topics, DLQ `region-bridge-dlq`) on the production broker | not queried: decision 5 forbids accessing production data from here. Metadata-only commands are built into the checker (`--kafka`), to be run by the operator | blocked, operator action |
| NATS subjects/streams (`EVENTS_OUT_<region>`, `EVENTS_IN_<region>`), persistent stream data, peers | no NATS container, volume or listener exists on this VM; other hosts unknown; the checker's `--nats` section lists stream metadata only | blocked on other hosts |
| Dead-letter queue contents | unknown; creating the topic is harmless, its contents are not readable from here | blocked, operator action |
| Multi-region dependencies, scheduled jobs, external integrations | no code outside region-bridge reads its topics or calls it (section 1); `docs/CROSS-REGION.md` describes planned multi-region use; no second region is documented as deployed | owner intent still unconfirmed |

How to close it: run `bash scripts/ops/region-bridge-dependency-check.sh` on the VPS and on any other site, with `--kafka` (and `KAFKA_CONTAINER=...`) on the host that runs the production broker and `--nats` where NATS exists, then paste the output into this document. Retirement can be reconsidered only if every host reports no indication AND the owner confirms in writing that no second region is planned. If any host reports `FOUND`, the migration path (port to Rust with `async-nats`) applies instead, but only once a real peer region and a real NATS JetStream are available to test against.
