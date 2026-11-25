# Development-host environment gate — FAILED (2026-11-24)

Result: **STOP. This host is not an isolated development host.** No transfer, reconciliation, Cargo, Docker build, test or infrastructure step was executed. Only the read-only inspection commands below were run (`hostname`, `uname`, `nproc`, `free`, `df`, tool version probes, `ip`, `docker ps`, `ss`). The programme remains **BLOCKED**.

## Evidence (this session, 2026-11-24)

| Check | Observed | Requirement | Result |
|---|---|---|---|
| Hostname | `Blisswork-prod` | must not be `Blisswork-prod` | **FAIL (disqualifying)** |
| Running workload | 29 production containers up 26 h and healthy: caddy, nginx, graph-gw x2, sticky-relay, messaging-svc x2, integrations-svc x2, task-svc x2, telemetry-svc x2, email-worker, sticky-svc x2, notification-svc x2, ws-gateway, billing-svc x2, auth-svc x2, doc-converter, coturn, **postgres, redis, kafka**, livekit (`task-board-prod-*`) | no production services/data on the dev host | **FAIL** |
| Network | `eth0 192.168.30.200/24`, default route via `192.168.30.1`; Docker bridges for the production stack | no route to production services, DB, Redis or Kafka; isolated | **FAIL** (the production stack is local; nothing is isolated) |
| Storage | single `/dev/sda1`, 96 GB, 34 GB free, shared with production data and Docker layers | independent of production; ≥150 GB free | **FAIL** (34 GB free, shared) |
| CPU / RAM | 32 cores / 22 GB total (4 GB used, 17 GB available) | ≥8 vCPU / ≥24 GB | **FAIL on RAM** (22 GB < 24 GB), and RAM is production's |
| Rust toolchain | `rustc`, `cargo` not installed | pinned 1.100.0 | not present (would have to be installed on prod — not permitted) |
| Docker | 29.1.3, Compose 2.40.3 (this is the production daemon) | isolated daemon | **FAIL** (the existence of Docker on a production host is not isolation) |
| PostgreSQL / Redis / Kafka for tests | only the production instances exist | disposable, isolated instances | **FAIL** |

Any of the first three rows alone triggers the mandatory stop in the execution prompt ("If the machine is `Blisswork-prod`, sharing production storage, … STOP").

## What was deliberately not done
No `cargo`, `rustup`, compilation, tests or Docker builds; no archive extraction, copy or checksum run over the working copy as a "transfer" (a same-host copy is not a transfer to independent storage); no git baseline commit in the production repo or a new repo on this disk; no lock regeneration; no start of any PostgreSQL/Redis/Kafka instance; no reconciliation write-up (it is a read-only comparison that could be done here, but the instruction orders it after the gate and after a verified transfer, and Phase 3 needs the dev repository, so it is deferred rather than half-done).

State unchanged by this report: the frozen snapshot (archive checksum verified `OK` on 2026-11-23), the production repository (`git status` identical to the session start), the working copy (only documentation added).

## What is needed to proceed
1. A development host that meets: ≥8 vCPU, ≥24 GB RAM (more is better for the full workspace plus Kafka/Postgres/Redis), ≥150 GB free on independent storage, x86_64, **not** `Blisswork-prod`, no route to production application services/databases/Redis/Kafka (verify with `ip route`, firewall rules and a negative connectivity test from the host itself), explicit egress allowlist (crates.io or an approved mirror, approved registries, OS package repositories).
2. The pinned Rust toolchain (1.100.0, per `rust-toolchain.toml`) installed there, plus the native build dependencies for `rdkafka` (cmake, a C/C++ toolchain, libssl/zlib headers as required) and a Docker daemon of its own.
3. A user-supplied way to move the working copy there (e.g. `rsync`/scp over an approved path, or a transfer by the user), after which Phase 1 runs on the destination: archive checksum `a8133759858030a82093ab2f4969693a6263b551ccc7ce25a3f35db1e41dcb3b` for the frozen snapshot (matches the verified archive), a fresh manifest and SHA-256 list of `/home/blisswork/work/rust-migration-wc/` at the source, and a verified extraction at the destination.
4. Your confirmation of which host that is, so the session (or a new one) runs there. If this Claude Code session is meant to drive the work, it must be started on that host; it cannot be done from `Blisswork-prod`.

Everything the earlier phases produced is in the working copy and is ready to move: `INVENTORY_16_COMPLETION_MATRIX.md` (tracker), `NEXT_VALIDATION_PLAN.md` (this assignment's gates in order), `OWNER_DECISIONS_REGISTER.md`, `UNVALIDATED_SOURCE_CHANGES.md` (259 new / 67 changed files), `REMAINING_IMPLEMENTATION_GAPS.md`.
