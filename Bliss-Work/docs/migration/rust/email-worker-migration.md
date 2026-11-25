# email-worker Python-to-Rust migration

Status: **SOURCE_WRITTEN_UNCOMPILED** (inventory entry 4). Everything under `rust-services/email-worker/` was written
without a compiler and never compiled, linted or executed; no test has run; no differential or parity claim is made.
"Intended to match legacy `file:line`" is the strongest statement made anywhere. The only things that cannot work
until the lead acts: the SMTP transport (needs the `lettre` crate, see `REQUESTS.md`) and the workspace/lock edits.

## Legacy inventory

`services/email-worker` is a pure Kafka consumer: no HTTP server, no port, no `/metrics`. One process, two consumers
(`app/__main__.py`), one database (`emaildb`: `email_consumed`, `mail_transport`, `schema_migrations`), calls to auth-svc,
messaging-svc and integrations-svc internal APIs (each with its own `X-Internal-Token`), Redis (presence read only), SMTP.

| Legacy | Role | Rust | Status |
|---|---|---|---|
| `app/__main__.py` | two consumers, single signal handler, heartbeat reset | `runtime.rs`, `main.rs`, `stop.rs` | written |
| `app/config.py` | env settings, prod fail-closed validator | `config.rs` | written |
| `app/worker.py` `EmailWorker` | `auth.events` (group `email-worker`, earliest): invite, reset, verify, support, org-delete x3, billing notice; claim/fetch-secret/send/mark-sent; poison DLQ | `worker.rs` | written |
| `app/relay_consumer.py` `RelayConsumer` | `messaging.events.v1` + `task.events.v1` (group `email-worker-relay`, latest): message.created (presence-gated), task.assigned, mail.outbound; reaper; transport decision; attachments | `relay.rs` | written |
| `app/mailer.py` | aiosmtplib send, 5 attempts, 5xx permanent, header/filename sanitising, address validation | `mail.rs` (+ `logsafe.rs`) | decision logic written; wire = `MailTransport` trait |
| (aiosmtplib / `email.message`) | SMTP + MIME | `lettre_transport.rs` behind feature `smtp-lettre` (default) | **IMPLEMENTED 2026-11-25** (lettre 0.11.24; compiled, clippy-clean, 8 loopback tests). Not exercised: real STARTTLS/implicit-TLS handshakes, Mailpit, Jinja goldens |
| `app/templates.py`, `templates_billing.py` | Jinja2 mail bodies | `templates.rs`, `templates_billing.rs` | written |
| `app/templates_invite.py`, `templates_relay.py`, `templates_user_mail.py`, `templates_env.py` | dead duplicates (imported by nothing) | not ported | n/a |
| `app/provider_mail.py` | integrations-svc `/internal/mail/send`, non-idempotent retry, breaker, 409 handling | `clients.rs` `HttpProviderMail`, `resilience.rs` | written |
| `app/attachments.py` | budget + streamed fetch from messaging-svc | `attachments.rs`, `clients.rs` `HttpAttachments` | written |
| `app/presence.py` | Redis `presence:u:<id>` ZCOUNT, 70 s staleness, fail-open | `presence.rs` | written (ZRANGEBYSCORE emulation) |
| `app/internal_ids.py` | UUID path-segment validation | `clients.rs` `uuid_path_segment` | written |
| `app/log_safety.py` | recipient hash, address redaction | `logsafe.rs` | written |
| `app/healthcheck.py` | file heartbeats, `HEALTHCHECK` | `health.rs`, `main.rs healthcheck` | written |
| `app/migrations.py` + `migrations/0001..0005` | locked, ledger-backed runner (`taskboard:email-worker:migrations`) | `runtime.rs` -> `bliss_db::migrate::run_with_lock_key`; SQL files NOT copied (Dockerfile copies the legacy directory) | written |
| `app/tracing.py`, shared `tracing`, `kafka_security`, `kafka_stuck_metrics`, `resilience` | OTel, Kafka TLS/SASL, gauges, retry/breaker | not ported (OTel) / `bliss-kafka` / `bliss-kafka::stuck` / `resilience.rs` | see differences |
| `Dockerfile` | python image, `-m app.healthcheck` | `Dockerfile`, `Dockerfile.dockerignore`, `deploy/` | written |
| 28 test files | behaviour specs | inline unit tests + `src/testkit.rs` fakes + `tests/postgres.rs` (ignored) | written, never run |

## Consumers (contract, all copied from legacy)

| | Invite worker | Relay |
|---|---|---|
| Topics | `auth.events` | `messaging.events.v1`, `task.events.v1` |
| Group | `email-worker` | `email-worker-relay` |
| `auto.offset.reset` | earliest | latest |
| Commit | manual, after the whole batch; seek-back to batch start on any transient failure, 2 s backoff | same; partitions of a batch concurrently (`RELAY_MAX_CONCURRENCY`, 16), one partition strictly in order |
| Dedup | `email_consumed (event_id, recipient_id)` claim BEFORE send; 3-state claim (claimed / duplicate / error) | same table, owner `relay`; a pending row is left for the reaper |
| DLQ | `email-worker-dlq`, after 3 consecutive failures per event id (1 for a permanent SMTP 5xx) | same topic; allow-listed envelope |
| Heartbeat file | `invite.heartbeat` | `relay.heartbeat` |
| Stuck-consumer gauges | added (`kafka_consumer_*`, service `email-worker`) | added |

Outbound producer: only the DLQ. No Redis writes. SMTP: envelope sender = `SMTP_FROM` always; one envelope recipient per copy.

## Behaviour reproduced (selection; each intended to match the cited legacy)

* Claim key `inviteId or userId or ownerUserId or recipientUserId`, else event id (`worker.py:243-251`); claim uses the slim
  event, each handler's mark-sent key comes from the fetched payload.
* Secrets: `outboxId` -> `GET /internal/outbox-events/{id}`; 404 = permanent (mark handled); other = transient
  (`worker.py:274-289`, `313-333`). There is NO decryption in email-worker (the secret is fetched in clear from auth-svc).
* Permanent SMTP rejection -> dead-letter on first failure (`max_failures=1`); notices record `attempts`, address-scrubbed
  `last_error` (200 chars) and `state='failed'` (`worker.py:584-641`, migration 0005); `failed` rows are re-claimable.
* Relay: self-send guard before claim; presence gate for `message.created` only, grace window from `occurredAt`
  (`min(threshold, threshold-age)`, >= 0), second presence check, shutdown mid-wait releases the claim and returns false;
  recipient must be verified, active, same `orgId`; sender reply-to only if verified + same org; circuit-open auth-svc ->
  skip a chat notice, retry a task; `mail.outbound`: no presence, no lookup, `(eventId, mailId)` key, attachments budget +
  named skipped files, provider-mailbox transport decided by the `providerCopy`, recorded first-wins with `covered_envelopes`,
  local-member copy still relayed, 409 never relayed over SMTP, bounded retries (cap 3 for 409, max(3, 30) otherwise).
* Every failure path after a claim settles the claim (`retry_or_dlq`): release on retry, terminal `sent` after the DLQ.
* Reaper: every 30 s, `pending AND owner='relay'` older than `max(OFFLINE_THRESHOLD_SECONDS, 180)` s and not in-flight in
  this process -> DELETE (never flips to sent).
* Config: aliases, defaults, prod fail-closed messages (`config.py:187-214`).

## D-02: what is implemented and what is blocked

D-02 is OPEN (`decisions/D-02-email-notification-tenant-isolation.md`, `analysis/d01-d02-security-model.md`).

**Implemented exactly as legacy, behind `ports::EmailStore` / `pg_store::PgStore`:** the five migrations unchanged (no RLS
policy, no org column, no schema change, no backfill); every statement is a global coordination-key query ported from
`worker.py` / `relay_consumer.py` (`claim`, `mark_sent`, notice status, relay claim/is_sent/mark_sent/release/touch,
reaper select+delete, transport read/record). `bliss-db` has no unscoped transaction, so each statement runs in
`begin_system(SystemPurpose::CrossOrgWorker)`, which on these tables sets a GUC no policy reads (changes nothing).
Tenant separation remains the application checks: `event.orgId == recipient.orgId` (and sender's), verified/active
recipient, in `relay.rs` `send_for_event` (legacy `relay_consumer.py:1281,1318`). The claim precedes the org check, as in
legacy (a global dedup record, not an org-attributed row).

**Blocked on D-02 (not implemented, nothing invented):**
1. Any `org_id` column / RLS policy / `FORCE RLS` / tenant-scoped access for `email_consumed` or `mail_transport`
   (decision form row 1; option B needs a schema change and a historical-row policy).
2. Retention / expiry of `mail_transport` (holds recipient addresses in `covered_envelopes`) and `email_consumed` rows
   (rows 2-3 and question 12): no pruning job exists in legacy and none was added.
3. Org-deletion behaviour: no `org.deleted` consumer exists in legacy (billing/email keep rows); none added.
4. Validating the event's org BEFORE the claim (D-02 recommendation) would change claim/retry semantics; kept as legacy.
5. `bliss-db` startup `require_forced_rls` for these tables: deliberately NOT called (there is no policy to require).
Replacing `PgStore` is the only code change an option-B answer implies.

## Differences from legacy (every one deliberate or unavoidable)

* **SMTP transport**: no SMTP/MIME crate in the lock; trait + `lettre` reference adapter; binary refuses to start without it.
* **Logging**: `tracing` JSON instead of structlog; event names and the redaction (address -> hash/`<email>`) are kept.
* **OpenTelemetry** (spans, Kafka `traceparent` extract/inject) not ported (same as other migrated services).
* **Kafka security** uses `bliss-kafka` `SecurityConfig` (Go `kafkaauth` contract): same variables and accepted values as the
  Python `kafka_security`; error TEXT differs (`kafkaauth: ...` vs `KAFKA_SECURITY_PROTOCOL='X'; want ...`). Clients are
  rdkafka (ADR deviation D-10 applies to this service too).
* **Batching**: `recv_batch(100, 250 ms)` instead of aiokafka `getmany`; a lone message may wait up to 250 ms.
* **DLQ**: serde compact JSON (no `", "` separators, UTF-8 not `\u` escapes); message key = event id (legacy: none); no
  `traceparent` header.
* **Time**: all parsing/formatting through PostgreSQL (`::timestamptz`, `to_char`); a timestamp without an offset is taken
  as UTC (Python's naive handling); an unparseable one yields the legacy fallback (raw string / "" / 0 wait). A database
  failure while formatting is a transient event failure (legacy had no DB in that path).
* **Presence**: `ZRANGEBYSCORE` emptiness instead of `ZCOUNT`; 2 s Redis timeouts (redis-py: none).
* **HTTP timeouts**: reqwest per-request timeouts are totals (httpx: per phase); attachments use per-read timeouts.
* **Pools**: one `bliss-db` pool of `4 + max(4, relay_max_concurrency // 2)` for both consumers (legacy two pools); 30 s
  `statement_timeout` (legacy none); privileged-role refusal outside `TB_ENV=development` (see QUESTIONS 6).
* **Migrations** run once at startup before both consumers (legacy: from the relay consumer only).
* **`RELAY_MAX_CONCURRENCY` < 1** is clamped to 1 (legacy `Semaphore(0)` would deadlock).
* **Python `str()`** of non-string event fields is approximated for containers (JSON text instead of repr).
* **Health**: PID-1 check is "argv[0] is `email-worker`" (legacy matched `-m app`).
* **Metrics**: parity = no listener by default; stuck gauges recorded always, served only if `METRICS_PORT` is set.

## Legacy observations kept as-is (flagged for the owner, see `REQUESTS.md` QUESTIONS)

* Invite-worker DLQ is a deny-list (5 secret fields): invitee/user `email` and the unredacted error text reach Kafka.
* A non-UUID `eventId` wedges the partition (claim error is retried forever, uncounted).
* DLQ publish failure is swallowed and the offset still advances (event lost; the `email-worker-dlq` alert cannot fire).
* `mark_sent` failure after a successful send is logged only (a redelivery can send twice: the documented unavoidable window).
* `docs/operations/OWNER_GOVERNANCE.md` is absent from this tree.

## Files (all uncompiled)

`rust-services/email-worker/`: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `REQUESTS.md`, `deploy/docker-compose.rust.yml`,
`src/{lib,main,runtime,config,ports,worker,relay,mail,lettre_transport,templates,templates_billing,clients,attachments,presence,
dlq,health,kafka_loop,logsafe,pyval,resilience,stop,metrics,pg_store,testkit}.rs`, `tests/postgres.rs`,
`tests/run-postgres-tests.sh`. `lettre_transport.rs` is compiled with feature `smtp-lettre`, which is a DEFAULT feature (and passed explicitly by the Dockerfile).

## Remaining / not done

1. Lead: workspace member, `Cargo.lock` entries, `lettre` decision (REQUESTS.md). 2. First compile + `clippy -D warnings` +
unit tests (expect fixes: nothing here has seen rustc). 3. Run `tests/run-postgres-tests.sh`. 4. A differential harness
against the Python worker (Kafka + Mailpit + fake auth/messaging/integrations, comparing sent messages and `email_consumed`
rows) was not written. 5. Real-broker runs of the consume loop (rebalance, seek-back, reaper races) are untested.
6. Template byte-equality against Jinja output was reasoned, not diffed: generate goldens with the Python templates.
7. D-02 owner answers (above).
