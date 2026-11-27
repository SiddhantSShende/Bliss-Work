# email-worker Python-to-Rust migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/email-worker/REQUESTS.md` | [email-worker: requests to the lead](#merged-record-email-worker-requests-to-the-lead) | `2eaf35228881ace9` |


> **Update 2026-11-26 (verified against the repository).** the captcha/`lettre` blockers described below were resolved on 2026-11-25 (`rust-services/email-worker/src/lettre_transport.rs` and `rust-services/auth-svc/src/captcha*.rs` exist), and the deploy-configured/running state of this service is in [Current state at a glance](MIGRATION_STATUS.md#current-state-at-a-glance-verified-2026-11-26). The reference below to ADR deviation D-10 is a resolved item.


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

D-02 is OPEN (`OWNER_DECISIONS_REGISTER.md` (section "Merged record: D-02 — Email and notification data isolation"), `MASTER_MIGRATION_AUDIT.md` (section "Merged record: D-01 / D-02 security model: facts for the owner decision")).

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


---

## Merged record: email-worker: requests to the lead

> **Former file:** `rust-services/email-worker/REQUESTS.md` (last modified 2026-11-25, SHA-256 `2eaf35228881ace9…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Everything here is uncompiled/untested source (see the migration doc). Nothing below was applied.

### LOCK-EDITS

New workspace member `email-worker` (package `email-worker`, lib `email_worker`, bin `email-worker`). Its manifest adds
only crates that are ALREADY in `Cargo.lock`; the lead must add the package entry and its dependency list by hand.

Dependencies of `email-worker` (all already locked):

* path crates: `bliss-config`, `bliss-db` (feature `system-scope`), `bliss-kafka`, `bliss-redis`
* `base64 = "0.22"` (provider mail attachments), `futures-util = "0.3"` (`default-features = false`, feature `alloc`:
  `join_all`), `getrandom` (workspace), `metrics-exporter-prometheus = "0.16"` (opt-in `/metrics`), `reqwest`
  (workspace), `serde_json` (workspace), `sha2` (workspace), `sqlx` (workspace), `thiserror` (workspace), `tokio`
  (workspace, `signal`; dev: `test-util`), `tracing` (workspace), `tracing-subscriber = "0.3"` (`env-filter`, `json`),
  `uuid` (workspace)
* NOT used (deliberately): `chrono`/`time` (D-C1), `regex`, `async-trait`, `rand`.

Root `Cargo.toml`: add `"email-worker"` to `[workspace] members` (the comment there already lists it as phase 3).
Feature `smtp-lettre = ["dep:lettre"]` is a DEFAULT feature (lettre 0.11, approved 2026-11-25); see NEW-CRATES-NEEDED (resolved).

### SHARED-CRATE-REQUESTS

1. `bliss-redis`: add `zcount(key, min, max)`. The presence gate is `ZCOUNT presence:u:<id> <now-70s> +inf > 0`
   (legacy `presence.py`); today it is emulated with `zrangebyscore` and an emptiness test (same answer, transfers the
   members). Low priority.
2. `bliss-redis`: a `RedisConfig` constructor for non-guard callers (e.g. `RedisConfig::with_timeouts(url, connect,
   response)`). email-worker builds the struct literal with 2 s timeouts; redis-py had no timeouts and the 250 ms guard
   default would turn a slow Redis reply into a skipped email.
3. `bliss-kafka`: a `Producer::publish` without a key, or a documented empty-key behaviour. The DLQ sink uses the event id
   as key (legacy sent no key).
4. `bliss-kafka` `Consumer`: a `commit` that reports asynchronous commit failures (today `CommitMode::Async` errors are
   not observable, so a failed commit looks like success). Same limitation as sticky-svc/telemetry-svc.
5. `bliss-db`: an explicit "no tenant" scope for tables that are not tenant data (D-02 outcome "worker-only operational
   state"). Today `begin_system(CrossOrgWorker)` sets `app.bypass_rls`, which these tables ignore.
6. `bliss-resilience` (new shared crate, optional): `retry_async` with the Python `idempotent=False` mode exists in
   `email-worker/src/resilience.rs` and not in `bliss-auth`'s copy; integrations-svc/messaging callers may want it.

### NEW-CRATES-NEEDED

* **`lettre` (SMTP client + MIME builder)**: RESOLVED 2026-11-25 (owner approval, Q-LETTRE). `lettre = { version = "0.11",
  optional = true, default-features = false, features = ["builder", "smtp-transport", "tokio1", "tokio1-rustls", "ring",
  "rustls-native-certs"] }` (matches the workspace's rustls + ring + native-roots stack); `smtp-lettre = ["dep:lettre"]`, enabled
  by default and passed explicitly in `Dockerfile`. Lock delta: +6 packages (async-trait, email-encoding, email_address, lettre
  0.11.24, nom 8.0.0, quoted_printable), no other change. `src/lettre_transport.rs` compiles, is clippy-clean and is tested against an
  in-process loopback SMTP server. Without the feature the binary still refuses to start (`mail::build_transport`) rather than drop
  mail. aiosmtplib specifics kept: implicit TLS on 465, STARTTLS required on 587 or `SMTP_STARTTLS`, otherwise opportunistic,
  AUTH only with a username, 20 s timeout, explicit envelope sender/recipient, per-recipient 5xx classification.
  INTENTIONAL SECURITY DEVIATION: configured credentials force STARTTLS (legacy would send them in cleartext to a server that did not
  offer it). Not yet exercised: real STARTTLS/implicit-TLS handshakes, AUTH over TLS, the 20 s timeout.

### QUESTIONS

1. **D-02** (open): see the migration doc "Owner-decision blockers". Implemented as legacy (global, no org); asks for
   the answers to D-02 questions 8-12 before any schema/RLS change.
2. **Metrics scrape**: the legacy has no `/metrics` and `infra/observability/prometheus.yml` says "NOT SCRAPED". The Rust
   worker publishes the shared stuck-consumer gauges and serves them only if `METRICS_PORT` is set. Should a scrape
   job (and the compose port exposure) be added when the Rust worker replaces it? (Outside this assignment's dirs.)
3. **DLQ content (legacy observation, NOT changed)**: the invite-worker DLQ envelope strips only five secret fields, so
   the invitee/user `email` of invite/reset/verify events and the UNREDACTED error text reach Kafka. Legacy tests assert
   the `email` survives. Do you want the relay's allow-list applied to the worker too (a behaviour change)?
4. **Non-UUID event ids** wedge a partition in the legacy worker (claim -> DB error -> retry forever, never counted).
   Reproduced exactly (ids are bound as text and cast in SQL). Fix (skip/DLQ after N) is a behaviour change: approve?
5. **`docs/operations/OWNER_GOVERNANCE.md`** (named in the assignment and in `authorization.yml`) does not exist in this
   working copy; the `email_consumed.state='failed'` semantics were taken from migration 0005 and `worker.py` instead.
6. **Privileged-role refusal**: `bliss-db` refuses a superuser/BYPASSRLS role unless `TB_ENV=development`. The legacy worker
   had no such check and the live attributes of `email_user` are unknown (security-model analysis). Confirm `email_user`
   is NOSUPERUSER NOBYPASSRLS before cutover, or the Rust worker will not start.
7. **Python `sslmode`**: legacy turned any non-`disable` sslmode into a verifying context (`require` behaved as
   verify-ca); sqlx's `require` does not verify. Production requires `verify-full` (enforced), so only non-prod differs.
