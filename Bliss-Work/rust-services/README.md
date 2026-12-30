# rust-services

The Rust implementation of the BlissWork backend, migrated **service by service** from `../services/` (Go and Python). One independent microservice per directory, same names, same contracts. The legacy implementations stay in `../services/` untouched and remain the behavioural reference until each Rust service has earned its replacement with evidence.

**Audience:** engineers building, testing or reviewing the Rust workspace. **Status of every service:** [`../docs/migration/rust/MIGRATION_STATUS.md`](../docs/migration/rust/MIGRATION_STATUS.md) and [`../docs/migration/rust/SERVICE_MIGRATIONS.md`](../docs/migration/rust/SERVICE_MIGRATIONS.md). **Design:** [`../docs/architecture/rust-target/README.md`](../docs/architecture/rust-target/README.md). **Owner decisions:** [`../docs/migration/rust/OWNER_DECISIONS_REGISTER.md`](../docs/migration/rust/OWNER_DECISIONS_REGISTER.md).

```
rust-services/
  Cargo.toml  Cargo.lock  rust-toolchain.toml  rustfmt.toml  clippy.toml  deny.toml
  crates/             shared crates (reference below)
  <service>/          one directory per service (own Dockerfile, tests, parity corpus, deploy overlay)
                      workspace members today: doc-converter, sticky-relay, sticky-svc, task-svc, integrations-svc,
                      ws-gateway, telemetry-svc, auth-svc, billing-svc, email-worker, notification-svc, messaging-svc
                      (`graph-gw` and `region-bridge` have no Rust port). Per-service build/deploy overlays used by
                      `make prod-deploy` live outside this tree in `../docker-compose.rust.d/<service>.yml`
  tools/
    response-diff/      compare two recorded HTTP exchanges under justified rules
    golden-capture/     capture a running service's real behaviour (raw HTTP/1.1)
    parity-runner/      same scenario -> legacy and Rust -> diff -> report
    loadgen/            closed-loop load for like-for-like old/new measurements
    ws-loadgen/         WebSocket load generator (Rust crate; added after this README was written)
    ws-load/            Python/shell harness for WebSocket load, handshake and failure-injection runs (not a cargo member)
    dev/cargo.sh        run cargo inside the pinned toolchain container
  docker/toolchain.Dockerfile
```

## Working here

Nothing is installed on the host: every cargo command runs in the pinned toolchain image (resource-capped so it cannot starve co-located services). **Do not build on the production host** (a previous parallel build load powered the VM off).

```bash
docker build -f docker/toolchain.Dockerfile -t bliss-rust-toolchain:1.100.0 docker   # once            [WRITE: local image]
tools/dev/cargo.sh test --workspace
tools/dev/cargo.sh fmt --all --check
tools/dev/cargo.sh clippy --workspace --all-targets -- -D warnings
BLISS_RUN='cargo deny check' tools/dev/cargo.sh
BLISS_RUN='cargo audit'      tools/dev/cargo.sh
```

## Rules this workspace follows

- **Behavioural equivalence is proven, not assumed.** Each service ships a parity corpus run against the legacy service and the Rust service; every relaxation of "byte-identical" is a rule with a mandatory written reason and appears in the report.
- **No placeholders.** No stub routes, fake health checks, mock integrations or empty crates. A shared crate exists because a service needs it, with real code and tests.
- **Security tooling gates the build.** `cargo clippy -D warnings`, `cargo deny`, `cargo audit`; `unsafe` is forbidden workspace-wide; `unwrap`/`expect`/`panic` are denied outside tests.
- **Parity runs only against isolated stacks.** Never point `golden-capture` or `parity-runner` at a production URL with a mutating scenario.

## Services with their own README content

### doc-converter

The Office Document Sandbox, ported from `services/doc-converter` (Python). Untrusted DOC/DOCX/XLS/XLSX/PPT/PPTX in; a PDF, a sheets JSON, or a closed error code out. LibreOffice headless converts exactly as before. Migration report: [`SERVICE_MIGRATIONS.md`](../docs/migration/rust/SERVICE_MIGRATIONS.md).

```
POST /convert?kind=<doc|docx|xls|xlsx|ppt|pptx>   body = the raw file, Content-Length required
GET  /healthz     GET /metrics      (anything else: 415 unsupported / 501 for other methods)
doc-converter healthcheck           exit 0 iff /healthz is 200 (the image has no Python/curl)
```

Configuration: the same environment variables as the Python service (`CONVERT_*`, `PORT`); see `doc-converter/src/config.rs`. `doc-converter/deploy/docker-compose.rust.yml` is an overlay for the existing compose files that changes only this service and its healthcheck; rollback is the same command without the overlay.

```bash
tools/dev/cargo.sh test -p doc-converter                                                    # 45 unit + 10 HTTP integration
docker build -f rust-services/doc-converter/Dockerfile -t bliss/doc-converter-rust:dev .    # from the project root
# parity (throwaway containers on an internal-only network, never the production stack):
python3 -I doc-converter/tests/parity/gen_parity_assets.py                                  # hostile corpus + scenarios + rules
doc-converter/tests/parity/run-parity.sh --image parity-legacy-lo --mode live               # Rust vs live Python, same LibreOffice
doc-converter/tests/parity/run-parity.sh --image dev --mode golden                          # production image vs committed goldens
doc-converter/tests/parity/run-parity.sh --control                                          # Python vs Python: harness noise floor
doc-converter/tests/parity/run-python-suite.sh dev                                          # the ORIGINAL unmodified Python test suite
doc-converter/tests/security_check.sh                                                       # uid, read-only fs, caps, network isolation, OOM
doc-converter/tests/parity/bench.sh > .parity-out/bench.json                                # like-for-like performance
```

`tests/data/gen_python_vectors.py` regenerates the CPython differential vectors (run inside the legacy image).

### sticky-relay

The delivery watchdog: sweeps sticky-svc for pins nobody confirmed receiving and publishes one `sticky.refresh` nudge per person to Kafka (`task.events.v1`). Port of `services/sticky-relay` (Go); same environment variables, metric names, log lines and wire formats.

```
sticky-relay               run the watchdog
sticky-relay healthcheck   exit 0 iff GET /healthz on 127.0.0.1:$METRICS_PORT is a 200 (the image has no wget)
```

| Variable | Default | Notes |
|---|---|---|
| `STICKY_INTERNAL_TOKEN` | required | sent as `X-Internal-Token`; the service refuses to start without it |
| `STICKY_INTERNAL_BASE` | `http://sticky-svc:8008` | |
| `KAFKA_BROKERS` | `kafka:9092` | comma separated |
| `KAFKA_SECURITY_PROTOCOL`, `KAFKA_SASL_*`, `KAFKA_SSL_CA_LOCATION` | plaintext | see `bliss-kafka` below |
| `SWEEP_INTERVAL_S` / `STALE_AFTER_S` | 60 / 300 | whole seconds, `> 0`, otherwise the default |
| `SWEEP_BATCH_LIMIT` | 100 | capped at 500 (sticky-svc rejects more) |
| `DRY_RUN` | false | only the exact string `true`; logs what would be sent, publishes nothing |
| `METRICS_PORT` | 8010 | `/healthz`, `/metrics` |
| `LOG_LEVEL` | info | Go slog levels (`debug`, `info`, `warn`, `error`, `INFO+2`) |

```bash
tools/dev/cargo.sh test -p sticky-relay                                   # 33 tests (parity vs real Go goldens, sweep loop)
sticky-relay/tests/gen_relay_goldens.sh                                   # regenerate the goldens from the real legacy packages
sticky-relay/tests/parity/run-system-parity.sh                            # old vs new, real Kafka (SCENARIO=outage for the outage run)
docker build -f rust-services/sticky-relay/Dockerfile -t bliss/sticky-relay-rust:dev .    # from the project root
```

## Shared crates (`crates/`)

Each crate states what it guarantees, how that was verified (against the **real legacy code**, regenerated by scripts under the crate's `tests/`), and its pinned differences. Crates `bliss-error`, `bliss-http-metrics`, `bliss-outbox-worker` and `bliss-worker-metrics` have no README of their own; see their `src/` and [`../docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md`](../docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md) for the outbox pair.

### bliss-auth — bearer-token verification
Port of sticky-svc `app/auth.py::verify_bearer` with the JWKS cache and circuit breaker (`services/shared/jwks_auth`, `services/shared/resilience`).

| Module | Contract |
|---|---|
| `jwt` | EdDSA (Ed25519, `ring`) with **PyJWT 2.13** claim semantics: `alg` exactly `EdDSA`, `kid` a string, `crit`/`b64` rules, issuer match, 30 s leeway, `sub`/`exp`/`iat` required, `sub`/`jti` strings, **any truthy `aud` refused** |
| `resilience` | `CircuitBreaker` (5 consecutive transient failures open it for 30 s, then one half-open probe; a cancelled probe re-opens); `retry_async` (3 attempts, full-jitter backoff; transient = transport errors and 5xx) |
| `jwks` | `JwksCache`: single-flight refresh, 300 s TTL, **10 s kid-miss cooldown** (unknown `kid` is unauthenticated input), retry + breaker; `HttpJwksFetcher` (3 s timeout, no redirects, `X-Request-Id` forwarded) |
| `authenticate` | `verify_bearer(authorization, method, request_id)` → `Principal` or `AuthFailure{status, detail}`: 401 `missing bearer token` / `malformed token` / `unknown signing key` / `invalid token` / `missing claims`; 503 `auth keys unavailable`; then the `bliss-authz` guard |

*Verified* against the real `app.auth.verify_bearer` over 1,238 generated cases: 234 identical principals, 963 identical refusals (same status and `detail`), 41 in the pinned classes below, 0 unexplained; "Rust never accepts what Python rejects" held in every case. `JwksCache` matches the real `jwks_auth.JwksCache` (same results and **fetch counts**) through 12 scripted frozen-clock scenarios, including one reproduced quirk: an *empty* JWKS document refetches on every request. Ten mutation checks each fail the suite.
*Pinned differences* (all reject more; reachable only with the signing key): non-canonical base64url refused (Python accepts padding/junk); payloads with `NaN`/`Infinity`, >64-bit integers or non-ASCII digits refused/approximated; claim shapes that make Python raise an unhandled 500 are 401/503 here; malformed JWKS or a non-32-byte Ed25519 key fails the refresh (503, old keys kept); non-scalar `roles`/`org_id`/`username` formatted with Python `repr`.
*Open decision:* JWT `aud` (tokens with non-empty `aud` are refused exactly as Python does) — see the owner decisions register.

### bliss-authz — stale-authorization guard
Rejects tokens older than the holder's latest role/standing change (port of `services/shared/authz_version`; Go twin `services/shared/authzver`). auth-svc stamps `av` into each token and publishes the current value to Redis; `AuthzGuard::check(claims, method)` compares in one `MGET` (`authz:ready` sentinel, `authz:v:{sub}`, `orgsusp:{org}`):

```
av older than Redis / av missing                 -> 401 stale_authorization
organization flagged (unless allow_admins+admin) -> 403 organization_suspended
Redis down / sentinel missing / corrupt version  -> 503 for org_admin or any non-GET/HEAD/OPTIONS (FAIL CLOSED)
                                                    allowed (counted degraded_allow_*) for a member's read
super_admin                                      -> passed through
```

A missing key means "unchanged" **only while the sentinel is present**, so a flushed Redis can never re-validate a revoked token. Metric result strings are exactly the legacy ones (`ok`, `stale`, `missing_av`, `org_suspended`, `fail_closed_*`, `degraded_allow_*`, `org_flag_unavailable`) because alert regexes match them.
*Verified* against the real `AuthzGuard` + a real Redis over 5,336 generated cases including the `authz_check_total` counters: 0 differences apart from one pinned class; the test found a real port bug (`av: 0` accepted). Five mutations are caught.
*Deliberate differences:* (1) **fail-fast window — needs owner confirmation**: after a Redis failure the guard answers "degraded" for 1 s without calling Redis; Python re-arms the window on every rejected call (Redis never re-probed under steady traffic, strict callers keep getting 503 after recovery), Go does not. `FailFastPolicy::ProbeAfterWindow` (Go-like, default) and `RearmOnReject` (Python) are both implemented and tested; the default never admits a request Python would refuse. (2) A numeric/boolean `roles` claim is 503 `invalid_roles` (Python: unhandled 500). (3) Non-ASCII-digit versions in Redis are corrupt. (4) `av` as an integral float: rejected (Go twin accepts).

### bliss-config — environment parsing with legacy semantics
The two legacy families disagree, and a port that "improves" a parser changes what existing deployments' variables mean.

| Module | Behaviour |
|---|---|
| `go` | Never fails: unset/empty/invalid → default. Integers are `strconv.Atoi` (`+5`, `007` ok; `5_0`, ` 5`, `1e3`, `0x10`, `٣` not) and `> 0`. A flag is on only for the exact string `true`. `format_duration` prints like `time.Duration.String()`. `slog_level` parses `DEBUG/INFO/WARN/ERROR[+N]`. |
| `py` | pydantic-settings 2.7.1: names case-insensitive (last wins); a SET value of the wrong type fails startup, even an empty one; `int` trims, single `_` between digits, `12.0` ok, `12.5`/`1e3` not; `float` accepts `inf/infinity/nan`; `bool` accepts `1/true/t/yes/y/on` + opposites, case-insensitive, **no trimming**; `str` verbatim; `refuse_insecure_in_production` reproduces the fixed refusal text. |

Values are never echoed in errors/warnings (names only). `Lenient::ignored()` lists set-but-unusable Go-style variables so a service can log them (legacy ignored them silently).
*Verified* against the real Go `sticky-relay` image under 85 environment values and the real `sticky-svc` pydantic image (explicit cases plus every string up to length 5 over `10_.e+-` = 19,607 strings parsed as int and float); `tests/matrices.rs` requires agreement; five mutations fail the suite.
*Pinned differences:* `py::parse_int` refuses values beyond `i64` and 60 leading-zero-quirk strings (`0-1`, `0__1`); `go::Lenient::seconds` ignores values above 9,223,372,036 s (Go wraps to a negative `Duration` and `time.NewTicker` panics); non-UTF-8 environment entries skipped. Per-service field lists belong to each service.

### bliss-crypto — at-rest column encryption (byte-compatible with Python and Go)
Rows written by any of Python (`services/shared/crypto/crypto.py`), Go (`services/messaging-svc/internal/crypto/crypto.go`) or Rust are readable by the others; the format is fixed by production data.

| | |
|---|---|
| Ciphertext | `0x01 ‖ key_version (u16 BE) ‖ nonce (12) ‖ AES-256-GCM(ct ‖ tag)`, AAD = org id (UTF-8) |
| Envelope | per-org 32-byte DEK wrapped by a KEK; wrapped dev DEK = `nonce(12) ‖ AES-256-GCM(dek)`, AAD = org id |
| Dev KEK | Argon2id `t=3, m=64 MiB, p=4, len=32` (pinned) from `DATA_MASTER_PASSPHRASE` + salt (≥16 bytes) |
| Prod KEK | HashiCorp Vault Transit (`vault:vN:…` stored verbatim) |
| Blind index | `HMAC-SHA256(key, strip(lower(value)))`, `key = SHA-256(DATA_BLIND_INDEX_KEY)` |

No algorithm is implemented here (RustCrypto crates); secrets zeroize on drop, are never `Debug`-printed, and errors are fixed strings. `Cryptor<K, S>` provides per-org DEK management (TTL cache default 300 s, single-flight cold lookups, lazy rotation, `purge_org` for crypto-shredding, batch decrypt, and the original's **cache-a-new-key-only-on-COMMIT** rule). `pg::PgDekStore` (feature `postgres`) uses the real `org_keys` table via `bliss-db` with the same SQL and advisory-lock key (`hashtext('org_dek_rotate:<org>')`) as Python so mixed Python/Rust replicas serialise first-key creation and rotation. `store::memory` (feature `test-support`) is for tests. DEK-cache metrics keep the Python/Go names (`dek_cache_hits_total`, `dek_cache_misses_total`, `dek_cache_lookup_duration_seconds{outcome}`).
*Compatibility proof:* (1) fixed vectors shared by the Python and Go suites, extracted by a script that refuses to proceed unless the languages agree; (2) the real deployed Python `Cryptor` generates a corpus (key creation, two rotations, 198 ciphertexts over 3 KEK configurations incl. non-ASCII passphrase/org id, 474 blind-index inputs each) that Rust must read, and vice versa — **0 mismatches both ways** (`tests/interop/run-interop.sh`); (3) exhaustive Unicode agreement — blind indexes depend on `str.lower()/strip()`; CPython 3.13 is Unicode 15.1 while Rust's tables are newer (e.g. U+1C89), so normalisation is **pinned to the legacy tables** and tested for every code point.
*Deliberate differences:* DEKs must be exactly 32 bytes; Vault failures are classified retryable-vs-permanent as in Go (`CryptoError::is_unavailable`), 3xx never followed; a malformed unwrap fails closed as `UnwrapFailed`; no process-global singleton (share an `Arc<Cryptor>`).
*Inherited (identical to Python):* a second call in the same uncommitted transaction may cache a pending key early; first-key creation holds the process-local per-org lock while waiting on the database advisory lock, so creating an org's first key and calling `rotate_dek` on the same org from another task can deadlock against a concurrent creator. Out of scope: password hashing, JWT, audit hash chain, Razorpay HMAC.
```bash
tools/dev/cargo.sh test -p bliss-crypto                 # 58 unit + 6 vector + 5 python-corpus tests, no database
crates/bliss-crypto/tests/interop/run-interop.sh        # both directions against the real Python crypto.py
crates/bliss-db/tests/run-db-tests.sh                   # + 8 tests over the real org_keys table (throwaway Postgres)
```

### bliss-db — Postgres with fail-closed tenant isolation
```rust
let db = Db::connect(&DbConfig::new("task-svc", url)).await?;     // refuses a role that bypasses RLS
db.require_forced_rls(&["tasks", "org_keys"]).await?;             // ENABLE + FORCE, per table
db.with_tenant(org, async |tx| { /* commit on Ok, rollback on Err/panic/cancel */ }).await?;
```
Guarantees: the tenant GUC `SELECT set_config('app.org_id', $1, true)` is the transaction's first statement and transaction-local (cannot leak through a pooled connection; messaging call tables also bind `app.user_id` via `Tenant::with_caller`); `Db` exposes no pool, only scoped `Tx`; IDs are typed (`OrgId`/`UserId`); with no context the production policy (`org_id = NULLIF(current_setting('app.org_id', true), '')::uuid`) matches no rows and `WITH CHECK` refuses unscoped/cross-tenant writes (`DbError::RlsViolation`); a superuser/`BYPASSRLS` role is refused at connect (`PrivilegedRolePolicy::Refuse` default; `Warn` is an explicit dev opt-out); the only escape hatch is the policy's `app.bypass_rls` switch (129 call sites in legacy services) behind the off-by-default **`system-scope`** Cargo feature, a closed `SystemPurpose` enum, counted in `db_system_scope_total{purpose}`; errors are value-free (fixed message, constraint name or SQLSTATE).
Defaults match the Python services: 10 connections (5 + 5 overflow), `max_lifetime` 30 min, `test_before_acquire`, 30 s acquire timeout, `statement_timeout=30000`; TLS from the URL (`sslmode=verify-full&sslrootcert=…`). Metrics: `db_pool_checked_out`, `db_pool_idle`, `db_pool_max_capacity`, `db_pool_acquire_duration_seconds`, `db_pool_acquire_timeouts_total` (`service`, `pool` labels).
`migrate::run` ports the Python startup runner so Python and Rust replicas share one ledger: every `*.sql` in lexical order in one transaction, `pg_advisory_xact_lock(hashtext('taskboard:migrations')::bigint)` first, `schema_migrations(filename, checksum, applied_at)`, checksum over `read_text` text (universal newlines), a changed file re-runs with a warning, any failure rolls the whole run back.
*Verified* on a throwaway `postgres:17-alpine` (internal network, tmpfs, non-superuser role, production policy verbatim): no-context reads return nothing; cross-tenant writes refused; after commit/rollback/drop/error/panic/cancelled statement the reused connection carries no tenant identity; 48 tasks × 25 transactions on a 3-connection pool never see another tenant; mutation (session-scoped GUC) fails the leak tests. The runner applied **all 111 real migrations of the 7 Python services** to empty databases as the unprivileged role; ledger checksums equal Python's (and for all 160 files in the repo); a second run is a no-op; every policy table has RLS enabled and forced. That run confirmed from DDL that `billing-svc` and `email-worker` define **no** RLS policies (owner decisions D-01/D-02).
*Not covered:* TLS to Postgres is configured but not exercised against a TLS server; PgBouncer transaction pooling only with `statement_cache_capacity = 0`; `LISTEN/NOTIFY`, read replicas and Go pgx-specific settings are not ported.
```bash
tools/dev/cargo.sh test -p bliss-db                 # 12 unit/checksum tests, no database
crates/bliss-db/tests/run-db-tests.sh               # + 20 database tests (13 RLS, 7 migration) and 8 in bliss-crypto
```

### bliss-internal-auth — `X-Internal-Token` comparison
Constant-time, fail-closed comparison of the service-to-service secret (`matches(headers.get(HEADER), &settings.internal_token) -> bool`). Each service validates callers against its **own** secret, so one leak opens one service; only the comparison is shared. An empty expected secret never means "accept anyone"; an empty/missing provided value is rejected up front; it returns a `bool` so each service keeps its own status code and body. Lengths are not hidden (as in `hmac.compare_digest` and Go `ConstantTimeCompare`). *Verified* against the real Python `internal_token_matches` and Go `internalauth.Matches` over 2,324 pairs (`tests/gen_goldens.sh`); a case-insensitive mutation fails.

### bliss-kafka — Kafka building blocks (`rust-rdkafka`, ADR-06)
| Module | Verified against |
|---|---|
| `security` — `KAFKA_SECURITY_PROTOCOL`/`KAFKA_SASL_*`/`KAFKA_SSL_CA_LOCATION` → TLS + SASL; same accepted values, refusals and error text as `services/shared/kafkaauth` | the real legacy relay binary under 179 environments (70 accepted, 109 refused, identical messages) |
| `partitioner` — segmentio/kafka-go `Hash` balancer (FNV-1a 32 → `int32` → signed modulo → negate) | the real kafka-go v0.4.48 over 1,612 keys × 21 partition counts (33,852 placements) |
| `producer` — lazy, `acks=all`, explicit partition; all-or-error batches; bounded send timeout | legacy unit/parity evidence plus a real-broker suite that must be rerun after migration |
| `consumer` — groups, manual commit, seek, pause/resume, W3C trace-parent extraction | not yet real-broker verified |

The partitioner exists because Kafka only keeps a key's messages ordered if the key keeps landing on the same partition, and librdkafka's default hash differs from kafka-go's; a Rust producer must pick the same partition or in-flight nudges lose ordering across a rolling cutover. Behaviour: construction never connects (a service serves health with Kafka down); `DEFAULT_RETRY_DEADLINE` 10 s bounds acknowledgement; if any partition fails the whole batch is reported failed (at-least-once) and the connection dropped; `Debug` of `SecurityConfig` prints protocol/mechanism only; compression off.
`crates/bliss-kafka/tests/run-broker-tests.sh` (9 tests, single-node KRaft broker with PLAINTEXT + SASL_PLAINTEXT on a private `--internal` network, labelled containers) proves: 400 messages over 6 partitions land on the kafka-go partition in per-key order; SASL PLAIN/SCRAM-SHA-256/-512 publish; a wrong password is rejected and writes nothing; a plaintext client is refused by the SASL listener; an unreachable broker / unknown topic error instead of hanging. `gen_kafkaauth_matrix.py CA_DIR OUT` regenerates the legacy-binary matrix.
*Not covered:* TLS (`SSL`/`SASL_SSL`) against a real TLS broker (config and refusals verified; no handshake run; tracked in `MIGRATION_STATUS.md`).

### bliss-observability — logs and metrics in the legacy formats
Log pipelines, dashboards and alert rules were written against the legacy formats, so both dialects are reproduced byte for byte.

| | slog (Go) | structlog (Python) |
|---|---|---|
| Layout | `time`, `level` (UPPER), `msg`, attributes in order | attributes, `event`, context (`request_id`), `level` (lower), `timestamp` |
| Separators / non-ASCII | `,` `:` / raw UTF-8 (U+2028/2029, controls escaped) | `, ` `: ` / `\uXXXX` outside printable ASCII, surrogate pairs |
| Time / levels | RFC 3339 trimmed nanoseconds `Z` / `DEBUG INFO WARN ERROR` (`Critical` = `ERROR+4`) | `isoformat()` microseconds `Z` / `debug info warning error critical` |
| Numbers | Go `encoding/json` floats | Python `repr(float)` |

*Verified* against the real Go 1.26 `log/slog` JSONHandler (35 cases), the real structlog 24.4.0 pipeline of the Python services (same cases), 17,114 doubles through Python `json.dumps` and Go `json.Marshal`, and 26 level names; the bulk float corpus found a real bug (Rust rounded an exact shortest-digit tie up; digits now come from `ryu`). Metrics: `metrics::{Counter, Gauge, Exposition}` write Prometheus text 0.0.4; labelled series and histograms arrive with the services that need them.
*Differences:* always UTC `Z` (Go prints the local offset); non-finite floats are not representable; a Python level name that is a non-integer `logging` attribute falls back to INFO (Python crashes); no tracebacks (log the error as a field); a Python field named `event` is a `TypeError` in Python, the message wins here. **OpenTelemetry tracing is not implemented** (the legacy sticky-relay has none; sticky-svc's `tracing.py` is ported with sticky-svc).

### bliss-outbox — outbox database primitives
SQLx primitives for the transactional outbox tables: advisory-lock coordination, `FOR UPDATE SKIP LOCKED` batch claiming, publish-state updates, oversized-payload quarantine, attempt/dead-letter transitions, bounded exponential backoff values, explicit transaction/row-lock ownership. It deliberately owns neither tenant policy nor Kafka publishing (callers begin the tenant/system transaction and supply the producer). Delivery is at-least-once: a row is marked published only after broker acknowledgement; per-key ordering follows each service's own partition/key behaviour. Protocol and verification: [`../docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md`](../docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md).

### bliss-redis — small Redis client with the failure behaviour services rely on
Built from the documented Redis usage inventory (see `MIGRATION_STATUS.md`). **Lazy** (`open` never connects); hard limits of 250 ms connect and 250 ms per command (`RedisConfig::guard`; the authz guard is on every authenticated request, so this is a latency SLO); **no retries** (the caller decides what a failure means); `redis://` and `rediss://` (rustls + ring, system roots), user/password/DB from the URL, errors never contain the URL; commands `MGET`, `GET`, `SCAN MATCH`, `PING` (more are added by the first service that needs them, e.g. `INCR`/`EXPIRE` for sticky-svc's rate limiter). *Verified* against a real Redis 7 (`tests/run-redis-tests.sh`, 6 tests): `MGET` order with missing keys and Unicode/empty values, a 1,800-key `SCAN`, fast refused connection without URL leak, a `docker pause`d server cut off at 250 ms, reconnection, malformed URL rejected without echoing a password. *Not verified:* `rediss://` against a real TLS Redis. *Open shared-crate requests* (EVAL/token-bucket helper for fleet-wide rate limiting, Redis Cluster client, error-kind classification) are tracked per service in `SERVICE_MIGRATIONS.md`.

## Related documentation
Merged into this file (2026-12-04): the READMEs of `bliss-auth`, `bliss-authz`, `bliss-config`, `bliss-crypto`, `bliss-db`, `bliss-internal-auth`, `bliss-kafka`, `bliss-observability`, `bliss-outbox`, `bliss-redis`, `doc-converter` and `sticky-relay`. Earlier text is recoverable from git history (tracked files) or the cleanup backup noted in `docs/cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md`.

**Last verified:** 2026-12-30 against the tree: toolchain pin `1.100.0` (`rust-toolchain.toml`, `tools/dev/cargo.sh` image tag), workspace members in `Cargo.toml` (edition 2024), the `crates/` and `tools/` directory listings, every script/test path cited above, and the Go version (`go 1.26.0` in all `services/*/go.mod`). **Unverified (not re-run):** every test count, corpus size and verification figure — they are as recorded 2026-12-04 from the twelve merged READMEs, and no builds were run. Per-service migration status is in `../docs/migration/rust/MIGRATION_STATUS.md`, not here.
