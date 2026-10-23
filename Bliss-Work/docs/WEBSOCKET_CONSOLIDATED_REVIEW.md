# WebSocket Reliability — Consolidated Review (Phases 1–4)

Reviewed 2026-10-23 on branch `Prod-Sid`, HEAD `20f6311` ("Real time messaging"). Nothing is committed or
deployed; production was not touched. The deployment steps are in `WEBSOCKET_DEPLOYMENT_RUNBOOK.md`
(written, not executed).

## 1. Executive verdict: **READY WITH CONDITIONS** — for a *controlled staging* deployment

The combined tree builds, passes its automated suites (including race-detector runs and real Kafka + Redis +
Postgres integration tests) and, after this review's fixes, has no known open correctness, data-loss or
compatibility defect that the evidence supports. It is **not** cleared for production. Conditions, all
documented in the runbook:

1. **Consumer group (audit F-07) — a production blocker, deliberately not changed here.** A naive rollout starts
   group `ws-gateway-prod` at the log tip and permanently skips the changeover window. Deploy with an explicit
   `WS_BROADCAST_GROUP_ID` equal to the live group (and verify committed offsets on all five topics first).
2. Create `ws.fanout.parked.v1` first (the gateway now refuses to start without it when parking is enabled).
3. Rehearse migration `0042`/`0043` on a staging copy (`ACCESS EXCLUSIVE` + 3 s `lock_timeout` vs an old replica's
   long Kafka-write claim) and roll `messaging-svc` one replica at a time.
4. Reload Prometheus (F-08) and verify the loaded rules/targets; the new alerts do nothing before that.
5. Staging evidence for the items in §6 (packaged desktop Origin, mobile Origin, soak at the 5,000-record bound,
   rolling deploy behaviour).
6. Routed mode stays **off**; §7 lists what must be true before it may be enabled.

## 2. Inventory (Stage 1)

* Branch `Prod-Sid`, HEAD `20f6311`; 102 changed paths (56 modified, 46 untracked at review start) — all backed up
  (tar + `git diff`) before any edit; nothing reset, cleaned or stashed (7 stale stash entries left untouched).
* Intended scope: `services/ws-gateway`, `services/messaging-svc` (Phase 1 outbox/DLQ), `packages/shared` +
  `packages/app` (client), `apps/desktop` (Origin), `infra/observability`, `infra/kafka`, `docs/`, `.env.prod.example`.
* **Outside the WebSocket scope, do not commit with it:** `package-lock.json` and `apps/desktop/package.json`
  (a `vitest` 4.1.9 → 4.1.12 bump and lockfile churn left by an unrelated session; `apps/extension` stanza removed).
* Scratch/secret scan: untracked files are source, tests, docs and migrations only; no keys, `.env` files, pid/JWKS
  scratch or generated artifacts. `.env` / `.env.prod` are git-ignored; `.env.prod.example` holds placeholders.
* Pre-existing, untouched formatting debt: `services/ws-gateway/internal/signal/signal.go`,
  `services/messaging-svc/internal/readcache/readcache.go` (`gofmt -l`).

## 3. Audit-finding status matrix

| Finding | Status in the tree | Evidence / remaining |
| --- | --- | --- |
| F-01 empty-Origin desktop rejection | **Fixed for rebuilt desktop** (`ws-origin.ts` supplies an allowed Origin; fail-closed rule unchanged) | needs rebuild/Store release; old installs stay rejected; packaged-app smoke and **mobile Origin unverified** |
| F-02 sockets die at token expiry | **Fixed** (server nudge + in-socket `auth.renew`, same-user/session checks; renewal that would shorten the session now refused) | staging: no presence flap, expiry closes flat |
| F-03 500 ms outbox tick | **Fixed** (LISTEN/NOTIFY wake + safety poll, migration 0042) | rolling-deploy lock behaviour needs rehearsal |
| F-04 task-inbox poison event | **Fixed** (bounded retry → encrypted dead letter, `redrive-dead-letters`); review fixed transient-vs-permanent classification and the gauge | Vault 401/403/404 are treated as infrastructure (held, not parked) — decision recorded in §4 |
| F-05 single-host topology | **Not addressed** (architecture/ops) | routed-mode prerequisites in §7 |
| F-06 deployed outbox quarantine | **Fixed in the tree** (HEAD `20f6311`); deployment-dependent | deploy this tree; verify image |
| F-07 gateway group loses events | **Intentionally unchanged** | **blocker** until §1.1 is followed; no seeding tool exists |
| F-08 stale Prometheus config | **Prepared, not performed** (rules + `delivery-svc` scrape job validated with promtool) | reload is a deploy step |
| F-09 live coupled to Redis | **Fixed** (live-first, commit watermark, deferral) | |
| F-10 presence O(N) | **Partly** (Redis reads ↓ via batching/snapshot sharing; frames still O(N)) | needs protocol change (deferred) |
| F-11 reconnect storm shape | **Fixed** (equal-jitter backoff, stable-socket reset, failed-replay sockets never "stable") | staging soak |
| F-12 serial fan-out | **Fixed** (writer pool, parallel chunks) | benchmark 7.8× on a synthetic store only |
| F-13 blocking `readLoop` | **Fixed** (dispatch-only loop, per-connection worker) | `auth.renew` shares the serial worker (§6) |
| F-14 unthrottled control frames | **Fixed** (token buckets, size caps, per-user hello budget) | limits derived from the shipped client; watch `ws_frames_rejected_total` |
| F-15 call connectivity / TURN | **Not addressed** (out of scope) | |
| F-16 internal-push trust | **Fixed in code** (signed, body-bound, single-use, role-scoped; legacy default off) | no compose scaffold for per-service seeds; recipient authorisation is a documented limitation; replay guard is per node |
| F-17 outbox head-of-line | **Was claimed fixed, was not for a missing topic — fixed in this review** (per-topic retry; row backoff counts row rejections; migration 0043) | regression tests incl. real Kafka |
| F-18 no end-to-end metrics | **Largely addressed** (stage metrics, replay outcomes, parking, paused/outstanding, route stuck/abandoned) | no client QoS |
| F-19 shutdown close reason | **Not addressed** (P3); shutdown *behaviour* improved (waits for cleanup/consumer) | |
| F-20 self-ack | Not addressed (P3) | |
| F-21 legacy P2P call stack | Not addressed (out of scope) | |
| F-22 inverted `occurredAt` vs cursor | Not addressed (structural); note `bad_request` rejects cursors >1 h ahead of the gateway clock | |
| F-23 JWT in `?token=` | Not addressed | |
| F-24 plaintext body in outbox/Kafka | Not addressed; **parked records extend exposure** (7 d, same data) | compliance review |
| F-25 doc drift | Partly corrected (stale comments/docs fixed here) | |
| F-26 orphan consumer groups | Runbook only; never deleted by this work | |

## 4. Confirmed defects and fixes (this review)

Found by independent read-only reviewers (client/lifecycle, durability/outbox, metrics/security) plus my own
checks; every fix was verified against the code, and each has a regression test unless stated.

| # | Defect | Fix | Regression test |
| --- | --- | --- | --- |
| 1 | An outbox row for a **missing topic** blocked the whole batch (kafka-go returns it as a whole-call error; tests had faked a per-row error) — platform-wide head-of-line (F-17) | `writeRows`: on a topic-level rejection retry one topic at a time; the rejected topic's rows get row-level deferral | `outbox_topic_rejection_test.go`, `…_db_test.go` incl. **real Kafka**; fails without the fix |
| 2 | Dead-letter backlog gauge always 0 (RLS) → `ConsumerDeadLettersPending` could never fire | count under the RLS bypass | `TestCountUnresolvedDeadLetters_SeesEveryOrgsRows` (2 orgs, least-privilege role) |
| 3 | Transient failures could be dead-lettered: infra retries consumed the event allowance; Vault failures lost their error chain and were classified "event" | only event-class failures count; `crypto.ErrUnavailable` keeps transport/5xx/429/401/403/404 as infrastructure (400/bad ciphertext/missing DEK stay permanent) | classification + projector tests |
| 4 | Row backoff exponent used whole-batch outage attempts (a row got the 300 s cap after a 5-min outage) | separate `row_rejections` counter (additive migration 0043) | `TestDrain_BackoffCountsRowRejectionsNotOutageAttempts` |
| 5 | `OutboxOldestEventStale(Critical)` counted backed-off rows → one rejected row paged CRITICAL "not delivering" | age over eligible rows only | `TestOutboxBacklog_OldestAgeIgnoresDeferredRows` |
| 6 | Client: the cursor was not frozen across a give-up **reconnect** — live events raised it and the next hello skipped the owed range | `owedCatchup` keeps the original cursor until a replay succeeds | `WsClient.replay.test.ts` |
| 7 | Client: `replayFailedOnSocket` never cleared after a successful retry → permanently inflated backoff on long sockets | cleared on `replay.done` (resets backoff if already past the window) | test |
| 8 | Client replay grace (10 s) < gateway hello budget → replayed events announced as live (toast storm) on a slow hello | grace 35 s | updated/added tests |
| 9 | Shutdown did not wait for connection cleanup → users stayed "online" (≤120 s) and the batcher had already stopped (O(N) immediate path) | `Server.GracefulShutdown`: close, wait ≤8 s, then stop batcher; `main` also waits for the consumer to stop | `TestGracefulShutdown_WaitsForPresenceToBeWithdrawn` (**mutation-checked**) |
| 10 | `auth.renew` could shorten the session / roll membership back (success metric even if not extended) | a renewal expiring before the held token is refused as `invalid` | `TestAuthRenew_TokenThatWouldShortenTheSessionIsRefused` |
| 11 | Presence batcher timer goroutine: an unrecovered panic would kill the process or wedge an org | guarded delivery | `TestBatcher_PanickingDeliveryDoesNotWedgeTheOrg` |
| 12 | Parking disabled (`WS_FANOUT_PARK_TOPIC=`) was an Info line; no check the topic exists | startup `AnnounceParking`: WARN + `ws_fanout_parking_enabled` + alert `WSGatewayParkingDisabled`; **refuse to start** if the broker says the topic is missing | **no automated test** (needs a broker; logic reviewed only) |
| 13 | `WSGatewayClientsNotRenewingTokens` fired permanently with `WS_TOKEN_RENEW_LEAD_SECONDS=0` | gauge `ws_token_renew_lead_seconds`; alert requires > 0 | promtool syntax only |
| 14 | Docs/comments wrong: `KEY-ROTATION.md` (peer pushes are not recoverable; no overlap; no compose scaffold), replay-guard "per node" comment (replay to another node is possible), Dockerfile "two binaries", Prometheus comment, 8 alerts missing from `OBSERVABILITY-ALERTS.md`, Phase 1/2 statements | corrected; corrections noted in the Phase docs | n/a |

Earlier in Phase 4 (separately reviewed and fixed, see that document): sticky health flag could park during an
outage (mutation-checked test), hello-deadline silence, retry cursor, backoff reset, legacy-client close reverted,
refusal counting, alert/scrape fixes.

Decision recorded (not a defect): Vault `401/403/404` are classed as *infrastructure* — operator-fixable and
affecting every event, so the projector holds the event rather than parking every task.

## 5. Security and data-integrity assessment

* **Offsets / durability.** Verified by reading and by real-Kafka tests: an offset is released only when every
  recipient is in Redis or in an acked (acks=all) parked record; the watermark commits only the leading finished run;
  crash windows (before park-ack, between park-ack and commit) re-read and are idempotent. At-least-once; no
  exactly-once claim. Routed and broadcast write identical outbox bytes with the same idempotent `ZADD`.
* **Redis failures:** bounded memory (5,000 outstanding records, 64-job inline channel, Retrier ≤ outstanding).
  Caveat: the bound counts records, not bytes — large-channel payloads × 5,000 against a 1 GiB container is **unsoaked**.
* **Push auth:** body-hash bound, single-use `jti`, ≤60 s lifetime, role from the verifying key with a role-to-event
  vocabulary split, replay check after signature verification, legacy auth default off, unparseable flag = false.
  Limits: no per-recipient authorisation (documented); replay guard is per node, in memory, constant audience
  (a captured request can be replayed to *another* node within its lifetime); one verify key per role, no overlap;
  with legacy auth on, an unparseable verify key falls back to unsigned.
* **Redrive tooling:** `outbox-redrive` and `redrive-dead-letters` run only via `docker exec` in the service containers
  (no separate credential or audit trail), dry-run by default, print counts/ids only, never payloads. **`outbox-redrive`
  writes whatever is on the parked topic into the named users' outboxes** — anyone who can produce to that topic can
  inject events; Kafka is PLAINTEXT with no ACLs, the same trust boundary as the main topics, so restrict produce
  access to the parked topic when ACLs exist.
* **Sensitive data:** the changed code logs no payloads/tokens/JWTs (park logs carry type, eventId, offsets).
  `consumer_dead_letters` stores payloads encrypted under the org DEK, unparseable events keep none, RLS enabled and
  forced. **Parked replay records hold the full outbox bytes unencrypted for 7 days** (same content as the main topics
  and the 24 h Redis outbox) — extends F-24 exposure.
* **Origin:** fail-closed empty-Origin rule intact; `file://`/`app://`/`null` allowed as before; Origin never replaces the JWT.
* **Environment:** all new variables have safe code defaults and are documented in `.env.prod.example`; defaults cannot
  make a service refuse to start except the deliberate missing-parked-topic check. `.env.prod.example` still ships
  `WS_ADVERTISE_ADDR=http://ws-gateway:8080` uncommented — a single-gateway deployment that copies it will log an
  ERROR at boot and reject self-addressed pushes (prod itself has it unset).
* **Migrations/replicas:** 0041–0043 additive; old binary ↔ new schema safe; new binary ↔ old schema cannot start
  (exits before the poller). Not tested: an old binary running against the 0043 schema beyond the existing
  insert/claim upgrade test.

## 6. Risks that need staging evidence (not confirmed defects)

* Packaged-desktop Origin end to end (only a fake server tested), Caddy forwarding `Origin`; **mobile Origin** (React
  Native derives it from the URL host; matches `WEB_ORIGIN` only if equal) — check for `ws origin rejected origin=…`.
* `auth.renew` shares the single serial per-connection worker with hello (≤30 s) and relay frames; under a slow
  dependency a young connection's renewal can wait past expiry. A priority lane would fix it; left as a decision.
* Only `hello` has a per-user budget (and it is keyed per org membership id); `auth.renew` / `message.ack` are
  per-connection only (up to 20 connections per user). A user with >6 devices reconnecting together gets 1013 on extras.
* Parking `Kafka down` blocks a Retrier worker up to 15 s (4 workers) — can starve unrelated deferred jobs during a Kafka outage.
* Redrive window is by *event score* (24 h), not parked time; base64 inflation makes ~675 KiB the real payload ceiling
  (`ErrTooLarge`, event stays owed).
* `ConsumerQuarantineSpike` needs 7 events (series created on first event); `ConsumerStuckOnOneEvent` can fire
  during a >5 min catch-up; no alert on `-1` ("database read failed") gauges; `WSGatewayRecipientsParked` stays up 24 h.
* Slow peer: closing a socket can wait ≤5 s, delaying hub removal/presence withdrawal.
* Same-key reordering after a per-row deferral; `AuthConsumer` still retries unclassified failures forever (pre-existing).
* 2-replica messaging gauges are identical per replica → duplicate (not missing) alerts.
* `GracefulShutdown`/consumer-wait and `AnnounceParking` are covered by one test / none respectively.

## 7. Routed mode (delivery-svc): remaining limitation and enabling conditions

Disabled by default (`WS_FANOUT_MODE=broadcast`; compose profile `routed`; `delivery-svc` exits without a signing key).
Its consumer is **serial** by design (live pushes need the same Redis as the outbox and per-node push order must
hold): one record that cannot be made durable stalls the partition set (`ws_route_stuck_seconds`, `WSRoutedConsumerStuck`);
refused recipients are parked after 3 refusals, routing lookups give up after 30 s (live push abandoned, outbox kept),
pushes retry 3× for retryable errors and shed per node when a queue fills. There is **no commit watermark** and no
concurrent processing. Before enabling: per-service secret wiring for signing seeds, per-replica advertise addresses,
`delivery-svc` offsets (first start is at the tip), a soak test at production rates, a scrape target and a proven
alert path, and a multi-gateway scrape job. (Full list: runbook §11.)

## 8. Consolidated test results (Stage 4)

Environment: scratch Redis 7.4 (`:16379`), Apache Kafka 3.9.0 KRaft with topic auto-creation **off** (`:19092`),
Postgres 17 (`:55440`) with a least-privilege `messaging_user` (NOSUPERUSER, NOBYPASSRLS — required, otherwise the RLS
tests fail on purpose) and a fresh database per Go package. All throw-away containers/images were removed afterwards.

| Check | Command (abridged) | Result |
| --- | --- | --- |
| ws-gateway format | `gofmt -l .` (services/ws-gateway) | only pre-existing `internal/signal/signal.go` |
| ws-gateway vet | `go vet ./...` | clean |
| ws-gateway build | `go build ./cmd/{ws-gateway,delivery-svc,outbox-redrive}` | ok |
| ws-gateway tests, race, real Kafka+Redis | `go test -race ./... -count=1` with `WS_GATEWAY_TEST_{KAFKA_BROKERS,REDIS_URL}` | **all 11 test packages pass** (incl. `server` 51 s with the 3 broker lifecycle tests, `fanout`, `router`, `durable`, `store`, `presence`) |
| messaging-svc format / vet | `gofmt -l .`, `go vet ./...` | only pre-existing `internal/readcache/readcache.go`; vet clean |
| messaging-svc tests | per package, fresh DB as `messaging_user`, `-race` for `internal/kafka` and `internal/store`, real Kafka for the poller test | **all 13 test packages pass** |
| Shared client | `tsc --noEmit -p packages/shared`; `vitest run src/ws-client src/types` | 0 errors; 84 tests pass (8 files) |
| App client | `tsc --noEmit -p packages/app`; `vitest run src/lib/reconnectResync.test.ts src/lib/queryBridge.resync.test.tsx` | 0 errors; 13 tests pass |
| Prometheus | `promtool check rules gateway.yml eventpipeline.yml`; `check config prometheus.yml` | 33 + 13 rules SUCCESS; config valid |
| Docker builds | `docker build -f services/ws-gateway/Dockerfile .`; `… messaging-svc/Dockerfile .` (private tags, removed) | both build; images contain `ws-gateway`, `delivery-svc`, `outbox-redrive` / `messaging-svc`, `gc-attachments`, `prune-event-tables`, `redrive-dead-letters`; both run as uid 10001. `delivery-svc` and `outbox-redrive` ship in the ws-gateway image |
| Config/migration consistency | scripted greps | migrations 0041–0043 present once each (pre-existing duplicate prefixes 0014/0022/0029 are in HEAD; ledger is by file name); every `WS_*` variable read by the gateway config is in `.env.prod.example` (except two long-standing defaults `DELIVERY_PORT`, `TB_MESSAGING_INTERNAL_BASE`); all five fan-out topics and `ws.fanout.parked.v1` are in `create-topics.sh` |
| CLI smoke | `outbox-redrive` dry run against the scratch broker; with the topic env empty; inside the built image | exit 0 / exit 2 / exit 2 as designed |

Regression tests were mutation-checked (fix removed → test fails) for: sticky health flag, graceful shutdown, and every
messaging-svc defect fix (reported by the fixing agent, who reverted each fix and observed the failure).

### Pre-existing failures (not caused by this work)
* `packages/shared` `notification.kinds.test.ts` — client list vs `notification-svc` Go constants (`MEMBERSHIP_GRACE_STARTED` …).
* `packages/app` (full run, taken before the client edits of this stage, which touch only `WsClient`): 5 failures in
  `Analytics.test.tsx` (4) and `chatFileActivityContext.test.tsx` (1) — files untouched by this work.
* messaging-svc suite passes only with the least-privilege role on **fresh** databases (a superuser/reused DB fails by design).

### Not run (and why)
* Full `packages/app` and full `packages/shared` vitest **after** this stage's client edits (time; the changed paths —
  `WsClient`, `events.ts`, `reconnectResync`, `queryBridge` — were covered by the targeted runs above and both `tsc` runs).
* `apps/desktop` type check and tests, the packaged Electron runtime, mobile type check/tests (baseline red; untouched).
* The business-transaction → outbox → poller stage against a *production-like* Postgres/Kafka pair as one flow
  (covered piecewise: outbox poller + real Kafka in messaging-svc, Kafka → consumer → Redis → websocket in ws-gateway).
* Load/soak, multi-broker or partition faults, Redis Cluster slot failure, a rolling deploy, real clients.
* A test of `AnnounceParking`/`CheckTopic` against a broker, and of the consumer-stop wait in `main`.

## 9. Production actions NOT authorised and NOT performed

No commit, push, deploy, image publish or tag; no write to any production database, Redis, or Kafka (no topic
creation, offset reset, group creation/deletion, or produce); no Prometheus reload or recreate; no production secret
read, created or changed; no routed-mode enablement; no F-07 migration; no `docker exec` into any `task-board-*`
container. Everything above ran against throw-away scratch containers. Still required, by an authorised operator and
after staging: create the parked topic, preserve consumer offsets, apply migrations, roll services, reload Prometheus,
distribute client builds.
