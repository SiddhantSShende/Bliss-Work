# Cargo Workspace Design

DESIGN-DECISION throughout. This is a design proposal — no directory or file under it has been created on disk by this phase, per the architecture-only constraint.

## 1. Workspace root

A single Cargo workspace at a new top-level `rust/` directory (sibling to `services/`, `apps/`, `packages/`), so the eventual Rust services live alongside, not inside, the existing per-language service directories — avoiding any ambiguity with `services/<name>/Dockerfile` build contexts during mixed-fleet operation (`mixed_fleet_and_rollback_strategy.md`).

```
rust/
  Cargo.toml            # [workspace], workspace.dependencies
  apps/
    auth-svc/
    billing-svc/
    task-svc/
    telemetry-svc/
    sticky-svc/
    integrations-svc/
    email-worker/
    messaging-svc/
    notification-svc/
    ws-gateway/
    delivery-svc/
    outbox-redrive/
    sticky-relay/
    doc-converter/
  crates/
    bliss-auth/          # JWT/JWKS verification (replaces jwks_auth + jwtauth + ws-gateway's own verifier)
    bliss-authz/         # authorization-version guard (replaces authz_version + authzver)
    bliss-internal-auth/ # internal-service auth (replaces internal_auth + internalauth)
    bliss-kafka-auth/     # Kafka client auth (replaces kafka_security + kafkaauth)
    bliss-db/            # Postgres pool + per-request RLS transaction helper
    bliss-redis/          # fred wrapper, named-key-family constants
    bliss-kafka/          # rust-rdkafka wrapper, outbox producer + idempotent-consumer helper
    bliss-outbox/         # generic outbox poller (consumes bliss-db + bliss-kafka)
    bliss-crypto/         # AES-256-GCM envelope encryption, KEK providers (dev Argon2id + Vault Transit)
    bliss-audit/          # audit-log hash-chain client (write_audit + verify, byte-compatible with existing chain)
    bliss-contracts/      # shared request/response DTOs per documented endpoint, OpenAPI schema source
    bliss-error/          # canonical error enum + HTTP/WS error-response encoding
    bliss-observability/  # tracing/OTel/metrics setup, correlation-ID middleware
    bliss-config/         # typed env-var config loading, matching existing per-service config.py/config.go conventions
    bliss-test-support/   # fixture builders, cross-language test-vector loaders (JWT fixtures, crypto interop vectors)
  xtask/                  # workspace-level dev tooling (migration-aware test runner, parity-fixture generator)
```

## 2. Crate responsibilities, interfaces, dependencies, consumers

| Crate | Responsibility | Public interface (sketch) | Depends on | Consumers | Ownership |
|---|---|---|---|---|---|
| `bliss-auth` | Verify EdDSA JWTs against JWKS; single-flighted, cooldown-bounded `kid` cache | `verify_bearer(token: &str) -> Result<Claims, AuthError>` | `bliss-error`, `jsonwebtoken` | every HTTP/WS service | Platform/security |
| `bliss-authz` | Authorization-version Redis guard; read side only (write side stays in Postgres triggers) | `AuthzGuard::check(claims: &Claims, method: &str) -> Result<(), AuthError>` | `bliss-redis`, `bliss-error` | every service | Platform/security |
| `bliss-internal-auth` | Internal-service-to-service auth for `/internal/*` routes | `verify_internal(req) -> Result<(), AuthError>` | `bliss-error` | every service exposing `/internal/*` | Platform/security |
| `bliss-kafka-auth` | Kafka client TLS/SASL config loader | `kafka_client_config() -> ClientConfig` | `rust-rdkafka` | every Kafka producer/consumer | Platform |
| `bliss-db` | `PgPool` construction; `with_org_context(pool, org_id, \|tx\| ...)` helper that issues `SET LOCAL app.org_id` as the first statement of a transaction and never exposes the pool's raw connections to request handlers directly | `with_org_context<T>(pool, org_id, f: impl FnOnce(&mut Transaction) -> BoxFuture<Result<T>>) -> Result<T>` | `sqlx` | every database-backed service | Platform/data |
| `bliss-redis` | `fred` client wrapper; named constants for every key/channel family in `redis_architecture.md` | `AuthzKeys::version(user_id)`, etc. | `fred` | every service touching Redis | Platform |
| `bliss-kafka` | Producer/consumer wrapper; idempotent-consumer helper matching `consumed_events` | `Producer::publish(topic, key, payload)`, `Consumer::run(group, topics, handler)` | `rust-rdkafka`, `bliss-db` | every Kafka-touching service | Platform |
| `bliss-outbox` | Generic transactional-outbox poller + optional `LISTEN/NOTIFY` fast path | `OutboxPoller::run(pool, kafka, table: &str)` | `bliss-db`, `bliss-kafka` | every service with an `outbox` table | Platform |
| `bliss-crypto` | Envelope encryption; KEK providers | `Cryptor::encrypt/decrypt`, `DevKekProvider`, `VaultTransitKekProvider` | `aes-gcm`, `argon2`, `bliss-db` | auth-svc, integrations-svc, messaging-svc, task-svc, telemetry-svc (the 5 services with `org_keys`) | Platform/security |
| `bliss-audit` | `write_audit`/verify, byte-compatible hash computation | `write_audit(tx, entry) -> Result<()>`, `verify_chain(org_id) -> Result<VerifyReport>` | `bliss-db`, `sha2` | auth-svc only | Platform/security |
| `bliss-contracts` | DTOs for every endpoint brought to contract depth; OpenAPI generation source | per-route request/response structs | `serde` | every HTTP service | Per-domain, reviewed by platform |
| `bliss-error` | One closed error-code enum; HTTP/WS encoding | `AppError`, `impl IntoResponse for AppError` | `serde_json` | every service | Platform |
| `bliss-observability` | `tracing`/OTel/metrics init, correlation-ID middleware | `init_observability(service_name)` | `tracing`, `opentelemetry` | every service | Platform |
| `bliss-config` | Typed config loading from env | `Config::from_env() -> Result<Self>` (per-service config structs compose this) | `serde`, `envy`-equivalent | every service | Per-service |
| `bliss-test-support` | Fixture builders; loads the existing cross-language test vectors (JWT fixtures, `crypto_interop_vectors`) | `fixtures::jwt::valid()`, `fixtures::crypto::blob_v7()` | `bliss-auth`, `bliss-crypto` | every service's test suite | Platform |

## 3. Avoiding a "god `common` crate"

Each crate above has exactly one cross-cutting concern. `bliss-auth` does not depend on `bliss-db`; `bliss-crypto` depends on `bliss-db` only for the `org_keys` read, not the other direction. `bliss-contracts` (DTOs) has no runtime dependency on any infrastructure crate — it is pure data types plus `serde`, so a frontend-facing OpenAPI generator can consume it without pulling in Postgres/Redis/Kafka clients transitively. This mirrors the actual current-system separation (`services/shared/crypto` never imports `services/shared/jwtauth`, confirmed by this phase's own directory inspection) rather than inventing a new one.

## 4. Dependency graph (crates only, no cycles)

```
bliss-error, bliss-config, bliss-observability   (leaf — no internal deps)
        |
bliss-db, bliss-redis, bliss-kafka-auth          (depend on bliss-error)
        |
bliss-kafka (depends on bliss-db for idempotent-consumer bookkeeping)
        |
bliss-outbox (depends on bliss-db + bliss-kafka)
bliss-crypto (depends on bliss-db for org_keys)
bliss-audit  (depends on bliss-db)
bliss-auth, bliss-authz, bliss-internal-auth     (depend on bliss-redis + bliss-error, not bliss-db)
        |
bliss-contracts (depends only on serde — no infra crate)
bliss-test-support (depends on bliss-auth + bliss-crypto for fixture generation)
        |
apps/* (each app depends on the platform crates it needs; no app-to-app dependency)
```

No service-specific business logic lives in any `crates/` entry — every `crates/bliss-*` member is infrastructure or a cross-service contract, never a home for one service's domain logic that another is tempted to reach into.

## 5. Test support crates

`bliss-test-support` is the one place cross-language test fixtures are loaded into Rust test suites: it reads the literal fixture files this architecture recommends extracting from `services/shared/crypto/tests/test_crypto_interop_vectors.py` / `services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` into a language-neutral format (e.g. a small JSON fixture file both Python, Go, and Rust test suites load), per `testing_and_acceptance_architecture.md`'s cross-language parity requirement — rather than each language hand-copying the hex constants into its own source as happens today.
