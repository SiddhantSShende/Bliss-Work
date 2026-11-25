# Microservice build certification (2026-11-25)

Written for: the release owner deciding whether the Rust microservices can produce their release executables. Evidence class: every status below was produced by a command executed on 2026-11-25; anything not executed is stated as such.

## Verdict

| | |
|---|---|
| Microservices discovered | **12** (12 Cargo packages, 12 Dockerfiles, 18 binaries: 12 primary + 4 messaging-svc helpers + 2 ws-gateway extras) |
| Independent release builds (`cargo build -p <pkg> --release --locked`) | **12 succeeded, 0 failed** (plus 4 feature-configuration invocations, all exit 0: 16/16) |
| Binaries verified (static) | **18 / 18** |
| Docker images built | **0** (blocked: the only Docker daemon on this host is the production one) |
| Services with missing features or dependencies | **none** in the build; two runtime-image points to confirm on a real builder (section 6) |
| Production tracing lost by migration | **No**: it is not configured (section 8) and the Rust services cannot export traces anyway |

Scope limits, stated first: the binaries were **built and inspected, never started**; the build ran on the **host toolchain**, not inside the Docker images, so these artifacts prove the code builds and what it links, not that the images build or the services run.

## 1. Method

* Snapshot: working copy `/home/blisswork/work/rust-migration-wc/Bliss-Work/rust-services` (the path `/home/blisswork/work/Bliss-Work` named in the task does not exist), `Cargo.lock` sha256 `c704153260f0aba5…`. The source tree was re-hashed against `SOURCE_SHA256_final.txt` after the builds: **identical, no file changed during the build window**, so this is a stable snapshot and no service needed deferral.
* Toolchain: `cargo 1.100.0 (3acc79c0c 2026-11-05)`, release profile from the workspace manifest (`lto = "thin"`, `codegen-units = 4`, `strip = "symbols"`).
* **Isolation from the concurrent session** (which was running the same kind of builds in the shared `cargo-target`): a **fresh, empty target directory** `/home/blisswork/work/cargo-target-cert` (final size 2.2 GB), my own log directory `cert-logs/`, 8 GB / 8-CPU cgroup cap, `nice 10`, and a disk watchdog at 60 GB free (never triggered; 122 GB free at the end). The first build (`auth-svc`) was a cold build of everything it needs; later services reuse dependency artifacts only where cargo's fingerprint (including the feature set) is identical, because each `-p` invocation resolves features for that package alone. Existing `cargo-target` (104 GB) was not touched or deleted.
* Per service: build, then copy and hash each expected binary immediately (`/home/blisswork/work/cert-artifacts/`, 359 MB), then static inspection with `readelf`/`file`/`strings` (`cert-logs/binary-verification.json`; script: scratchpad `verify.py`). Nothing from the binaries was executed.
* Expected binaries came from each Dockerfile's `install -D target/release/<bin>` lines, not from assumption.

## 2. Certification table

| Service | Cargo package | Release build | Binary verified | Docker build | Result |
|---|---|---|---|---|---|
| auth-svc | `auth-svc` | PASS (exit 0, 186s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| billing-svc | `billing-svc` | PASS (exit 0, 46s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| doc-converter | `doc-converter` | PASS (exit 0, 17s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| email-worker | `email-worker` | PASS (exit 0, 52s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| integrations-svc | `integrations-svc` | PASS (exit 0, 36s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| messaging-svc | `messaging-svc` | PASS (exit 0, 114s) | PASS (5 binaries) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| notification-svc | `notification-svc` | PASS (exit 0, 45s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| sticky-relay | `sticky-relay` | PASS (exit 0, 87s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| sticky-svc | `sticky-svc` | PASS (exit 0, 29s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| task-svc | `task-svc` | PASS (exit 0, 46s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| telemetry-svc | `telemetry-svc` | PASS (exit 0, 47s) | PASS (1 binary) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |
| ws-gateway | `ws-gateway` | PASS (exit 0, 66s) | PASS (3 binaries) | NOT RUN (blocked) | **RELEASE BUILD + BINARY VERIFIED; IMAGE UNVERIFIED** |

"Binary verified" means all of: file exists in `target/release`, size > 0, ELF64 x86-64, executable bit, glibc symbol requirement <= 2.41 (Debian trixie), and every `NEEDED` library is either glibc base, `libsasl2.so.2` or `libz.so.1` (section 6). Builds produced **no compiler warnings or errors** (no `warning`/`error` line in any of the 16 logs).

## 3. The 18 binaries

| Service | Binary | Bytes | sha256 (first 16) | max GLIBC needed | Non-base shared libraries |
|---|---|---|---|---|---|
| auth-svc | `auth-svc` | 27,882,200 | `b71d02c930c2e72b…` | 2.38 | libsasl2.so.2, libz.so.1 |
| billing-svc | `billing-svc` | 19,979,576 | `13b6ccbbb87db9ea…` | 2.38 | libsasl2.so.2, libz.so.1 |
| doc-converter | `doc-converter` | 1,478,440 | `d08632dd1c68bf5d…` | 2.39 | base libc only |
| email-worker | `email-worker` | 19,238,712 | `1d088096fb6e72e1…` | 2.38 | libsasl2.so.2, libz.so.1 |
| integrations-svc | `integrations-svc` | 19,161,144 | `ef7d06474097fa42…` | 2.38 | libsasl2.so.2, libz.so.1 |
| messaging-svc | `messaging-svc` | 23,753,688 | `e5486b3d2395b68c…` | 2.38 | libsasl2.so.2, libz.so.1 |
| messaging-svc | `prune-event-tables` | 3,975,600 | `6a6013984b6b5b46…` | 2.34 | base libc only |
| messaging-svc | `gc-attachments` | 4,781,576 | `abbd3bea5002bd82…` | 2.34 | base libc only |
| messaging-svc | `redrive-dead-letters` | 6,817,216 | `9f8732c197a9762d…` | 2.34 | base libc only |
| messaging-svc | `backfill-threads` | 6,602,872 | `0def8b954d34a0cd…` | 2.34 | base libc only |
| notification-svc | `notification-svc` | 19,119,288 | `27cda774d224f48a…` | 2.38 | libsasl2.so.2, libz.so.1 |
| sticky-relay | `sticky-relay` | 12,184,088 | `1511965994c259b0…` | 2.38 | libsasl2.so.2, libz.so.1 |
| sticky-svc | `sticky-svc` | 18,331,192 | `27d55bb588a4a4bf…` | 2.38 | libsasl2.so.2, libz.so.1 |
| task-svc | `task-svc` | 21,480,440 | `cab239d11e6f8d37…` | 2.38 | libsasl2.so.2, libz.so.1 |
| telemetry-svc | `telemetry-svc` | 20,559,736 | `4c977422620fd02f…` | 2.38 | libsasl2.so.2, libz.so.1 |
| ws-gateway | `ws-gateway` | 18,352,440 | `0aa4f0b800db7f15…` | 2.38 | libsasl2.so.2, libz.so.1 |
| ws-gateway | `delivery-svc` | 16,238,488 | `ad7d0c47b902ba94…` | 2.38 | libsasl2.so.2, libz.so.1 |
| ws-gateway | `outbox-redrive` | 12,189,016 | `c69043f23fed4d10…` | 2.38 | libsasl2.so.2, libz.so.1 |

Full hashes and ELF fields: `cert-logs/binary-verification.json`. These hashes identify the **host-built** artifacts only; images built in `rust:trixie` will differ (different toolchain image, paths, link environment).

## 4. Feature configurations

Only `email-worker` defines features (`default = ["smtp-lettre"]`). No other service has a `[features]` table, so there is nothing further to vary. `ws-gateway` was additionally built with the Dockerfile's exact `--bin ws-gateway --bin delivery-svc --bin outbox-redrive` command (exit 0, same three binaries).

### email-worker SMTP support (explicit verification)

| Build command | sha256 (first 16) | Bytes | lettre code linked | "refusing to start rather than drop mail" path |
|---|---|---|---|---|
| `cargo build -p email-worker --release --locked` | `1d088096fb6e72e1…` | 19,238,712 | yes | absent |
| `… --all-features` | `1d088096fb6e72e1…` | 19,238,712 | yes | absent |
| `… --features smtp-lettre` (the Dockerfile command) | `1d088096fb6e72e1…` | 19,238,712 | yes | absent |
| `… --no-default-features` | `ed23a188a5511206…` | 18,811,128 | no | **present** |

* The **default**, **`--all-features`** and **Dockerfile-command** builds are **byte-identical** (same SHA-256): the production build configuration is the SMTP build.
* The default binary contains the lettre code (`lettre-0.11` source paths) and **does not contain** the refusal message, because that branch is compiled out when `smtp-lettre` is on. The `--no-default-features` build is different (smaller, no lettre, **contains** the refusal message): the failure mode found earlier is real and is now excluded from the shipped configuration.
* Behavioural proof that the default build creates a transport and the feature-off build refuses is in the unit tests (`a_build_with_smtp_starts_a_transport`, `a_build_without_smtp_refuses_to_start`, 2026-11-25 remediation). The service was not started here.

## 5. Dockerfile cross-check (static)

For all 12 Dockerfiles: the build command is the certified `cargo build --release --locked -p <pkg>` (email-worker adds `--features smtp-lettre`, ws-gateway adds the three `--bin` flags); every `install -D target/release/<bin>` names a binary that was built; every `COPY --from=build /out/<x>` is produced by an `install`; every binary a package builds and the image is meant to ship is copied. **No mismatch found.** Notes: `notification-svc` copies its main binary a second time as `/app/prune-event-tables`; `src/main.rs` selects prune mode from `argv[0]` (source-level check, not executed). `ws-gateway` has no `EXPOSE`/`HEALTHCHECK` (known, unrelated to buildability).

## 6. Runtime dependencies versus the images

Runtime layer of every service image: `debian:trixie-slim` + `ca-certificates` + `libsasl2-2` (doc-converter: LibreOffice base, its binary needs only glibc).

| Check | Result |
|---|---|
| glibc | highest symbol version required is **2.39** (doc-converter) and 2.38 elsewhere; trixie ships 2.41, so **compatible** (the host has 2.43, so this was worth measuring) |
| `libsasl2.so.2` (librdkafka SASL) | provided by `libsasl2-2`, which every Dockerfile installs: **satisfied** |
| `libz.so.1` | needed by 11 of 12 primary binaries. Provided by `zlib1g`, which Debian's slim base carries as a dependency of core packages: **expected present, UNVERIFIED** (no image was inspected; confirm with `docker run --rm --entrypoint ldd <image> /app/<bin>` on the builder) |
| OpenSSL, zstd, curl | **not** dynamically linked (vendored/static), so the runtime layer needs none |
| messaging-svc helpers, doc-converter | glibc only |

No missing library was found, but the `libz.so.1` line is an inference, not a measurement of the image.

## 7. Docker builds

**Not executed.** The only Docker daemon on this host is the production daemon, which the owner's rules exclude; no Docker command was run. Nothing in this document supports a claim that an image builds. Exact commands and post-build checks are in `DOCKER_BUILD_RUNBOOK.md`. The host-built binaries above remove the main source-level unknowns (the code compiles per service, the Dockerfile references are right, glibc and library needs fit the runtime base), but image builds remain **BLOCKED**.

## 8. Production tracing (OpenTelemetry)

| Evidence | Finding |
|---|---|
| `.env.prod`: `grep -c '^OTEL_EXPORTER_OTLP_ENDPOINT=.' .env.prod` (the authorised check; no values read) | **0**: no non-empty endpoint line. File last modified 2026-11-12 |
| `docker-compose.prod.yml` | no `OTEL_*` variable and no `${OTEL…}` interpolation for any service; services take their environment from `.env.prod` via the shared anchor. The file only *defines* an `otel-collector` service (Tempo/Prometheus/Loki fan-out) |
| `.env.example` | ships `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317` as an example default; `.env.prod` does not carry it |
| Legacy gating (`services/shared/tracing/tracing.py`) | tracing is a **no-op when the endpoint is unset or empty** |
| Rust services | `Cargo.lock` has **0** OpenTelemetry packages; no binary links an exporter. `sticky-svc` and `telemetry-svc` contain the `OTEL_EXPORTER_OTLP_ENDPOINT` gate; the sticky-svc binary even carries the log text "*OTEL_EXPORTER_OTLP_ENDPOINT is set but this build has no OpenTelemetry exporter; only Kafka traceparent headers are produced*" |

**Conclusion: production tracing is not configured today, so nothing that exists would be lost when a service moves to Rust.** This **resolves the concern raised in `FINAL_REMEDIATION_REPORT.md` section 12**: decision D-I8's premise (production runs with the endpoint unset) is **consistent** with `.env.prod`. Rust services cannot export traces; they are at parity with production's *current* behaviour, and would diverge from legacy only if someone later sets the endpoint (then legacy exports, Rust warns and does not).
Limits of this evidence: only `.env.prod` was authorised and checked; the other `env_file` secret files the compose mentions were not read; running containers were not inspected (that would require the production Docker daemon).
Separate pre-existing gap noticed: the collector's `logs/activity` exporter targets `http://telemetry-svc:8006/telemetry/otlp/logs`, a route that **neither** the legacy telemetry-svc (production checkout `ac10fa2f`) nor the Rust one serves. Not caused by the migration.

## 9. Concurrent sessions

* Another session ran its own per-service builds in the shared `cargo-target` (logs in `build-logs/`, not mine) while I built in a separate target directory; neither touched the other's files, and I did not stop its processes. Its results are not used as evidence here.
* The production checkout is being edited by another session (HEAD moved to `ac10fa2f` during this work). I wrote nothing there.
* No source file changed during my build window (verified by re-hashing), so no service certification was deferred.

## 10. What this certification does NOT establish

Image builds (BLOCKED); that any service starts or serves correctly; the 155 infrastructure tests (still blocked); legacy parity; `libz.so.1` in the runtime image (inference); reproducibility of these hashes inside Docker. Status of every service therefore remains **COMPILE VALIDATED + RELEASE-BUILD VERIFIED on the host**, not INTEGRATION VALIDATED, PARITY VALIDATED or RELEASE CANDIDATE.

## 11. Artifacts

`cert-logs/` (16 build logs, `results.tsv`, `binary-verification.json`), binaries in `/home/blisswork/work/cert-artifacts/` (359 MB, kept), fresh target `/home/blisswork/work/cargo-target-cert` (2.2 GB, kept; safe to delete when no longer needed). `cargo-target` (104 GB) untouched.
