# Integration test runbook (isolated host only)

Written for: the engineer or CI owner who will run the Rust migration's real-infrastructure suites on a **dedicated, disposable,
non-production** machine. Status of everything below: **NOT EXECUTED** (BLOCKED, see "Why nothing was run").

## Why nothing was run

All 22 `run-*.sh` scripts start containers through `docker`, and the only Docker daemon on the authoring host is the production
daemon (29 live task-board containers, Kafka data in a container layer, shared root volume). The owner's rule is "never start
throwaway infrastructure on the production Docker daemon", so every script was inspected statically and none was executed.
No native PostgreSQL, Redis or Kafka is installed on that host either, so there was no non-Docker alternative.
Consequently **131 `#[ignore]` tests (inventory 2026-11-25) have not run**; the numbers in the final report list them as BLOCKED, never as passed.

## 1. Host requirements (the "dev host")

| Item | Requirement | Why |
|---|---|---|
| Machine | dedicated VM, >= 8 vCPU, >= 24 GB RAM, >= 150 GB own disk | Rust builds peaked at 36 GB `target/`; Kafka + Postgres + builds run together |
| Docker | its **own** daemon, Docker Engine >= 24 with BuildKit | scripts rely on `--internal` networks, `--tmpfs`, `--cap-drop`, labels |
| Network | **no route** to the production LAN/VPN/cloud VPC; egress only to the image registry and crates.io (can be cut after the "build online" step: scripts run tests with `CARGO_NET_OFFLINE=true`) | tests must not be able to reach prod brokers or databases |
| Credentials | none from production: no `.env`, no `~/.docker/config.json` for the prod registry, no SSH agent forwarded, no cloud CLI profile | scripts generate random throwaway passwords themselves |
| Toolchain | none installed on the host: `tools/dev/cargo.sh` runs cargo inside `bliss-rust-toolchain:1.100.0` | build `docker build -f rust-services/docker/toolchain.Dockerfile -t bliss-rust-toolchain:1.100.0 rust-services/docker` |
| Source | copy of the **working copy** `rust-migration-wc/Bliss-Work` (not the frozen handoff, not the old partial `rust-services/` in the production checkout) with `rust-services/Cargo.lock` unchanged | evidence binds to `SOURCE_SHA256_after_gate.txt` plus the remediation manifest |

### Pre-flight isolation checks (all must pass before the first script)

```bash
# 1. the Docker daemon is local and empty of anything production
docker context ls                       # only "default" (unix:///var/run/docker.sock); no ssh:// or tcp:// to prod
docker ps -a                            # empty, or only containers you started
docker network ls                       # bridge/host/none only
# 2. no route to production (substitute the real prod addresses)
ip route                                # default route must not lead into the production network
for h in <prod-host-ip> <prod-kafka-ip> <prod-postgres-ip>; do ! timeout 3 bash -c "</dev/tcp/$h/22" && echo "unreachable: $h"; done
# 3. no production secrets on disk
test ! -e ~/.docker/config.json -o "$(grep -c prod ~/.docker/config.json 2>/dev/null)" = 0
env | grep -iE 'password|secret|token|kafka|redis_url|database_url' && echo "REMOVE THESE" || echo "env clean"
# 4. enough disk
df -h /var/lib/docker /tmp
```

## 2. Versions and ports (all scripts)

| Component | Image / version | Published host port | Notes |
|---|---|---|---|
| PostgreSQL | `postgres:17-alpine` | **none** (reached by container name on an `--internal` network) | tmpfs data, `fsync=off`, random passwords; roles `bliss_app` (NOSUPERUSER NOBYPASSRLS), `bliss_bypass` (BYPASSRLS, proves refusal), admin |
| Redis | `redis:7-alpine` | none (6379 inside the network) | a second instance is `docker pause`d to prove the 250 ms response limit |
| Kafka | `apache/kafka:3.9.0` single-node KRaft | none (9092 PLAINTEXT, SASL_PLAINTEXT listener for PLAIN / SCRAM-256 / SCRAM-512) | **no SSL listener exists in any script**, see gaps |
| Python helper | `python:3.13-slim` | none | scripted fake sticky-svc / TLS fake provider in the differential scripts |
| Legacy images | `task-board/<service>:63ecf26b` (built from git commit `63ecf26b`) | none | needed by interop/parity/differential scripts only; must be BUILT on the dev host from that commit |

Every script creates `docker network create --internal --label <label>` (no gateway, no outbound), publishes no port, labels all
containers, and removes them on exit (`trap cleanup EXIT`). `run-interop.sh` uses `--network none`.

## 3. The 22 scripts

Commands are run from `rust-services/` unless noted. "Env" lists variables the script sets itself; **you do not set them by hand**.
Expected result = `test result: ok`, 0 failed, and the executed count equals the `#[ignore]` inventory for that crate.

| # | Script | Infrastructure | Env set by the script | Command | Expected | Cleanup |
|---|---|---|---|---|---|---|
| 1 | `crates/bliss-db/tests/run-db-tests.sh` | Postgres 17 | `BLISS_TEST_PG_HOST`, `BLISS_TEST_ADMIN_PW`, `BLISS_TEST_APP_PW`, `BLISS_TEST_BYPASS_PW` | `crates/bliss-db/tests/run-db-tests.sh` | bliss-db `--features pg-tests` + bliss-crypto pg tests pass (RLS fail-closed, no pool leakage, migrations with legacy lock keys) | automatic (`docker rm -f bliss-pg-test; docker network rm bliss-pg-test-net`) |
| 2 | `crates/bliss-redis/tests/run-redis-tests.sh` | Redis 7 + frozen twin | `BLISS_TEST_REDIS`, `BLISS_TEST_REDIS_DOWN`, `BLISS_TEST_REDIS_FROZEN`, `REDIS_IMAGE` | `crates/bliss-redis/tests/run-redis-tests.sh` | 6 ignored live tests (timeouts, TTL, Lua, reconnection) | automatic |
| 3 | `crates/bliss-authz/tests/run-live-tests.sh` | Redis 7 | `BLISS_TEST_REDIS`, `BLISS_TEST_REDIS_DOWN` | same pattern | 2 tests (golden replay vs Python, org helpers) | automatic |
| 4 | `crates/bliss-auth/tests/run-live-tests.sh` | Redis 7 | `BLISS_TEST_REDIS` | same | 1 test (replay of real Python `verify_bearer`) | automatic |
| 5 | `crates/bliss-kafka/tests/run-broker-tests.sh` | Kafka 3.9 KRaft, PLAINTEXT + SASL_PLAINTEXT | `BLISS_TEST_KAFKA`, `BLISS_TEST_KAFKA_SASL`, `BLISS_TEST_TOPIC`, `KAFKA_*` broker env | `crates/bliss-kafka/tests/run-broker-tests.sh` | 9 ignored broker tests (produce/consume, groups, offsets, SASL PLAIN/SCRAM, partitioner on a real topic) | automatic |
| 6 | `crates/bliss-crypto/tests/interop/run-interop.sh` | legacy `task-board/auth-svc:63ecf26b`, `--network none` | none | `crates/bliss-crypto/tests/interop/run-interop.sh` | Rust<->Python crypto interop both directions; corpus test | automatic |
| 7 | `billing-svc/tests/run-postgres-tests.sh` | Postgres 17 | `BLISS_TEST_BILLING_URL` | `billing-svc/tests/run-postgres-tests.sh` | 5 ignored tests | automatic |
| 8 | `email-worker/tests/run-postgres-tests.sh` | Postgres 17 | `BLISS_TEST_EMAIL_URL` | `email-worker/tests/run-postgres-tests.sh` | 4 ignored tests (dedup, notices) | automatic |
| 9 | `notification-svc/tests/run-postgres-tests.sh` | Postgres 17 | `BLISS_TEST_NOTIFICATION_ADMIN_URL`, `_APP_URL` | `notification-svc/tests/run-postgres-tests.sh` | 6 ignored tests | automatic |
| 10 | `integrations-svc/tests/run-postgres-tests.sh` | Postgres 17 | `BLISS_TEST_INTEGRATIONS_ADMIN_URL`, `_APP_URL` | `integrations-svc/tests/run-postgres-tests.sh` | 33 ignored tests (`postgres oauth_flow lifecycle delivery`) | automatic |
| 11 | `task-svc/tests/run-postgres-tests.sh` | Postgres 17 | `BLISS_TEST_TASK_ADMIN_URL`, `_APP_URL` | `task-svc/tests/run-postgres-tests.sh` | 34 ignored tests (comments, reassign, availability, deadlines, schedules, analytics, ...) | automatic |
| 12 | `telemetry-svc/tests/run-postgres-tests.sh` | Postgres 17 | `BLISS_TEST_TELEMETRY_ADMIN_URL`, `_APP_URL` | `telemetry-svc/tests/run-postgres-tests.sh` | 21 ignored tests | automatic |
| 13 | `telemetry-svc/tests/run-redis-tests.sh` | Redis 7 | `BLISS_TEST_TELEMETRY_REDIS` | `telemetry-svc/tests/run-redis-tests.sh` | 1 ignored test (`--lib`) | automatic |
| 14 | `sticky-svc/tests/run-postgres-tests.sh` | Postgres 17 | `BLISS_TEST_STICKY_ADMIN_URL`, `_APP_URL` | `sticky-svc/tests/run-postgres-tests.sh` | 1 ignored test (RLS) | automatic |
| 15 | `sticky-svc/tests/run-redis-tests.sh` | Redis 7 | `BLISS_TEST_STICKY_REDIS` | `sticky-svc/tests/run-redis-tests.sh` | 1 ignored test | automatic |
| 16 | `sticky-svc/tests/run-kafka-tests.sh` | Kafka 3.9 + Postgres 17 | `BLISS_TEST_STICKY_KAFKA`, `_ADMIN_URL`, `_APP_URL`, `KAFKA_*` | `sticky-svc/tests/run-kafka-tests.sh` | 1 ignored consumer test (Kafka + Postgres) | automatic |
| 17 | `ws-gateway/tests/run-redis-tests.sh` | Redis 7 | `BLISS_TEST_WS_REDIS` | `ws-gateway/tests/run-redis-tests.sh` | 2 ignored tests | automatic |
| 18 | `sticky-svc/tests/differential/run-differential.sh` | legacy FastAPI sticky-svc image + Rust image, Postgres 17, Redis 7, `python:3.13-slim` | `REDIS_URL`, `AUTHZ_REDIS_URL`, `AUTHZ_TEST_REDIS_URL`, `KAFKA_BROKERS` | `sticky-svc/tests/differential/run-differential.sh > sticky-matrix.txt` | HTTP contract matrix with zero unexplained differences | automatic |
| 19 | `integrations-svc/tests/differential/run-differential.sh` | legacy `task-board/integrations-svc:63ecf26b`, Rust candidate, Postgres 17 (FORCE RLS), Redis 7, Kafka 3.9, TLS fake provider | `REDIS_URL`, `AUTHZ_REDIS_URL`, `KAFKA_BROKERS`, `BLISS_RUST_CPUS`, `BLISS_RUST_MEM`, `KAFKA_*` | `integrations-svc/tests/differential/run-differential.sh` | 215-step differential, 0 unexpected differences (previous result: 0 unexpected, mock providers only) | automatic |
| 20 | `sticky-relay/tests/parity/run-system-parity.sh` | legacy Go `task-board/sticky-relay:63ecf26b`, Rust image, Kafka 3.9, `python:3.13-slim` | `KAFKA_BROKERS`, `KAFKA_IMAGE`, `KAFKA_*` | `sticky-relay/tests/parity/run-system-parity.sh` | records, partitions (FNV), request shapes, `/metrics`, `/healthz` identical (re-earn on the current Kafka client and record source hashes) | automatic |
| 21 | `doc-converter/tests/parity/run-parity.sh` | legacy `task-board/doc-converter:63ecf26b`, Rust image (`--image dev` or `parity-legacy-lo`), isolated network `bliss-rust-parity-doc-converter_parity` | `BLISS_DOCKER_NET`, `BLISS_RUN` | `doc-converter/tests/parity/run-parity.sh --image dev` | parity corpus (zip acceptance included) all equal | script prints removal; verify with `docker network ls` |
| 22 | `doc-converter/tests/parity/run-python-suite.sh` | same stack; ORIGINAL Python `test_server.py` mounted read-only | none | `doc-converter/tests/parity/run-python-suite.sh dev` | the unmodified Python HTTP suite passes against the Rust service | as above |

Three more things that are **not** in these scripts but are needed for the remediation work of 2026-11-25:

* `crates/bliss-kafka/tests/tls_floor.rs` (2 tests, need only the `openssl` CLI + loopback): **already executed on the authoring host**, passed
  (`cargo test -p bliss-kafka --test tls_floor -- --ignored --nocapture --test-threads=1`).
* `auth-svc` `dump_samples` (dev utility, not a check).
* Everything under "Gaps" below.

## 4. Execution strategy

1. Provision the VM (section 1), copy the working copy, run the pre-flight checks, snapshot the VM.
2. Build once online: toolchain image; the legacy images from commit `63ecf26b` (`docker build` per service, tag `task-board/<svc>:63ecf26b`).
3. Run the scripts **one at a time** (they share fixed container/network names for some crates), in this order, stopping at the first failure:
   `1, 2, 3, 4, 5` (shared crates) -> `7..17` (services) -> `6, 18..22` (interop, differentials, parity).
4. Save stdout of each run to `evidence/<date>-integration/<script>.log`; record `docker images --digests` for the legacy and Rust images and the
   `sha256sum` manifest of the source tree used.
5. A script only counts as PASS if it exits 0 **and** the log shows the expected number of tests executed (not merely `0 failed`: a run that
   filters everything out also reports 0 failed).
6. Revert the VM to the snapshot or destroy it.

### Cleanup commands (if a run was interrupted)

```bash
# The scripts use many distinct label KEYS (bliss.rust.pgtest, bliss.rust.task.pgtest, bliss.rust.ws.redis-test, ...). Docker's
# `--filter label=` matches a key exactly, not a prefix, so match on the label text instead. DEDICATED VM ONLY.
docker ps -a --format '{{.ID}} {{.Labels}}' | grep 'bliss\.rust' | awk '{print $1}' | xargs -r docker rm -f
docker network ls -q | while read n; do docker network inspect -f '{{json .Labels}}' "$n" | grep -q 'bliss\.rust' && docker network rm "$n"; done
docker network ls --format '{{.Name}}' | grep -E 'bliss-(pg|rust)' | xargs -r docker network rm
docker ps -a; docker network ls                       # confirm nothing is left
```

## 5. Gaps: no script exists for these (write them before claiming integration validation)

| Area | What is missing | Needed infrastructure |
|---|---|---|
| auth-svc | no PostgreSQL/RLS, Redis (CAPTCHA store Lua script, rate limiter), Kafka (authz publish) suites | Postgres 17, Redis 7, Kafka 3.9; the **Redis-backed CAPTCHA store** has never run against a live Redis |
| messaging-svc | no database/Redis/Kafka tests at all (legacy has 102 DB test files); BW2-03 crypto corpus Go<->Rust<->Python | Postgres 17, Redis, Kafka, legacy Go + Python images |
| email-worker | no Kafka/real-broker rebalance and reaper suite; no SMTP-over-TLS test; no Mailpit end-to-end | Kafka 3.9, Mailpit (`axllent/mailpit`) with STARTTLS, a TLS-capable SMTP fixture |
| Kafka TLS | no SSL/SASL_SSL listener in `run-broker-tests.sh`: only PLAINTEXT and SASL_PLAINTEXT are covered. The TLS floor and hostname checks were proven with `openssl s_server` loopback only, not against a broker | Kafka 3.9 with an SSL listener (private CA) |
| Partitioner | murmur2 vs a real `aiokafka` producer on a >= 12-partition topic (`CROSS_SERVICE_CONTRACT_AUDIT`) | Kafka 3.9, `python:3.13-slim` + aiokafka |
| auth-svc / email-worker DLQ | DLQ record read-back from a real topic after the privacy change | Kafka 3.9 |
| ws-gateway | multi-node cross-node push, outbox byte equality vs Go, Redis outage > 5 min eviction | 2x gateway, Redis, legacy Go gateway |
| CI | `.github/workflows/rust-services.yml` has never run on GitHub; only 6 of the suites are wired | GitHub runner |

## 6. What "done" looks like

* Every script above exits 0 with the expected executed counts, logs and image digests archived.
* The Gaps table is closed or each row has a signed deferral.
* Only then may a service move from `UNIT TEST VALIDATED` to `INTEGRATION VALIDATED`, and only for the infrastructure actually exercised.
