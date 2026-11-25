# Next validation plan (consolidated, dev host only)

Nothing in this plan has been run. It starts only when (a) the isolated development host is confirmed, (b) the working copy has been transferred and reconciled with the production tree, and (c) the user authorizes validation explicitly. Production deployment is a separate, later authorization. Never run any of this on Blisswork-prod.

## 0. Preconditions
1. Transfer the working copy (not the frozen snapshot) to the dev host; reconcile with the repo's uncommitted production-side changes (`docker-compose.prod.yml`, `scripts/prune-event-tables.sh`, sticky-svc `auth.py`). Decide which legacy `auth.py` sticky-svc must match.
2. Owner answers (or recorded signed deferrals) for the decisions that gate validation scope: D-01, D-02a/b, BW2-03, D-06, D-T1, D-C1, D-I1..D-I10, region-bridge. Validation can start without them, but each service's result is then valid only for the legacy-reproducing default.
3. Regenerate `Cargo.lock` with the pinned toolchain (`cargo generate-lockfile` / `cargo metadata --locked` will fail first on the hand-edited lock — expected). Review the diff against the hand-edited version: 401 packages, 29 workspace members, new entries for auth-svc, billing-svc, email-worker, notification-svc, messaging-svc, and dependency-list edits for sticky-svc and integrations-svc. Confirm the `redis` feature `tls-rustls-insecure` (added to `bliss-redis`) exists in redis 1.8.2 and pulls no new package.

## 1. Compile gate (fix-forward loop, per crate in dependency order)
`cargo check --workspace --locked` → `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` → `cargo fmt --all -- --check`. Expect many errors: roughly 69,000 new lines of Rust (plus edits to ~67 existing files) were never seen by rustc. First suspects named by the authors: `RDKafkaErrorCode::from(code)` (delivery.rs), `serialize_with` on `Arc<RawValue>` (pushclient.rs), borrow shapes in `route_consumer.rs::run_connected`, axum 0.8 layer/extractor typing and `Router::layer` + `MatchedPath` on the fallback, matchit routing of `/tasks/analytics/overview` vs `/tasks/{task_id}/…`, `bliss_redis::Redis::open_with_tls`/`build_with_tls`, the script-assisted refactor of `auth-svc/src/routes/admin.rs`, sqlx without `chrono`/`json` features (bliss-outbox claim/insert), `bliss-db` call signatures.

## 2. Unit tests
`cargo test --workspace --locked`. New unit tests exist inline (murmur2 vectors, normalize_addr, pyjson, TOTP, media signer, pydantic validators, middleware ordering helpers…). Record any test whose expectation turns out wrong separately from code defects.

## 3. Supply-chain gate
`audit.sh` / `cargo deny` with D-08/D-09 policy; re-check chrono advisory status after the rdkafka switch; confirm BSL-1.0 allow-list.

## 4. Real-dependency integration (throwaway Postgres, Redis, Kafka; no shared state)
Per service: `tests/run-postgres-tests.sh` (all `#[ignore]` PostgreSQL tests were written, none run), Redis live suites, broker suites (`crates/bliss-kafka/tests/run-broker-tests.sh` rerun on the rdkafka client; TLS/SASL handshake; rebalance; offset commit/seek-back; stuck-gauge behaviour). Migrations: all legacy migration sets apply through `bliss_db::migrate` with legacy lock keys and identical ledger checksums. Role check: connect as each service's intended non-superuser NOBYPASSRLS role (billing/email/notification/messaging roles are unconfirmed).

## 5. Differential parity against the REAL legacy images (per service, old vs new, same inputs)
Order by risk: **auth-svc** (token/JWKS, refresh rotation/reuse detection, authz publish; every `/auth/*`, `/internal/*`, `/admin/v1/*` JSON shape, plus 422 shapes), **messaging-svc** (+ BW2-03 crypto corpus Go↔Rust↔Python both directions; `org_keys` first-key concurrency with a mixed fleet; signed media tokens and multipart uploads against real Go tokens/uploads; `GET /inbox/peers` keys vs graph-gw), **billing-svc** (money paths with mock Razorpay and FX; webhook replay; renewal machine; decimal edge cases; byte-identical idempotency keys `purchase:{id}` and `membership_renewal:{org}:{user}:{period_start}`), **task-svc** (schedule worker, analytics, export, recurrence), **telemetry-svc**, **notification-svc** (pagination cursors, JSON escaping, UUIDv5 dedup ids vs Go vectors, consumer event matrix), **email-worker** (Jinja template goldens; Mailpit + fake services; real-broker rebalance and reaper), **integrations-svc** (rerun the 215-step differential; then real provider sandboxes), **sticky-svc**, **ws-gateway/delivery-svc/outbox-redrive** (cross-node push, multi-node delivery, outbox byte equality vs Go, redrive runbook with `-apply`, Redis outage > 5 min for consumer eviction), sticky-relay (rerun parity on the current Kafka client; ACL `IDEMPOTENT_WRITE`), doc-converter (zip acceptance corpus).

Cross-service differential that must not be skipped:
* **Partitioner:** for every producer, publish keyed records with the real legacy producer and the Rust producer into the same N-partition topic and compare partition per key (task, auth, billing, sticky, integrations, email DLQ = murmur2; sticky-relay, notification, messaging, delivery park = FNV). Use realistic partition counts (≥12) and many UUID keys.
* **Rate limiting:** measure effective limits during a mixed rollout (D-06 option A) and, if B is chosen, read real slowapi keys from a disposable Redis with the legacy image before pinning.
* **Authz propagation:** auth-svc publish → every Rust verifier (including the 503 `AUTHZ_PROPAGATION_PENDING` path, pub/sub watcher in ws-gateway, org suspension).
* **Redis namespace agreement:** gateway vs delivery-svc key names and the 120 s / 70 s presence windows.

## 6. Failure and security tests
Broker/Redis/Postgres outage and recovery per service; graceful shutdown; poison messages and DLQ; outbox quarantine (1 MiB / 600 attempts); RLS fail-closed and no pool leakage (where policies exist); fuzz/pydantic-error-shape corpora; secret redaction (auth outbox, email DLQ); signed internal push replay; media signed-URL tampering; CSRF origin guard; MFA replay; admin CSV formula injection.

## 7. Observability
Scrape each service and diff the series names/labels/buckets with the legacy (`http_requests_total`, `authz_check_total`, `kafka_consumer_*`, `db_pool_*`, `ws_*`, `outbox_*`, size summaries); run the Prometheus rule tests in `infra/observability/tests` against Rust output; confirm structlog/slog JSON line shape; confirm `traceparent` only with `OTEL_EXPORTER_OTLP_ENDPOINT`.

## 8. Packaging
Build every Dockerfile (new: auth, billing, email-worker, notification, messaging; changed: ws-gateway family) on the dev host only; check non-root user, read-only fs, healthcheck subcommands, image sizes; `.github/workflows/rust-services.yml` first real GitHub run (still never executed).

## 9. After validation (separate authorization each)
Shadow/dual-run, traffic switch per service with rollback to the legacy image, legacy removal. Region-bridge follows its own disposition. None of this is part of the current phase.

## Exit criteria for moving any entry past SOURCE_IMPLEMENTED_UNVALIDATED
Compiles under `-D warnings`; its unit + integration tests pass; differential against the legacy image shows zero unexplained differences and every accepted difference is written down and owner-approved; its open decisions are answered or explicitly deferred in writing.
