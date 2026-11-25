# integrations-svc REQUESTS (for the lead)

Nothing below was compiled. Shared crates, `Cargo.toml` (workspace) and `Cargo.lock` were not edited.

## LOCK-EDITS

Package `integrations-svc` (`rust-services/integrations-svc/Cargo.toml` already edited):

* added normal dependency: `bliss-observability` (path crate)
* removed: none (`getrandom` and `tracing-subscriber` were already dependencies; `tracing-subscriber`'s `json`/`env-filter` features are now unused by this crate but still enabled)

In `Cargo.lock`, the `integrations-svc` package `dependencies` list gains `bliss-observability`.

## SHARED-CRATE-REQUESTS

1. **`bliss-kafka::producer` partitioner** (cross-service, high importance): the outbox producer here replaces an aiokafka producer (murmur2) with the shared kafka-go-`Hash` (FNV-1a) one; keys map to different partitions in a mixed rollout. Full spec, reference algorithm and vectors are in `rust-services/sticky-svc/REQUESTS.md` item 3. Applies to `integration.events.v1` (key: recipient id).
2. **`bliss-observability` tracing layer**: same as `sticky-svc/REQUESTS.md` item 2 (service-local copy: `src/structlog_layer.rs`).
3. **`bliss-crypto` KMS KEK provider** (only if owner decision D-I6/D-03 says production uses `DATA_KEK_PROVIDER=kms`): `KmsKekProvider` = Vault Transit `wrap`/`unwrap` of the per-org DEK with the legacy key-version semantics (`services/shared/crypto/crypto.py` `KMSKEKProvider`, `build_cryptor`), https only, token auth, `DATA_KMS_BACKEND`, `DATA_KMS_KEY_ID`, `VAULT_ADDR`, `VAULT_TOKEN`. Needs Vault-dev-server tests.
4. **`bliss-http-metrics` size summaries**: not ported here (no alert reads them); when the shared crate provides them (`sticky-svc/REQUESTS.md` item 1) call the same render helper from `/metrics`.

## NEW-CRATES-NEEDED

OpenTelemetry (`opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`, `tracing-opentelemetry`) for real spans/export (D-I8). Not in the lock. An HTTP-client crate for Vault is already available (`reqwest`).

## QUESTIONS

1. D-I1..D-I10: see `docs/migration/rust/decisions/D-I-integrations.md`; the exact-legacy switches are constants in `src/legacy_exact.rs` and `src/workers.rs::ORG_CONSUMER_LEGACY_OFFSET_RESET`, all `false`.
2. `/docs`, `/redoc`, `/openapi.json` (served by the legacy outside production) are NOT implemented here (404). A faithful OpenAPI document needs the request/response models of `app_creds.py`, `oauth.py`, `internal.py`; sticky-svc has the equivalent (`sticky-svc/src/docs.rs`) as a template. Should it be done for a non-production-only feature?
3. The legacy uvicorn runs with `--proxy-headers --forwarded-allow-ips <private ranges>`: it rewrites the client address and scheme from `X-Forwarded-*` for peers in those ranges. The Rust service reads `X-Forwarded-For` itself with the legacy hop rule, and uses `http` in redirect `Location`s; it does not rewrite the scheme from `X-Forwarded-Proto`. Only the trailing-slash 307 URL is affected. Confirm this is acceptable.
