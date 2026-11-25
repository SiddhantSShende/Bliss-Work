# CROSS_SERVICE_ARCHITECTURE_AUDIT

Shared crates, messaging (Kafka), authentication, data and operational architecture.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
# Lead summary

1. **Shared crates are mostly a faithful port of the legacy libraries** (`bliss-auth`, `bliss-authz`, `bliss-internal-auth`, `bliss-crypto`, `bliss-observability`, `bliss-db`), with executed evidence from 2026-11-17/18 for most; the defects are at the edges: Kafka (TLS property, blocking metadata fetch per publish, async commits, null keys), Redis (no cluster client, TLS never run), outbox (five copies of the drain loop with constant drift: 900,000 vs 1<<20 bytes, dead pool-owning API dead-letters after 8 attempts instead of 600).
2. **Partitioner finding (FNV vs Murmur2):** *Go-replacing* producers (sticky-relay, messaging, notification, ws-gateway park/delivery) must use kafka-go `Hash{}` (FNV-1a) — legacy sets `Balancer: &kafka.Hash{}` explicitly, so the kafka-go default (round-robin) does not apply. *Python-replacing* producers (task, billing, sticky-svc, integrations, auth, email-worker DLQ) must use Murmur2 — aiokafka 0.12.0 `DefaultPartitioner`, no `partitioner=` override anywhere. Every Rust producer site selects accordingly (table in §2.3). Source-level equivalence is assertable; broker-level is not (no real-aiokafka run, no rdkafka explicit-partition run, no TLS). The default of `KafkaPublisher::new` is the Go hash — a trap for future Python-replacing services.
3. **No OpenTelemetry anywhere** (0 hits in any manifest or lock).
4. **Operational architecture:** Python-shaped ops wiring (healthchecks, scripts, runbooks) for auth, billing, email, notification, messaging, ws-gateway; ws-gateway image has no HEALTHCHECK/EXPOSE and no compose overlay; auth-svc has no overlay.
5. **Concurrent-session artefacts:** ws-gateway crate was edited by two sessions on 2026-11-23; lib/module and cross-crate reference checks found no dangling modules (28 modules, 72 references resolve), but stale comments/docs contradict code (e.g. `route_consumer.rs` header says broadcast is not implemented; it is in `fanout.rs`).

---


## 0. Executive summary (top findings)

| # | Sev | Finding |
|---|---|---|
| X-01 | **Critical (build)** | `Cargo.lock` is corrupt: 27 duplicate `[[package]]` entries (23 name+version pairs appear 2-3 times), 58 dependency references point at versions that are not in the file, and 3 crates are locked at versions that violate their Cargo.toml requirement (`base64 0.23.1` vs `"0.22"`, `getrandom 0.4.3` vs `"0.3"`, `nix 0.32.0` vs `"0.30"`). Every `cargo ... --locked` (all 12 Dockerfiles, CI) is expected to be rejected by Cargo. The docs' "static lock check: 0 problems" only compared names. |
| X-02 | **High (functional)** | `bliss-kafka/src/security.rs:148` sets `ssl.minimum.tls.version`, which is not a librdkafka 2.12.1 property (absent from the `rdkafka_conf.c` property table shipped in the registry cache). With `KAFKA_SSL_CA_LOCATION` set, `ClientConfig::create()` should fail -> every Rust producer/consumer reports "invalid kafka producer/consumer configuration". Never exercised (no TLS test exists). |
| X-03 | **High (evidence)** | All Kafka broker/partition evidence (`evidence/phase0/kafka-broker-tests.txt` 2026-11-18T06:13Z, sticky-relay system parity) predates the rskafka -> rdkafka swap and the producer rewrite; docs admit it (`MIGRATION_STATUS.md:65,119`). No broker-level evidence exists for Murmur2 at all. |
| X-04 | Medium | Supply-chain gate is red by construction: `tools/dev/audit.sh:19` requires chrono's only dependent to be `rskafka` (no longer in the lock; dependents are integrations-svc and telemetry-svc); `deny.toml:13` and `.cargo/audit.toml:9` carry the stale reason. CI job `checks` would fail on `audit.sh`. |
| X-05 | Medium | `ws-gateway/src/frames.rs:138` has a production `.expect()`; workspace lint is `warn` (`Cargo.toml:94-96`) and CI runs clippy `-D warnings`, so the `checks` job fails. README claims these are "denied". |
| X-06 | Medium | Redis Cluster is not supported by `bliss-redis` (single-node `redis::Client`). Legacy Go (messaging-svc x2, ws-gateway) builds a `ClusterClient` when `REDIS_URL` has >1 comma-separated URL. Rust ws-gateway/delivery-svc refuse to start; messaging-svc silently uses the first URL. Production compose is single-node, so impact is latent. |
| X-07 | Medium | CI has never run; only doc-converter and sticky-relay images + 4 shared-crate suites are in the workflow. 9 services have DB/Redis/Kafka suites (`run-*.sh`) that CI never calls, and auth-svc/messaging-svc have no DB/Redis/Kafka suite at all. |
| X-08 | Medium | Outbox drain loop is implemented 5 times (bliss-outbox-worker, sticky-svc, integrations-svc, auth-svc, messaging-svc) with divergent constants/semantics; `bliss-outbox` has an unused pool-owning `Outbox` API with different semantics (dead-letter at 8 attempts, 900_000-byte limit) and no DB test suite. |
| X-09 | Medium | Local fixed-window rate limiter copy-pasted in task-svc, sticky-svc, integrations-svc (identical), plus telemetry-svc/auth-svc/messaging-svc variants; no shared crate; copies without a hard map cap. |
| X-10 | Medium | No OpenTelemetry anywhere (0 crates in Cargo.toml and Cargo.lock). Go services (messaging/notification/ws-gateway) and Python services exported OTLP spans; Rust exports nothing. 3 services mint a `traceparent` header that references a trace that is never exported. |
| X-11 | Low-Med | Partitioner: source-level equivalence CAN be asserted for every producer site (table in section 2); two small behavioural deltas (null key -> empty key in outbox-worker, email-worker DLQ, notification DLQ). |

---


## 1. Shared crates audit (13 crates)

Sizes/tests (non-test src has 0 `unwrap/expect/panic/todo/unimplemented/unsafe` in all 13 crates — script output). All 13 crates use `[lints] workspace = true`, `edition/rust-version/version/publish` from workspace.

| Crate | LOC | #[test]+async | #[ignore] | Legacy counterpart | Evidence (latest) |
|---|---|---|---|---|---|
| bliss-auth | 1630 | 14 | 1 | `services/shared/jwks_auth` (py), PyJWT verify in each Py svc; Go `shared/jwtauth` | 11-18 live replay 1,238 cases vs real sticky-svc `verify_bearer` (auth-live-tests.txt) |
| bliss-authz | 949 | 8 | 2 | `shared/authz_version` (py), `shared/authzver` (go) | 11-18 5,336 cases vs Python guard (authz-live-tests.txt) |
| bliss-config | 950 | 17 | 0 | pydantic-settings + Go env parsing | 11-18 workspace run (12 matrix + 5 unit) |
| bliss-crypto | 4981 | 78 | 1 | `auth-svc/app/crypto.py` | 11-17 interop both directions (crypto-interop.txt) |
| bliss-db | 2005 | 32 | 0 | SQLAlchemy pool / pgx pool, RLS GUCs | 11-17/18 real PG17 (postgres-suites*.txt) |
| bliss-error | 643 | 10 | 0 | FastAPI error envelopes | 11-18 workspace run |
| bliss-http-metrics | 401 | 7 | 0 | prometheus-fastapi-instrumentator | **none** (not in any evidence file) |
| bliss-internal-auth | 115 | 3 | 0 | `shared/internal_auth`, `shared/internalauth` | 11-18, 2,324 pairs vs both legacy impls |
| bliss-kafka | 1498 | 24 | 10 | `shared/kafkaauth` (go), `kafka_security`+`kafka_lazy_producer` (py) | 11-18, **pre-rdkafka** |
| bliss-observability | 1388 | 21 | 0 | Go slog / structlog / Prom text | 11-18 goldens |
| bliss-outbox | 361 | 3 | 0 | `shared/outbox_dlq`, per-svc outbox | **none** (not in workspace-tests.txt; no tests dir) |
| bliss-outbox-worker | 338 | 2 | 0 | `app/outbox.py` pollers | **none** |
| bliss-redis | 974 | 6 | 7 | redis-py / go-redis | 11-18 6 live; source changed after (TLS `open_with_tls`, 2026-11-23 05:52, "written without a compiler") |

Evidence is not bound to a source hash (no file in `evidence/phase0` records a tree hash); all crate files carry the copy mtime 2026-11-23 05:33, so "unchanged since evidence" cannot be shown. Files demonstrably changed after the freeze: `bliss-kafka/src/{partitioner,producer}.rs` (08:25), `bliss-redis/src/lib.rs` + Cargo.toml (05:52), `bliss-outbox-worker/src/lib.rs`.

### 1.1 bliss-auth (`crates/bliss-auth`)
- JWT: EdDSA only (`jwt.rs:203-205` alg must equal `"EdDSA"`; `none`/HS*/RS* refused), ring Ed25519 verify, 64-byte signature check, canonical base64url, `crit`/`b64` handling, `iss` exact match, `exp/iat/nbf` with 30 s leeway, any truthy `aud` refused (`jwt.rs:~170`), `sub` and `jti` must be strings. Requires `sub, exp, iat` (PyJWT-derived).
- Deliberate deltas from Python: stricter (documented). **Delta vs Go jwtauth** (`services/shared/jwtauth/jwtauth.go:70-78`): Go (jwx) requires `exp` and non-empty `sub` + `org_id`, does NOT require `iat`, ignores `aud`, accepts any alg matching a JWKS key. Rust applies the Python rule to the Go services (messaging, notification, ws-gateway) too. Tokens minted by auth-svc carry `iat`/no `aud`, so no live regression expected; `aud` decision is open (OWNER BW2-03). Info.
- JWKS cache (`jwks.rs`): single-flight (state mutex held across fetch+retries), 300 s TTL, 10 s kid-miss cooldown, breaker 5/30 s, only OKP/Ed25519 with kid+x, refresh replaces key set, failed refresh keeps old keys. Matches `jwks_auth.py`. Gap kept from legacy: **no response-size cap** on the JWKS body (`jwks.rs` `resp.json::<Value>()`), 3 s timeout only (Low, legacy-preserved). `kid` of non-string truthy type -> no key (Python raises -> 500) — stricter.
- `resolve()` no-kid path: resolves only when exactly one key (legacy-identical).
- Evidence 11-18 predates bliss-redis TLS edit; guard path through `bliss-authz` -> `bliss-redis` changed since.

### 1.2 bliss-authz
Port of `authz_version.py` + Go `authzver`: `authz:v:{uid}`, `authz:ready` sentinel, `orgsusp:{org}`; one MGET; fail-closed 503 for org_admin/unsafe methods; member GET degraded-allow. Matches docs; fail-fast policy D-05 open (Python re-arm vs Go none). `AUTHZ_REDIS_URL`/`REDIS_URL`/`TB_ENV` read at `lib.rs:189-206`; production without Redis URL refuses to start (matches Go `NewVerifier`). MGET across 3 keys is not cluster-safe (CROSSSLOT) — see section 3.

### 1.3 bliss-internal-auth
Constant-time (`subtle`), empty expected/provided -> false, length mismatch early-exit (same as `compare_digest`/`ConstantTimeCompare`). Behaviour preserved (`src/lib.rs:25-32`). Python encodes both to UTF-8 bytes; Rust compares `as_bytes()` of `&str` — same.

### 1.4 bliss-config / bliss-error / bliss-observability / bliss-crypto / bliss-db
- Evidence-backed parity claims (real Go binary under 85/179 envs, pydantic 19,607 strings, slog/structlog byte-for-byte). Read: none found contradicting. NOT re-verified; evidence date 11-17/18 vs tree at 11-23.
- bliss-db: GUCs `app.org_id`, `app.user_id`, `app.bypass_rls` set with `set_config(..., true)` (tx-local) (`tx.rs:64,70,79`); `begin_system` gated by cargo feature `system-scope` (`lib.rs:21`, `tx.rs:30,77`); every consumer that calls `begin_system` enables it in its own Cargo.toml (checked: auth, billing, email-worker, integrations, messaging, notification, sticky-svc, task, telemetry, outbox-worker). Pool: 10 conns, 30 s acquire, `statement_timeout` 30 s (`config.rs:69-72`) = legacy. `bliss-crypto` `postgres` feature wiring OK (`Cargo.toml:15,33-34`).
- sqlx workspace features `runtime-tokio, tls-rustls-ring-native-roots, postgres, uuid` (`Cargo.toml:59`): `serde_json::Value` binds are fine because `sqlx-postgres` depends on `sqlx-core` with `features=["json"]` (registry `sqlx-postgres-0.8.6/Cargo.toml:167-169`); the docs' "sqlx without json" risk is unfounded. No `chrono/time/decimal` sqlx bindings exist in source (grep) — OK.
- `bliss-http-metrics/src/size.rs` (163 lines) is **orphaned**: not declared by any `mod` (`lib.rs` has only `pub mod go` and `mod tests`), `lib.rs:17` says "NOT ported", yet `size.rs` documents itself as wired via `crate::render`. Dead, never compiled. Docs (`UNVALIDATED_SOURCE_CHANGES.md`) acknowledge it. Info.

### 1.5 bliss-kafka (producer/consumer/security)
- `producer.rs`: lazy `FutureProducer`; config `acks=all`, `enable.idempotence=true`, `compression.type=none`, `message.timeout.ms=10000`, `socket.timeout.ms=10000` (`:48-51`, duplicated at `:93-96` in `client_id()` which rebuilds a second producer). Matches `kafka_lazy_producer.py` (acks all + idempotence) and kafka-go `RequireAll`.
  - **F-K1 (Medium, ops/perf)**: `partitions()` (`:114-141`) calls blocking `client().fetch_metadata(topic, 10 s)` inside an `async fn` on every `publish`; and `flush()` (`:207`) is sync. A metadata round trip per outbox row (KafkaPublisher publishes one message per call) and up to 10 s of blocked tokio worker thread when the broker is slow. No `spawn_blocking`. Legacy clients cache metadata.
  - `Message.key: Vec<u8>` — **no null-key representation**. Every record is sent with a non-null (possibly zero-length) key (`FutureRecord::key(&[])`). Legacy: aiokafka `key=None` -> random partition; kafka-go nil key -> round-robin.
  - Sequential awaits per message (no batching) — throughput only.
- `consumer.rs`: `enable.auto.commit=false`, `enable.auto.offset.store=false`, `session.timeout.ms=10000`, `auto.offset.reset` earliest default; **`commit_offset` uses `CommitMode::Async`** (`:~140`): the `Result` only reflects enqueue; commit errors are invisible (legacy Python `await consumer.commit()` / kafka-go `CommitMessages` are synchronous). No `max.poll.interval.ms` override (default 5 min; `ws-gateway/src/route_consumer.rs:32` already flags a known difference). No rebalance handling. Low-Med, NOT VERIFIED.
- `security.rs`: mapping of `KAFKA_SECURITY_PROTOCOL`/`KAFKA_SASL_*`/`KAFKA_SSL_CA_LOCATION` with Go error strings (179-env matrix, `tests/kafkaauth_matrix.rs`, passed 11-18 pre-rdkafka). **F-K2 (High)**: `security.rs:146-150` `config.set("ssl.minimum.tls.version","TLSv1.2")` — property does not exist in librdkafka 2.12.1 (`rdkafka-sys-4.10.0+2.12.1/librdkafka/src/rdkafka_conf.c` lists `ssl.cipher.suites`, `ssl.curves.list`, `ssl.ca.location`, `ssl.endpoint.identification.algorithm`, … no min-version property). librdkafka rejects unknown properties at `rd_kafka_conf_set`, so `config.create()` returns an error and `Producer.config_error` makes every publish fail (and `Consumer::with_offset_reset` returns Err). Triggered only when a CA path is configured (private-CA SASL_SSL/SSL). Current prod compose has no `KAFKA_SECURITY_PROTOCOL` in the visible file (plaintext internal Kafka) so latent, but any TLS rollout breaks. No test builds a client with a CA (broker suite covers PLAINTEXT + SASL_PLAINTEXT only; docs: "TLS handshake … remain required"). Also when no CA is set the TLS 1.2 floor of the Go config is not expressed at all (OpenSSL default).
  - Secrets: `sasl.password` passed via `ClientConfig` (not logged here; `SecurityConfig` Debug impl not checked — NOT VERIFIED).
- `ssl-vendored` + `cmake-build` (`Cargo.toml:29` workspace rdkafka) builds OpenSSL and librdkafka from source (needs cmake, C/C++ compiler, perl, make). Dockerfiles install `cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev` only; g++/make/perl come from the `rust:trixie` (buildpack-deps) base — implicit. Runtime image installs `libsasl2-2` (sasl2-sys links dynamically); no `libssl` needed (vendored). NOT VERIFIED.
- Lock also contains `aws-lc-rs/aws-lc-sys` (via rustls default features, needs cmake) alongside `ring` (explicit in bliss-redis `Cargo.toml:12`, sqlx, auth-svc, ws-gateway, notification-svc). With both rustls providers compiled, `rustls::ClientConfig::builder()` panics unless a process default is installed; only `bliss-redis/src/lib.rs:73` installs it (inside `Redis::open`). auth-svc's own `redis::Client` (`auth-svc/src/redisx.rs`, `rediss://` per `docker-compose.prod.yml:611`) relies on that having run first (**F-K3, Low-Med, NOT VERIFIED**: fragile init-order dependency).

### 1.6 bliss-outbox / bliss-outbox-worker
- `OutboxTx` (used by workers): advisory xact lock `pg_try_advisory_xact_lock(hashtext($1)::bigint)`, claim `ORDER BY created_at, id ... FOR UPDATE SKIP LOCKED`, quarantine-oversize, record failure with `max_attempts` — mirrors legacy `outbox_dlq` (limit `1<<20`, 600 attempts).
- **F-O1 (Medium, parity)**: constants disagree inside the same crate pair: `bliss-outbox/src/lib.rs:11` `DEFAULT_MAX_PUBLISH_BYTES = 900_000` vs `bliss-outbox-worker/src/lib.rs:41` `1 << 20` and legacy `services/shared/outbox_dlq/outbox_dlq.py:66` `1 << 20`. sticky-svc overrides to `1<<20` (`sticky-svc/src/app.rs:690`); anything using the bliss-outbox default is at 900_000.
- **F-O2 (Medium)**: the pool-owning `Outbox` API (`lib.rs:~160-330`) is dead code with different semantics: `record_publish_failure` dead-letters at `attempts >= 8` (`:307`), `claim` omits `id` tiebreak, `quarantine_oversize` writes fixed text. Nothing in the workspace calls it (grep: only `OutboxConfig`/`OutboxTx`/consts used). A future caller silently gets 8 attempts instead of 600.
- **F-O3 (Medium, dup)**: the loop exists in 5 variants: `bliss-outbox-worker` (task-svc, billing-svc, notification-svc), `sticky-svc/src/workers.rs`, `integrations-svc/src/workers.rs`, `auth-svc/src/events.rs`, `messaging-svc/src/outbox_poller.rs` (Go-poller port). Header comment (`outbox-worker/src/lib.rs:6-8`) names only two copies. Each independently re-states `MAX_PUBLISH_BYTES/ATTEMPTS` (auth-svc `events.rs:47-48`, integrations `workers.rs:27-28`).
- Payload bytes: worker publishes `payload.to_string()` (compact serde_json, UTF-8) (`outbox/src/lib.rs:122`), legacy Python re-serializes with `json.dumps` default separators + `ensure_ascii`, Go publishes PG jsonb text. Semantically equal JSON; byte-different on the wire and in the oversize measurement. Low, NOT VERIFIED consumer impact.
- `kafka_key NOT NULL` in all legacy outbox tables (migrations: task `001_init.sql:47`, billing `0001:159`, sticky `005_outbox.sql:16`, integrations `0001:128`, auth `0001:83`), so `unwrap_or_default()` at `outbox-worker/src/lib.rs:253` is unreachable in practice (Info).
- `KafkaPublisher` holds a tokio `Mutex` across `producer.publish().await` (`:89`) -> all topics serialized; plus F-K1. Behavioural parity with the legacy single-threaded drain, but throughput lower.
- Evidence: none for either crate (`workspace-tests.txt` lists neither; `bliss-outbox` has no `tests/`, docs call it "FOUNDATION IN PROGRESS … requires a real database suite", yet 5 services use it).

### 1.7 bliss-redis
See section 3. Additional: commands limited to what legacy exercised; hard 250 ms connect/response timeout for all (including pipelines — ws-gateway delivery bins override to 1 s connect, `delivery-svc.rs:~103`); no retries; Lua via `redis::Script` (EVALSHA/EVAL fallback); pub/sub `Subscription` on a dedicated connection (`lib.rs:780-809`) with no auto-reconnect (callers must). `tls-rustls-insecure` is compiled into every service (`Cargo.toml:11`); `REDIS_TLS_SKIP_VERIFY` honored in ws-gateway (Go parity), production-reachable by env (Low).

### 1.8 Duplicate implementations across services (grep evidence)
| Concern | Where | Notes |
|---|---|---|
| JWT verification | single: `bliss-auth` (+ `auth-svc/src/security.rs:83` calling `bliss_auth::jwt::decode`; `ws-gateway/src/claims.rs` derives from verified map) | **No second verifier found**; good. |
| Rate limiter | `task-svc/src/middleware.rs:68-93`, `sticky-svc/src/middleware.rs:20-48`, `integrations-svc/src/middleware.rs:20-48` (identical: `HashMap<String,(window,count)>`, `retain` only when `len>4096`, no hard cap), `telemetry-svc/src/ratelimit.rs`, `auth-svc/src/ratelimit.rs` (MAX_BUCKETS 100_000), `messaging-svc/src/middleware.rs:187-262` (sharded, evicting), `ws-gateway/src/frames.rs` (`buckets.clear()` when full, `:127`) | Local fallback only used when Redis absent; within one window the map is unbounded (key includes client IP; spoofable if trust-hops misconfigured). D-06 slowapi bucket compatibility open. Medium/Low. |
| Outbox drain | see F-O3 | |
| structlog layer | `sticky-svc/src/structlog_layer.rs` == `integrations-svc/src/structlog_layer.rs` (diff = 4 lines, name only) | `bliss-observability` has the formatter but no `tracing` layer |
| traceparent | `sticky-svc/src/trace.rs` == `integrations-svc/src/trace.rs` (0-line diff); `telemetry-svc/src/trace.rs` variant | |
| test harness | `tests/postgres.rs` in 7 services (1615 lines) | |
| redis commands | `auth-svc/src/redisx.rs` (own `redis` dep for publish/script/SCAN/pipeline) | REQUESTS.md asks to move to bliss-redis |
| healthcheck | each main.rs implements `healthcheck` subcommand | fine |

Unbounded resources: 1 `unbounded_channel` (`ws-gateway/src/bin/ws-gateway.rs:594`, worker->socket out queue; slow client can grow memory — NOT VERIFIED whether backpressured upstream); JWKS body uncapped; local limiters as above. Error handling: libs return `Result`; no `unwrap`/`panic` in production code except `ws-gateway/src/frames.rs:138` `.expect("inserted above")`.

---

## 2. KAFKA PARTITIONER DEEP CHECK

### 2.1 Algorithm correctness (source level)
`crates/bliss-kafka/src/partitioner.rs`
- **kafka-go `Hash{}` (v0.4.48 per every legacy go.mod: `services/{sticky-relay,messaging-svc,notification-svc,ws-gateway,region-bridge}/go.mod`, `shared/kafkaauth/go.mod:5`)**: FNV-1a 32 (`0x811c9dc5`, prime `0x01000193`, xor-then-multiply) `:9-16`; `int32(sum) % int32(n)`, negate if negative (`:20-27`, `wrapping_rem`). Matches kafka-go's documented Sarama-compatible logic (`Hash.Balance`: `partition := int32(hasher.Sum32()) % int32(len(partitions)); if partition < 0 { partition = -partition }`; nil key -> round-robin). I cannot read kafka-go source on this host (not in a module cache — `find` found none); statement is from the library's known code plus the Go oracle below.
- Go oracle: `sticky-relay/tests/legacy_parity.rs:195` compares `hash_partition` to golden placements generated by the real Go package (`tests/oracle_go`, 1,612 keys x 21 partition counts = 33,852 placements, docs `sticky-relay-migration.md:30`). `hash_partition` is byte-identical to the 11-23 05:33 freeze (diff of freeze vs now shows only additions) so the golden result transfers to the function (executed 2026-11-18, `workspace-tests.txt` sticky-relay `legacy_parity` 7 passed).
- Unit test `negative_hashes_are_negated_not_wrapped` (`:112-117`) is self-referential (compares with its own expression) but FNV vectors are the published reference (`a`->0xe40c292c, `foobar`->0xbf9cf968 — I re-computed both).
- **Murmur2** (`:50-84`): seed `0x9747b28c ^ len`, m=`0x5bd1e995`, r=24, little-endian 4-byte blocks, tail switch (3/2/1 bytes xor, multiply by m after tail byte 0), final `h^=h>>13; h*=m; h^=h>>15`, logical u32 shifts, returns signed i32. I re-implemented the Java `Utils.murmur2` independently in Python and obtained identical values for all five vectors in the Rust test (`"21"` -973932308, `"foobar"` -790332482, `"abc"` 479470107, `"a-little-bit-long-string"` -985981536, `"a-little-bit-longer-string"` -1486304829) plus Kafka's long vector (`lkjh234lh9fiuh90y23oiuhsafujhadof229phr9h19h89h8` = -58897971, not in the Rust test). `murmur2_partition` = `(murmur2 & 0x7fffffff) % n` (`:87-91`) = Kafka `Utils.toPositive` + aiokafka `DefaultPartitioner` (`idx = murmur2(key); idx &= 0x7fffffff; idx %= len(all_partitions)`). The two UUID-key partition expectations in `murmur2_partitions_match_aiokafka_for_known_uuid_keys` (`:140-145`: (2,11), (1,1)) I reproduced with my Python port; they are NOT derived from a real aiokafka run (no aiokafka on host; docs `UNVALIDATED_SOURCE_CHANGES.md` "verified in an independent Python port, Rust never compiled").
- Null key: aiokafka `DefaultPartitioner` -> `random.choice(available)`; kafka-go -> round-robin. Rust has no null-key path (see 2.4). Empty string vs None distinction lost.
- Explicit-partition send: `FutureRecord::partition(p)` bypasses librdkafka's own partitioner; partition count taken from fresh metadata per publish (`producer.rs:114-141`), assumes ids `0..n-1` (same assumption as legacy partition lists sorted).

### 2.2 Legacy producers (read from source)
- **Go (all `kafka.Hash{}`, kafka-go v0.4.48; `Balancer` set explicitly, so the unset default (RoundRobin in v0.4.x `Writer`) does not apply):** `sticky-relay/internal/emit/producer.go:102-109` (key = assignee id `:85`, RequireAll, BatchTimeout 50 ms); `messaging-svc/internal/kafka/outbox.go:103-118` (key `[]byte(r.Key)` `:346`); `notification-svc/internal/outbox/outbox.go:56-65` (key `:189`) and DLQ writer `notification-svc/internal/consumer/consumer.go:108-116` (key = original `m.Key`, may be nil -> round-robin `:302`); `ws-gateway/internal/durable/park.go:132-140` (key `:206`); `region-bridge/cmd/bridge/main.go:201-226` (retained Go, not ported). No `Murmur2Balancer`/`CRC32Balancer`/LeastBytes anywhere (`grep Balancer` over all `*.go`).
- **Python (aiokafka==0.12.0 in 8 requirements files; no `partitioner=` argument anywhere — `grep partitioner` over `services` = 0):** default `DefaultPartitioner` = murmur2. Producers: `shared/kafka_lazy_producer` (acks=all, idempotence on) used by task/billing/sticky/integrations pollers (`key=row.kafka_key` via `key_serializer` that encodes str / passes None); `auth-svc/app/events/poller.py:222-224` (`key=row.kafka_key.encode()`); `email-worker/app/worker.py:143` + `relay_consumer.py:295` plain `AIOKafkaProducer(bootstrap, **security)` (no acks/idempotence args, default acks=1) and DLQ sends **without a key** (`worker.py:661-665`, `relay_consumer.py:1157-1161`). telemetry-svc has no producer.

### 2.3 Rust producer sites vs legacy
| Rust site | Partitioner in Rust | Legacy producer / partitioner | Equivalent? |
|---|---|---|---|
| `sticky-relay/src/emit.rs:88` (`Producer::new(..).client_id`) | default `KafkaGoHash` | Go `Hash{}` (producer.go:106) | **Yes (source + Go oracle + old/new broker parity, pre-rdkafka)** |
| `messaging-svc/src/outbox_poller.rs:199` | default Hash | Go `Hash{}` (outbox.go:107) | Yes (source) |
| `ws-gateway/src/park.rs:209` (delivery-svc park) | default Hash | Go `Hash{}` (park.go:136) | Yes (source) |
| `notification-svc/src/main.rs:157` -> `bliss_outbox_worker::KafkaPublisher::new(..)` (no `.partitioner`) | default Hash | Go `Hash{}` (outbox.go:60) | Yes (source) |
| `notification-svc/src/consumer.rs:799` DLQ `Producer` | default Hash | Go `Hash{}` (consumer.go:113), key = original (nil->round-robin) | Yes for keyed; **null key -> empty key** (`consumer.rs:882` `unwrap_or_default`) |
| `task-svc/src/main.rs:171-176` (outbox-worker) | `.partitioner(Murmur2)` | aiokafka default | Yes (source) |
| `billing-svc/src/main.rs:128-137` (outbox-worker) | Murmur2 | aiokafka default | Yes (source) |
| `integrations-svc/src/workers.rs:76-83` | Murmur2 | aiokafka default | Yes (source) |
| `sticky-svc/src/workers.rs:225-232` | Murmur2 | aiokafka default | Yes (source) |
| `auth-svc/src/events.rs:156-159` | Murmur2 | aiokafka default | Yes (source) |
| `email-worker/src/dlq.rs:100` | Murmur2 | aiokafka, **key=None** | Partition choice differs by design: legacy random, Rust deterministic hash of `eventId` (`worker.rs:539-541`, `relay.rs:870-871`); record gains a key legacy did not have. Low. |
| `crates/bliss-outbox-worker` default (no override) | Hash | n/a | Any new service using `KafkaPublisher::new` defaults to the Go hash, even if its legacy was Python — **default is a trap** (Info; each current Python-svc caller overrides explicitly; verified for task, billing; integrations/sticky/auth use own loops). |
| `ws-gateway/src/bin/outbox-redrive.rs`, `delivery.rs` | consumers only (rdkafka direct, no producer) | n/a | n/a |
| `telemetry-svc`, `doc-converter` | no Kafka producer | n/a | n/a |
`grep Producer::new|FutureProducer|BaseProducer|ThreadedProducer` over the workspace finds no producer construction outside `bliss-kafka` (other than tests/doc comments). Every site therefore passes through `Producer::publish*`, which always sets an explicit partition.

### 2.4 Behavioural deltas
1. Null key: `Message.key: Vec<u8>` — legacy None-key records (email-worker DLQ; notification DLQ of key-less poison; outbox `kafka_key` is NOT NULL so n/a) become keyed with a zero-length or eventId key (Low).
2. Python `email-worker` producers use default acks (aiokafka 0.12 default `acks=1`) and no idempotence; Rust uses acks=all + idempotence for all (stricter, Info).
3. Per-publish metadata fetch (F-K1).
4. Compression: none both sides. `message.timeout.ms=10000` vs kafka-go `WriteTimeout` 10 s (ws-gateway) / default.

### 2.5 Verdict
- **Source-level equivalence CAN be asserted** for every producer site: FNV-1a/kafka-go-Hash (Go oracle 33,852 placements, unchanged function) and Murmur2/aiokafka (independent re-implementation matches Kafka's published vectors, `&0x7fffffff % n`, UTF-8 key bytes as `key_serializer` produces).
- **Broker-level evidence**: (a) `bliss-kafka` `plaintext_publish_lands_on_the_kafka_go_partition_in_order` passed 2026-11-18 (`kafka-broker-tests.txt`) but compares against the Rust `hash_partition` (self-referential) and ran on the pre-rdkafka client; (b) sticky-relay old(Go)-vs-new system parity 26/26 + 9/9 compares real kafka-go partitions with Rust's on a real broker — the only true cross-implementation broker evidence, also pre-rdkafka; (c) **none** for Murmur2 against a real aiokafka producer, none for any Rust service producing through rdkafka with an explicit partition, none for TLS. `NOT VERIFIED — REQUIRES ISOLATED VALIDATION`: rdkafka honours the explicit partition on a real broker for idempotent producer; murmur2 placement vs a real aiokafka 0.12.0 run over a multi-partition topic; behaviour after partition-count change.

---

## 3. REDIS

- `bliss-redis` capabilities (`crates/bliss-redis/src/lib.rs`): single `redis::Client` + one multiplexed connection (lazy, re-established); `redis://`/`rediss://` (rustls+ring, system roots, optional CA PEM/insecure via `open_with_tls` `:97-117`, written without compiler); GET/MGET/SCAN/PING/ZADD(+EXPIRE Lua)/ZRANGEBYSCORE/ZREM/ZCARD/ZSCORE/SET EX/DEL; Lua scripts (rate-limit INCR+EXPIRE `:370-390`, outbox append, presence add/remove); pipelines; **pub/sub** subscribe (`:780-809`); a `*_clustered` variant of one presence op (`:648`) that only changes key tagging. **No `ClusterClient`, no `cluster-async` feature, no sentinel.**
- Which services need Cluster: legacy Go only when `REDIS_URL` holds several comma-separated URLs: `messaging-svc/internal/middleware/ratelimit_shared.go:122-148`, `messaging-svc/internal/readcache/readcache.go:155-185`, `ws-gateway/internal/store/store.go:85-115` (ws-gateway also `REDIS_CLUSTER_URLS`). Python services use a single URL. `docker-compose.prod.yml` (production checkout, names only): one `redis:7.4-alpine` service (`:606`), `REDIS_URL` pointing at `rediss://…@redis:6379/0` (`:611`), `REDIS_ADDR: redis://redis:6379` (`:1457`); **no cluster in production** -> latent.
- Rust behaviour on a multi-URL config: `ws-gateway/src/bin/ws-gateway.rs:1241-1250` and `ws-gateway/src/delivery.rs:55-67` refuse to start (clear message); `delivery-svc.rs:98` / `outbox-redrive.rs:100` hardcode `redis_clustered = false`; **`messaging-svc/src/app.rs:86` silently takes the first URL** for the read cache (and its rate limiter is in-process, not the Go shared Redis store — separate auditor). Authz MGET of `authz:v:{uid}` + `authz:ready` + `orgsusp:{org}` in one call would raise CROSSSLOT under a cluster (Go twin presumably same; NOT VERIFIED).
- `rediss://` against a real TLS Redis: not run (`MIGRATION_STATUS.md` redis row). Production compose already specifies `rediss://` -> first real TLS use will be in prod unless validated.
- Pub/sub users: authz/org-suspension announcements (`authz:changed`, `orgsusp:changed`); `Subscription` has no reconnect; consumers must re-check on drop (documented in source).

---

## 6. OpenTelemetry coverage
- `grep -i opentelemetry|tracing-opentelemetry|otlp` over all `Cargo.toml` and `Cargo.lock`: **0 hits**; registry cache has no opentelemetry crate. `REQUESTS.md` of sticky/integrations/telemetry list "NEW-CRATES-NEEDED".
- Legacy: Python `services/shared/tracing/tracing.py` (OTLP when `OTEL_EXPORTER_OTLP_ENDPOINT` set; PRODUCER spans + `traceparent` Kafka headers in outbox pollers, e.g. `task-svc/app/outbox.py:202-213`), Go `messaging-svc|notification-svc|ws-gateway/internal/tracing` + `messaging-svc/internal/store/dbtracing.go`.
- Rust: `sticky-svc/src/trace.rs`, `integrations-svc/src/trace.rs` (identical), `telemetry-svc/src/trace.rs` mint a syntactically valid `traceparent` when the env var is set (`integrations-svc/src/workers.rs:96-110` -> `publish_with_headers`) but cannot export spans: header refers to a never-exported trace. `bliss-kafka` consumer exposes `w3c_traceparent()` (`consumer.rs:32`) but no service continues a trace. `email-worker/src/runtime.rs:14` states OTel not ported. auth-svc, task-svc, billing-svc, messaging-svc, notification-svc, ws-gateway, sticky-relay, doc-converter: no trace propagation or env handling at all (task/billing/auth outbox rows publish **without** `traceparent` even if OTLP is enabled, unlike their Python legacy). Impact: loss of distributed tracing and trace-linked Kafka headers; env var silently ignored. Owner decision needed (not made here).

---

## 7. Docs-vs-source contradictions (cross-cutting)
1. `UNVALIDATED_SOURCE_CHANGES.md` "static lock check … 0 problems" vs lock with 27 duplicates, 58 dangling refs, 3 requirement violations (4.3). The doc's description of the lock edits (+5 members only) omits the 25 rewritten entries.
2. `README.md`/`MIGRATION_STATUS.md`/`ENVIRONMENT_GATE_REPORT.md`: "no Rust/cargo on the host" vs `~/.rustup/toolchains/1.100.0*` + `~/.cargo/bin` + `~/.cache/bliss-cargo` (4.1).
3. `README.md` "unwrap/expect/panic are denied outside tests" vs `Cargo.toml:94-96` `warn` (effective only through `-D warnings`) and `ws-gateway/src/frames.rs:138`.
4. `MIGRATION_STATUS.md` phase table: `bliss-kafka` partition parity "real kafka-go Hash over 33,852 placements" fine for Hash, but the same row/doc says the evidence predates the client replacement; sticky-relay remains labelled `PARITY_VALIDATED` (row 2, `MIGRATION_STATUS.md:42`) although its own `:119` says the status must not stand until rerun.
5. `MIGRATION_STATUS.md` `bliss-outbox`: "FOUNDATION IN PROGRESS … requires a real database suite before use by a service" while 5 services use it and `bliss-outbox-worker/src/lib.rs:6-8` mentions only two copies of the loop (there are five).
6. `deny.toml:13`, `.cargo/audit.toml:9`, `tools/dev/audit.sh:17-22` describe an rskafka-based build graph (ADR-06 replaced it with rdkafka); `MIGRATION_STATUS.md:86` admits deny not rerun.
7. `docs/migration/rust/*` sqlx "`json` feature" compile-risk is moot (4.x / 1.4): `sqlx-postgres` forces `sqlx-core/json`.
8. `crates/bliss-http-metrics/src/size.rs` header says it is appended by `crate::render`; `lib.rs:17` says "NOT ported"; file is not compiled.
9. `docker/toolchain.Dockerfile` comment "SASL_SSL, the transport kafkaauth configures" vs `security.rs:148` unsupported property (2.F-K2).
10. `CI` header "Every step is a command that was run locally" — true only for the 11-17/18 command set; `checks` now covers 29 members never built together.

---

## 8. Findings list (cross-cutting)

| ID | Sev | Cat | Title | Location | Detail / consequence | Evidence |
|---|---|---|---|---|---|---|
| F-X-01 | Critical | build | Corrupt Cargo.lock | `Cargo.lock:292-303,1129-1165,1844-1859,2306-2331,3342-3360` (+58 dangling refs, e.g. `:185,852`) | duplicates, stale references, 3 requirement violations; all `--locked` builds fail until regenerated | read source + script |
| F-X-02 | High | functional | Unknown librdkafka property | `crates/bliss-kafka/src/security.rs:146-150` | CA-configured TLS/SASL_SSL clients cannot be created; never tested | read source + librdkafka conf table |
| F-X-03 | High | test | Kafka evidence predates rdkafka rewrite | `evidence/phase0/kafka-broker-tests.txt`, `evidence/sticky-relay/*` vs `producer.rs`, `Cargo.toml:29` | no valid broker evidence for current producer, explicit partitions, Murmur2, TLS | doc claim + source |
| F-X-04 | Medium | ops | Supply-chain gate stale/red | `tools/dev/audit.sh:17-22`, `deny.toml:13`, `.cargo/audit.toml:9` | CI `checks` fails; D-C1 open | read source |
| F-X-05 | Medium | build | Production `.expect` fails clippy gate | `ws-gateway/src/frames.rs:138`; lint `Cargo.toml:94-96` | CI red; README contradicts | read source |
| F-X-06 | Medium | parity | No Redis Cluster client | `bliss-redis`; `ws-gateway.rs:1244-1250`, `delivery.rs:55-67`, `messaging-svc/src/app.rs:86` | refusal / silent first-URL vs legacy `NewClusterClient` (`ratelimit_shared.go:133`, `readcache.go:167`, `store.go:101`) | read source |
| F-X-07 | Medium | test | CI wiring incomplete, never executed | `.github/workflows/rust-services.yml` | 10 services without image build; 8 services' DB/Redis/Kafka suites not in CI; auth/messaging have none | read source |
| F-X-08 | Medium | parity/dup | Outbox loop x5, constant drift | `bliss-outbox/src/lib.rs:11,307`; `outbox-worker/src/lib.rs:41`; `auth-svc/src/events.rs:47`; `integrations-svc/src/workers.rs:27` | 900_000 vs 1<<20; dead `Outbox` API dead-letters at 8 attempts | read source |
| F-X-09 | Medium | perf/ops | Blocking metadata fetch per publish | `bliss-kafka/src/producer.rs:114-141,207` | blocks tokio workers up to 10 s; per-row metadata RTT | read source |
| F-X-10 | Medium | security/ops | Local rate-limiter copies without hard cap | `task-svc/src/middleware.rs:80-93`, `sticky-svc/src/middleware.rs:37-50`, `integrations-svc/src/middleware.rs:37-50`; `ws-gateway/src/frames.rs:127` clears all buckets when full | memory growth within a window / limiter reset | read source |
| F-X-11 | Medium | ops | No OTel anywhere | all Cargo.toml / Cargo.lock; `sticky-svc/src/trace.rs:1-13` | no spans; headers point to nonexistent traces; Rust outbox rows lack `traceparent` | read source |
| F-X-12 | Low-Med | parity | Async offset commit | `bliss-kafka/src/consumer.rs` `commit_offset` | silent commit failure; no `max.poll.interval.ms` handling | read source |
| F-X-13 | Low-Med | ops | ws-gateway image: no HEALTHCHECK/EXPOSE/overlay | `ws-gateway/Dockerfile`; legacy `services/ws-gateway/Dockerfile:70` | deploy health gate blind | read source |
| F-X-14 | Low-Med | build | rustls dual provider (aws-lc + ring) init-order dependency | `bliss-redis/src/lib.rs:73`; `auth-svc/src/redisx.rs`; lock rustls->aws-lc-rs, ring | possible `CryptoProvider` panic if a rustls client is built before `Redis::open` | read source; NOT VERIFIED |
| F-X-15 | Low | parity | Null key becomes empty key | `bliss-kafka/src/producer.rs:17-20`; `notification-svc/src/consumer.rs:882`; `email-worker/src/dlq.rs:107` | partition/keys differ for key-less legacy records | read source |
| F-X-16 | Low | parity | Event payload bytes differ (compact vs json.dumps / PG text) | `outbox/src/lib.rs:122` | wire/oversize-size difference | read source |
| F-X-17 | Low | security | `tls-rustls-insecure` compiled into all services; JWKS body uncapped | `bliss-redis/Cargo.toml:11`; `bliss-auth/src/jwks.rs` | reachable via env / legacy-preserved | read source |
| F-X-18 | Low | build | Orphan source file | `crates/bliss-http-metrics/src/size.rs` | dead, uncompiled | script |
| F-X-19 | Info | build | `KafkaPublisher::new` defaults to Go Hash | `bliss-outbox-worker/src/lib.rs:74` | a Python-legacy service forgetting `.partitioner(Murmur2)` silently repartitions | read source |
| F-X-20 | Info | ops | Toolchain installed on prod host contrary to docs | `~/.rustup`, `~/.cache/bliss-cargo` | doc contradiction; relates to incident 2026-11-20 | filesystem |

## 9. Claim verification
| Claim | Verdict |
|---|---|
| 13 shared crates, 29 workspace members all present | VERIFIED-IN-SOURCE |
| Toolchain 1.100.0 exists / pinned consistently | VERIFIED (host rustc 1.100.0 (0ef1bc386 2026-11-09); Dockerfile/CI/toolchain file agree) |
| Lock "static check 0 problems" | CONTRADICTED (4.3) |
| Cargo.lock 401 pkgs, +5 members only | CONTRADICTED (25 undocumented rewrites, 27 duplicates) |
| Partitioner Hash == kafka-go v0.4.48 | VERIFIED-IN-SOURCE + Go-oracle test (stale run, function unchanged) |
| Murmur2 == aiokafka default | VERIFIED-IN-SOURCE (independent re-implementation); no real-aiokafka evidence |
| Every Python-legacy Rust producer uses Murmur2, Go-legacy use Hash | VERIFIED-IN-SOURCE (section 2.3) |
| bliss-kafka "TLS 1.2 minimum like Go" | CONTRADICTED (invalid property) |
| CI covers all services | NOT-FOUND (4 jobs only; never run) |
| `bliss-outbox` safe to adopt | DOC-ONLY (docs say not; code adopted) |
| OpenTelemetry parity | NOT-FOUND |
| Redis Cluster parity | NOT-FOUND (refusal/first-URL) |

## 10. Audit limitations
No compiler/cargo/docker/network use; librdkafka property check and licence/feature checks used crate sources in the host's cargo registry cache (read-only); kafka-go and aiokafka sources are not on this host, so their behaviour is stated from the libraries' known code and the repo's Go oracle goldens. Test counts are grep counts (macros/generated tests not counted). Evidence-to-source binding is impossible because evidence carries no tree hash and all files share the copy mtime. Per-service security/parity details are out of scope here (other parts). Production compose was read only for REDIS/KAFKA env variable names (no `.env` or `keys/` files read).
