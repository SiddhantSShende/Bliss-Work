# 07 — Reliability and Resilience

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** failure modes, single points of failure, event-delivery and recovery findings. **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

Scope: partial-failure behavior, retries, outbox/consumer semantics, graceful shutdown, health checks, cascading failure. Failure-matrix detail is in the architecture inventory (doc 12).

**31 findings in scope:** P0 0 · P1 1 · P2 13 · P3 15 · INFO 2



## Findings

### OPS-02 — The observability/alerting stack is not running in production; no alert can reach anyone
- Severity: P1 | Status: Confirmed | Platform: infra | Component: prometheus / alertmanager / grafana / loki / exporters
- Location: `docker-compose.prod.yml:1431-1640` (stack defined, no `profiles:`, excluded from deploy by `Makefile:408-415` comment/`DEPLOY_CORE_SERVICES`); `infra/observability/prometheus/rules/*.yml` (about 130 alerts, defined only in git)
- Explanation: `docker ps -a` lists no prometheus, alertmanager, grafana, loki, tempo, otel-collector, pushgateway, postgres/redis/kafka-exporter or cadvisor container. `make prod-deploy` deliberately never starts them (`DEPLOY_CORE_SERVICES` excludes them), so they only exist if an operator started them by hand. Therefore none of the alerts for Kafka lag (`KafkaConsumerLagHigh`), disk (`HostDiskFillingUp`), DB connections, 5xx (`ServiceHigh5xxErrorRate`), `CoreServiceDown`, `BackupFailed/BackupStale`, Redis, outbox, or VM memory can fire. The one running monitor, `blisswork-vm-memory.timer`, writes to syslog (`logger`) and to `/var/lib/blisswork-alerts/vm_memory.prom`; there is no node_exporter/textfile consumer and no `ALERT_COMMAND` configured, so nobody is notified. Docs (`docs/OBSERVABILITY-ALERTS.md`, DEPLOYMENT_AND_INFRASTRUCTURE.md §5) describe a Prometheus that ran on the old VPS; they say alert delivery was also a dev sink with a non-URL webhook secret there.
- Root cause: The stack was left out of the deploy path and never started on the migrated VM.
- Impact: Silent outages: DB down, Kafka stuck, disk full (the 2026-11-20 incident class), cert/edge failure, 5xx storms and failed/absent backups are all unobserved. Only the 60 s deploy-time health gate and Docker HEALTHCHECK restart/mark exist.
- Verification: `docker ps -a --format '{{.Names}}'` (no observability names); `grep -n 'DEPLOY_CORE_SERVICES' Makefile` shows the exclusion; `ls /etc/default/blisswork-vm-memory` shows thresholds only.
- Remediation: Start the stack (with ALERTMANAGER_WEBHOOK_URL_FILE pointing at a real https receiver; run `scripts/preflight-alertmanager-webhook.mjs`), add a node_exporter with the textfile directory, add an external uptime probe (HTTPS + cert expiry; there is no blackbox/cert-expiry rule at all), and an alert route for backup/disk that does not depend on the host being healthy.
- Prerequisites: owner decision on receiver; OPS-01 for backup alerts to have a source
- Complexity: M
- Evidence: ```# Makefile: "Deliberately EXCLUDES the observability stack (otel-collector, prometheus, ... grafana)"
docker ps -a | grep -Ei 'prometheus|alertmanager|grafana|loki' -> (no match)```
- **Remediation status:** PREPARED — Observability services behind profile 'observability' (--profile observability); node-exporter added; HostDiskFillingUp uses real node_filesystem_* metrics with a promtool test. Needs alert receiver (owner), Grafana password, disk headroom; nothing started.

### APP-04 — New IPC sender-validation layer is committed but declared "NEVER COMPILED, NEVER RUN"; a fail-closed mistake would ship via APP-03 and break the app for all users
- Severity: P2 | Status: Potential | Platform: desktop | Component: `ipc-sender.ts`, `ipc-sender-core.ts`, `harden.ts`
- Location: `apps/desktop/src/main/ipc-sender-core.ts:3-5`, `apps/desktop/src/main/ipc-sender.ts:3-4`, `apps/desktop/src/main/harden.ts:96-100`
- Explanation: Both files state "written source-only on the production VM. NEVER COMPILED, NEVER RUN", yet they are in HEAD (commit dd0a302e) and gate 42 `trustedOn/trustedHandle` channels. The locally built `apps/desktop/out/main/index.js` (built 2026-12-02) contains zero occurrences of `evaluateSender`/`IPC_CHANNEL_ROLES`, so this code has never been exercised in a packaged build here. The policy is fail-closed (unknown role, null `senderFrame`, URL not under `rendererDir`, unlisted channel -> denied; ipc-sender-core.ts:196-215). A wrong `rendererDir`/`senderFrame.url` assumption (e.g. packaged `file://` path vs `app.asar` path, Windows drive-letter casing) would silently deny shell:open-external, rtc:send, meeting windows, pinning, etc. Prior history in the same repo (0.3.26 black-screen) shows packaged-runtime-only regressions have shipped before. The release gate checks fuses/renderer files, not a launched-app smoke test.
- Root cause: No packaged-app smoke test in the release gate; unverifiable-here code merged to the auto-release branch.
- Impact: Potential loss of calls/meetings/pinning/updates-check on all clients after the next auto-published release; the update-check channel itself (`app:check-updates`) is among those gated, but background auto-update is not.
- Verification: `grep -c "evaluateSender" apps/desktop/out/main/index.js` -> 0; read header comments; `grep -rn "trustedOn(\|trustedHandle(" apps/desktop/src/main | grep -v test | wc -l` -> 42.
- Remediation: Run `npm test -w @taskboard/desktop` and a Playwright/Electron smoke (launch packaged `win-unpacked`/`linux-unpacked`, assert one IPC round-trip per role) as a release gate before enabling; keep behind the tag-only trigger (APP-03).
- Prerequisites: Non-production build host.
- Complexity: M
- Evidence: ```STATUS: written source-only on the production VM. NEVER COMPILED, NEVER RUN.```
- **Remediation status:** MITIGATED — Layer re-read line by line vs all ipcMain registrations, preloads, 5 window factories: no logic defect; added win/mac case-insensitive path option; inventory tests now cover preload<->table<->registrations. Still never compiled/run; header status kept.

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

### ARCH-05 — `billing.pricing_changed.v1` is produced but the topic is never created (auto-create disabled); Python outbox then head-of-line-blocks all billing events for hours
- Severity: P2 | Status: Confirmed in repo; live broker topic list Not verified | Platform: backend/infra | Component: billing-svc outbox, infra/kafka/create-topics.sh
- Location: producer `services/billing-svc/app/routes/pricing.py:75-86` (enqueue_outbox topic="billing.pricing_changed.v1"), Rust `rust-services/billing-svc/src/store/outbox.rs:17`; topic list `infra/kafka/create-topics.sh` (no such topic); broker `docker-compose.prod.yml:797` (`KAFKA_AUTO_CREATE_TOPICS_ENABLE: "false"`); poller `services/billing-svc/app/outbox_poller.py:155-171` (break on first failure) + `services/shared/outbox_dlq/outbox_dlq.py:74` (MAX_PUBLISH_ATTEMPTS = 600).
- Explanation: A super-admin pricing change writes an outbox row for a topic the broker does not have. The Python poller sends rows `ORDER BY created_at LIMIT 100`, stops at the first failure and backs off 0.5->30 s; the failing row stays at the head until 600 attempts (~5 h at the 30 s cap) dead-letter it. Everything behind it in `billing.events.v1` (membership.low_balance / grace_started / suspended consumed by notification-svc) is not published for that period; the pricing audit event itself is then quarantined (lost). The Go messaging outbox avoids this with per-topic retry and `next_attempt_at` deferral; the Python pollers do not.
- Root cause: topic created list drifted from producers; no startup check that outbox topics exist.
- Impact: billing notices delayed up to ~5 h after any pricing change; audit trail event lost. (The comment at create-topics.sh:51-57 records the identical class of incident for billing.events.v1 in 2026-10/11.)
- Verification: `grep -n pricing_changed infra/kafka/create-topics.sh` -> none; routes/pricing.py:77.
- Remediation: add `create "billing.pricing_changed.v1"` to create-topics.sh; add a CI check that every topic string used by any producer appears in create-topics.sh; give Python pollers per-row deferral like the Go one.
- Prerequisites: none.
- Complexity: S
- Evidence: ```topic="billing.pricing_changed.v1"``` vs create list: messaging, task, notification, auth, integration, billing.events.v1, routing, *.dlq, ws.fanout.parked.v1, region-bridge-dlq.
- **Remediation status:** RESOLVED-SRC — create-topics.sh creates billing.pricing_changed.v1 (and supports KAFKA_COMMAND_CONFIG for the SASL overlay). test_topics_created.py fails if a billing producer topic is missing (unrun). Existing broker needs a kafka-init re-run.

### ARCH-06 — `call.declined` / `call.no_answer` (and any unlisted type) are emitted by messaging-svc but silently dropped by ws-gateway routing (Go and Rust); client expects them
- Severity: P2 | Status: Confirmed | Platform: backend/web | Component: ws-gateway contract, messaging-svc calls
- Location: `services/ws-gateway/internal/contract/contract.go:195-198` (`default: return nil`), no case for the two types; `rust-services/ws-gateway/src/contract.rs` (same, grep finds no match); producer `services/messaging-svc/internal/store/calls.go:2213` + `internal/api/calls_actions.go:234`, `calls_sweepers.go:246` (ringUsers -> EmitCallLifecycle -> insertOutbox with Members=recipients); events defined `services/messaging-svc/internal/events/events.go:96-104`; client consumer `packages/app/src/lib/queryBridge.callResolution.test.tsx:5`, `CallRoom.tsx:515`, `MeetingSession.tsx:164-174` ("call.declined/call.no_answer ... realtime-only, addressed ONLY to the inviter").
- Explanation: RecipientsOf is an explicit allow-list; a type not in it returns nil and the event reaches neither live clients nor the replay outbox. messaging-svc writes both events with the inviter in `members`, the web client has handlers for them, but no routing case exists. (The comment in contract.go for message.forwarded records the same bug class having happened before.)
- Root cause: event contract maintained by hand in four places (TS zod `packages/shared/src/types/events.ts`, Go events.go, Go contract.go, Rust contract.rs); the TS routing spec the Go file says to keep in lockstep, `packages/shared/src/types/event-routing-spec.ts`, does not exist in the tree.
- Impact: inviter never learns that an invitee declined or did not answer a ring (ring UI stays "calling"); events still consume outbox/Kafka bandwidth.
- Verification: `grep -n "call.declined\|call.no_answer" services/ws-gateway/internal/contract/contract.go rust-services/ws-gateway/src/contract.rs` -> no hits; `ls packages/shared/src/types | grep -i rout` -> none.
- Remediation: add cases returning `dedupe(e.Members)`; add a test that iterates every `events.Type*` constant of messaging-svc (and TS EventType) and asserts it is either routed or in an explicit internal-only list; generate the routing table from one source.
- Prerequisites: none.
- Complexity: S
- Evidence: ```default:\n\t\t// user.created / invite.created and anything unknown are internal-only.\n\t\treturn nil```
- **Remediation status:** RESOLVED-SRC — call.declined and call.no_answer routed to Members (inviter) in Go and Rust ws-gateway; tests incl. a drift guard reading messaging events.go. call.missed intentionally unrouted (bell notification path).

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

### GO-02 — notification-svc outbox quarantines rows after 600 whole-batch broker failures, with no redrive tool
- Severity: P2 | Status: Confirmed (mechanism) / Potential (needs a multi-minute to multi-hour Kafka outage) | Platform: backend | Component: notification-svc outbox publisher
- Location: `services/notification-svc/internal/outbox/outbox.go:41-45` (`maxPublishAttempts = 600`), `:225-250` (`publishBatch` failure branch), `:341-377` (`recordPublishFailure`)
- Explanation: Every WriteMessages failure, including a plain broker outage that affects the whole batch, increments `publish_attempts` for all 100 claimed rows and sets `dead_lettered_at` once the counter reaches 600. The code comment equates 600 attempts to about five minutes (500 ms tick), but each attempt can take longer when kafka-go retries internally, so the real time is longer; either way it is a bounded outage window after which the head-of-queue rows are quarantined and the next 100 are claimed. messaging-svc's equivalent drain leaves `MaxAttempts` unset (retry forever, only oversize rows are quarantined). notification-svc has no redrive command (cmd/ has only `prune-event-tables` and `server`).
- Root cause: Attempt counter used for both "this row is unpublishable" and "the broker is down", with no distinction (messaging-svc added `row_rejections` for exactly this, notification-svc did not).
- Impact: After a sufficiently long Kafka outage (the 2026-11-20 disk-full incident was one) notification events (and the events carried to ws-gateway / projections) are permanently marked dead-lettered, "accepted but never published". Recovery requires hand-written SQL to clear `dead_lettered_at`.
- Verification: read `outbox.go`; `ls services/notification-svc/cmd` shows no redrive tool; `grep -rn MaxAttempts services/messaging-svc` shows `outbox.go` passes only `MaxPayloadBytes`.
- Remediation: Only count attempts on row-level rejections (as messaging-svc does with `row_rejections`), or make whole-batch failures not charge attempts. Add a redrive command and a `dead_lettered` gauge/alert.
- Prerequisites: none
- Complexity: M
- Evidence: ```const maxPublishAttempts = 600
... WHEN publish_attempts + 1 >= $3 THEN now()   // applied to every row in the failed batch```
- **Remediation status:** RESOLVED-SRC — Outbox classifies write failures per row: whole-batch/broker outage never charges a row; only allowlisted per-row rejections count (max 20). New redrive package + cmd/redrive-outbox (dry-run default). UNTESTED, uncompiled.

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

### OPS-11 — The next deploy will recreate every stateful container (postgres, redis, kafka, livekit, coturn) in the same rollout as the app, under a 60 s health ceiling
- Severity: P2 | Status: Probable | Platform: infra | Component: Makefile deploy_core
- Location: `Makefile:1021-1031` (`compose up -d ... "${CORE_SERVICES[@]}"` includes postgres redis kafka livekit coturn clamav); `Makefile:380-382, 1192-1200` (health ceiling 60 s, clamped, cannot be raised); `docker-compose.prod.yml` postgres/redis command and `oom_score_adj`/reservation diffs
- Explanation: The running containers predate the compose changes of 2026-11-26 and 2026-12-05 (e.g. live postgres `max_connections=200` vs source `1000`; live redis `maxmemory=2147483648` vs source removed; `oom_score_adj: -300` and memory reservations not applied; `HostConfig.Memory=0`). `compose up -d` over the whole core set will therefore recreate postgres, redis and kafka (and probably livekit/coturn) at once, which the compose header explicitly says was avoided. A Postgres recreate with a heavier config and a cold cache must become healthy inside the hard 60 s gate or the ERR trap triggers a rollback (which rolls images back but not the already-applied migrations, OPS-04). Compose comments are also stale (`6144M limit` / `~4GB of cache`, lines 556-562, but no limit exists).
- Root cause: Config drift between source and running prod (several source-only edits since 3d28c0ce).
- Impact: Unplanned brief outage of DB/Redis/Kafka (WebSocket drop, outbox stalls) during an unattended push-triggered deploy.
- Verification: `docker exec ... psql -c "show max_connections"` -> 200 vs compose 1000; `redis-cli config get maxmemory` -> 2147483648.
- Remediation: Do a planned, attended first deploy; stage stateful-tier changes in a maintenance window; make the health ceiling configurable per service (DB/Kafka need more) while keeping rollback.
- Prerequisites: none
- Complexity: S
- Evidence: ```postgres:  -c max_connections=1000   (source)   vs   live: 200
redis: --maxmemory removed (source)   vs   live: 2147483648```
- **Remediation status:** RESOLVED-SRC — App services start with --no-deps and postgres/redis/kafka/livekit/coturn use --no-recreate, so deploys no longer restart stateful containers; DEPLOY_RECREATE_STATEFUL=1 opts in. Static-tested only.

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

### PY-09 — Email-worker (Python path, not live): transient SMTP outage is converted to a DLQ message and the offset committed; DLQ publish failure is swallowed
- Severity: P2 | Status: Probable | Platform: backend | Component: email-worker worker.py (Python path not live; prod runs Rust)
- Location: `services/email-worker/app/worker.py:610-641` (`_on_failure`, `dead = n >= (max_failures or poison_max_failures)`), `:643-672` (`_to_dlq` catches all exceptions), `config.py:33-36` (`poison_max_failures` default 3), `mailer.py:272-315` (retry loop)
- Explanation: Failures are counted per event id in process memory; after 3 consecutive failed deliveries (an SMTP relay outage of a few minutes suffices, since each redelivery waits only `_RETRY_BACKOFF=2s`) the invite/password-reset/verification event is routed to `email-worker-dlq` and the offset is committed. If the DLQ publish itself fails, `_to_dlq` only logs and `_on_failure` still returns True, so the event is dropped with no durable record. There is no DLQ replay tool in the service.
- Root cause: poison-message logic treats transient provider outages as poison; best-effort DLQ.
- Impact: lost password-reset / invite emails during an SMTP incident. Counter resets on restart (in-memory dict).
- Verification: reading; tests named `test_provider_unavailable_bounded`, `test_poison_dlq` assert bounded behaviour (not run).
- Remediation: classify transient errors separately (do not count toward poison, pause consumer with backoff), persist failure counts in `email_consumed.attempts`, treat DLQ publish failure as retry (do not commit).
- Prerequisites: confirm whether the Rust worker shares the behaviour.
- Complexity: M
- Evidence: ```except Exception as exc:  # noqa: BLE001 - DLQ best-effort self._log.error("dlq_publish_failed", ...)``` followed by `return True` in `_on_failure`.
- **Remediation status:** RESOLVED-SRC — Transient SMTP/delivery errors now retry (no DLQ+commit) up to TRANSIENT_MAX_FAILURES (default 500) before dead-lettering; DLQ publish failure no longer commits. Python email-worker only.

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

### ARCH-17 — billing purchase advisory lock: session lock on a pooled SQLAlchemy connection may leak if unlock fails
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc/app/purchase_order_orchestration.py
- Location: `services/billing-svc/app/purchase_order_orchestration.py:33-67`.
- Explanation: `_claim_order_lock` takes `pg_try_advisory_lock` on a connection checked out of the SQLAlchemy pool; `_release_order_lock` swallows unlock errors and then `conn.close()`, which returns the connection to the pool - it does not terminate the backend, contrary to the docstring ("released the moment its backend connection terminates"). If the unlock fails, the lock stays held by an idle pooled backend and later `pg_try_advisory_lock` for that purchase returns false ("in flight") until the connection is recycled. Impact limited: purchases are gated by RAZORPAY_PURCHASES_ENABLED (off).
- Remediation: use `pg_advisory_xact_lock` in a held transaction, or `conn.invalidate()` on unlock failure.
- Prerequisites: none.
- Complexity: S
- Evidence: ```That means a failure here is purely cosmetic (the lock still gets released, just not "early")```
- **Remediation status:** RESOLVED-SRC — Same fix as PY-21: try/finally around the claim and invalidate() of the connection when unlock fails, so a session advisory lock cannot stay on a pooled connection.

### FE-02 — Web sign-out swallows a failed /auth/logout, so the refresh cookie stays valid
- Severity: P3 | Status: Confirmed | Platform: web | Component: packages/app/src/lib/signOut.ts
- Location: `packages/app/src/lib/signOut.ts:57-62` (symbol: `signOut`); caller `packages/app/src/features/ProfileMenu.tsx:47-50`
- Explanation: `await api.logout(bodyToken ?? undefined).catch(() => {});` ignores any failure (offline, 5xx, timeout), then clears the in-memory store, broadcasts logout, and navigates to /login. On web the only credential is the HttpOnly refresh cookie, and it is cleared only by the server's response to /auth/logout.
- Root cause: Sign-out is best-effort on the network leg, with no retry and no user-visible warning.
- Impact: After a "signed out" click on a flaky or offline connection, the refresh cookie and server session remain valid. The next page load runs `SessionBootstrap` → `/auth/refresh` and silently signs the user back in. On a shared computer this is an account-exposure window.
- Verification: Code trace as above. `SessionBootstrap.tsx` calls `refreshSessionDetailed` on every load. `signOut.ts` comments confirm the failure is intentionally ignored.
- Remediation: If the logout call fails, warn the user ("sign-out not confirmed") and retry, or persist a "pending logout" marker so the next load retries /auth/logout before refreshing.
- Prerequisites: none
- Complexity: S
- Evidence: ```await api.logout(bodyToken ?? undefined).catch(() => {});\n  useSession.getState().clear();```
- **Remediation status:** RESOLVED-SRC — signOut: failed/5xx/408 revoke still signs out locally, toasts 'sign-out not confirmed' (9 locales) and sets tb.pendingRevoke marker; SessionBootstrap retries /auth/logout first on next load and skips refresh while pending; setSession clears marker. Body-token platforms (desktop/mobile) warn only. Untested.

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

### GO-07 — Background goroutines in messaging-svc without panic recovery
- Severity: P3 | Status: Potential | Platform: backend | Component: messaging-svc cmd/server workers
- Location: `services/messaging-svc/internal/kafka/outbox.go` (`OutboxPoller.Run`), `services/messaging-svc/internal/api/calls_sweepers.go:39-50,200-211` (`RunCallSweeper`, `RunRingSweeper`), started via `trackedGo` in `cmd/server/main.go:241-247`
- Explanation: `trackedGo` runs the worker with no `recover`. The HTTP path has a recoverer, the Kafka consumers and extmail workers have recover blocks, notification-svc's outbox tick has one, and ws-gateway wraps goroutines in `safego`. These three loops do not. A panic in any of them terminates the whole pod (all in-flight HTTP requests, both consumers).
- Root cause: Inconsistent recovery policy.
- Impact: A data-dependent nil-deref in a sweeper (they process call rows and fan out events) would crash both replicas repeatedly, since the same rows are reclaimed after restart. No concrete panic path found.
- Verification: `grep -rn 'recover()' services/messaging-svc --include=*.go` lists mimeparse, extmail send/syncer, kafka/consumer, kafka/task_projection, api_helpers (HTTP only); none in outbox.go or calls_sweepers.go.
- Remediation: Wrap each tick in a recover that logs and increments a counter (pattern at notification-svc outbox `tick`).
- Prerequisites: none
- Complexity: S
- Evidence: ```trackedGo(apiSrv.RunCallSweeper)
trackedGo(apiSrv.RunRingSweeper)```
- **Remediation status:** RESOLVED-SRC — Background goroutines (outbox, call sweepers, trackedGo) wrapped with recover+log+Prometheus counter BackgroundPanicsTotal; recover test added.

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

### OPS-16 — Hard 60-second health ceiling plus migrations at container boot can turn a slow migration into a failed deploy and rollback
- Severity: P3 | Status: Potential | Platform: backend/ci | Component: Makefile deploy_wait_healthy
- Location: `Makefile:381-383` (`HEALTH_TIMEOUT_MAX := 60`), `Makefile:1192-1200`, `Makefile:1022`
- Explanation: Each replica applies its pending migrations before reporting healthy; any migration (index build, backfill, e.g. telemetry `0015_rec_by_slot`) exceeding the clamp fails the gate even though it is progressing, and the rollback then runs against a half-migrated schema. The clamp cannot be raised by operators (`HEALTH_TIMEOUT` clamped down to 60).
- Remediation: Run migrations as a separate pre-roll step (one-off job, advisory-locked, with its own timeout and backup) and keep the 60 s gate for readiness only.
- Prerequisites: OPS-04
- Complexity: M
- Evidence: ```HEALTH_TIMEOUT_MAX   := 60```
- **Remediation status:** RESOLVED-SRC — Health ceiling is configurable: default 180 s, cap HEALTH_TIMEOUT_MAX=900 (was fixed 60 s); documented. Static-tested only.

### PY-10 — Renewal run aborts on first unexpected exception; one poison membership blocks all later ones
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc renewal (dormant)
- Location: `services/billing-svc/app/renewal.py:383-394` (`run_due_renewals`), `app/jobs/run_renewals.py:27-46`
- Explanation: The loop has no per-membership try/except. `_due_memberships` orders by `(org_id, user_id)`, so a membership that raises deterministically (e.g. DB constraint error, ValueError from the ledger) prevents every membership after it from ever renewing on every run. `main()` also returns 0 even when some outcomes are failures.
- Root cause/Remediation: wrap each membership in try/except with rollback, log and continue; exit non-zero on any error.
- Impact: dormant until renewals are scheduled (PY-02). Prerequisites: none. Complexity: S
- Verification: reading.
- Evidence: ```for org_id, user_id in memberships: async with db_factory() as db: outcome = await run_renewal_for_membership(...)```
- **Remediation status:** RESOLVED-SRC — Renewal loop isolates each membership (try/except, outcome 'error'); run_renewals exits 1 if any errored so the failure is visible; later memberships still run.

### PY-11 — Lock-order inversion between renewal and membership-commitment updates
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc renewal / membership_commitment (dormant)
- Location: `services/billing-svc/app/renewal.py:213` (locks `org_membership_billing` row, then `ledger._lock_or_create_account`), `app/membership_commitment.py:68-72, 120-135` (locks `billing_accounts` row, then UPDATEs the membership row)
- Explanation: T1 (renewal) locks membership row then account row; T2 (role change for the SAME member) locks account row then updates membership row. Opposite order -> Postgres deadlock, one transaction aborted (500 / failed renewal).
- Impact: rare, self-resolving error; dormant. Remediation: lock account first in renewal too. Prerequisites none. Complexity: S
- Verification: reading both lock sequences.
- Evidence: ```FROM org_membership_billing WHERE org_id = :o AND user_id = :u FOR UPDATE``` (renewal) vs ```SELECT balance FROM billing_accounts WHERE org_id = :o FOR UPDATE``` (commitment).
- **Remediation status:** RESOLVED-SRC — Renewal now locks the account row before the membership row, the same order as membership-commitment updates; test asserts the order.

### PY-13 — Integrations OAuth callback keeps a DB transaction open across IdP token exchange and userinfo calls (Python path not live)
- Severity: P3 | Status: Probable | Platform: backend | Component: integrations-svc routes/oauth.py
- Location: `services/integrations-svc/app/routes/oauth.py:90-156` (state row read/deleted under `session()`; `exchange_code` + `fetch_identity` at :149-150, each `retry_async(attempts=3)` with 10s timeout)
- Explanation: the pooled connection (pool 5+5) and the open transaction (state DELETE uncommitted) span up to ~60s of outbound HTTP on a public (unauthenticated, state-gated) endpoint. The refresh worker in the same service explicitly avoids this pattern (its Phase A/B/C split), so the callback is inconsistent with the service's own design.
- Impact: connection starvation if several users connect during an IdP slowdown. Remediation: consume state and commit, then exchange, then a second short transaction (as in refresh_worker). Prerequisites none. Complexity: S.
- Verification: reading. Evidence: ```tokens = await oauth.exchange_code(cfg, code, verifier or "", redirect_uri)``` inside `async with session() as db:`.
- **Remediation status:** RESOLVED-SRC — OAuth callback consumes the state and commits before the token exchange/userinfo calls, then persists the connection in a second short session; no session held across IdP HTTP. Unit test with fake sessions added (not run).

### PY-20 — AEIV event retry back-off in `process_event` ignores `retry_count`; failed events retried forever
- Severity: P3 | Status: Confirmed | Platform: backend | Component: auth-svc billing/events.py (business logic only)
- Location: `services/auth-svc/app/billing/events.py:117-121` (constant `min(3600, 30 * 2 ** 3)` = 240s), `:496-512` (`_backoff` uses `min(rc,7)` but only when `process_event` returns FAILED), `process_pending` orders by `event_id`
- Explanation: the inline failure path always schedules +240s regardless of attempts; `_backoff` later overwrites with a growing delay but there is no terminal/dead state: `failed` rows are retried every up to 3600s indefinitely and only logged `billing_event_stuck` at rc>=5.
- Remediation: use retry_count in the first path; add a dead-letter status after N attempts with an alert. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```"t": n + timedelta(seconds=min(3600, 30 * 2 ** 3))```
- **Remediation status:** MITIGATED — Inline failure path now uses retry_count (30 s*2^n, cap 1 h); after 10 attempts the event is parked (retried daily, billing_event_parked error log). No terminal status: the CHECK constraint has none and a new value needs an owner-approved migration.

### PY-21 — Order-creation advisory-lock connection can leak, and a failed unlock returns a still-locked session to the pool
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc purchase_order_orchestration.py
- Location: `services/billing-svc/app/purchase_order_orchestration.py:33-51` (`_claim_order_lock`: no try/finally around `get_raw_connection`/`fetchval`), `:54-75` (`_release_order_lock`)
- Explanation: if `fetchval` raises, `conn` is never closed (connection leak until GC). The docstring claims Postgres frees the lock "the moment its backend connection terminates", but `conn.close()` returns the connection to the SQLAlchemy pool (it is not terminated), so an unlock that fails without killing the connection leaves a session-level advisory lock held on a pooled connection; later `pg_try_advisory_lock` from other connections for that purchase returns false (`409 retry in progress`).
- Impact: very low probability (unlock failure normally means a dead connection which pre-ping discards); dormant (Razorpay off). Remediation: wrap in try/finally; on unlock failure `await conn.invalidate()`. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```acquired = await apg.fetchval("SELECT pg_try_advisory_lock(hashtext($1))", ...)``` with no exception handling before `return conn`.
- **Remediation status:** RESOLVED-SRC — Advisory-lock claim wrapped in try/finally; a failed unlock invalidates the pooled connection (backend closed, lock dropped) instead of returning it still locked. Docstring corrected.

### RS-08 — Background-worker liveness is not part of readiness; panics are unwind-and-die-silently
- Severity: P3 | Status: Potential | Platform: backend | Component: sticky-svc, telemetry-svc, integrations-svc (consumer/outbox/refresh tasks)
- Location: `rust-services/sticky-svc/src/app.rs:213-232` (`readyz`), `sticky-svc/src/main.rs:150-160`, `sticky-svc/src/workers.rs:72,376`; same pattern `telemetry-svc/src/consumer.rs:99-135`, `integrations-svc/src/workers.rs:140,493`; `Cargo.toml` `[profile.release]` has no `panic` key (default unwind)
- Explanation: consumers/outbox are `tokio::spawn`ed and their `JoinHandle`s are only `.await`ed at shutdown; no `is_finished()`, no `catch_unwind`, no supervisor. `/readyz` (the container healthcheck) only runs `SELECT 1` with a 3 s timeout. A panic inside a worker task (e.g. in a dependency, since the workspace itself has none in non-test code) would kill that task while the container stays "healthy".
- Root cause: legacy parity (Python had equivalent behaviour) plus no supervisor in the shared worker crate.
- Impact: low likelihood (0 unwrap/expect/panic in non-test code), but consequence is silent stop of Kafka consumption (sticky pins, telemetry rows) or outbox publishing, detectable only via the `kafka_consumer_*` stuck gauges / alerts, not the health check.
- Verification: `grep -n 'is_finished\|catch_unwind' rust-services/{sticky-svc,telemetry-svc,integrations-svc}/src` → none; read readyz.
- Remediation: have each worker loop update a heartbeat (email-worker already has `health.rs` heartbeats), include it in `/readyz`, or abort the process (`panic = "abort"` + restart policy) on worker exit.
- Prerequisites: none
- Complexity: S
- Evidence: ```let server_result = server.await...; let _ = shutdown_tx.send(true); if let Err(error) = consumer.await {```  (handles awaited only after the server stops)
- **Remediation status:** RESOLVED-SRC — New bliss_kafka::liveness (Heartbeat, check_all, spawn_supervised). sticky/telemetry/integrations: each consumer/outbox/refresh/sweeper/roller ticks a heartbeat; /readyz returns 503 if silent or ended; a worker panic is logged, counted (worker_panics_total), flips readiness; WORKER_EXIT_ON_PANIC=1 exits. Untested.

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

#### Python services & billing (D)

- Razorpay webhook signature: HMAC-SHA256 over raw bytes, `hmac.compare_digest`, empty secret/signature => False (`billing-svc/app/razorpay.py:225-236`); route 404 unless explicitly enabled (`routes/razorpay_webhook.py:80-85`) and also blocked at the edge (`infra/caddy/Caddyfile:143-147`).
- Checkout confirm: order id compared with server-stored id, signature verified with server id, payment re-fetched from Razorpay and must be `captured` with matching order before settlement (`routes/purchase_resolution.py:134-185`); never trusts client amount.
- Settlement: single place (`purchase_settlement.py`), `FOR UPDATE` on the purchase row in webhook/confirm/reconciliation, amount/currency compared in Decimal against stored paise before any UPDATE, ledger grant keyed `purchase:{id}` (idempotent), final statuses never regress.
- Ledger: balance row locked `FOR UPDATE` before read, append-only ledger, partial unique idempotency key, integer credits only (no float money), debit idempotency serialised by `pg_advisory_xact_lock` (`ledger.py:104-139, 313-352`).
- Quote maths: all INR via `Decimal` with `ROUND_HALF_UP` to paise; pricing never accepts client price/tax (`pricing_quote.py`); `QuoteRequest.credits` bounded 1..1,000,000.
- Order creation: durable receipt persisted before the Razorpay call, ambiguous-timeout recovery by receipt, advisory-lock serialisation, DB session closed before network call (`purchase_order_orchestration.py`).
- Org scoping in billing routes: `principal.org_id` always from verified JWT; purchases/reconcile are `OrgAdminDep`; package/pricing writes need `platform_operators` membership (`platform_authz.py`); internal routes use constant-time fail-closed `internal_token_matches`.
- Prod config guard: billing-svc refuses to start in production with dev DB password, without `sslmode=verify-full`, or without internal token (`config.py:_enforce_prod_safety`).
- Outbox pollers: single-drainer advisory lock, leases, oversize quarantine, bounded attempts/DLQ, no row marked published before ack (`billing-svc/app/outbox_poller.py:_drain_locked`).
- AEIV webhook (auth-svc): raw-body HMAC `t.body`, `compare_digest`, +-300s tolerance, bounded header parsing (`billing/signing.py:verify_event_signature`); store-first with unique event id (`events.store_event` ON CONFLICT DO NOTHING); duplicate => 200 no-op; 401 stores nothing; version monotonic check, conflicting second subscription/other-org/live-complimentary all recorded as `conflict`; payment evidence required to extend period/seats and a reference can be used once (`subscription_payments` unique) (`events.py:_apply`); state machine is a pure function of stored facts + clock (`state_machine.py`).
- Entitlement enforcement point: `shared/authz_version.AuthzGuard.check` reads Redis org-suspension flag and raises 403 `organization_suspended` on JWT paths; background workers exclude suspended orgs in SQL (`task-svc/app/schedule_worker.py:249-273`, `deadlines.py:220-233`). Production refuses to start without Redis URL (`build_guard`).
- Donations: no donation code in billing-svc `app/`; archival gate in 0014/0043 refuses to drop unarchived data; AEIV `donation.*` events are stored as `stale` and never applied (`events.py:153`).
- task-svc: pydantic bounds on all list/text fields (`schemas.py:MAX_ASSIGNEES=500`, channel cap 20, description 10k); RLS context set first in every transition; status transitions are compare-and-set UPDATEs with idempotent re-reads and deadline guard (`routes/transitions.py`); recipients resolved before opening the create transaction (`tasks_write.py:452` then `:472`); Kafka consumer commits only after handlers succeed, seeks back on failure, poison skip after 8 attempts (`consumer.py:_consume_loop/_process_batch`); analytics SQL fragments are code constants, user values bound (`tasks_analytics.py:606-621`).
- integrations-svc (Python path): refresh worker claims row with UPDATE before IdP call, no transaction/connection across HTTP, guarded persist against disconnect/reconnect, rotated-token persist retried (`refresh_worker.py:_refresh_one`); OAuth state single-use with browser-session cookie binding and credential snapshot (`routes/oauth.py:92-104`); token endpoints use `idempotent=False` retry for single-use codes/rotating tokens (`providers/oauth_tokens.py`); tokens stored encrypted via `cryptor()`.
- sticky-svc: every handler sets org context first, queries scoped by `org_id`+`assignee_id` from token, capped LIMIT/OFFSET with tie-break (`routes/pins.py`).
- telemetry-svc beacon: org/user from the verified token only, timestamp clamped, client categories whitelisted, reserved security actions dropped, batch idempotency via `beacon_batches` (`routes/ingest.py`); `rec_by_slot` maths: 48 x 30-min UTC slots, exact ms split, `sum(by_slot)==active_ms`, dense expansion capped at 50 slots (`reconcile.py:_add_slots`, `analytics_dto.py:_dense_slots`).
- email-worker (Python path): claim-before-send with three-state result so a DB error never commits the offset or drops an email (`worker.py:_claim`), secrets fetched from an outbox row rather than Kafka and stripped from the DLQ envelope (`worker.py:_SECRET_URL_FIELDS`), SMTP 20s timeout with bounded retries and permanent-code classification (`mailer.py:272-315`).
- Background tasks: all `asyncio.create_task` calls keep a reference (`self._task`) and wrap the loop in try/except with backoff; every httpx client created in `app/` has an explicit timeout (grep: only `providers/httpclient.py:66` lacks inline timeout; shared client config not read); no `time.sleep`/`requests`/blocking subprocess in `app/` trees; no string-built SQL from request input found (f-string SQL uses code constants or service config only).
- Pools: `pool_size=5, max_overflow=5, pool_recycle=1800, pool_pre_ping=True, statement_timeout=30000ms, hide_parameters=True` in billing/task-svc db.py.

#### Architecture & contracts (K)

- Transactional outbox everywhere: no request-path direct Kafka publishing. Only direct producers: sticky-relay sweep (`services/sticky-relay/internal/emit/producer.go:99-125`, idempotent refresh), ws-gateway park (`ws-gateway/internal/durable/park.go:126-136`), notification-svc consumer DLQ (`notification-svc/internal/consumer/consumer.go:118-123`), region-bridge (not deployed). Event INSERT happens in the same tx as state change (e.g. `auth-svc/app/events/outbox.py:56-79`, `integrations-svc/app/events.py:53-62`, `task-svc/app/routes/helpers.py:47,72`).
- Per-key ordering across replicas: Go messaging claim serialized by advisory lock + "live key" exclusion (`messaging-svc/internal/store/outbox_drain.go:84-107`); Python pollers use `drain_lock` (`task-svc/app/outbox.py:41-47,143-150`; billing `outbox_poller.py:140-147`). Publish uses acks=all (`messaging outbox.go:106-124`, Python acks).
- Idempotent consumers: eventId dedup tables (messaging consumer.go:236-246, notification dedup incl. byte-hash for billing events), outbox DLQ/quarantine with attempt counter (`shared/outbox_dlq`), oversize quarantined before produce (`outbox.go:25-45`), poison-message DLQs for notification/email-worker.
- Partitioner parity is deliberate: Go `kafka.Hash` (FNV-1a) vs Python murmur2 reproduced in Rust (`rust-services/crates/bliss-kafka/src/partitioner.rs:1-60`, selected per service in task-svc main.rs:189, billing main.rs:148, integrations workers.rs:84, sticky-svc workers.rs:339, email-worker dlq.rs:137, auth events.rs:209). Different producers on `task.events.v1` use different keys (taskId vs assigneeId) so no per-key interleaving between hash families.
- Consumer group ids are identical across legacy/Rust ports (`task-svc`, `notification-svc`, `messaging-svc`, `messaging-svc-inbox-tasks`, `telemetry-svc`, `sticky-svc`, `integrations-svc`, `email-worker`, `email-worker-relay`), so a Python<->Rust swap resumes offsets. ws-gateway broadcast group is stable (`ws-gateway-prod`) so deploys replay the gap (`fanout.go:140-163`).
- Topic parity checked: integration.activity.created payload identical in Python (`integrations-svc/app/events.py:39-50`) and Rust (`rust-services/integrations-svc/src/events.rs:49-60`); auth event envelopes carry eventId/orgId/occurredAt/type (`auth-svc/app/events/outbox.py:42-53`).
- Secret hygiene in events: raw reset/verify/invite URLs and PII are stripped before Kafka (`outbox.py:15-31`, SECRET_EVENT_TYPES) and fetched by email-worker over authenticated internal calls.
- Redis degradation is explicit: rate limiters degrade from fleet-wide to per-pod without failing requests (`messaging ratelimit_shared.go:20-23`); no Redis-based distributed lock/SETNX is used for coordination (only `ws-gateway/internal/wsticket/store.go:168` ticket single-use), cross-replica coordination is Postgres advisory locks / SKIP LOCKED / leases, so there is no fencing-token problem to audit.
- Background loops are replica-safe: task-svc schedule/deadline workers use SKIP LOCKED (`task-svc/app/schedule_worker.py:271`, deadlines.py:24-27); audit archive is idempotent (`ON CONFLICT DO NOTHING`, audit_archive.py:128); authz publisher idempotent; telemetry/integrations/sticky workers hold advisory locks (grep counts); migrations take an advisory lock at startup (`db.py` in each service).
- Service-to-service HTTP clients all set explicit timeouts (ws-gateway hydrate/blocklist/push/delivery, notification orgadmins 5 s, messaging->auth 5 s, billing->auth 2 s with documented fail-open, task->messaging 5 s/2 s connect with clean 503) and JWKS fetches are single-flighted with a circuit breaker (`shared/jwks_auth/jwks_auth.py:27-60`). HTTP call graph is acyclic (see Inventory).
- Kafka create-topics sets min.insync.replicas, retention.bytes, DLQ topics; notification-svc re-checks missing topics (`consumer/topics.go`), covering the 2026-10/11 billing-topic incident.
- Rust auth-svc cannot be deployed without an approval file (Makefile:464-473 guard).

---------------------------------------------------------------------------------------------------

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

#### Python services & billing (D)

- No prod DB or container access: could not verify donation-row counts (PY-01), actual billing_accounts/membership data, which migrations the running images already applied, or whether Rust ports share PY-07/PY-09 behaviour.
- Rust implementations (`rust-services/*`) of the four services live in prod were out of scope; the Python findings for telemetry/sticky/integrations/email-worker describe the legacy path only.
- Not read in depth: task-svc `tasks_write.py` body (only head/validation/assignee resolution), `reassign.py`, `participants.py`, `projects*.py`, `tasks_comments.py`, `deadlines.py` (beyond suspended-org filter), task-svc `outbox.py`/`org_purge.py`; telemetry `intervals.py`, `sessions.py`, `consumer.py`, `timeline.py`, `meeting_sync.py`; integrations-svc `internal*.py`, `app_credentials.py`, `outbound.py`, providers gmail/microsoft; sticky-svc consumer/transitions/outbox; email-worker `relay_consumer.py` (1,583 lines), templates, attachments; auth-svc billing modules other than signing/state_machine/events/webhook route (`reconcile.py`, `scheduler.py`, `complimentary.py`, `deletion.py`, `backup_verification.py`, `entitlement.py`).
- Attachments handling in task-svc (not located in scope; may live in messaging/auth).
- Tests were not run; counts are static. Integration tests need a live Postgres/Kafka environment (not available under the no-build rule); I did not verify that task/billing/sticky/integrations integration tests skip or fail without one.
- `httpclient.shared()` timeout configuration in integrations-svc not read (individual calls pass `timeout=10.0`).

#### Architecture & contracts (K)

- Live Kafka topic list (docker exec denied) -> ARCH-05 live state not verified; live consumer lag/DLQ depth not checked.
- /var/backups/blisswork (permission denied) and host iptables/DOCKER-USER (root needed): backup freshness and the Postgres 5432 allowlist are Not verified.
- Go-side JWKS (jwx cache) stale policy; per-service Go/Rust handler-level business logic; web/desktop/mobile clients beyond event-name checks.
- Each Python/Rust consumer's full event-field-level schema comparison (only auth/task/billing/integration/sticky spot-checked); Rust ports not deployed (task, billing, notification, messaging, ws-gateway, auth) were not diffed against legacy beyond topic/group/partitioner constants.
- Regex env scan is approximate (pydantic implicit env names, Rust helper wrappers); `env_missing.json` in the scratchpad lists raw results.
- Running images are 3d28c0ce from Nov 26; whether source changes since then (e.g. ws tickets, donation removal) are deployed is out of scope.
