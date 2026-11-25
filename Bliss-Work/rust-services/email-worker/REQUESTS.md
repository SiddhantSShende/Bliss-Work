# email-worker: requests to the lead

Everything here is uncompiled/untested source (see the migration doc). Nothing below was applied.

## LOCK-EDITS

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

## SHARED-CRATE-REQUESTS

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

## NEW-CRATES-NEEDED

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

## QUESTIONS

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
