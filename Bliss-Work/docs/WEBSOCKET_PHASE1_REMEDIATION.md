# WebSocket Remediation — Phase 1

| | |
|---|---|
| **Date** | 2026-10-23 |
| **Branch / base** | `Prod-Sid`, working tree on top of `20f6311`. **Nothing here is committed or deployed.** |
| **Deployed today** | every prod container is image tag `e185cfd` (4 commits behind HEAD) |
| **Source audit** | [WEBSOCKET_ENTERPRISE_AUDIT.md](WEBSOCKET_ENTERPRISE_AUDIT.md) — findings F-01 … F-04, F-06 |
| **Production actions taken** | None that write. Read-only: `docker ps/logs`, Prometheus queries, aggregate `SELECT`s on `messagingdb` (see §9). |

---

## 1. Findings confirmed against the current tree

Each audit finding was re-verified in the working tree before any edit.

| # | Audit claim | Verified how | Result |
|---|---|---|---|
| F-01 | Desktop utilityProcess `ws` client sends no `Origin`; gateway rejects empty Origin | Re-ran a local probe with `ws@8.21.0` (no Origin header sent); `server.go:70` `if origin == "" { return false }`; `origin_test.go` asserts it; prod logs show 2,197 empty-Origin rejections/24 h | **Confirmed** |
| F-02 | `token.refresh.required` is only sent after a failed `auth.renew`; nothing initiates renewal, so every socket dies at JWT expiry (300 s) | `grep` of all senders in gateway + clients; prod logs: 455 of 513 disconnects were "token expired", socket lifetime p50 240 s | **Confirmed** |
| F-03 | Outbox ticker fixed at 500 ms | `kafka/outbox.go` at HEAD; DB measurement p50 159 / p95 425 ms (7 d, n=374) | **Confirmed** |
| F-04 | Task-inbox consumer wedged by "assignee has no projected email" | Code path traced (`apply` → inbox upsert OK → `DeliverTaskAssignmentMail` fails → `handleWithRetry` retries forever); prod: 2,537 failures/24 h, lag stuck on partitions 3 and 7; **21 of 52 `user_projection` rows have no email** (18 active) | **Confirmed — and broader than one user:** it is systemic |
| F-06 | Deployed outbox quarantines after 600 failed drains; HEAD removes the cap and adds migration 0040 | `git show e185cfd:…/kafka/outbox.go` has `maxPublishAttempts = 600`; HEAD diff `20f6311` removes it | **Confirmed** |

Two facts that changed the design:

* **The inbox row was never the problem.** For `task.assigned` the projector writes the inbox row first and only then the optional Mail-history record. The mail record failed, the event was retried forever, and the *partition* stood still. So "a missing optional email must not stop projection" was already true for the inbox row — the defect was unbounded retry on a failure about the event.
* **Migration 0040 is a no-op in production today.** The prod ledger ends at `0039_call_ring_invitation_state.sql`; `outbox` has 0 quarantined and 0 pending rows. (Dev stack ledger ends at 0037.)

---

## 2. Root causes and fixes

### 2.1 Desktop Origin (F-01)

**Cause.** The gateway's Origin policy was written for Chromium renderers (`null` / `file://`). The desktop's *only* real-time socket is opened by the Node `ws` client in `ws-process.ts`, which has no page and sends no Origin.

**Fix.** `DesktopWebSocket` (new `apps/desktop/src/main/ws-origin.ts`) subclasses `ws`'s `WebSocket` and always passes `{ origin: "file://" }`; `ws-process.ts` uses it as the `WebSocketImpl`. A subclass is needed because `WsClient` constructs sockets as `new Impl(url)` (the browser signature).

**Why `file://`.** The packaged renderer is loaded from disk (`windows.ts` `loadFile`), so `file://` is the scheme the app genuinely runs under, and the gateway already allows exactly this form in every environment (`desktopOriginRe = ^(file://.*|app://.*|null)$`). No gateway policy change, no new allowlist entry. The gateway is **unchanged** in this respect: empty and unapproved Origins are still rejected, and Origin is never a substitute for the JWT.

### 2.2 Token renewal (F-02)

**Cause.** A circular protocol: the client renews only on `token.refresh.required`; the server sent that only in answer to a *failed* renewal; the server closes at expiry.

**Chosen mechanism: server-initiated, one system.** The gateway already has the token's `exp` and a 20 s tick, and clients already handle `token.refresh.required`, so no client needs a timer (and no client clock matters). No competing client-side timer was added.

Protocol (`ws-gateway/internal/server/renew.go`):

```
server → client  token.refresh.required        at exp − WS_TOKEN_RENEW_LEAD_SECONDS (default 60 s),
                                               ≤ 3 times per expiry, on the ping tick
client → server  auth.renew {token}
server → client  auth.renewed {expiresAt}      accepted — socket untouched
server → client  auth.renew_failed {reason}    invalid | identity_mismatch | session_mismatch
```

* **Server.** `renewNudge.due()` is pure (clock passed in) and keyed on the expiry instant, so a renewed token resets the budget by itself. Success swaps `sess.claims` (an `atomic.Pointer`) after `reconcilePresence` — no close, no presence reset, no replay. A renewal must be the **same user** and, when the socket was opened by a refresh-token family, the **same session family** (`sid`); otherwise it is refused and the socket closed. (The session check is a tightening: previously a token from a different login of the same user could adopt a socket whose own session was later revoked, escaping the session-scoped revoke.) An invalid/expired token gets an explicit `auth.renew_failed{invalid}` and the socket survives with its current credentials. If the client never answers, the existing expiry close is the fail-secure backstop.
* **Client** (`packages/shared/src/ws-client/WsClient.ts`). One in-flight renewal per socket (duplicate requests are ignored). It reuses a newer token already in hand — the web app's own proactive refresh usually got there first — so the refresh token is not rotated twice; otherwise it calls `refreshToken()` (single-flight). `auth.renewed` clears the state. `invalid` → one retry with a freshly refreshed token; a second refusal, or `identity_mismatch` / `session_mismatch`, closes the socket so the ordinary reconnect authenticates from scratch (and learns of a dead session via `isDead`). A refresh that fails leaves the socket alone (the gateway reminds up to three times); if the session is dead it parks exactly as a handshake would. The ack timer and state are cleared on `close()`, on socket close, and when the socket is replaced; a renewal started for an old socket never writes to its replacement.
* **No status change, no resync.** A renewal emits no `reauth`/`closed`/`open` status, so `watchReconnectResync` (which fires on closed→open) does not run.
* **Observability.** `ws_token_renew_requests_total`, `ws_token_renewals_total{result}`, `ws_token_expiry_closes_total`; alert `WSGatewayClientsNotRenewingTokens`.

**Closing race found by the tests and fixed.** A close initiated *inside* a frame handler (the new refusals; also the existing buffer-full path) let `serveConn`'s deferred `cancel()` pre-empt `writeLoop`'s close frame, leaving the socket open until the client's own timeout. `serveConn` now delivers the close once itself (`closeFrameFor`) before cancelling. This also corrects the pre-existing identity-mismatch close.

### 2.3 Task-inbox consumer (F-04)

**Cause.** `handleWithRetry` retries forever by design (correct for outages — see below), and "assignee has no email" was classified as a transient race. In production it is a standing data gap.

**Fix** (`internal/kafka/task_projection.go`, `skip.go`, `internal/store/consumer_dead_letters.go`, migration **0041**):

| Failure | Behaviour |
|---|---|
| Applied | commit |
| Cannot ever succeed (malformed JSON, permanent DB error) | **park**, then commit (previously: log + counter only) |
| Infrastructure (connection/timeout/serialization/deadlock/resources/closed pool/context) | retried for as long as it lasts; **never parked** — the event is fine and parking needs the same database |
| Anything else that keeps failing (incl. missing assignee email) | `taskProjectorMaxAttempts` = 8 attempts (≈ 90 s with the existing 1 s → 30 s backoff), then **park**, then commit |

A parked event is written to `consumer_dead_letters` — consumer, topic, **partition, offset**, org, event id/type, reason code, truncated error text, attempts, first-failure time, SHA-256, and the **original payload encrypted under the org DEK** (task titles/descriptions are sensitive, same posture as `mail_messages`). If parking fails, the event stays uncommitted and is retried loudly — it is never dropped. A parked event is deliberately **not** marked consumed, so a re-drive runs the full handler. Re-parking the same coordinates is idempotent, refreshes the identity fields (a recreated topic reuses offsets) and reopens a resolved row.

The inbox row is still projected before the mail step, as before; a missing email now costs one bounded wait and one dead-letter row instead of a stalled partition.

**Underlying data gap (not fixed in code — it is production data).** 21 of 52 projected users have no email. auth-svc already has the repair: `POST /internal/users/reproject/{org}` re-emits `user.created` with the address. See §6.

**Repair tool.** `cmd/redrive-dead-letters` (built into the messaging-svc image as `/app/redrive-dead-letters`): dry-run by default, `-apply` re-runs parked events through the same handler (idempotent upserts), closes the rows that succeed, never prints payloads.

**Observability.** `messaging_consumer_retries_total{consumer,class}`, `messaging_consumer_quarantined_total{consumer,reason}`, `messaging_consumer_head_event_age_seconds` (the lag-*age* signal — an event stuck in retries makes it climb while offset lag barely moves), scrape-time gauges `messaging_consumer_dead_letters` and `messaging_consumer_lag`. Alerts `ConsumerStuckOnOneEvent`, `ConsumerDeadLettersPending`, `ConsumerQuarantineSpike`.

### 2.4 Outbox latency and reliability (F-03, F-06)

Preserved: the business row and its outbox row still commit in one transaction; claim is still `FOR UPDATE SKIP LOCKED`; quarantine of **oversized** rows stays (they are the only rows that genuinely cannot be published); no retry cap is reintroduced — HEAD's retry-forever is kept.

**Latency — wake-on-commit** (migration **0042** + `OutboxPoller`). A statement-level `AFTER INSERT` trigger on `outbox` runs `pg_notify('outbox_wake','')`; Postgres delivers it when the inserting transaction **commits**. Each publisher holds its own `LISTEN` connection (not one of the 10 pooled ones) and drains immediately. It is a **hint**: the table remains the record, the periodic poll (`OUTBOX_POLL_INTERVAL_MS`, default 500) still runs, a lost/coalesced notification costs at most one interval, and a publisher that cannot LISTEN (`OUTBOX_LISTEN=false`, a transaction-mode pooler, a dropped connection — re-established with backoff) behaves exactly as before. The trigger lives on the table, so replicas still running the old binary during a rolling deploy also wake the new ones. A burst coalesces into one drain; a full batch keeps draining (≤ 20 batches per wake).
Measured **in the scratch test environment** (local Postgres, fake broker): commit → publish ≈ 1 ms with the poll timer set to 1 h; the production baseline it replaces is p50 159 / p95 425 ms. This is not a production measurement — the end-to-end effect must be read from `messaging_outbox_publish_latency_seconds` after deploy.

**Reliability.**
* `Store.Drain` accepts a row-level outcome. kafka-go reports a partial failure as `WriteErrors`; previously that rolled back the **whole** batch, so one rejected row was re-claimed first on every tick and held back everything claimed with it. Now accepted rows are marked published and rejected rows get `publish_attempts+1`, `publish_error`, and — from the third rejection — `next_attempt_at` with exponential backoff (1 s doubling, capped at 300 s), all in the same transaction that holds their locks. Rows on backoff are skipped by the claim, so any number of them cannot occupy the claim window ahead of healthy rows, yet they are retried forever and never quarantined. A whole-call failure (broker unreachable, timeout) keeps the all-or-nothing rollback.
* `publishTimeout` (10 s) bounds the Kafka write and therefore how long the claim transaction/locks can be held.
* **Metrics:** `messaging_outbox_publish_latency_seconds` (database clock), `…_publish_failures_total{kind=batch|row}`, `…_wakeups_total{source=notify|poll}`, `…_listener_up`, and scrape-time gauges `messaging_outbox_pending`, `…_deferred`, `…_oldest_pending_age_seconds`. **Alerts:** `OutboxOldestEventStale` (>30 s, 2 m), `…Critical` (>300 s), `OutboxRowsRejectedByBroker`, `OutboxListenerDown`.

**Residual risk accepted.** `NOTIFY` makes concurrent committers that notify serialise briefly at commit (a Postgres property). At this system's write rate (hundreds of events/day) it is irrelevant; at many thousands of commits/second revisit (in-process signal, or `OUTBOX_LISTEN=false` plus a 20–50 ms poll — an index probe on `idx_outbox_unpublished` is cheap).

---

## 3. Files changed and why

**Desktop / shared client**
* `apps/desktop/src/main/ws-origin.ts` *(new)* — `DESKTOP_WS_ORIGIN`, `DesktopWebSocket`.
* `apps/desktop/src/main/ws-origin.test.ts` *(new)* — stock `ws` sends no Origin; `DesktopWebSocket` sends `file://`; that value matches the gateway's policy regex; arbitrary/empty do not.
* `apps/desktop/src/main/ws-process.ts` — use `DesktopWebSocket`.
* `packages/shared/src/types/events.ts` — `ControlFrame` gains `auth.renewed`, `auth.renew_failed`.
* `packages/shared/src/ws-client/WsClient.ts` — renewal state machine (replaces the inline handler).
* `packages/shared/src/ws-client/WsClient.test.ts` — 15 renewal tests.

**ws-gateway**
* `internal/server/renew.go` *(new)*, `renew_test.go` *(new)* — nudge logic, `handleAuthRenew`, tests.
* `internal/server/conn.go` — nudge on the ping tick; `auth.renew` delegates to `handleAuthRenew`; `pingInterval` const→var (test seam, as `heartbeatInterval` already is); close-race fix + `closeFrameFor`.
* `internal/server/server.go`, `internal/config/config.go`, `cmd/ws-gateway/main.go` — `WS_TOKEN_RENEW_LEAD_SECONDS` plumbing.
* `internal/metrics/metrics.go` — three counters.
* `internal/server/origin_test.go`, `origin_e2e_test.go` — bare `file://` pinned; missing Origin → 403; valid Origin + no/garbage/expired token → 401; bare `file://` + valid token → connects.

**messaging-svc**
* `migrations/0041_consumer_dead_letters.sql` *(new)*, `migrations/0042_outbox_wakeup_and_backoff.sql` *(new)*.
* `internal/store/consumer_dead_letters.go` *(new)*; `internal/store/outbox.go` (`Drain`, `RowFailure`, `PublishOutcome`, claim filter, `OutboxBacklog`, `ListenOutbox`; `DrainUnpublished` kept as a wrapper); `internal/store/mail_task_assignment.go` (`ErrAssigneeEmailMissing`).
* `internal/kafka/task_projection.go`, `skip.go`, `outbox.go`; `internal/config/config.go`; `internal/metrics/metrics.go`; `cmd/server/main.go` (gauges, poller options); `cmd/redrive-dead-letters/main.go` *(new)*; `Dockerfile` (builds/copies the tool).
* Tests *(new)*: `internal/kafka/task_projection_quarantine_db_test.go`, `internal/kafka/outbox_poller_db_test.go`, `internal/store/outbox_drain_db_test.go`, `internal/store/migrate_upgrade_db_test.go`.

**Ops / docs**
* `infra/observability/prometheus/rules/eventpipeline.yml`, `gateway.yml` — alerts above.
* `.env.prod.example` — `WS_TOKEN_RENEW_LEAD_SECONDS`, `OUTBOX_POLL_INTERVAL_MS`, `OUTBOX_LISTEN`.
* `docs/OPERATIONS.md` — the existing reproject example used `TB_INTERNAL_TOKEN`; the endpoint checks `AUTH_INTERNAL_TOKEN` (corrected).
* This document.

---

## 4. Backward compatibility

* **Installed desktop builds cannot be fixed server-side.** They send no Origin and will keep being rejected until the user installs a build containing `ws-origin.ts`. The only server-side mitigation would be accepting an empty Origin (possibly gated on a client-type credential) — which would weaken a deliberate fail-closed control for every client, so it was **not** done. Desktop 0.1.0 additionally cannot self-update (memory: baked GitHub feed on a private repo) and must be reinstalled. Mobile (React Native) was not changed or verified.
* **Old web bundles / old clients keep working.** They already answer `token.refresh.required` with `auth.renew`; they will log "dropped unrecognized frame" for `auth.renewed`/`auth.renew_failed` (unknown frames are ignored) and leave their status at `reauth` until the next reconnect (cosmetic; the only consumer of that status is the resync watcher, which ignores it).
* **New clients on an old gateway.** Never receive a nudge or confirmation; nothing changes for them (the ack timer is only armed after a send).
* **`auth.renew` refusals changed.** A failed renewal used to answer `token.refresh.required` (which could loop with a client that kept getting invalid tokens); it now answers `auth.renew_failed`. A renewal across session families is newly refused.
* **Schema.** 0041 and 0042 are additive (new table; nullable column without default; trigger). The previous app version's `INSERT` and claim `SELECT` run unchanged on the new schema (asserted in `migrate_upgrade_db_test.go`), so old and new replicas can overlap.

---

## 5. Security considerations

* Origin validation is not relaxed anywhere; tests pin empty and unapproved Origins to 403 and approved Origin + bad/missing/expired token to 401.
* Renewal re-verifies the token exactly as a handshake (signature, issuer, expiry), is bound to the same user and (new) the same session family, and refusals are explicit and coarse (no detail about *why* a signature failed). Tokens are never logged.
* `consumer_dead_letters` payloads are ciphertext under the org DEK; the table has `org_isolation` RLS (`apply_org_isolation`, FORCE) — verified in the rehearsal test; consumers and the re-drive tool run under bypass like the other cross-org background paths. The re-drive tool prints coordinates and ids only. Unparseable events store coordinates and a hash, not their bytes.
* `NOTIFY` carries no payload. The LISTEN connection is the same role/DSN as the pool.
* Not addressed (out of scope, still true): `/internal/push` trust model, merged secret env file, unthrottled control frames, token in the URL query.

---

## 6. Migration and deployment prerequisites (no step below has been executed)

### 6.1 Migration facts

| Migration | Effect | Locks / transaction | Idempotent | Applied where |
|---|---|---|---|---|
| `0040_outbox_retry_recovery.sql` (existing) | `UPDATE outbox` un-quarantines non-oversized dead-lettered rows | row locks on matching rows only | yes (re-run changes nothing further) | **Not applied in prod** (ledger ends 0039); prod has 0 such rows → no-op. Dev ledger ends 0037 |
| `0041_consumer_dead_letters.sql` | new table + partial index + RLS policy | none on existing tables | yes | new |
| `0042_outbox_wakeup_and_backoff.sql` | nullable column, trigger fn + `AFTER INSERT` statement trigger | brief locks on `outbox`; `SET LOCAL lock_timeout='3s'` so it fails fast (service restarts and retries) instead of queueing every message INSERT behind a mid-claim publisher | yes (`IF NOT EXISTS`, `OR REPLACE`, `DROP TRIGGER IF EXISTS`) | new |

`Store.Migrate` applies all pending files in **one transaction** under an advisory lock on the first replica to boot; the other replica then finds them applied. A rehearsal of the real path (0001–0039 pre-applied and ledgered, awkward `outbox` rows seeded, then `Migrate` ×2) passes: `migrate_upgrade_db_test.go`.

### 6.2 Procedure

1. **Pre-flight (read-only).** Confirm the prod ledger still ends at 0039 and count dead-lettered/pending outbox rows (`SELECT filename FROM schema_migrations ORDER BY 1 DESC LIMIT 3;` and `SELECT count(*) FILTER (WHERE dead_lettered_at IS NOT NULL), count(*) FILTER (WHERE published_at IS NULL AND dead_lettered_at IS NULL) FROM outbox;` in `messagingdb`).
2. **⚠ ws-gateway consumer group — read before deploying the gateway image.** HEAD's `docker-compose.prod.yml` sets `WS_BROADCAST_GROUP_ID` to default `ws-gateway-prod`, a group that **does not exist yet**; its first start begins at the log tip and skips events published during the changeover. This phase did not touch that and does not seed or alter any group. To avoid the gap, set `WS_BROADCAST_GROUP_ID=<the live group>` in `.env.prod` for the first rollout (the live group at audit time was `ws-gateway-14d9122b319f` — **re-read it from `kafka-consumer-groups.sh --list` / the gateway's hostname before use**), so the committed offsets are kept. The proper offset-migration plan is a separate item (audit F-07).
3. **Back up** (`make`/`scripts/backup-db.sh` per `docs/BACKUPS.md`) — 0040 mutates `outbox` (zero rows today).
4. **Build and deploy via the normal path (`make prod-deploy`).** Order: messaging-svc and ws-gateway are independent (the new gateway nudges only; old clients already answer; new clients tolerate an old gateway). Roll messaging-svc replicas one at a time; if a replica exits at boot with `lock timeout`, it is retrying a contended `ALTER` — it succeeds once the mid-claim publish finishes (≤ 10 s).
5. **Reload Prometheus** so the new rules load (rule files are read at reload; the running instance has not reloaded since 2026-09-29 — audit F-08). Until then the new alerts do not exist.
6. **Desktop:** ship a build containing `ws-origin.ts` through the normal release path.

### 6.3 Unblocking the already-stuck task events

On first boot of the new messaging-svc the wedged consumer retries each stuck event ≈ 90 s and **parks** it, then moves on — no manual unblock. The inbox rows already exist. Then repair the cause and replay:

```
# 1. give the assignees an address in user_projection (auth-svc already has it)
curl -fsS -X POST -H "X-Internal-Token: $AUTH_INTERNAL_TOKEN" \
  http://auth-svc:8001/internal/users/reproject/<orgId>      # per org; from inside the compose network (/internal is 404 at the edge)
# 2. see what is parked (dry run, prints coordinates only)
docker exec task-board-prod-messaging-svc-1 /app/redrive-dead-letters
# 3. replay and close the ones that now apply
docker exec task-board-prod-messaging-svc-1 /app/redrive-dead-letters -apply
```
Rows that still fail stay parked (exit status 1). If auth-svc itself has no address for a user, no mail-history record can ever be built for them; close those rows deliberately: `UPDATE consumer_dead_letters SET resolved_at = now(), resolution = 'no_address' WHERE consumer='task_projector' AND resolved_at IS NULL AND error LIKE '%has no projected email%';` (their inbox rows exist; only the optional mail copy is skipped).

### 6.4 Verification after deploy
* `ws_token_expiry_closes_total` flat; `ws_token_renewals_total{result="success"}` ≈ one per live socket per 5 min; gateway log "ws closing: token expired" gone; zero `ws origin rejected origin=""` from new desktop builds.
* `messaging_outbox_publish_latency_seconds` p50 in milliseconds; `messaging_outbox_wakeups_total{source="notify"}` dominant; `messaging_outbox_listener_up == 1` on both replicas; `messaging_outbox_oldest_pending_age_seconds` ≈ 0.
* `kafka-consumer-groups.sh --describe --group messaging-svc-inbox-tasks` lag back to 0 on partitions 3 and 7; `messaging_consumer_dead_letters` = parked count.

### 6.5 Rollback
Previous images keep working on the new schema. `OUTBOX_LISTEN=false` removes the LISTEN dependency (latency back to the poll interval; lower `OUTBOX_POLL_INTERVAL_MS` to compensate); `WS_TOKEN_RENEW_LEAD_SECONDS=0` disables nudges (old close-at-expiry behaviour). The trigger is harmless without listeners; to remove it: `DROP TRIGGER outbox_wake_after_insert ON outbox;`. 0041/0042 need no reversal.

---

## 7. Verification actually run

Scratch infrastructure (loopback only, removed afterwards): Redis 7.4 for the gateway tests; Postgres 17 with a least-privilege `messaging_user` (RLS applies) and a **fresh database per package**. No production system was written to.

| Component | Command(s) | Result |
|---|---|---|
| ws-gateway | `gofmt -l`, `go vet ./...`, `go build ./...`, `go test ./... -count=1` (`WS_GATEWAY_TEST_REDIS_URL` → scratch) | vet/build/tests pass. `gofmt` lists only `internal/signal/signal.go` (not modified by me). `go test -race` on the `server` package renewal/origin tests passes |
| messaging-svc | `gofmt -l`, `go vet ./...`, `go build ./...`, `go test` for all non-DB packages | pass (`gofmt` lists only `internal/readcache/readcache.go`, not modified) |
| messaging-svc `internal/kafka` | `go test ./internal/kafka/ -count=1` on a fresh DB; again with `-race`; again on the reused (dirty) DB | pass all three |
| messaging-svc `internal/store` | `go test ./internal/store/ -count=1` on a fresh DB (79 s); `-race` on the outbox subset | pass (including the two mail tests the memory notes flag as DB-state-dependent, which pass on fresh DBs) |
| `packages/shared` | `tsc --noEmit`; `vitest run` | tsc clean. 160/161 pass; **1 failure** `src/api/notification.kinds.test.ts` (compares `NOTIFICATION_KINDS` with `notification-svc/internal/events/events.go`; neither file touched; not baseline-run, so "pre-existing" is inferred from that) |
| `apps/desktop` | `tsc --noEmit`; `vitest run` | tsc clean. 377/377 tests pass; **3 files cannot load** (`notifier*`, `notification-open`, `notification-read-state`): the Electron binary is not installed in this environment (`failed to create destination …/electron/dist`) |
| `packages/app` | `tsc --noEmit`; `vitest run` (two full runs) | tsc clean. Run 1: 5 failures / 2 files; run 2 (limited workers): 2187/2191 pass, **4 failures, all in `src/routes/Analytics.test.tsx`** (untouched). A third attempt was OOM-killed (exit 137) before reporting |
| ESLint | `eslint` on the changed TS files | clean |
| Repo checks | `scripts/check-migrations.mjs`; `check-migration-backcompat.mjs --files` on 0041/0042; `check-alertmanager-prod.mjs`; `promtool check rules` on both rule files (in the pinned `prom/prometheus:v3.1.0` image) | all OK. The un-scoped backcompat run reports `BLOCKING` only for old, already-shipped auth/integrations/task/messaging migrations |

New tests (all passing): gateway — nudge logic (controlled clock), renew-then-outlive-original-expiry, un-renewed close at expiry, bounded requests (exactly 3), invalid/expired/garbage/wrong-signature renewals refused with the socket kept, identity and session mismatch refuse-and-close, Origin matrix; client — 15 renewal cases (same-socket renewal with no status change/second hello, reuse of a newer token, single flight, re-arm after confirmation, old-gateway ack timeout, one retry then close + reconnect with a fresh handshake token, terminal reasons, refresh failure keeps the socket, dead session parks, close-in-flight leaves no timers, no write to a replacement socket); desktop — Origin header actually sent; projector — missing email → inbox projected + parked after exactly N attempts with the payload preserved byte-for-byte, poison event does not block the next, infrastructure failure retried 10+ times and never parked, malformed/permanent parked, re-drive after backfill creates the mail record and is idempotent, quarantine idempotent/reopen/identity-refresh, error classification table; outbox — row-level rejection with backoff then recovery, deferred rows cannot starve the queue, 700 consecutive broker failures strand nothing and recover, 4 concurrent workers publish 300 rows exactly once, interrupted worker leaves rows for the next, backlog gauge query, NOTIFY fires on commit and not before, wake-on-commit with a 1 h timer, timer-only fallback, startup backlog, one rejected row, publish-timeout bound, two replicas exactly-once, migration rehearsal.

### Not run, and why
* **Real Kafka.** The publisher tests use a fake broker. The `kafka.WriteErrors` partial-failure shape is taken from the kafka-go source/type, not observed from a real broker.
* **Real Electron / real gateway handshake.** The Origin behaviour is verified at the `ws` library level plus gateway handler tests; I did not launch the packaged app or connect to production.
* **Browser end-to-end of renewal** (live token expiry in a real tab) — covered by unit/protocol tests only.
* **`docker build` of the messaging-svc image** (new `redrive-dead-letters` binary): `go build ./...` compiles it; the image build itself was not run.
* **Mobile**: typecheck is red at baseline in this environment (1,726 errors, none in ws-client paths); no mobile tests run.
* **Load / failure injection at scale** (audit §17) — out of this phase.

---

## 8. Remaining risks and deferred audit findings

Unchanged by this phase (explicitly out of scope): persistent gateway Kafka group / offset seeding and orphan-group cleanup (F-07 — **but see §6.2 step 2**); Prometheus config reload (F-08 — needed for the new alerts); presence fan-out and `presence.offline` debouncing (F-10); reconnect-storm shape, including `attempt` resetting on `onopen` (F-11); Redis-coupled fan-out and serial per-recipient writes (F-09, F-12); blocking calls inside `readLoop` and unthrottled control frames (F-13, F-14); LiveKit/TURN/call telemetry (F-15, F-21); `/internal/push` trust model (F-16); single-host topology (F-05); misleading shutdown close reason (F-19).

New or residual:
* **Systemic missing emails.** 21 of 52 projected users have none; until `reproject` is run, every new assignment to them will take the bounded-retry-then-park path (≈ 90 s of delay for that partition each time, one dead-letter row each). Running `reproject` first is strongly advised.
* **Per-key order on a rejected row.** A row on backoff is published after later events with the same Kafka key. Applies only to rows Kafka rejects individually; clients order messages by `seq`.
* **A genuinely transient event-class error** (not matched as infrastructure) is parked after ~90 s rather than retried forever; it is preserved and re-drivable, and `ConsumerDeadLettersPending` surfaces it.
* **Old clients** log a warning per renewal until updated.
* **Prod Prometheus** has not reloaded since 2026-09-29, so rate-based alerts for the 2-replica services remain unreliable even after the rules load (audit F-08).
* **HEAD ≠ deployed:** these changes sit on top of the undeployed `20f6311` (retry-forever outbox, `0040`, group-id default). They ship together.


---
### Correction recorded by the consolidated review (2026-10-23)
Phase 1 stated that an outbox row for a topic that does not exist is deferred per row and no longer blocks the queue (F-17). That was **not true for the real Kafka writer**: kafka-go returns `UnknownTopicOrPartition` as a whole-call error, not per-message `WriteErrors`, so the whole batch was rolled back and re-claimed in order on every wake. The tests faked a per-row error. Fixed in the consolidated review (`OutboxPoller.writeRows` retries one topic at a time; regression tests include one against a real broker). Also fixed there: the dead-letter backlog gauge read 0 (RLS), transient Vault/DB failures could park task events, the row-backoff exponent counted outage attempts (migration `0043_outbox_row_rejections.sql`, additive), and the stale-event alerts counted backed-off rows. See `docs/WEBSOCKET_CONSOLIDATED_REVIEW.md`.
