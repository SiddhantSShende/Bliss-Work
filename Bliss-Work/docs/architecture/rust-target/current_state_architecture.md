# Current-State Architecture

Evidence tags per the README legend. This document is the precise current-system model required before any target design — §4 of the design brief.

## 1. Repository and environment baseline

- Branch `Prod-Sid`, commit `63ecf26b` (AUDIT-VERIFIED, all five phases).
- Monorepo root (`/home/blisswork/projects/Bliss-Work`) holds two products: `Bliss-Website` (marketing site, out of scope) and `Bliss-Work` (this system).
- No Rust toolchain installed in this environment; no Go toolchain either (SOURCE-VERIFIED, this phase — `rustc`/`cargo`/`go` all absent). This matters for §16: no dynamic (executed) cryptographic or Rust-build verification is possible from this environment as-is.
- **Critical interpretive finding carried forward (AUDIT-VERIFIED, Phase 3 §1):** the Docker Compose stack every prior phase inspected (`task-board-prod`) is a disposable sandbox replica, not the system actually serving `blissworknetwork.com`/`communication.rnrtechs.com`. Every container in it restarted simultaneously ~90 minutes before Phase 3's inspection; every core business table was empty; Caddy could not complete a TLS handshake for the real domains; a direct `curl` to the real domain returned a different, actively-maintained nginx build. **Consequence for this architecture:** every performance/scale number in Phases 1-3 describes an idle sandbox, not production load. This architecture does not derive capacity targets from that data (see `performance_and_capacity_requirements.md`) and explicitly flags where a target is provisional pending real measurement.

## 2. Backend service inventory (14 components + 1 shared library tree)

| Component | Language | Type | Port | Own DB? |
|---|---|---|---|---|
| auth-svc | Python/FastAPI | HTTP API | 8001 | authdb |
| billing-svc | Python/FastAPI | HTTP API | 8010 | billingdb |
| integrations-svc | Python/FastAPI | HTTP API | 8005 | integrationsdb |
| sticky-svc | Python/FastAPI | HTTP API | 8008 | stickydb |
| task-svc | Python/FastAPI | HTTP API | 8002 | taskdb |
| telemetry-svc | Python/FastAPI | HTTP API | 8006 | telemetrydb |
| doc-converter | Python, plain `http.server` (no FastAPI) | HTTP worker (sandboxed LibreOffice wrapper) | 9000 | none |
| email-worker | Python | Kafka-consumer worker, no HTTP API | n/a | emaildb |
| messaging-svc | Go/chi | HTTP API | 8004 | messagingdb |
| notification-svc | Go/chi | HTTP API | 8003 | notificationdb |
| ws-gateway | Go | WebSocket gateway (+ `delivery-svc`/`outbox-redrive` binaries from the same module) | 8080 (client WS) / 8090 (internal) | none (Redis+Kafka only) |
| sticky-relay | Go | Background worker (HTTP client to sticky-svc) | n/a | none |
| region-bridge | Go | Kafka↔NATS bridge, **not deployed in production** | n/a | none |
| graph-gw | Node/TS (`graphql-yoga`) | Read-only GraphQL BFF | 8007 | none |
| `services/shared` | mixed Python+Go | Shared library tree, duplicated per language (see §4) | n/a | n/a |

Full per-service disposition, rationale, and evidence is in `service_catalog_and_disposition.csv`. This table reconciles the design brief's seed list of 15 names against the actual repository: **`delivery-svc` is not an independent component** — it is the same Go binary as `ws-gateway`, built from `services/ws-gateway/cmd/delivery-svc`, gated behind the `routed` Compose profile and never deployed (AUDIT-VERIFIED, Phase 1 §3).

## 3. Frontend and shared-package inventory

- `apps/web` (Vite/React SPA), `apps/desktop` (Electron), `apps/mobile` (React Native/Expo) — AUDIT-VERIFIED existence; call-site-level mapping was never performed in any audit phase for any of the three (OPEN, carried forward).
- `packages/shared` — the single cross-platform API/WebSocket/GraphQL client (`ApiClient`/`CoreTransport`, `ws-client/WsClient.ts`, `graphql/operations.ts`, `activity/`, `policy/`). AUDIT-VERIFIED as the sole client surface all three frontends use — this is the compatibility boundary (see `api_compatibility_architecture.md`).
- `packages/app`, `packages/ui` — exist, never opened in any phase (OPEN).
- The Electron desktop app runs **two separate `ApiClient` instances in two OS processes** (renderer + a dedicated utility process, `apps/desktop/src/main/ws-process.ts`), bridged by `token-bridge.ts`'s IPC single-flight mechanism. AUDIT-VERIFIED (Phase 3 §3, Phase 4 §9e). The renderer's own `refreshSession()` was never located; this is the leading (not yet reproduced) explanation for the open intermittent-401 bug BW2-03/BW3-03 in messaging-svc's auth path (OPEN — see `open_decisions_and_blockers.md`).

## 4. Duplicated cross-cutting security/infra packages (`services/shared`)

SOURCE-VERIFIED this phase (directory listing + per-file-extension check), confirming and detailing Phase 1's BW-05 finding:

| Concept | Python package | Go package | Shared literal contract? |
|---|---|---|---|
| Authorization-version cache | `authz_version` | `authzver` | Yes — identical key/channel strings (`authz:v:`, `authz:ready`, `authz:changed`, `orgsusp:`, `orgsusp:changed`), AUDIT-VERIFIED |
| Internal-service auth | `internal_auth` | `internalauth` | Not independently verified (OPEN, all 5 phases) |
| JWKS/JWT verification | `jwks_auth` | `jwtauth` | Partially — several concrete divergences found, see `authentication_and_authorization_architecture.md` |
| Kafka auth | `kafka_security` | `kafkaauth` | Not independently verified (OPEN) |

Other `services/shared` members are single-language utilities, not duplicated pairs: `backoff` (Go), `client_ip` (Python), `crypto` (Python — **the Go side does not live here**, see §5 below), `db_pool_metrics`, `kafka_lazy_producer`, `kafka_stuck_metrics`, `logging_setup`, `org_purge_tables`, `outbox_dlq`, `prune_events`, `resilience`, `tracing` (all Python).

ws-gateway maintains its **own**, separate JWT verifier (not `jwtauth`), per its own package doc comment (AUDIT-VERIFIED, Phase 5 `service_auth_inventory.csv`).

## 5. New this phase: the Go cryptography implementation's real location

Every one of Phases 1-5 searched `services/shared/` for a Go equivalent of `services/shared/crypto/crypto.py` and did not find one, leaving cross-language ciphertext-format compatibility marked NOT VERIFIED. **SOURCE-VERIFIED, this phase**: the Go implementation exists, but is per-service rather than shared — `services/messaging-svc/internal/crypto/crypto.go` (834 lines), explicitly documented in its own package comment as "a faithful Go port of `services/auth-svc/app/crypto.py` so a row written by either service uses an interchangeable ciphertext format." It implements:
- The identical self-describing ciphertext framing: `0x01 || key_version(uint16 BE) || nonce(12) || AES-256-GCM(ct||tag)`, AAD = org_id.
- The identical Argon2id dev-KEK parameters (`time_cost=3, memory=64MiB, parallelism=4, keyLen=32`).
- A `KMSKEKProvider` implementing HashiCorp Vault Transit (not aws-kms/gcp-kms, which fail closed at construction) — matching Python's `KMSKEKProvider` design.
- The same per-org DEK cache, advisory-lock-guarded DEK generation/rotation (`pg_advisory_xact_lock(hashtextextended(...))`), and crypto-shredding-on-delete model as Python's `crypto.py`.

**Further SOURCE-VERIFIED finding**: `services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` is a committed (git-tracked, authored by a real engineer, commit `0747291e`, 2026-10-27) Go test file explicitly built as "the Go-side half of the Python ↔ Go at-rest-encryption interoperability contract," paired with `services/shared/crypto/tests/test_crypto_interop_vectors.py`. Both files assert against **identical fixed hex vectors** (ciphertext blob, Argon2id KEK digest, wrapped-DEK bytes) — confirmed by direct text comparison, not inference. This proves, by static evidence, that the two languages' AES-256-GCM framing, AAD binding, and Argon2id KDF parameters produce byte-identical output for the same input. **What remains unverified**: the Go test file's own comment states it was "written during a read-only-constrained audit pass in an environment with no `go` toolchain available" and "MUST be run with `go test ./...` ... before being trusted" — this phase confirms that constraint still holds (no `go` binary present) and has not executed either test suite. See `cryptography_and_key_management.md` and `open_decisions_and_blockers.md`.

One additional divergence the Python test file's own comments record as **already resolved by the current source** (not an open gap): an earlier asymmetry where `crypto.go`'s `Encrypt` rejected a `key_version` above `uint16` range with a typed `CryptoError`-equivalent while `crypto.py`'s `encrypt()` had no such guard (and would raise a bare `struct.error`) has been closed — Python's `Cryptor.encrypt()` now performs the identical `0 <= version <= 0xFFFF` check before any nonce generation, confirmed by the Python test suite's own `test_version_65536_rejected_with_crypto_error_not_struct_error` and `test_invalid_version_rejected_before_any_binary_packing_or_crypto_work`.

## 6. Database ownership (9 physically separate Postgres databases)

AUDIT-VERIFIED, Phase 2 §4 (live `information_schema` pull) and Phase 5 §7 (RLS discovery). Full detail in `database_architecture.md`; summary:

| Database | Owner | Logical tables | FKs | Triggers | RLS |
|---|---|---|---|---|---|
| authdb | auth-svc | 31 | 1 | 12 | YES |
| billingdb | billing-svc | 16 | 2 | 0 | **NO** |
| emaildb | email-worker | 3 | 0 | 0 | **NO** |
| integrationsdb | integrations-svc | 11 | 4 | 0 | YES |
| messagingdb | messaging-svc | 40 (103 incl. partitions) | 11 | 2 | YES |
| notificationdb | notification-svc | 5 | 0 | 0 | **NO** |
| stickydb | sticky-svc | 4 | 0 | 0 | YES |
| taskdb | task-svc | 14 | 8 | 0 | YES |
| telemetrydb | telemetry-svc | 18 (50 incl. partitions) | 0 | 0 | YES |

No cross-service database access was found in any phase — every service that needs another's data either owns its own Kafka-consumed projection or calls that service's internal HTTP API (AUDIT-VERIFIED, Phase 1 §8, re-verified Phase 2 at the strongest level: physically separate databases, not just schemas, each with its own narrowly-privileged role; superuser grants `CONNECT` only).

## 7. Redis, Kafka, WebSocket — summary

See the dedicated documents (`redis_architecture.md`, `kafka_event_architecture.md`, `websocket_realtime_architecture.md`) for full detail. Headline facts:
- Redis: `authz:v:*`/`authz:ready`/`orgsusp:*` are an exact, live cross-language key/channel contract between Python and Go (AUDIT-VERIFIED). billing-svc has **no** Redis usage of any kind (AUDIT-VERIFIED, BW4-01).
- Kafka: 11 real topics exist; in the sandbox environment inspected, 10 of 11 have never carried a single message (AUDIT-VERIFIED, Phase 2 §11) — this is a property of the inspected sandbox, not evidence about real production traffic (Phase 3 §1).
- WebSocket (`ws-gateway`): 64-slot non-blocking per-connection send buffer with shed-and-replay; race-guarded teardown ordering; 20-second ping-tick authorization re-check, fail-closed; WebRTC signaling bypasses the replay outbox entirely. Currently deployed as a **singleton in broadcast mode**; a horizontally-scalable "routed" mode (`delivery-svc`) exists in code and has never been deployed or load-tested (AUDIT-VERIFIED, Phases 1-3).

## 8. Security contract — summary

See `authentication_and_authorization_architecture.md` and `cryptography_and_key_management.md`. Headline: JWT is EdDSA/Ed25519, verified via JWKS (`auth-svc` is the sole issuer); authorization is version-stamped and revocation propagates to live WebSocket connections within ~20s; several concrete Python/Go verification divergences exist (missing `iat` requirement on Go, non-array `roles` handling, JSON-escaping bug in Go's error responses) — all AUDIT-VERIFIED, all catalogued in `jwt_jwks_parity.csv`.

## 9. What is explicitly NOT yet known (carried into `open_decisions_and_blockers.md`)

- ~315 of 325 total HTTP routes lack full contract-depth documentation.
- GraphQL operations (graph-gw) have never been enumerated by name.
- `apps/web` and `apps/mobile` call-site mapping was never performed.
- Whether billing-svc/notification-svc/email-worker's application code substitutes adequately for their absent database-level tenant isolation was never checked (D-01/D-02).
- Whether `scripts/provision-audit-roles.sql` has been run against any real environment (D-04).
- Which KEK backend production actually uses (D-03).
- The Electron token-refresh race's root cause (hypothesis only, not reproduced).
