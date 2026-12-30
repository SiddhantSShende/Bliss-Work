# 05 — Performance and Scalability

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** static performance and scalability risks (nothing was measured for this audit). **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

**All findings are static risk findings. No benchmark, load test or profile was run for this audit** (existing results under `loadtest/` and `docs/performance` were not re-verified; the `loadtest/ci-gate.sh` gate points at nonexistent files — TEST-13). Horizontal scaling: messaging, task, auth, billing, notification and telemetry run ×2 behind Caddy; **ws-gateway is a stateful singleton** (ARCH-13); Postgres, Redis, Kafka are single-node.

**27 findings in scope:** P0 0 · P1 0 · P2 11 · P3 14 · INFO 2



## Findings

### ARCH-03 — Redis outage, or auth-svc's authz publisher stalling for >90 s, turns every mutating request platform-wide into 503
- Severity: P2 | Status: Confirmed (code) | Platform: backend | Component: services/shared/authz_version, services/shared/authzver, auth-svc authz_publish
- Location: `services/shared/authz_version/authz_version.py:176,231-234` (guard.check/_degraded); `services/auth-svc/app/authz_publish.py:47-48,175` (SENTINEL_TTL_SECONDS=90, reconcile every 20 s); Go twin `services/shared/authzver/authzver.go`; Rust `rust-services/crates/bliss-authz`.
- Explanation: Every service verifies a per-user `authz_version` from Redis on each request. When Redis is unreachable OR the sentinel key `authz:ready` is missing, requests that are non-GET/HEAD/OPTIONS or carry the org_admin role raise AuthzUnavailable (503, "fail closed"). The sentinel is written only by auth-svc's background publisher with a 90 s TTL. So task-svc, notification-svc, messaging-svc, integrations, sticky, billing, telemetry all lose their entire write path whenever (a) Redis is down/flushed/restarted without the AOF key, or (b) both auth-svc replicas are down/wedged (deploy gap, crash loop, DB outage affecting the publisher) for >90 s. Reads by plain members continue (`degraded_allow`).
- Root cause: a security control implemented as a shared synchronous dependency on one Redis key owned by one service.
- Impact: Distributed-monolith coupling: auth-svc/Redis availability gates writes in all other services even though their own DBs are healthy. A rolling auth-svc deploy that exceeds 90 s of no running publisher, or any Redis restart, blocks task creation, messaging sends, etc.
- Verification: read the decision table in the module docstring and the `strict = ...` line; sentinel TTL constant in authz_publish.py.
- Remediation: fail closed is a deliberate security choice; mitigate availability instead: run the publisher as its own tiny HA worker (or from both replicas with SET NX keepalive), raise sentinel TTL to several minutes (token TTL is 300 s so 5 min bounds exposure the same), add alert on `authz_check_total{result=~"fail_closed.*"}`, and run Redis with persistence verified/replica.
- Prerequisites: security sign-off on TTL.
- Complexity: M
- Evidence: ```strict = any(r in PRIVILEGED_ROLES for r in roles) or (method or "POST").upper() not in SAFE_METHODS``` / ```SENTINEL_TTL_SECONDS = 90```
- **Remediation status:** NEEDS-DECISION — Publisher sentinel TTL now env-configurable AUTHZ_SENTINEL_TTL_SECONDS (Python+Rust auth-svc), default 90 = current behaviour, clamp [60,900]. Raising it (recommend 300) widens revocation-propagation window during a publisher stall: security sign-off. Consumers unchanged (fail closed). Alert handoff

### ARCH-04 — JWKS caches have no stale-if-error: an auth-svc outage longer than the 300 s cache TTL makes every authenticated request in Python/Rust services 503
- Severity: P2 | Status: Confirmed | Platform: backend | Component: services/shared/jwks_auth (task-svc, billing-svc, auth-svc; legacy telemetry/sticky/integrations) and rust-services/crates/bliss-auth
- Location: `services/shared/jwks_auth/jwks_auth.py:102-109` (`_refresh_if_stale`), `services/task-svc/app/auth.py:66-85` (503 "auth keys unavailable"); `rust-services/crates/bliss-auth/src/jwks.rs:212-225` (`get_key` refresh `?`, mutex held across the network refresh).
- Explanation: After `cache_ttl` (300 s) the cache is considered stale and `_refresh()` is attempted; on failure the exception propagates, the old good key set is not served. Python wraps it as 503; the shared CircuitBreaker (fail_max/reset 30 s) then fast-fails. Rust holds `state.lock()` across `refresh(...).await` so concurrent requests serialize behind the fetch timeout (3 s x attempts) during an outage. The signing keys change rarely (rotation is an operator event), so serving last-good keys for e.g. 1 h on error costs nothing in security but removes the SPOF.
- Root cause: TTL cache implemented as hard expiry.
- Impact: auth-svc down (deploy, OOM, DB issue) for >5 min => all other services reject all logged-in traffic although their own data plane is healthy; the Go side uses jwx's cache (not examined for stale policy).
- Verification: code trace above.
- Remediation: keep `last_good` and serve it on refresh failure up to a max-stale bound; do the network fetch outside the state mutex in Rust.
- Prerequisites: none.
- Complexity: S
- Evidence: ```if self._keys and (now - self._fetched_at) <= self._cache_ttl: return\n await self._refresh()```
- **Remediation status:** RESOLVED-SRC — Python JwksCache and Rust bliss-auth JwksCache serve last good keys up to JWKS_STALE_IF_ERROR_SECONDS (default 24h) after failed refresh, rate-limited retry, loud log; unknown kid still refreshes/fails. Go: jwx already keeps last good set; added ErrSink logging + test. Rust mutex-held-across-fetch N

### DB-09 — Migrations run in one boot-time transaction per replica under a 30 s statement_timeout with no lock_timeout; plain CREATE INDEX / ALTER TABLE on live tables
- Severity: P2 | Status: Potential | Platform: backend | Component: all Python/Rust/Go migration runners
- Location: `services/auth-svc/app/db.py:105-177`; `rust-services/crates/bliss-db/src/migrate.rs:97-140`; `services/auth-svc/app/config.py:349` (statement_timeout=30000); `services/messaging-svc/internal/store/store.go` (Migrate)
- Explanation: Every pending file is executed in a single transaction while holding a transaction-scoped advisory lock; there are 275 non-CONCURRENTLY `CREATE [UNIQUE] INDEX` statements (CONCURRENTLY is impossible inside the transaction) and many `ALTER TABLE` statements (each takes ACCESS EXCLUSIVE). The runner pool sets `statement_timeout=30s` (Python and Rust `bliss-db` config.rs:72) but no `lock_timeout`/`idle_in_transaction_session_timeout`. Consequences: (1) an `ALTER TABLE outbox …` / `CREATE INDEX … ON outbox` (e.g. auth 0040, task 021, sticky 006, integrations 0023, billing 0013, messaging 0050 — all pending) queues behind any in-flight query on the table and, once queued, blocks every later query on that table (lock queue) for the whole of the transaction; (2) any statement/backfill exceeding 30 s on a large table (e.g. a future index on `activity_events`, `messages`, `channel_messages`) rolls back the entire run and crash-loops all replicas, because every replica retries the same migration. Large-table risk is static only — current table sizes were not measured (the 2026-11-25 dumps suggest authdb is ~3 MB, so today's practical risk is low).
- Root cause: "migrate at boot" model with no expand/contract tooling or lock budget.
- Impact: Potential deploy-time stalls/outages as data grows; latent today.
- Verification: `grep -ci "concurrently" services/*/migrations/*.sql` (only comments); runner code above.
- Remediation: Set `SET LOCAL lock_timeout='5s'` in the runner, run heavy index builds as out-of-band CONCURRENTLY steps, and add a pre-deploy table-size check.
- Prerequisites: none
- Complexity: M
- Evidence: ```connect_args = {"server_settings": {"statement_timeout": "30000"}}   (no lock_timeout)```
- **Remediation status:** RESOLVED-SRC — All Python runners now take a pg advisory lock, set lock_timeout (MIGRATION_LOCK_TIMEOUT_MS, default 15 s) and run one transaction per migration file, so a failure rolls back only that file. RISK: DDL behind a long query can fail boot; tune the env. || W9: W9 added the Go messaging runner (per-file txn, advisory lock, lock_timeout).

### GO-03 — ws-gateway connection caps disabled (=0) on a single, uncapped instance
- Severity: P2 | Status: Confirmed (config) / Potential (exploitation) | Platform: backend/infra | Component: ws-gateway hub
- Location: `.env.prod:238-239` (names `WS_MAX_CONNECTIONS`, `WS_MAX_CONNS_PER_USER`, both value `0`), `services/ws-gateway/internal/hub/hub.go` (`Hub.Add`: `if maxTotal > 0 && ...`), `docker-compose.prod.yml:1310-1325`
- Explanation: Both node-wide and per-user caps are 0, which `Hub.Add` treats as unlimited. The container has no memory limit (only a 48 MB memory.low reservation) and is the only gateway. Any authenticated user (a free signup if registration is open) can open sockets in a loop. The code comments measure about 64 KiB per socket and 3 goroutines per connection. The comment block in the compose file still describes the cap as protecting against OOM and says the cap was removed on 2026-12-05. There is also no per-IP connect rate limit in the gateway itself (only `hello` budget per user once connected).
- Root cause: Capacity limits removed (owner decision per project notes) without a replacement guard.
- Impact: One user can exhaust VM RAM and the OOM killer picks a victim on the production host that also runs Postgres/Kafka; this VM has had hypervisor shutdowns under load. Static risk only; no load test run.
- Verification: `grep '^WS_MAX' .env.prod` shows both 0; `hub.go` Add; `docker inspect` env names for ws-gateway list `WS_MAX_CONNECTIONS` and `WS_MAX_CONNS_PER_USER`.
- Remediation: Restore a per-user cap (e.g. 10-20) at minimum, and a node cap derived from free RAM; or enforce a per-IP connect limit in Caddy. Keep the per-user cap even if the node cap stays unlimited.
- Prerequisites: none
- Complexity: S
- Evidence: ```WS_MAX_CONNECTIONS=0
WS_MAX_CONNS_PER_USER=0
if maxPerUser > 0 && len(conns) >= maxPerUser {```
- **Remediation status:** MITIGATED — Safe defaults in code (total 20000, per-user 20; 0 = unlimited only if explicitly set) with tests. Prod .env.prod sets explicit 0 so behaviour is unchanged until infra owner edits it (handoff).

### OPS-09 — Stateful containers have no log rotation; logs are never shipped; app logs rotate at 30 MB per container
- Severity: P2 | Status: Confirmed | Platform: infra | Component: docker logging
- Location: `docker-compose.prod.yml:122-148` (comment explains postgres/redis/kafka/livekit/coturn are intentionally excluded), absent `/etc/docker/daemon.json`
- Explanation: Live `docker inspect` shows `LogConfig {json-file, {}}` (no max-size) for postgres, redis, kafka, livekit, coturn and clamav; app services/caddy have `max-size=10m, max-file=3`. There is no daemon-wide `log-opts`. Kafka's json log is already 14 MB after 3 days. The repo's own 2026-11-04 incident was 4.6 GB of logs on a 97 % disk. In the other direction, every app container keeps at most 30 MB, there is no Loki/promtail (nothing running, see OPS-02), so post-incident forensics lose most history within hours on busy services.
- Root cause: Avoided recreating the stateful tier for a log setting.
- Impact: Slow unbounded growth of postgres/kafka logs; no central retention/audit trail.
- Verification: `docker inspect -f '{{json .HostConfig.LogConfig}}' task-board-prod-kafka-1` -> `{"Type":"json-file","Config":{}}`; `cat /etc/docker/daemon.json` -> not found.
- Remediation: Set `log-driver/log-opts` in `/etc/docker/daemon.json` (applies on next recreate) and ship logs (journald or Loki) with a retention policy.
- Prerequisites: Docker daemon restart window (live-restore decision)
- Complexity: S
- Evidence: ```task-board-prod-kafka-1: json-file {} ... task-board-prod-auth-svc-1: json-file {"max-file":"3","max-size":"10m"}```
- **Remediation status:** PARTIAL — json-file rotation added to postgres/redis/coturn (recreated anyway). kafka/livekit/clamav untouched (recreate cost); daemon.json log-opts is a host step (snippet in runbook); log shipping only via the observability profile (loki).

### OPS-12 — Memory/CPU/pids are unlimited for every service except doc-converter; no swap; test and load-test workloads share the prod Docker daemon
- Severity: P2 | Status: Confirmed (facts); failure Potential | Platform: infra | Component: resource management
- Location: `docker-compose.prod.yml:171-172`; host `free -h` (Swap 0B), `docker ps -a`
- Explanation: Container memory shows `HostConfig.Memory=0` and no ulimits/pids limit on all inspected prod containers. FD limits are fine (ws-gateway/kafka/caddy soft 524287-524288, redis 10032, postgres soft 1024/hard 524288, `fs.file-max` effectively unlimited; ws-gateway currently has 135 fds). RAM 29 GiB total, ~21 GiB "available" mostly page cache, no swap, hypervisor balloon in use. `oom_score_adj` and `memory.low` reservations are in source only (not applied). The same Docker daemon hosts `test-pg`, `bliss-itest-kafka/redis/pg` (still running), and exited `ws-load-test-*` containers; 783 local volumes (40.5 GB, 89 % reclaimable) and 23.4 GB of build cache accumulate. Root disk is 70 % used (200 G of 290 G, 90 G free), so disk is not currently critical.
- Impact: One runaway service/build/test kills a random process (OOM killer) on a no-swap host; ws-gateway FD exhaustion is not bounded by anything but the VM.
- Verification: `docker inspect -f '{{.HostConfig.Memory}} {{json .HostConfig.Ulimits}}' task-board-prod-*`; `/proc/<pid>/limits`; `docker system df`.
- Remediation: Keep a global safety net: apply the already-written `oom_score_adj`/reservations via the deploy; give build/test workloads a separate Docker context or cgroup slice with a memory cap; prune unused volumes/build cache on a schedule (carefully; check creation time first); add a swap file or zram.
- Prerequisites: owner decision (limits were removed deliberately 2026-11-26)
- Complexity: M
- Evidence: ```task-board-prod-postgres-1: mem=0 ulimits=null pids=<nil>
Mem: 29Gi total, Swap: 0B```
- **Remediation status:** NEEDS-DECISION — Owner removed limits on purpose and CI forbids them in the deploy set, so none added. Opt-in docker-compose.pids-limit.yml (APP_PIDS_LIMIT, pids only) is not layered by deploy tooling. Recommend leaving off; cap pids only after measuring.

### PY-06 — Ledger debit calls auth-svc over HTTP (consuming an exemption) inside the open DB transaction
- Severity: P2 | Status: Probable | Platform: backend | Component: billing-svc ledger / exemptions (dormant, see PY-02)
- Location: `services/billing-svc/app/ledger.py:326-351` (`debit_credits`), `app/exemptions.py:26-61`, `app/renewal.py:213, 294-307`
- Explanation: `debit_credits` takes `pg_advisory_xact_lock`, then calls `exemptions.check(..., consume=True)` (HTTP POST, 2s timeout) before `_apply_delta`. The caller (`run_renewal_for_membership`) already holds `FOR UPDATE` on the membership row. The exemption "usage counter is consumed atomically by auth-svc" at call time, but the ledger write commits later; if the local transaction rolls back (insufficient funds path, DB error, crash) the exemption slot stays consumed with no compensation. Failure policy is fail-open ("not exempt, charge") which is documented.
- Root cause: non-transactional side effect (counter consume) inside a DB transaction.
- Impact: exemption allowance can be burned without a corresponding free ledger entry; DB row/advisory locks and a pooled connection are held across a network call (pool is 5+5).
- Verification: reading; the idempotency retry returns the existing entry before the check (`ledger.py:333-338`), which limits but does not remove the window.
- Remediation: do the check/consume after commit with an idempotent consume keyed by the ledger idempotency key, or two-phase (reserve then confirm).
- Prerequisites: none.
- Complexity: M
- Evidence: ```exemption = await exemptions.check(workspace_id=org_id, ..., consume=True)``` inside `debit_credits` before `_apply_delta`.
- **Remediation status:** RESOLVED-SRC — ledger.debit_credits no longer calls auth-svc inside the DB transaction: exemption is peeked, applied, and consumed after commit (at-most-once). Tests rewritten for the new exemption= contract.

### PY-08 — Schedule materialisation holds a `FOR UPDATE` row lock and a DB connection across HTTP calls to messaging-svc
- Severity: P2 | Status: Probable | Platform: backend | Component: task-svc schedule_worker (live)
- Location: `services/task-svc/app/schedule_worker.py:259-285` (claim), `:354` (`_resolve_targets` -> `_resolve_channel_members` httpx, 5s read/2s connect each), `:423` (`sync_assignees_to_project_channel` HTTP) all inside the same `async with session()` transaction
- Explanation: The claimed schedule row is locked `FOR UPDATE OF s SKIP LOCKED` and the transaction stays open while it calls messaging-svc once per channel (up to 20 channels per schedule, `MAX_CHANNELS_PER_TASK`) plus a project-channel sync. Per poll up to 50 schedules (`BATCH_SIZE`) are processed serially. A slow messaging-svc keeps connections (pool 5+5, shared with API traffic) and row locks for many seconds; failures park the schedule but only after the timeout.
- Root cause: external I/O inside a DB transaction.
- Impact: pool exhaustion / API latency in task-svc when messaging-svc degrades (static risk, no measurement).
- Verification: read lines above; `_claim_due_schedule` opens `session()` at :253 and calls `_materialize(db,row)` before any commit.
- Remediation: resolve recipients before taking the lock (claim -> commit lease -> resolve -> short insert transaction), mirroring integrations-svc's refresh worker.
- Prerequisites: none.
- Complexity: M
- Evidence: ```assignee_ids, channel_ids, channel_origin = await _resolve_targets(row)``` (inside the transaction that holds the schedule row lock)
- **Remediation status:** RESOLVED-SRC — Schedule materialisation now claims+leases the row (next_run_at pushed 300 s) and commits, calls messaging-svc with no session open, then re-locks, checks the lease and persists in a short transaction. Failure releases the lease and parks. Unit tests with fake sessions added (not run).

### RS-03 — `make prod-deploy` compiles Rust (librdkafka + vendored OpenSSL, 6 images) on the production host and drains replicas
- Severity: P2 | Status: Confirmed | Platform: infra | Component: Makefile, rust-services/*/Dockerfile
- Location: `Makefile:459-460,481-482`; `rust-services/sticky-svc/Dockerfile` (`ARG CARGO_BUILD_JOBS=3`, `cargo build --release --locked`), `doc-converter/Dockerfile` (`CARGO_BUILD_JOBS=6`)
- Explanation: Rust images are built by `docker compose ... build` on the deploy host (`RUST_DEFAULT_SERVICES := doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`). Each build compiles the full dependency tree (rdkafka `cmake-build`+`ssl-vendored`, sqlx, lettre, reqwest). `RUST_DRAIN_SERVICES ?= auth-svc task-svc telemetry-svc integrations-svc sticky-svc notification-svc` makes the rollout STOP all running replicas of those services before starting the other implementation (documented as "a short per-service outage").
- Root cause: no registry/build host; the Rust path only exists when `REGISTRY`/`PRELOADED` are unset (`Makefile:482`).
- Impact: build load on the prod VM (project memory records the hypervisor powering the VM off twice after parallel Rust work); a build failure mid-rollout hits the per-service fallback path; telemetry/integrations/sticky each take a full outage during deploy. Static risk (not measured).
- Verification: read Makefile 422-482 and the Dockerfiles; `grep -n 'cargo build' rust-services/*/Dockerfile`.
- Remediation: build images off-host, push by digest, deploy with `PRELOADED`/registry flow; make the Rust services part of that flow (see RS-04).
- Prerequisites: build host / registry
- Complexity: L
- Evidence: ```DEPLOY_RUST_SERVICES := $(if $(or $(REGISTRY),$(PRELOADED)),,$(filter-out none,$(RUST_SERVICES)))```
- **Remediation status:** MITIGATED — Build-mode deploy now runs a resource guard (RAM, memory PSI, load, disk) before compiling on the production VM; override is explicit. Registry/build-host deploys remain the real fix (owner decision).

### RS-05 — 66 GB Cargo debug build cache lives on the production disk
- Severity: P2 | Status: Confirmed | Platform: infra | Component: rust-services/target
- Location: `rust-services/target` (git-ignored via `rust-services/.gitignore:2 /target/`; not tracked)
- Explanation: `du -sh target` = 67G (`target/debug` 66G, `target/release` 244M), modified as recently as 2026-12-05 05:55. `/` is 290G with 201G used / 90G free (70%). The 2026-11-20 Kafka outage was caused by this disk filling (project memory).
- Root cause: compiling/testing the workspace directly on the prod VM with a persistent target dir.
- Impact: 33% of used space is regenerable build output; a further full build/test run can add tens of GB and recreate the disk-full condition that killed Kafka. Not a repo-state problem (untracked, ignored; `git status` clean).
- Verification: `du -sh rust-services/target/*`, `df -h /home`, `git check-ignore -v target`.
- Remediation: delete `target/debug` (read-only audit: not done), build on a separate host, or set `CARGO_TARGET_DIR` on a dedicated volume with a quota.
- Prerequisites: none
- Complexity: S
- Evidence: ```66G target/debug ; /dev/sda1 290G 201G 90G 70% /```
- **Remediation status:** PREPARED — scripts/ops/clean-cargo-target.sh reports sizes (dry-run default) and removes only rust-services/target/debug with --apply; refuses while cargo runs. Nothing deleted.

### TEST-13 — Performance gate (`loadtest/ci-gate.sh`) is wired to a workflow and a README that do not exist; no performance results are gated or stored
- Severity: P2 | Status: Confirmed | Platform: ci/infra | Component: loadtest/
- Location: `loadtest/ci-gate.sh:2-7,26-28,80-92`; `loadtest/results_prodlimits/` (empty); `ls loadtest/README*` (absent)
- Explanation: Script header says "Nightly k6 capacity gate ... see .github/workflows/loadtest-gate.yml" and anchors thresholds to `loadtest/README.md`; neither exists (workflows: build-msix, ci, codeql, deploy-prod, deploy-site, infra-policy, release*, rust-services, security-extra). Nothing in Makefile/Jenkinsfile/ci.yml references `ci-gate.sh`, `step.sh`, or k6. Only committed outputs are pprof/heap/goroutine profiles (`loadtest/pprof_profiles/`), no k6 summaries. The script runs `grafana/k6:latest` with `sudo -n docker run --network host` and ends k6 with `|| true` (the python thresholds are the real gate). Load scripts target `127.0.0.1` published ports and "are safe to run by hand on a box that also runs prod" per their own guard (aborts only if a `-prod-` container is unhealthy or load is high) — i.e. on this host they would compete with production. WS load test environment `docker-compose.ws-load.yml` exists; `ws-load-test-*` containers are exited on this host. Also `loadtest/provision.sh:27` and `mint-tokens.sh:15` carry a hard-coded default test password and tracked `users*.json` hold 26-char test emails (no tokens); accounts created by `provision.sh` would be weak if ever run against a real stack.
- Impact: no performance regression detection; any past capacity numbers in docs are unverifiable from the repo.
- Verification: `ls ../.github/workflows | grep -i load`; `grep -rn ci-gate ../.github Makefile Jenkinsfile`.
- Remediation: create the workflow against a dedicated runner (not prod), commit the baseline README/summary, pin the k6 image digest.
- Prerequisites: non-prod load host
- Complexity: M
- Evidence: ```# .github/workflows/loadtest-gate.yml``` (file absent)
- **Remediation status:** PARTIAL — ci-gate.sh no longer cites a missing workflow/README, pins k6 (K6_IMAGE), fails on k6 errors other than threshold breach; provision/mint refuse the default password off loopback. Still no workflow, dedicated runner or baseline.

### ARCH-13 — ws-gateway is a stateful singleton; scaling it by `--scale` silently splits Kafka partitions and loses events
- Severity: P3 | Status: Potential | Platform: infra/backend | Component: ws-gateway, docker-compose.prod.yml:1267-1310
- Location: `docker-compose.prod.yml:1275-1281` (`WS_BROADCAST_GROUP_ID: ${WS_BROADCAST_GROUP_ID:-ws-gateway-prod}`, no deploy.replicas); `services/ws-gateway/cmd/ws-gateway/main.go:176-226`; delivery-svc (routed mode) behind `profiles: [routed]` and not running.
- Explanation: Broadcast mode requires one Kafka group per pod (each pod must see the full stream). The compose pins a constant group id for restart-stability; if an operator runs `docker compose up --scale ws-gateway=2` both replicas share one group, Kafka splits partitions, and each pod drops events for users connected to the other with no error. Code only checks "empty group id". Also a gateway restart (every deploy) disconnects all sockets; there is no draining/rolling path.
- Impact: not an active defect; a trap + hard ceiling on connections of one process (WS_MAX_CONNECTIONS was removed 2026-12-05 => unlimited).
- Verification: compose comment says it is a singleton; env WS_BROADCAST_GROUP_ID visible in running container env names.
- Remediation: either enable routed mode (delivery-svc shared group, already implemented) or enforce one-instance with a Redis lease at startup that exits on duplicate group id.
- Prerequisites: none.
- Complexity: M
- Evidence: ```# No `deploy:` block: no `replicas:` — one gateway.```
- **Remediation status:** NEEDS-DECISION — Singleton documented; startup watcher (Redis lease) logs a warning if a second broadcast-mode ws-gateway shares the Kafka group. Real fix (per-replica group ids or sharded fanout) is an architecture decision.

### ARCH-14 — Redis has no maxmemory; docs/code comments still describe 2 GiB noeviction
- Severity: P3 | Status: Potential (+ documentation drift Confirmed) | Platform: infra | Component: redis
- Location: `docker-compose.prod.yml:627-650` (command: appendonly yes, requirepass only; maxmemory removal noted at :701); `docs/architecture/REDIS_AND_SCALABILITY.md:22,155` and `services/ws-gateway/internal/store/outbox.go:14-21` still cite "2 GiB maxmemory + noeviction".
- Explanation: Per-user replay ZSET (<=100 entries ~605 B, 24 h inactivity TTL refreshed on every append) plus presence/rate-limit/authz/captcha keys now share an unbounded Redis on a 28 GB, no-swap VM that also hosts Postgres/Kafka. Redis currently uses ~15 MiB (docker stats), so risk is capacity-planning only; oom_score_adj -300 makes the kernel kill other services first.
- Remediation: set maxmemory with noeviction (as designed) or an alert on used_memory; fix docs.
- Prerequisites: none.
- Complexity: S
- Evidence: ```command: redis-server --appendonly yes --requirepass ...``` (no --maxmemory)
- **Remediation status:** NEEDS-DECISION — Redis cap removal is the owner's 2026-12-05 choice and CI forbids --maxmemory in the deploy set; nothing added. Runtime option documented (CONFIG SET maxmemory). Doc/comment drift handed off (REDIS_AND_SCALABILITY.md, outbox.go).

### DB-15 — Go services have no statement/idle-in-transaction timeouts; Postgres runs near-stock tuning
- Severity: P3 | Status: Confirmed | Platform: infra/backend | Component: messaging-svc, notification-svc, postgres
- Location: `services/messaging-svc/internal/store/store.go:73-90`, `services/notification-svc/internal/db/db.go:42`, `docker-compose.prod.yml:523-572`
- Explanation: Python (`statement_timeout=30000`) and Rust (30 s default) set a server-side statement timeout; messaging-svc/notification-svc (pgx) set none, and the server sets none (no `statement_timeout`, `idle_in_transaction_session_timeout`, `log_min_duration_statement`, `pg_stat_statements`, autovacuum or checkpoint tuning in the `-c` list). A stuck transaction in a Go pod can hold row locks/vacuum horizon indefinitely. Connection budget (computed): Python 6 services × 2 replicas × (5+5) = 120; auth admin read engines 2 × (2+2) × 2 = 16; messaging 2 × 10 (+5 if replica URL) = 20–30; notification 2 × 10 = 20; Rust telemetry/integrations/sticky/email-worker use the same defaults (counted above/≈10 each) ⇒ roughly 200–220 backends worst case vs `max_connections=1000` (compose:553) — no exhaustion risk; the 1000 figure is ~5x demand (and costs per-backend memory), and comments at compose:73 ("128 of max_connections=200"), :545-549, :554 ("6144M limit") are stale (limits were removed; box has 29 GB RAM, 32 cores, no swap).
- Remediation: set `idle_in_transaction_session_timeout` (server) and pgx `RuntimeParams{"statement_timeout":…}`; enable `pg_stat_statements` and slow-query logging; refresh comments.
- Prerequisites: none
- Complexity: S
- Evidence: ```poolCfg.MaxConns = 10  (no statement_timeout in pgxpool config)  /  - max_connections=1000```
- **Remediation status:** RESOLVED-SRC — statement_timeout (30s) and idle_in_transaction_session_timeout (60s) set as pgx startup params in messaging-svc and notification-svc, env-overridable; SET LOCAL exemptions for migrations and org purge.

### DB-18 — Duplicate / redundant indexes (messaging-svc call tables)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc
- Location: `services/messaging-svc/migrations/0015_calls.sql:120-121` (`idx_call_participants_user (user_id, call_id)`) duplicated by `0029_call_transcript.sql:123-124` (`idx_call_participants_user_call (user_id, call_id)`)
- Explanation: Byte-identical key definitions under two names → double write amplification on `call_participants`. (My scan of all migration dirs for same-table duplicate/prefix-redundant indexes found only this; `idx_call_screenshares_call` was already dropped by 0037.)
- Remediation: `DROP INDEX idx_call_participants_user_call;` in a new migration.
- Prerequisites: none
- Complexity: S
- Evidence: ```CREATE INDEX IF NOT EXISTS idx_call_participants_user_call ON call_participants (user_id, call_id);```
- **Remediation status:** RESOLVED-SRC — Migration 0052 drops the duplicate call_participants index idempotently with lock_timeout (runner is single-tx, so no CONCURRENTLY); static test added.

### FE-05 — ApiClient.req ignores caller AbortSignals: no cancellation on unmount or navigation
- Severity: P3 | Status: Confirmed | Platform: web | Component: shared/api/core.ts
- Location: `packages/shared/src/api/core.ts:318-326` (symbol: `CoreTransport.req`); the only caller-signal users are `uploadAttachment` (client.ts:1684-1764) and `staticMap` (client.ts:~1852-1895)
- Explanation: `fetch(url, { ...init, headers, credentials, signal: controller.signal })` overwrites any `init.signal`. `req()` has no signal parameter at all, and the grep shows only `useStaticMap` forwards TanStack Query's `signal`.
- Root cause: Cancellation is not part of the transport contract.
- Impact: Unmounting a view or changing the query key does not abort in-flight GETs, so slow requests keep running and the replies are discarded. This is wasted load, not a correctness bug (React Query ignores stale results). I have no measurements.
- Verification: Read core.ts:318-326; `grep -rn "{ signal }" packages/app/src` returns one hit.
- Remediation: Accept `init.signal`, link it to the internal controller (`signal.addEventListener('abort', ...)`), and pass `({signal})` from `queryFn`s on heavy lists.
- Prerequisites: none
- Complexity: S-M
- Evidence: ```res = await fetch(`${base}${path}`, { ...init, headers, credentials: "include", signal: controller.signal });```
- **Remediation status:** RESOLVED-SRC — CoreTransport.req links caller init.signal to its timeout controller (caller abort rethrown as AbortError, not 408; pre-aborted short-circuits; listener cleaned up). conversations/channels/directory/unreadCounts/channelMessages accept {signal}; ChatsList, DMView, MembersList, AppShell, ChannelsList, ChannelView pass it. ~120 other queryFns can adopt incrementally. Untested.

### FE-06 — Admin Panel (about 5.4K LOC) is statically imported into the public entry bundle; AdminApi signs out on any 403
- Severity: P3 | Status: Confirmed | Platform: web | Component: App.tsx, features/admin
- Location: `packages/app/src/App.tsx:66-67` (eager `AdminLogin`, `AdminDashboard` imports); `packages/app/src/features/admin/api.ts:106-109,155-158`
- Explanation: Every other authed route is `lazyRoute`, but the operator admin surface is imported eagerly, so every anonymous visitor downloads it. Separately, `AdminApi.request` treats both 401 and 403 as "session expired" and calls `onUnauthorized()`, so a legitimate permission denial on one admin endpoint logs the operator out.
- Root cause: The "eager for signed-out" rule was applied to /admin/* with no code-split.
- Impact: Larger first-load JS for all users (about 5.4K LOC of admin UI; the bytes were not measured on a current build). It also advertises the admin client surface. The 403 behaviour is a UX bug only.
- Verification: Read App.tsx:49-67 and api.ts. The stale repo-local `apps/web/dist` (2026-11-25, git-ignored, root-owned) has a single `index-*.js` of 809,146 bytes raw (228,417 gzip) plus 5 modulepreloads. I did not confirm this is what prod serves.
- Remediation: Use `lazyRoute()` for AdminLogin and AdminDashboard. Treat only 401 as session expiry; show an error on 403.
- Prerequisites: none
- Complexity: S
- Evidence: ```import { AdminLogin } from "./routes/AdminLogin";\nimport { AdminDashboard } from "./routes/AdminDashboard";```
- **Remediation status:** RESOLVED-SRC — AdminLogin/AdminDashboard now lazyRoute (route tree already in Suspense+RouteErrorBoundary); AdminApi signs out only on 401, 403 surfaces as an AdminApiError (request and download). Bundle-size effect not measured. Untested.

### FE-09 — Message lists are neither virtualized nor memoized
- Severity: P3 | Status: Potential (static; no measurements) | Platform: web | Component: features/ChatThread.tsx, lib/useOlderMessages
- Location: `packages/app/src/features/ChatThread.tsx:532` (`groupMessages(messages).map(...)`); zero `React.memo` and no windowing library anywhere (`grep -rn "react-window|virtuoso"` returns only test setup)
- Explanation: Every loaded message renders as a full DOM subtree. "Load older" pagination appends more and nothing trims them. 254 useMemo/useCallback exist, but there is no `memo()` on row components. Largest files: CallRoom.tsx 1606 LOC, queryBridge.tsx 1176, ChatThread.tsx 936, DMView.tsx 884.
- Impact: Likely slow scrolling and typing in very long threads. Not measured.
- Verification: grep results above.
- Remediation: Window the message list (or cap the loaded window), memoize the row component.
- Prerequisites: none
- Complexity: M
- Evidence: ```groupMessages(messages).map(({ msg: m, day, grouped }) => {```
- **Remediation status:** NEEDS-DECISION — No virtualization library is a dependency. Row is a ~250-line inline closure in ChatThread (many handler props), so a memo extraction is not safe to do blind. Options: add @tanstack/react-virtual, cap loaded window, or extract MessageRow + stabilise callbacks. Recommended: measure first, then window.

### GO-05 — notification-svc HTTP server has only ReadHeaderTimeout
- Severity: P3 | Status: Confirmed | Platform: backend | Component: notification-svc
- Location: `services/notification-svc/cmd/server/main.go` (`httpServer := &http.Server{... ReadHeaderTimeout: 10 * time.Second}`)
- Explanation: No ReadTimeout, WriteTimeout or IdleTimeout. messaging-svc, ws-gateway and region-bridge set all four; sticky-relay also only has ReadHeaderTimeout (not deployed).
- Root cause: Omission.
- Impact: Slow-body and idle keep-alive connections can pile up on the service (Caddy fronts it but does not buffer request bodies by default). Handlers use MaxBytesReader so memory per request is bounded; the exposure is connection/goroutine count.
- Verification: read the struct literal; compare with `messaging-svc/cmd/server/main.go:523-538`.
- Remediation: Add ReadTimeout 30s, WriteTimeout 30s, IdleTimeout 60s as in messaging-svc.
- Prerequisites: none
- Complexity: S
- Evidence: ```httpServer := &http.Server{ Addr: ..., Handler: handler, ReadHeaderTimeout: 10 * time.Second, }```
- **Remediation status:** RESOLVED-SRC — notification-svc server built via newHTTPServer with Read/Write/Idle/ReadHeader timeouts; test added.

### GO-08 — Unbounded list queries on channel endpoints (ListChannels, ChannelMemberIDs) against a 10-connection pool
- Severity: P3 | Status: Potential | Platform: backend | Component: messaging-svc store
- Location: `services/messaging-svc/internal/store/channels_read.go:104-200` (`ListChannels`), `services/messaging-svc/internal/store/channels_membership.go:335-366` (`ChannelMemberIDs` -> `channelMemberIDsAll`), `services/messaging-svc/internal/store/store.go:83` (`poolCfg.MaxConns = 10`)
- Explanation: `GET /api/v1/channels` has no LIMIT (a paged variant `/channels/mine` exists) and runs a correlated unread count (`SELECT count(*) FROM channel_messages ... seq > last_read_seq`) plus a LATERAL last-message lookup per channel. `GET /channels/{id}/members` returns every member ID by design. Pool size is a hard-coded literal 10 per replica (not env-configurable); code comments record a previous incident of ~260 goroutines waiting on pgxpool.Acquire.
- Root cause: Legacy un-paged endpoints retained; fixed small pool.
- Impact: Heavy users or very large channels hold pooled connections longer and can starve the pool, delaying all requests on that replica. Not measured.
- Verification: read the SQL (no LIMIT, `WHERE c.org_id = $1`), `MaxConns = 10` literal.
- Remediation: Deprecate `/channels` in favour of `/channels/mine`, bound the unread count (cap at e.g. 100, `LIMIT` subquery), page the member list, make pool size an env setting.
- Prerequisites: client migration for pagination
- Complexity: M
- Evidence: ```poolCfg.MaxConns = 10
... WHERE c.org_id = $1
ORDER BY c.last_msg_at DESC NULLS LAST, c.created_at DESC`   // no LIMIT```
- **Remediation status:** RESOLVED-SRC — ListChannels/ChannelMemberIDs take optional limit/offset with finite default and X-Next-Offset header; response body shape unchanged. DB and handler tests added, UNTESTED.

### GO-09 — notification-svc consumer shuts the whole service down on any non-poison batch error
- Severity: P3 | Status: Confirmed (behaviour) | Platform: backend | Component: notification-svc consumer
- Location: `services/notification-svc/internal/consumer/consumer.go:229-255` (`runBatch`), `:89-135`
- Explanation: Transient errors (begin tx failed, commit failed, DB blip) call `c.stop()`, which is main's `signal.NotifyContext` cancel, so the whole process (HTTP API, outbox publisher, push dispatcher) exits and relies on the container restart policy for redelivery. Both replicas share the same DB, so a DB blip restarts both at once. A genuinely persistent non-permanent error becomes a crash loop that also takes down the notifications HTTP API.
- Root cause: Fail-fast design instead of in-process retry with backoff (messaging-svc's consumers retry in-process with 1-30 s backoff).
- Impact: Short notification API outages during DB incidents; log/metric noise; no data loss (offset uncommitted).
- Verification: read `runBatch`.
- Remediation: Retry the batch in-process with backoff; reserve `stop()` for unrecoverable states.
- Prerequisites: none
- Complexity: M
- Evidence: ```poison, err := c.projectBatch(ctx, batch)
if err != nil { c.stop(); return }```
- **Remediation status:** RESOLVED-SRC — Consumer retries transient batch errors in place with capped backoff (preserves kafka-go reader position) instead of exiting; poison handling unchanged. Tests added.

### PY-13 — Integrations OAuth callback keeps a DB transaction open across IdP token exchange and userinfo calls (Python path not live)
- Severity: P3 | Status: Probable | Platform: backend | Component: integrations-svc routes/oauth.py
- Location: `services/integrations-svc/app/routes/oauth.py:90-156` (state row read/deleted under `session()`; `exchange_code` + `fetch_identity` at :149-150, each `retry_async(attempts=3)` with 10s timeout)
- Explanation: the pooled connection (pool 5+5) and the open transaction (state DELETE uncommitted) span up to ~60s of outbound HTTP on a public (unauthenticated, state-gated) endpoint. The refresh worker in the same service explicitly avoids this pattern (its Phase A/B/C split), so the callback is inconsistent with the service's own design.
- Impact: connection starvation if several users connect during an IdP slowdown. Remediation: consume state and commit, then exchange, then a second short transaction (as in refresh_worker). Prerequisites none. Complexity: S.
- Verification: reading. Evidence: ```tokens = await oauth.exchange_code(cfg, code, verifier or "", redirect_uri)``` inside `async with session() as db:`.
- **Remediation status:** RESOLVED-SRC — OAuth callback consumes the state and commits before the token exchange/userinfo calls, then persists the connection in a second short session; no session held across IdP HTTP. Unit test with fake sessions added (not run).

### PY-23 — telemetry rollup filters events with a non-sargable expression (Python path not live)
- Severity: P3 | Status: Potential | Platform: backend | Component: telemetry-svc jobs/rollup.py
- Location: `services/telemetry-svc/app/jobs/rollup.py:129-139` (`WHERE (occurred_at AT TIME ZONE '{_TZ}')::date = :day`)
- Explanation: wrapping the column defeats any btree on `occurred_at`; the nightly job scans `activity_events` (90-day retention). `_TZ` is service config (not request input), so no injection. Remediation: compare `occurred_at >= :day_start AND < :day_end` computed as in `_SESSION_ROLLUP`. Complexity: S. Prerequisites none. No performance numbers claimed.
- Verification: reading; also whether the Rust rollup (live) shares this is not checked.
- Evidence: ```WHERE (occurred_at AT TIME ZONE '{_TZ}')::date = :day```
- **Remediation status:** RESOLVED-SRC — Rollup day filter is a half-open range on the bare occurred_at column (sargable) with DST-correct end bound; SQL-shape test added. Python path only.

### RS-09 — 250 ms Redis budgets plus a single shared connection that is dropped on any timeout turn VM stalls into 503s / fail-open
- Severity: P3 | Status: Confirmed (code) / observed in logs | Platform: backend | Component: crates/bliss-redis, bliss-auth, telemetry-svc ratelimit
- Location: `rust-services/crates/bliss-redis/src/lib.rs:63-64` (default connect/response 250 ms), `:147-170` (`connection()` holds `self.conn.lock().await` across the connect attempt), `:172-190` (`run`: any error/timeout → `forget()`); `sticky-svc/src/config.rs:122-123`
- Explanation: one `MultiplexedConnection` behind a tokio Mutex. While reconnecting, the lock is held for up to the 250 ms connect timeout, so concurrent callers serialize behind failed connects during an outage (latency ≈ N × 250 ms). Any command that exceeds 250 ms drops the shared connection for everyone. The authz guard and rate limiter use this client.
- Impact (observed, last 72 h, per replica): telemetry-svc-1 logged 37× "telemetry rate limit store unavailable; failing open" and 3× `authentication rejected ... 503 redis_unreachable`; sticky-svc-1 4× `redis_unreachable` 503. So a Redis hiccup on this VM currently produces user-visible 503s on authenticated requests (auth fails closed) and disables rate limiting (fails open). Rates are low.
- Verification: read lib.rs 40-190; `docker logs --since 72h task-board-prod-telemetry-svc-1 | grep -c 'failing open'`.
- Remediation: raise response timeout to ≥1 s for authz/revocation lookups (or tolerate with a short stale cache), do not hold the mutex across connect (use a `OnceCell`/`ArcSwap` + single-flight reconnect), only reset the connection on I/O errors not on slow replies.
- Prerequisites: none
- Complexity: M
- Evidence: ```connect_timeout: Duration::from_millis(250), response_timeout: Duration::from_millis(250),```
- **Remediation status:** MITIGATED — bliss-redis: defaults 250->1000 ms (REDIS_CONNECT_TIMEOUT_MS/REDIS_RESPONSE_TIMEOUT_MS), shared connection kept on a slow reply/server error (dropped on broken socket or 3 timeouts in a row), 250 ms fail-fast cooldown after a failed connect. sticky/integrations/task rate limiters use guard(). ConnectionManager not used (not in use before, no new crates).

### RS-10 — Graceful shutdown has no deadline; compose gives the Rust services the default 10 s stop window
- Severity: P3 | Status: Potential | Platform: backend/infra | Component: sticky-svc, telemetry-svc, integrations-svc (axum `with_graceful_shutdown`)
- Location: `rust-services/sticky-svc/src/main.rs:157-175`; `docker-compose.prod.yml` (only one `stop_grace_period: 20s`, line 1401); `docker inspect` StopTimeout nil for the Rust containers
- Explanation: `axum::serve(...).with_graceful_shutdown(shutdown_signal())` waits for every open connection with no timeout; after it returns the code awaits consumer then outbox then `db.close()`. Docker SIGKILLs at 10 s. doc-converter, by contrast, bounds drain to 8 s (`server.rs` `DRAIN`).
- Impact: a long in-flight request or keep-alive client turns every deploy into a SIGKILL: consumer group not left cleanly (rebalance waits up to `session.timeout.ms`=10 s), outbox lease must expire before another replica drains. Duplicates are tolerated (at-least-once + leases) so no data loss expected; availability blip only.
- Verification: read main.rs; `grep -n stop_grace_period docker-compose.prod.yml`.
- Remediation: wrap `server` in `tokio::time::timeout(8s)`, or set `stop_grace_period`.
- Prerequisites: none
- Complexity: S
- Evidence: ```.with_graceful_shutdown(shutdown_signal()); let server_result = server.await.map_err(...)```
- **Remediation status:** PARTIAL — sticky/telemetry/integrations: HTTP graceful drain capped at 8 s after SIGTERM, each worker join capped at 8 s (liveness::drain_deadline/join_bounded). stop_grace_period (30s) for the Rust services is W1's: handoff/W5-to-W1.md. email-worker/sticky-relay shutdown not reviewed.

### ARCH-18 — Kafka and Redis are single-node with RF=1 / no replica; Postgres is single instance (accepted single-VM topology)
- Severity: INFO | Status: Confirmed | Platform: infra | Component: kafka, redis, postgres
- Location: `docker-compose.prod.yml:754-800` (`KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR: 1`, `REPLICATION_FACTOR` default 1 in kafka-init), redis block, postgres block (published `0.0.0.0:5432`, gated only by a host DOCKER-USER allowlist script I could not verify without root).
- Explanation: Any broker/VM loss is total event-bus loss; durability relies on the outbox tables (which ARCH-02 shows are not being pruned/backed up by timers). Port 5432 exposure depends on `infra/host/db-allowlist.sh` having been applied: Not verified (needs iptables root).
- Remediation: documented trade-off; verify allowlist with `nmap`/iptables as root.
- Complexity: L
- Evidence: ```ports: - "0.0.0.0:5432:5432"```
- **Remediation status:** NO-ACTION — Accepted single-node topology, now documented (DEPLOYMENT s11, SERVICE_ARCHITECTURE s6). Postgres is loopback-bound by default in source; DOCKER-USER allowlist still unverified (needs root).

### ARCH-19 — Outbox claim transactions hold row locks across the Kafka produce (accepted trade-off, bounded)
- Severity: INFO | Status: Confirmed | Platform: backend | Component: messaging-svc/internal/kafka/outbox.go, notification-svc/internal/outbox, Python pollers
- Location: `services/messaging-svc/internal/kafka/outbox.go:48-60` (publishTimeout 10 s, batch 500), `services/messaging-svc/internal/store/outbox_drain.go:84-100`.
- Explanation: A broker stall holds up to 500 rows locked (and a pooled DB connection) for <=10 s per attempt; Python pollers use lease columns instead (`claim_rows` + `start_lease_renewal`). Documented and bounded; noted only because a broker outage multiplies connection hold time x replicas x services.
- Remediation: none required.
- Complexity: -
- Evidence: ```publishTimeout bounds one Kafka write. The claim transaction (and with it the row locks) is held open across the write```

---------------------------------------------------------------------------------------------------
- **Remediation status:** NO-ACTION — Premise stale: Store.Drain commits claim+lease before publish and completes in a separate tx, so row locks are not held across Kafka. OUTBOX s8 corrected; stale outbox.go comment handed off (#5).


## Verified-OK controls (checked and found correct)

#### Go services (C)

- SQL injection: all store queries parameterised. Only `Sprintf`/concat SQL: `messaging-svc/cmd/prune-event-tables/main.go:180` and `notification-svc/cmd/prune-event-tables/main.go:154` (table/where from a static in-code list, offline tool); `store/channels_receipts.go:322-338` and `store/calls_sharing.go:254-258` concatenate fixed SQL fragments chosen by code, not input.
- Tenant isolation: Postgres RLS ENABLE+FORCE with `app.org_id` set via transaction-local `set_config` (`store/store.go:341-545`, `withOrg`/`withBypass`); bypass reserved for workers/internal routes; app connects as plain role `messaging_user` (`infra/postgres/init/02-create-roles.sh:47`). Handlers pass `claims.OrgID` into every store call (e.g. `api/calls.go:536-549`). DB tests assert the test role is not superuser/bypassrls (`store/calls_lifecycle_db_test.go:79`).
- Internal routes: every `/internal/*` handler in messaging-svc checks `internalAuthOK` (constant-time, empty token rejected: `shared/internalauth/internalauth.go`); Caddy returns 404 for `*/internal/*` and `*/metrics` (`infra/caddy/Caddyfile.internal:170-175`). ws-gateway `/internal/push` requires token + optional Ed25519 role JWT, replay guard, per-role payload-type authorization (`server/push.go`).
- Outbox (messaging-svc): claim in a short tx under `pg_advisory_xact_lock`, lease + commit, Kafka publish OUTSIDE any DB tx with owner-fenced lease renewal, oversize rows quarantined pre-publish, per-row rejection backoff, LISTEN/NOTIFY wake with poll fallback, release on shutdown (`store/outbox_drain.go:75-275`, `kafka/outbox.go`). Producer `RequireAll`, `AllowAutoTopicCreation=false`, 10 s publish timeout. Insert rejects oversized payload in-tx (`outbox_write.go:69-80`).
- Consumers: manual `FetchMessage`/`CommitMessages`, per-event dedup tables, bounded retry with 1-30 s backoff, malformed/permanent-DB errors counted and skipped, task projection parks poison events into `consumer_dead_letters` after 8 attempts, panic recovery in handlers (`kafka/consumer.go`, `skip.go`, `task_projection.go:105-260`). ws-gateway fan-out: tracker-based offset commit only after durable Redis write, bounded outstanding records (5000), 8 writers + retrier, `safego` guards (`fanout/fanout.go`).
- Graceful shutdown: messaging-svc `cmd/server/main.go:548-566` stops HTTP then waits for tracked workers before `st.Close()`; ws-gateway `gracefulShutdown` drains sockets then consumer then HTTP; notification-svc drains workers with 10 s bound.
- HTTP hardening: messaging-svc ReadHeader 10 s / Read 30 s / Write 30 s / Idle 60 s with explicit per-route lifting for uploads (`api_helpers.go:14-30`); `MaxBytes(smallBody=1 MiB)` on JSON groups, 8 KiB message cap; per-IP + per-user token buckets with Redis-backed fleet-wide limiter and bounded in-memory shards (`middleware/ratelimit*.go`); XFF handling trusts exactly N hops from the right (`ratelimit_clientip.go`). All outbound `io.ReadAll` calls use LimitReader/MaxBytesReader. Outbound HTTP to map providers uses fixed hosts and a context timeout (`api/maps.go:100-136`).
- WebSocket: origin allow-list parsed and normalised (`server/origin.go`), single-use ticket via atomic `GETDEL` (`wsticket/store.go:175`), no cookie auth, per-frame size/rate limits with abuse close, bounded per-conn frame queue, 64-slot send channel with shed-and-replay for slow consumers, ping every 20 s with 10 s timeout, write timeout 10 s, token expiry/authz re-check each ping, per-conn goroutine cleanup ordering, replay buffer capped at 100 entries per user with 24 h TTL (`store/outbox.go`), RTC signalling restricted to same-org online peers plus block-list check (`signal/dispatcher.go:73-120`).
- Rate-limit/ack dispatcher: delivery ack batching bounded (1024 ids per recipient, 256 per POST, 8 parallel flushes) with circuit breaker (`delivery/delivery.go`).
- Webhook: LiveKit webhook verifies signature before any action and refuses unsigned posts even with the SFU unconfigured (`api/recordings.go:150-200`).
- Idempotency middleware: per-user key, route binding, stale-claim recovery, release on non-2xx, 64 KiB stored-response cap (`middleware/idempotency.go`).
- Redis: ws-gateway and rate-limit keys all carry TTLs (`EXPIRE` in Lua / pipeline); read-cache keys set with TTL backstop (`readcache.go:122,266`).
- Migrations: advisory-locked, single-transaction, checksum-verified (`store/store.go:152-215`).

#### Rust workspace (E)

- No `.unwrap()`, `.expect()`, `panic!`, `unreachable!`, `todo!` in non-test code of sticky-svc, sticky-relay, telemetry-svc, integrations-svc, doc-converter, and all 14 `crates/*` (counted with a script that stops at the first `#[cfg(test)]`); email-worker has one `unreachable!` in `src/testkit.rs:369` (test kit module, not on a request path). `unsafe_code = "forbid"` at `Cargo.toml:90`; all members inherit workspace lints except `tools/ws-loadgen` (dev tool, not deployed).
- Slicing on external strings is guarded: `telemetry-svc/src/interval_wire.rs:155-163` rejects non-ASCII before byte-offset slicing; `sticky-svc/src/app.rs:655-668` checks empty; `email-worker/src/templates.rs:37-51` slices at `find()` offsets.
- SQL: only identifier interpolation from fixed const lists (`integrations-svc/src/workers.rs:405-424`, `telemetry-svc/src/purge.rs:40-60`, `integrations-svc/src/maintenance.rs:87` with `target.table/eligibility` constants); all values bound with `.bind()`. RLS: request handlers use tenant-scoped `Db::begin(tenant)`; `begin_system` is limited to two purposes behind a cargo feature, refuses BYPASSRLS/superuser roles (`crates/bliss-db/src/system.rs:1-40`); `db.require_forced_rls(["sticky_pins"])` at startup (`sticky-svc/src/main.rs:81`); `PrivilegedRolePolicy::Refuse` in prod.
- JWT: EdDSA only via `ring` ED25519 (`crates/bliss-auth/src/jwt.rs`), strict canonical base64url, issuer/exp/iat/sub required, 30 s leeway, kid lookup with unknown-kid → 401, JWKS breaker → 503; no alg confusion possible. Authz guard (suspension / stale-version) wired into every service main.
- Request bodies: 1 MiB Content-Length cap + `to_bytes(…, 1<<20)` in sticky/telemetry/integrations (`middleware.rs:258-278`, `telemetry-svc/src/{beacon,settings,api}.rs`); 400 on malformed Content-Length; oversize drains max 16 MiB/5 s then 413.
- Kafka consumers (shared `crates/bliss-kafka/src/consumer.rs:66-72`): `enable.auto.commit=false`, `enable.auto.offset.store=false`, explicit commit of last offset+1 only after the whole batch succeeded; on transient failure every partition is `seek`ed back to the batch start (`sticky-svc/src/workers.rs:466-478`, `telemetry-svc/src/consumer.rs:140-150`, `email-worker/src/kafka_loop.rs`); idempotency tables (`consumed_events`, claim-many, `email_consumed`) make replays safe; permanent DB errors (SQLSTATE 22/23) skipped+counted, malformed JSON skipped. Producers `acks=all`, `enable.idempotence=true` (`producer.rs:55-56`).
- Outbox: lease-based claim in its own tx, session advisory lock on a dedicated connection, NO transaction held across the Kafka publish (`sticky-svc/src/workers.rs:150-247`), poison rows dead-lettered after `max_attempts`, oversize rows quarantined. (`drain_once_legacy` at `:249` holds a tx across publish but has no non-test caller — dead code.)
- Email: at-least-once with durable dedup row `email_consumed`, claim-before-send, `mark_sent` retried 3×; poison → DLQ topic with secret fields stripped; raw reset secrets never on Kafka (fetched from DB by `outboxId`, `worker.rs:285-300`); SMTP credentials force STARTTLS (`lettre_transport.rs:48-55`); recipient logged only as hashed `recipient_ref`; real send confirmed in logs 2026-12-02.
- integrations-svc OAuth: state single-use (deleted before token exchange), bound to browser-session cookie hash, provider match, expiry; PKCE verifier + client secret stored encrypted; provider endpoints hardcoded (`provider/http.rs:106-114`), `redirect(Policy::none())`, connect/read timeouts 10/15 s; no DB connection held during provider HTTP (`oauth_routes.rs:215`).
- doc-converter: sandbox layering is sound — per-job 0700 workspace, fresh LibreOffice profile copy, `prlimit` CPU/NOFILE/FSIZE/NPROC/AS, own process group killed on timeout and after exit, `env_clear`, magic + zip-bomb validation before spawn, output size cap and `%PDF-` check, workspace wiped before response, semaphore `try_acquire` → 429-style busy, read timeout per frame 60 s, drain 8 s on SIGTERM; container is read-only, internal-only `converter` network, cap_drop ALL, cpu/mem/pid limits retained (`docker-compose.prod.yml:1064-1091`).
- Async hygiene: no `std::thread::sleep`; the only `std::fs` in async-adjacent code is in `spawn_blocking` (doc-converter `convert.rs`) or startup/healthcheck (email-worker `health.rs` heartbeat touch is a tiny sync write); `std::sync::Mutex` guards are never held across `.await` (checked `email-worker/src/relay.rs:290-318`, `telemetry-svc/src/ratelimit.rs:148-170`, sticky/integrations middleware, doc-converter metrics); tokio Mutex used where awaiting (`workers.rs producers`, dropped before publish). No unbounded channels (`grep unbounded` hits only comments). Spawns are 1–3 per service, all long-lived loops with shutdown `watch` channels; join on shutdown.
- Release profile: `lto=thin`, `strip=symbols`, `debug=false`, default `panic=unwind` (a handler panic is isolated per task); Dockerfiles pin base images by digest, build `--locked`, run as uid 10001, `HEALTHCHECK` via the binary (no shell/curl), tests excluded from the build context; `rust-services/target` is in the Docker ignore allow-list exclusion.
- Dependency hygiene: Cargo.lock (version 4, 416 packages, 385 crates.io registry, 31 path crates, 0 git deps) is consistent with every one of the 31 workspace manifests (script compared declared vs locked dependency names: 0 mismatches). `deny.toml`: `yanked=deny`, `unknown-git=deny`, `unknown-registry=deny`, wildcards denied, permissive-licence allow-list; single advisory ignore `RUSTSEC-2026-0543` (chrono unmaintained, informational, with reason) plus `.cargo/audit.toml` ignores for rsa/libsqlite3-sys (present only via unused sqlx-mysql/sqlite). Duplicate versions only in rand(3), tungstenite(2), thiserror(2), nix(2), base64, syn, getrandom, hashbrown + windows-* — normal. TLS is rustls+ring (no `openssl` crate in the lock); rdkafka uses vendored OpenSSL via `ssl-vendored`.
- Route parity vs legacy for deployed services (by route/decorator lists): sticky-svc 5 routes + /healthz /readyz match Python exactly (+ Rust-only `/metrics`); telemetry-svc 9 `/telemetry/*` routes + health match Python (the `/internal/calls/stints` route in Rust is a test mock; real client at `meeting_sync.rs:74` calls Go messaging-svc `internal_call_stints.go:30`); integrations-svc 9 routes + callback + `/internal/messages/send` match. No frontend-called endpoint found missing for these three. Not done: field-level response differential (see Not examined).
- Observed prod health (docker): all 9 Rust containers healthy 3 days, 0 OOM, restarts=0/1 (the 1 is the 2026-12-02 04:12 host event), memory 12–31 MiB each, no `panicked` lines. Historic Kafka-unavailable error storms (Nov 26 disk-full incident) are the bulk of ERROR log lines; last 72 h are only Redis timeouts and slow COMMITs (1–7 s on sticky/telemetry — `slow statement ... summary COMMIT elapsed 7.0s`, consistent with host stalls, not code).

## Not examined / Blocked

#### Go services (C)

- No database access (denied), so table sizes, dead-lettered counts, RLS policy completeness per table (0007_rls.sql and later) and actual DB role attributes in prod were not verified; RLS reliance is read from code and migrations only.
- messaging-svc call lifecycle (calls.go, calls_lifecycle.go, calls_reconcile.go ~4K lines) and extmail IMAP/SMTP/OAuth stack (~6K lines) were sampled, not read line by line; netguard/SSRF logic for IMAP/SMTP host entry was not reviewed.
- crypto package (KEK/DEK handling, key rotation `rotateOrgDEK`) not reviewed for cryptographic correctness.
- messaging-svc attachment upload/download paths (disk quota enforcement, clamav scan, signed URL checks) only skimmed for body limits and deadlines.
- sticky-relay and region-bridge read only at main/export level (not deployed).
- ws-gateway router/delivery-svc routed mode, push (cross-node) transport, and durable parker/retrier internals were not read in full.
- Running image (3d28c0ce / meetfix1) differs from tree HEAD (56f4525a); findings are against the tree, behaviour of the running images assumed equal for these files.
- Whether the running Caddy container loaded the log-redaction block of Caddyfile.internal was not verified (relevant to GO-04).
- No builds or tests were run (hard rule), so the test counts above are file counts, not pass/fail status.

#### Rust workspace (E)

- No builds, no `cargo`, no test execution (brief): clippy/test status at HEAD, `cargo deny`/`cargo audit` results and RustSec advisory status for the locked versions (Cargo.lock holds tokio 1.54.1, hyper 1.12.0, rustls 0.23.46, rustls-webpki 0.103.17, sqlx 0.8.6, reqwest 0.12.28, rdkafka 0.38.0 / librdkafka 2.12.1, zip 9.6.1, lettre 0.11.24, redis 1.8.2, axum 0.8.9) are NOT verified; the advisory DB is not available offline.
- Not verified that the images tagged `3d28c0ce` were built from a clean checkout of that commit versus a dirty working tree (cannot rebuild/inspect layers beyond `docker images`).
- No response-level parity/differential run against legacy; route parity was by registered-path lists only. Frontend call inventory against Rust routes was spot-checked for telemetry only (`web/src` grep returned no direct `/telemetry/` literals, so calls may go through a base-URL helper).
- telemetry-svc analytics/timeline/reconcile SQL (≈16.7k LOC) and integrations-svc Gmail MIME builder were read only for panic/injection patterns, not for logic correctness; email-worker `relay.rs` (1.1k LOC) and `templates*.rs` (HTML/header injection in subject/body) not reviewed line by line.
- Source-only services (auth, billing, messaging, task, notification, ws-gateway: ≈124k LOC) were assessed only by stub/501/lint/test counts and header comments, not by line-by-line review; billing/AEIV/Razorpay-removal parity not examined.
- `rust-services/tools/*` (loadgen, golden-capture, parity-runner) and `tools/ws-load` not reviewed.
- Prod compose env/secret wiring for the Rust containers and live Kafka/Redis/PG state were not inspected beyond `docker ps/inspect/logs/stats` (read-only); no `.env.prod` values were read.
