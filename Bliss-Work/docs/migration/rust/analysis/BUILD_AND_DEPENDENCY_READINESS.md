# BUILD_AND_DEPENDENCY_READINESS

Static build-readiness assessment. **Nothing here claims the code compiles.** Every "OK" means a static cross-check passed; every consequence marked NOT VERIFIED requires an isolated cargo run.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
# Verdict

**Not build-ready.** Manifest-level hygiene is good; the lock file is not.

| Check | Result |
|---|---|
| Workspace members (29 = 4 tools + 13 crates + 12 services) | all exist, all have `Cargo.toml`; no unregistered crate dir |
| `mod x;` declarations vs files (381) | 0 missing; 1 orphan source `crates/bliss-http-metrics/src/size.rs` |
| `workspace = true` keys vs `[workspace.dependencies]` | 0 undefined; 0 unused |
| `use bliss_*` vs each Cargo.toml | 0 undeclared |
| Feature names / `[[bin]]` paths | resolve against cached registry sources |
| **`Cargo.lock` consistency** | **FAIL — 23 duplicate (name,version) pairs (27 duplicate entries), 15 distinct (58 total) dangling `dependencies` refs, 3 requirement violations (`base64`, `getrandom`, `nix`)**. Lead reproduced the duplicate/dangling counts independently. Frozen lock (`fde785e2…`) was clean |
| Lock checksums | 337/337 checked match cached `.crate` files; 8 not cached — checksums are real, structure is wrong |
| Toolchain pin | `1.100.0` (installed under `~/.rustup/toolchains/1.100.0-x86_64-unknown-linux-gnu`, rustc commit date 2026-11-09), edition 2024, `rust-version 1.100`; consistent across toolchain Dockerfile, CI, `clippy.toml`, `rustfmt.toml` |
| Native libs | rdkafka `cmake-build` + `ssl-vendored`: service Dockerfiles build in the pinned `rust:trixie` image (cmake/g++/perl present); runtime image installs `libsasl2-2` |
| email-worker `smtp-lettre = []` | with CI `clippy --all-features`, `lettre_transport.rs` imports an undeclared crate (E0432) |
| Clippy gate | production `.expect` at `ws-gateway/src/frames.rs:138` (workspace lint is `warn`, CI uses `-D warnings`) |
| `deny.toml` / `tools/dev/audit.sh` | stale: ignore reason says chrono is only via `rskafka` (not in lock); chrono's dependents are integrations-svc and telemetry-svc ⇒ `audit.sh` fails (D-C1) |
| Unknown librdkafka property | `bliss-kafka/src/security.rs:148` — runtime, not compile, failure |
| Docs vs host | docs say "no Rust on the host"; `~/.rustup`, `~/.cargo`, `~/.cache/bliss-cargo` (834 MB) exist on the production host — relevant to the 2026-11-20 disk-full incident |

Realism: after a dev-host `cargo generate-lockfile` + diff review, expect a long compile-fix loop: ~147k lines of Rust, large parts "written from memory of the API" (redis 1.8 `AsyncConnectionConfig`, lettre 0.11, ring RSA, `redis-rs` TLS options) per the project's own UNVALIDATED_SOURCE_CHANGES.md. Do not predict compilation outcome.

---


## 4. Build / dependency readiness (static)

### 4.1 Toolchain
- `rust-toolchain.toml`: channel `1.100.0`, components rustfmt/clippy, profile minimal. **1.100.0 exists**: `~/.rustup/toolchains/1.100.0-x86_64-unknown-linux-gnu` (rustc `1.100.0 (0ef1bc386 2026-11-09)`, cargo 0.101.0, installed 2026-11-19 11:56) and `~/.cargo/bin` rustup shims, plus `~/.cache/bliss-cargo` (834 MB registry, crates incl. rdkafka 0.38/0.39, redis 1.8.2). **Doc contradiction**: `rust-services/README.md` ("Nothing is installed on the host"), `MIGRATION_STATUS.md` ("The host has no Rust"), `ENVIRONMENT_GATE_REPORT.md` ("rustc, cargo not installed") vs this install on `Blisswork-prod` (also relevant to the 2026-11-20 disk-full incident: 29-37 GB of `rust-services/target` on prod).
- `docker/toolchain.Dockerfile` pins `rust:trixie@sha256:0b0ea868…` (comment: rustc 1.100.0, 2026-11-09 — consistent with the installed rustc commit date); CI and all service Dockerfiles use the same digest; `tools/dev/cargo.sh` default image `bliss-rust-toolchain:1.100.0`. `workspace.package`: edition 2024, rust-version `1.100`, `clippy.toml msrv 1.100.0`, `rustfmt.toml` edition 2024. `resolver = "3"`. Consistent. `if let … && let …` chains used (needs edition 2024) fine.
- Toolchain Dockerfile installs `cargo-deny cargo-audit` with `--locked`; build jobs capped by `CARGO_BUILD_JOBS`.

### 4.2 Workspace membership (script)
29 members = 4 tools + 13 crates + 12 services; **every member dir has a Cargo.toml; no unregistered Cargo.toml dir** exists under rust-services. `workspace.dependencies`: 0 unused; 0 `workspace = true` keys missing from `[workspace.dependencies]`; all `path` deps exist; all explicitly-requested features exist in the locked crate versions (checked against the registry cache sources, `feat.py`: no output); all `[features]` internals and `[[bin]]` paths resolve; every member inherits `[lints] workspace = true`. Style only: `uuid`, `bliss-db`, `bliss-crypto` re-declared locally with different features in 20+ crates (feature unification still works).
- `mod x;` vs files over all 381 declarations: **0 missing**; **1 orphan** source file: `crates/bliss-http-metrics/src/size.rs`.
- `use bliss_*::` / `response_diff::` crates: all declared in the using crate's Cargo.toml (0 undeclared; none dev-only used in src). Generic `crate::` name scan: only false positives (`ring::hmac`, `axum::http`).

### 4.3 Cargo.lock (hand-edited; X-01)
`Cargo.lock` header `version = 4`, 401 `[[package]]`, **0 packages without checksum**, only `registry` + path sources. Compared with the frozen snapshot lock (sha `fde785e2…`, 396 pkgs, internally consistent: 0 dups, 0 dangling refs), the current lock (sha `aca12a66…`, mtime 2026-11-23 09:33, i.e. after the last documented edit):
1. +5 hand-written workspace entries (auth-svc, billing-svc, email-worker, messaging-svc, notification-svc) — documented.
2. **Undocumented**: 25 existing entries rewritten in place to newer versions/checksums while keeping their old `dependencies` references: base64 0.22.1->0.23.1, cpufeatures 0.2.17->0.3.1, foldhash 0.1.5->0.2.0, getrandom 0.2.17+0.3.4->0.4.3 (x2 entries), hashbrown 0.15.5->0.17.1, nix 0.30.1->0.32.0, r-efi 5.3.0->6.0.0, rand 0.8.8/0.9.5->0.10.4, rand_chacha 0.3.1->0.9.0, rand_core 0.6.4/0.9.5->0.10.1, redox_syscall 0.5.18->0.9.5, syn 2.0.119->3.0.10, thiserror 1.0.69->2.0.21 (+impl), windows-* 0.48/0.52->0.52.6/0.61.2, etc. (diff of name/version/checksum lists).
3. Resulting state (script `dup.py`/`chk.py`): **27 duplicate entries** (23 name+version pairs: e.g. `base64 0.23.1` at lines 292 and 298; `getrandom 0.4.3` at 1129/1143/1157; `rand 0.10.4` at 2306/2317/2328; `nix 0.32.0` at 1844/1856; `thiserror 2.0.21` at 3342/3351 …), **58 dangling dependency references** (e.g. 17x `"base64 0.22.1"`, `"getrandom 0.3.4"` at lines 185,368,411,448,904,1548,3188; `"nix 0.30.1"` line 852, `"syn 2.0.119"`, `"rand_core 0.6.4/0.9.5"`, `"thiserror 1.0.69"`), 25 packages unreachable from any member (old windows-targets etc.).
4. Requirement violations vs member Cargo.toml: `base64 "0.22"` (11 members: response-diff, golden-capture, bliss-crypto, bliss-auth, task, integrations, ws-gateway, telemetry, auth, email-worker, notification) locked 0.23.1; `getrandom "0.3"` (workspace + bliss-crypto, bliss-error, bliss-auth, sticky-svc, integrations, auth, email-worker) locked 0.4.3; `nix "0.30"` (doc-converter) locked 0.32.0.
5. Checksum sanity: 337 locked crate checksums re-hashed against `~/.cache/bliss-cargo/registry/cache/*.crate`: 337 match, 0 mismatch, 8 not cached (android_system_properties, iana-time-zone-haiku, valuable, windows-core/implement/interface/result/strings) -> the checksums are real; the structure is wrong. Each member's lock `dependencies = [...]` equals the names derived from its Cargo.toml (0 missing, 0 extra) — this is what the docs' static check proved; it did not check versions.
Expected consequence: Cargo should reject the file (package specified twice / lock needs update); with `--locked` every `cargo build/test/clippy` in CI and in all 12 Dockerfiles (`cargo build --release --locked`) fails. Fix is a regenerated lock on a dev host (docs already say "the dev host must regenerate and diff"). NOT VERIFIED — REQUIRES ISOLATED VALIDATION (Cargo not run).

### 4.4 deny.toml / audit
- `deny.toml`: advisories ignore `RUSTSEC-2026-0543` (chrono unmaintained) with reason "only through rskafka" — false: `rskafka` is not in the lock; chrono's direct dependents are `integrations-svc` and `telemetry-svc` (lock). `.cargo/audit.toml` ignores `RUSTSEC-2023-0071` (rsa via sqlx-mysql), `-2026-0459` (libsqlite3-sys), `-2026-0543`. `tools/dev/audit.sh:17-22` fails unless chrono's dependent == `rskafka` -> **red** (D-C1 doc admits; owner decision open). `deny.toml` licences: I parsed the licence expression of every locked crate with a cached source (393 crates; 8 not cached) against the allow-list: **0 violations** (aws-lc-sys `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause …` and ring `Apache-2.0 AND ISC` are satisfiable). `multiple-versions = "warn"`, `unknown-registry/git = "deny"`, sources limited to crates.io. `cargo deny` last run 2026-11-17 (before rdkafka); `MIGRATION_STATUS.md:86` "not rerun after rdkafka".
- `BSL-1.0` allowance comment says it is for xxhash-rust (redis) — fine.

### 4.5 Dockerfiles (12)
Present for all 12 services (`<svc>/Dockerfile` + `Dockerfile.dockerignore`): auth, billing, doc-converter, email-worker, integrations, messaging, notification, sticky-relay, sticky-svc, task, telemetry, ws-gateway. Common: pinned base digests, `COPY rust-services/ ./`, `cargo build --release --locked -p <svc>` with cache mounts, runtime `debian:trixie-slim@sha256:a72b…`, non-root `app` uid 10001, `ca-certificates libsasl2-2`, `ENTRYPOINT`. Script check: bins installed == bins declared in Cargo.toml for all (messaging: 5 bins; ws-gateway: 3 bins). Migrations copied from the legacy trees (task/auth/sticky/telemetry/integrations/billing/email/messaging `services/<svc>/migrations`; notification `services/notification-svc/internal/db/migrations`) — the `.dockerignore` re-includes those paths. `HEALTHCHECK … <bin> healthcheck` present for 11, each binary implements `healthcheck`.
- **F-D1 (Low-Med)**: `ws-gateway/Dockerfile` has **no HEALTHCHECK and no EXPOSE** (legacy `services/ws-gateway/Dockerfile:70-71` checks `/readyz`); `ws-gateway.rs` has no `healthcheck` subcommand (only `delivery-svc.rs`), and `ws-gateway/deploy/` holds only `docker-compose.redrive.yml` (no service overlay), so the prod deploy health gate would not see the container's health. auth-svc also has no `deploy/docker-compose.rust.yml` overlay (10 other services have one).
- `messaging-svc/Dockerfile:1` and `billing-svc/Dockerfile` state "written without a build; never built"; the other 9 have no build evidence either (only doc-converter and sticky-relay images were built and exercised, pre-rdkafka for the relay). `**/tests` and `**/*.env` are excluded from contexts (fine; no `[[test]]`/build.rs/`include_str!` outside tests in src).
- Native libs: see 1.5 (implicit g++/make/perl from base image). `rust-toolchain.toml` 1.100.0 resolves because the official `rust:` image installs the toolchain under its versioned name (host layout confirms).
- Reproducibility: apt packages unpinned; first build downloads crates (no vendoring).

### 4.6 CI `.github/workflows/rust-services.yml` (repo root, untracked)
Header: "STATUS: written alongside the code and NOT yet executed on GitHub runners". Triggers: push to `Prod-Sid` and PRs touching `Bliss-Work/rust-services/**`, doc-converter, shared crypto, `services/*/migrations/**` (does not match notification's `internal/db/migrations`), sticky-relay/svc, `services/shared/**`. Jobs:
1. `checks`: build toolchain image, `fmt --check`, `clippy --workspace --all-targets --all-features --locked -D warnings`, `test --workspace --locked`, `test -p bliss-error --features axum`, `cargo deny check`, `tools/dev/audit.sh`. Will fail today on: lock (X-01), `ws-gateway/src/frames.rs:138` expect (X-05), audit.sh (X-04), rustfmt (docs: "not clean on rerun" and ~69k new unformatted lines written without rustfmt).
2. `doc-converter`: builds legacy+Rust image, sandbox checks, parity, Python suite.
3. `shared-crates`: bliss-db PG suite, crypto interop (needs legacy auth-svc image), kafka broker suite, redis suite, authz live, auth live.
4. `sticky-relay`: legacy vs Rust image parity (plain + outage).
Missing: image builds for the other 10 services; any `run-postgres-tests.sh` / `run-redis-tests.sh` / `run-kafka-tests.sh` / `run-differential.sh` of task, telemetry, integrations, billing, email-worker, notification, sticky-svc, ws-gateway (22 scripts exist in-tree, 6 are wired); no SBOM/trivy; no `cargo audit` on schedule; action SHAs/versions (`checkout v7.0.1`, `build-push v7.4.0` …) NOT VERIFIED (no network). `defaults.run.working-directory: Bliss-Work` + `tools/dev/cargo.sh` mounts `../services` read-only — fine. CI has never run.

### 4.7 tools / dev
`tools/dev/cargo.sh` (docker-run wrapper, resource caps, non-root) and `tools/dev/audit.sh` only. Parity/loadgen tools build as workspace members (`response-diff` 32 tests, `golden-capture` 15, `parity-runner` 7, `loadgen` 0).

---

# Per-entry static build findings

## Entry 1 — auth-svc

### Build-readiness static findings
- `lib.rs` `pub mod` list (37 modules) all have files; every `routes/*` module in `routes/mod.rs` exists; no orphan `.rs`.
- Crates used in source (`axum`, `base64`, `bliss-*`, `form_urlencoded`, `hmac`, `metrics`, `metrics-exporter-prometheus`, `redis`, `regex`, `reqwest`, `ring`, `serde`, `serde_json`, `sha1`, `sha2`, `sqlx`, `thiserror`, `tokio`, `tracing`, `tracing-subscriber`, `uuid`, `argon2`, `getrandom`) are all declared in `auth-svc/Cargo.toml`; declared but unused: `futures-util`, `percent-encoding` (and dev `http-body-util`, `tower` — no tests use them).
- 55 shared-crate symbols the service imports (`bliss_db::{Db,Tx,Tenant,OrgId,SystemPurpose,migrate::run,require_forced_rls,spawn_pool_gauges,pool_for_migrations}`, `bliss_outbox::OutboxTx::{try_advisory_lock,claim,mark_published,quarantine_oversize,record_publish_failure}`, `bliss_authz::{AuthzGuard,GuardOptions,FailFastPolicy,py_str,truthy,py_repr}`, `bliss_auth::{jwt,jwks}`, `bliss_kafka::{Producer,Partitioner::Murmur2,Consumer,StuckTracker,classify_postgres_error}`, `bliss_http_metrics::{instrument,install_recorder}`, `bliss_error::request_id::*`, `bliss_config::py::*`, `bliss_crypto::*`) exist by name (grep). Signatures spot-checked only for `bliss-outbox` and `begin_system`; everything else NOT VERIFIED.
- Cargo features: `bliss-db "system-scope"`, `bliss-crypto "postgres"`, `bliss-error "axum"` exist. `redis = "1.8"` features `script,tokio-comp,tokio-rustls-comp` and `redisx.rs:49-52` (`AsyncConnectionConfig::set_connection_timeout/response_timeout`, async closures) are API recalled from memory (the repo's own list, `UNVALIDATED_SOURCE_CHANGES.md:29`, flags `redisx.rs`).
- `Cargo.lock`: `auth-svc` package present (165-206) with deps equal to `Cargo.toml` (checked), but see F-auth-02 for the lock's overall state.
- `rust-version = "1.100"` / toolchain `1.100.0` pinned (`rust-toolchain.toml`); `edition 2024`. Not verified that this toolchain exists on the dev host.
- Lints: workspace `unwrap_used/expect_used/panic = warn`, CI uses `clippy -D warnings`; non-test `expect` only on static regexes (`middleware.rs`, `aeiv.rs`). `entry_hash` takes 8 args (threshold 8, `clippy.toml`) borderline.
- Dockerfile: builds `-p auth-svc --locked` from repo root; copies migrations; healthcheck `/app/auth-svc healthcheck`; user uid 10001 (same as legacy). `.dockerignore` re-includes whole `services/auth-svc` (Python source in the build context, harmless).


## Entry 2 — billing-svc

### Build-readiness static findings
* All `mod` declarations resolve (script over lib.rs, store/mod.rs, routes/mod.rs: 0 missing). No `use <crate>::` of an undeclared dependency (heuristic script over src+tests: 0 findings). All Cargo.toml dependencies exist in Cargo.lock; billing-svc lock entry dependency list matches Cargo.toml (lock:311-340).
* Shared-crate APIs referenced from `main.rs` exist (`AuthzGuard::from_env`, `FailFastPolicy::RearmOnReject`, `migrate::run_with_lock_key`, `spawn_pool_gauges`, `describe_metrics`, `http_metrics::install_recorder/instrument`, `Authenticator::verify_bearer`, `OutboxWorker::new/spawn`, `KafkaPublisher::partitioner`); signatures not type-checked.
* `store/outbox.rs:27` binds a `String` into `CAST($4 AS jsonb)`; `bliss-outbox` needs sqlx `json` feature that the workspace sqlx declaration lacks (REQUESTS.md:25-29 flags it). NOT VERIFIED.
* `clippy` runs with `unwrap_used = warn` + `-D warnings` in CI; lib code uses `Result`; not checked line by line.
* Everything else is NOT VERIFIED, REQUIRES ISOLATED VALIDATION (types, borrows, axum 0.8 `MethodRouter::fallback` with a zero-argument closure returning `Ready<Response>` at `routes/mod.rs:87-90`, handler extractor ordering).


## Entry 4 — email-worker

### Build-readiness static findings
* `lettre` undeclared (F-email-01/02). All other `use` roots are declared (heuristic script). All `mod` files exist. `[lib]`/`[[bin]]` paths exist. `bliss-redis` APIs used exist (`RedisConfig{url,connect_timeout,response_timeout}` at `bliss-redis/src/lib.rs:52-56`, `zrangebyscore` :226).
* `Cargo.toml:18-22` feature comment instructs a manual edit (`smtp-lettre = ["dep:lettre"]` + `[dependencies] lettre`) that would also require a new lock entry plus transitive crates (hundreds of lines) which cannot be hand-written reliably. NOT VERIFIED.
* `testkit.rs` is `#[cfg(test)] pub mod` (`lib.rs:38-39`): fine.


## Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

### Build-readiness static findings
- `mod` declarations in lib.rs (25 modules incl. `legacy_exact`, `trace`, `structlog_layer`) resolve to files. `provider/mod.rs` has gmail, http, microsoft, oauth, slack.
- Cargo.toml dependencies are in the lock's package entry (incl. chrono 0.4.45, present), but the entry lists `base64 0.22.1` and `getrandom 0.3.4`, which have no package (F-X-01).
- `use crate::internal as internal_routes` pattern: app.rs references `internal_routes::internal_send` (app.rs:116); module `internal` exists (internal.rs) - confirm the alias exists in app.rs imports (not re-verified; compile needed).
- Dockerfile: cmake installed, `--locked`, copies legacy migrations to /migrations.


## Entry 7 — messaging-svc

### Build-readiness static findings

- All `pub mod` in `R/src/lib.rs:7-33` and `R/src/store/mod.rs:11-37` have files; the 4 extra bin targets (`R/Cargo.toml:18-34`) have files; `main.rs` is the `messaging-svc` bin and `lib.rs` crate name `messaging_svc` matches `use messaging_svc::...`.
- Workspace: member present (`rust-services/Cargo.toml:35`); `Cargo.lock:1736` has a `messaging-svc` package whose dependency list equals `R/Cargo.toml` (axum, bliss-{auth,authz,config,crypto,db,http-metrics,internal-auth,kafka,observability,redis}, hmac, metrics, metrics-exporter-prometheus, reqwest, serde, serde_json, sha1, sha2, sqlx, thiserror 2.0.21, tokio, tracing, tracing-subscriber, uuid). The lock entry is hand-written, never verified by Cargo (`UNVALIDATED_SOURCE_CHANGES.md:8`); the Dockerfile builds with `--locked` so any mismatch fails the build.
- Imports vs declared deps: only declared crates are used (`use` scan: axum, serde, serde_json, sqlx, tokio, uuid, sha2, sha1, hmac, bliss_*, metrics_exporter_prometheus); `time::`/`http::` hits are `crate::http`, `std::time`, `tokio::time`, `bliss_observability::time`. `R/Cargo.toml` `[lints] workspace = true` -> clippy `todo`/`unimplemented` deny (`rust-services/Cargo.toml:90-92`); CI uses `-D warnings` so any warning fails.
- Symbol existence spot check (not exhaustive): `Db::require_forced_rls`, `spawn_pool_gauges`, `migrate::run_with_lock_key`, `begin_system`, `PrivilegedRolePolicy`, `StuckTracker::{on_batch_fetched,on_commit,on_shutdown}`, `AuthzGuard::build`, `org_suspended`, `Redis::open`, `RedisConfig`, `Env::{from_process,from_pairs}`, `UtcTime::{rfc3339_millis,rfc3339_nano}`, `CryptoError::is_unavailable`, `Authenticator::verify_bearer`, `bliss_http_metrics::go::{builder,instrument}` all exist in the shared crates. Cargo features: `sqlx` features are `runtime-tokio, tls-rustls-ring-native-roots, postgres, uuid` only (no `json`/`chrono`); the Rust code does not use `sqlx::types::Json`/chrono (grep: none), consistent. `reqwest` has `json` + rustls but not `stream`; code uses `response.chunk()` (`maps.rs:162`, `preview.rs:163`) which is available without `stream`. These are not compile proofs.
- Dockerfile: builds with `--locked -p messaging-svc`, copies migrations to `/migrations`, `useradd --uid 10001` same uid as Go image, `VOLUME /var/lib/blisswork/media`; `Dockerfile.dockerignore` excludes `**/tests`, which is fine for `cargo build`. Healthcheck problem: F-MSG-11. NOT VERIFIED - REQUIRES ISOLATED VALIDATION: that the crate compiles (edition 2024 / rust-version "1.100" in workspace manifest), clippy `-D warnings`, `rdkafka cmake-build`.


## Entry 8 — notification-svc

### Build-readiness static findings
* All `mod` files exist; all `use` roots declared (heuristic script: 0 findings); every Cargo.toml dependency present in Cargo.lock incl. `ring 0.17.14`, `percent-encoding`, `http-body-util`, `tower` (dev); notification-svc lock entry :1868-1893 matches the manifest.
* `bliss_http_metrics::go::install_recorder` exists (`bliss-http-metrics/src/lib.rs:119,160`).
* `ring::digest::SHA1_FOR_LEGACY_USE_ONLY` used for UUIDv5 (`consumer.rs:~115`); present in ring 0.17 by my knowledge, NOT VERIFIED against the vendored source (no registry access).
* The hand-written lock and un-compiled axum 0.8 layer typing are the main unknowns (UNVALIDATED_SOURCE_CHANGES "highest compile-risk" list omits notification-svc, but ring/RSA and the middleware stack are untested).


## Entry 10 — Entry #10 sticky-relay (Go to Rust)

### Build-readiness static findings
- Cargo.toml deps (bliss-config, bliss-kafka, bliss-observability, bytes, hyper, hyper-util, reqwest, serde_json, tokio, uuid, http-body-util) all appear in the lock's sticky-relay package entry. The lock itself is corrupt (F-X-01) and the Kafka path now needs cmake (Dockerfile installs it). `mod` files all present (lib.rs: config, emit, gotime, health, metrics, pins, relay, sweep).
- tests/data/relay_golden.json present (1.5 MB); the Dockerfile.dockerignore excludes tests, so the build context has no test data (fine).


## Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

### Build-readiness static findings
- Cargo.toml deps (axum, bliss-auth/authz/config/observability/db/error/http-metrics/internal-auth/kafka/outbox/redis, form_urlencoded, getrandom, http-body, metrics, metrics-exporter-prometheus, serde, serde_json, sqlx, tokio, tracing, tracing-subscriber, thiserror, uuid; tower dev) equal the lock's sticky-svc dependency list, but the list references `getrandom 0.3.4` which has no package entry (F-X-01).
- `mod` declarations in lib.rs (app, config, docs, domain, http_size, maintenance, middleware, structlog_layer, trace, workers) all resolve to files; `lib.rs` sets `recursion_limit = 1024` for the large `json!` in docs.rs.
- bliss_observability symbols used (`log::Logger::structlog`, `metrics::CONTENT_TYPE`) exist at freeze; `bliss_kafka::partitioner::Partitioner` exists only in the post-freeze edit.
- Dockerfile installs cmake and builds `--locked`; Dockerfile.dockerignore excludes `**/tests`.


## Entry 12 — task-svc

### Build-readiness static findings
* All 27 `pub mod` in `src/lib.rs` have a file; `main.rs` bins: `task-svc` only; `[lints] workspace = true`.
* Every external crate used in `src/` and `tests/` is declared in `task-svc/Cargo.toml` (checked axum, base64, bliss_*, reqwest, serde*, sha2, sqlx, tokio, tracing(-subscriber), thiserror, uuid, metrics_exporter_prometheus) and present in `Cargo.lock`. `uuid` features `v4,v7,serde` requested (`Cargo.toml:34`); lock entry lists the needed deps.
* No `unwrap/expect/panic/unreachable` in non-test code (scan of every `src/*.rs` up to its `#[cfg(test)]`), consistent with the workspace clippy denials; `clippy -D warnings` result itself is NOT VERIFIED.
* Rust 2024 let-chains (`if let .. && ..`, e.g. `middleware.rs:146`) require edition 2024 + toolchain 1.100.0 (`Cargo.toml:42-43`, `rust-toolchain.toml`) — consistent on paper only.
* Unchecked axum assumptions the author lists (`MatchedPath` available inside route-layer middleware; matchit priority/backtracking). NOT VERIFIED.
* Dockerfile builds `cargo build --release --locked -p task-svc`, copies `services/task-svc/migrations` to `/migrations` (CWD of Docker context = `Bliss-Work/`), runs as uid 10001, healthcheck binary subcommand. Never built in this tree revision.


## Entry 13 — telemetry-svc

### Build-readiness static findings
* All 25 `pub mod` in `src/lib.rs` have a file; manifest vs `use` check clean for axum, base64, bliss_*, chrono, reqwest, serde*, sqlx, tokio, tracing(-subscriber), uuid; `Cargo.lock:3300-3326` edges equal `Cargo.toml`; `uuid` features `serde,v4,v5,v7` (lock entry lists `sha1_smol`, `getrandom`). `new_v5` used at `beacon.rs:434`, `activity.rs:138`, `intervals.rs:463`.
* `chrono` is a direct dependency (D-C1 open; F-telem-03). No `sqlx` `chrono` feature is requested and no `bind(chrono..)` found (timestamps handled as text/SQL), consistent.
* No `unwrap/expect/panic` in non-test code (scan).
* `tests/run-postgres-tests.sh` names `postgres, settings, beacon, analytics, timeline, consumer` — all exist; `run-redis-tests.sh` exists. Never run.
* HTTP layer order (outermost first) CORS > security headers > request id > body cap (413) > principal > rate limit > 404/405 mapper (`http_layer.rs:64-77`) matches legacy `main.py` registration comments; `bliss_http_metrics::instrument` outermost (`main.rs:104`).


## Entry 14 — ws-gateway

### Build-readiness static findings
**F-build-01 | High | build | `rust-services/Cargo.lock` in the working copy is corrupted** - `W/rust-services/Cargo.lock` (mtime 2026-11-23 09:33:22, sha256 `aca12a66...`; the production-checkout lock `/home/blisswork/projects/Bliss-Work/Bliss-Work/rust-services/Cargo.lock` sha `fde785e2...` equals the handoff `SHA256SUMS.txt:129` and has 0 duplicate package entries). In the working copy: 23 `name+version` pairs occur twice (e.g. `base64 0.23.1` at lines 293 and 299 with identical checksum, `thiserror 2.0.21` at 3342/3351, `windows-targets 0.52.6`, `rand 0.10.4`, `syn 3.0.10`, ...); dependents still reference the versions whose package header was overwritten: `ws-gateway` depends on `"base64 0.22.1"` (`Cargo.lock:4143`, 17 other refs) but no `base64 0.22.1` package exists (the original lock has 0.22.1 at line 249 and 0.23.1 at 255), and one package references `"thiserror 1.0.69"` that no longer has an entry. Also hand-added entries (e.g. `auth-svc` block at ~165-208). cargo will reject this lock (duplicate package id / missing dependency) and `--locked` cannot repair it. This blocks `R/Dockerfile:12` (`cargo build --release --locked`) and CI (`rust-services.yml:70-72`) for every workspace member, not only ws-gateway. Evidence: read + diff against production-checkout lock. (Cross-cutting: report to coordinator.)

Other static checks (all by script/grep, not a compiler):
- `lib.rs` declares 28 `pub mod`; `ls src` has exactly 28 matching files; none missing, none undeclared. Bins: `src/bin/{ws-gateway,delivery-svc,outbox-redrive}.rs` all present; Dockerfile `--bin` names match.
- Every `use crate::x::{..}` / `use ws_gateway::x::{..}` item and every inline `ws_gateway::x::y` / `crate::x::y` path (72 distinct) resolves to a `pub` item in the target module (script `scratchpad/chk06.py`, 0 misses). All `ws_metrics::*`, `metrics::*` (`m::`), `renew::*`, `frames::*`, `presence_store::*` identifiers used by the bins exist as `pub`.
- External shared-crate references exist: `bliss_auth::resilience::random_fraction`, `bliss_config::py::is_production`, `bliss_http_metrics::go::{instrument,builder}`, `bliss_internal_auth::{HEADER,matches}`, `bliss_kafka::{consumer::{Consumer::with_offset_reset,recv_batch,commit_offset},producer::{Producer::client_id,publish},stuck::StuckTracker,security}`, `bliss_redis::{Redis::open_with_tls,subscribe,replay_outbox,presence_*,append_outbox_pipeline,zrangebyscore_pipeline,get_pipeline,TlsOptions}`; `Authenticator.guard` is `pub`.
- Duplicate/conflicting definitions across the concurrent-session split: none found (single definition of `Job` per module: `retrier::Job` and `router::Job` are distinct types imported separately; `node_key` exists in both `peer.rs:81` and `bin/ws-gateway.rs:1064` with identical bodies - harmless duplication).
- Cargo.toml deps vs usage: `axum 0.8` (ws/json/http1/tokio; `middleware` default), `base64 "0.22"` (lock mismatch above), `ring 0.17`, `url 2`, `futures-util`, `uuid{v4}`, `serde_json{raw_value}` (required by `RawValue`, present), clap (workspace derive), `tracing-subscriber{env-filter,json}` (both used). `serde` workspace has only `derive` (no `rc`) - handled by `pushclient.rs:35` custom serializer, the only `Arc<RawValue>` serialization.
- Edition 2024 `let ... && let` chains used (e.g. `bin/ws-gateway.rs:208-209,1038-1039`, `pushclient`...) require the workspace `rust-version = "1.100"` (`rust-services/Cargo.toml:43`) - unusual value; confirm toolchain pin (`rust-toolchain.toml`) on the dev host.
- NOT VERIFIED: trait-bound/lifetime correctness of the async-fn-in-trait uses (`PresenceChecker`, `BlockChecker`, `Deliverer`, `RetryHandler`, `SessionCloser`), `redis` 1.x API in `open_with_tls`, ring API signatures; none compiled.


## Entry 15 — delivery-svc

### Build-readiness
See F-build-01 (lock). `bin/delivery-svc.rs` locals named `metrics` coexist with the `metrics` crate (`metrics::gauge!` resolves in the type namespace; OK). Imports resolve (script).


## Entry 16 — outbox-redrive

### Build-readiness
`use ws_gateway::{delivery::park_topic_from_env, redrive::{...}, router::{Keys, OUTBOX_MAX_ENTRIES, OUTBOX_TTL_SECONDS}}` all `pub` and present. `rdkafka` APIs used: `fetch_metadata`, `fetch_watermarks`, `assign`, `recv`, `topic_metadata.error()`, `TopicPartitionList::add_partition_offset` (standard). `tracing_subscriber::fmt().json().try_init()` OK (json feature). F-build-01 applies.
