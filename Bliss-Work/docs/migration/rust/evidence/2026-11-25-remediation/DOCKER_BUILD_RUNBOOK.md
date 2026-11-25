# Docker image validation runbook (dedicated non-production builder only)

Written for: the engineer or CI owner who will build and smoke-test the 12 Rust service images.
Status: **IMAGE BUILDS: BLOCKED. No image was built.** The only Docker daemon on the authoring host is the production daemon, and the owner's rule forbids using it.
What WAS done is a static review of every Dockerfile (section 2) and the source-level checks that protect the image contract (section 3).

## 1. Builder requirements

Dedicated VM (>= 8 vCPU, >= 16 GB RAM, >= 60 GB disk as a starting point; release-build disk and RAM use was NOT measured here, only the 36 GB debug `target/` of the whole workspace), its **own** Docker Engine >= 24 with BuildKit
(the Dockerfiles use `RUN --mount=type=cache`), registry/crates.io egress, no route to production, no production credentials (see `INTEGRATION_TEST_RUNBOOK.md`, section 1).
Build **from the repository root** (the contexts copy `rust-services/` and `services/<svc>/migrations`). Each service has a `Dockerfile.dockerignore` whitelisting only what it needs.

## 2. Static review of the 12 Dockerfiles (executed 2026-11-25, read-only)

Common to all: build stage `rust:trixie@sha256:0b0ea868...` and runtime `debian:trixie-slim@sha256:a72b4433...` (both pinned by digest); `cargo build --release --locked -p <svc>` (the committed `Cargo.lock` is authoritative);
`ARG CARGO_BUILD_JOBS` (default 3); non-root `USER`; runtime packages `ca-certificates libsasl2-2` only (OpenSSL is vendored into librdkafka, `ssl-vendored`).

| Service | Build command / features | Port | HEALTHCHECK | Runtime user | Entrypoint | Extra artefacts |
|---|---|---|---|---|---|---|
| auth-svc | `-p auth-svc` (no features) | 8001 | `/app/auth-svc healthcheck` | `app` uid 10001 | `/app/auth-svc` | `/migrations`; **font** embedded at compile time (see 3b) |
| billing-svc | `-p billing-svc` | 8010 | `/app/billing-svc healthcheck` | `app` | `/app/billing-svc` | `/migrations` |
| doc-converter | `-p doc-converter`; build arg `RUNTIME_BASE` (default `libreoffice`: Writer/Calc/Impress `nogui`) | 9000 | `/app/doc-converter healthcheck` (15 s) | `appuser` | `CMD /app/doc-converter` | `/opt/profile-template` |
| email-worker | `-p email-worker --features smtp-lettre` (**fixed 2026-11-25**, see 3a) | none (Kafka consumer) | `/app/email-worker healthcheck` (file heartbeats, 90 s start period) | `app` | `/app/email-worker` | `/migrations` |
| integrations-svc | `-p integrations-svc` | 8005 | `/app/integrations-svc healthcheck` | `app` | `/app/integrations-svc` | `/migrations` |
| messaging-svc | `-p messaging-svc` + 4 helper bins | 8004 | `/app/messaging-svc healthcheck` | `app` | `/app/messaging-svc` | `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`, `backfill-threads` |
| notification-svc | `-p notification-svc` | 8003 | `/app/notification-svc healthcheck` | `app` | `/app/notification-svc` | `prune-event-tables` is the same binary under another name |
| sticky-relay | `-p sticky-relay` | 8010 (see note) | `/app/sticky-relay healthcheck` (10 s start) | `app` | `/app/sticky-relay` | none |
| sticky-svc | `-p sticky-svc` | 8008 | `/app/sticky-svc healthcheck` | `app` | `/app/sticky-svc` | `/migrations` |
| task-svc | `-p task-svc` | 8002 | `/app/task-svc healthcheck` | `app` | `/app/task-svc` | `/migrations` |
| telemetry-svc | `-p telemetry-svc` | 8006 | `/app/telemetry-svc healthcheck` | `app` | `/app/telemetry-svc` | `/migrations` |
| ws-gateway | `-p ws-gateway --bin ws-gateway --bin delivery-svc --bin outbox-redrive` | **none declared** | **none** | `app` | `/app/ws-gateway` (run `delivery-svc` / `outbox-redrive` by overriding the command) | three binaries in one image |

Static findings (not build results):

* billing-svc and sticky-relay both `EXPOSE 8010`: harmless in isolation, but confirm they are never published on the same host port.
* **ws-gateway has no `EXPOSE` and no `HEALTHCHECK`** (audit finding F-D1, still open). Orchestrators relying on image health will treat it as always healthy.
* No Dockerfile sets `STOPSIGNAL`; `docker stop` sends SIGTERM. Every other service crate contains a SIGTERM handler (source grep only, not a per-binary test), whereas `ws-gateway` handled only SIGINT until 2026-11-25 (finding F-ws-01). It now uses `ws_gateway::shutdown::shutdown_signal()`, proven by a unit test that sends a real SIGTERM (section 3c). `delivery-svc` already handled both. `outbox-redrive` is a run-to-completion tool.
* The build stage tag is `rust:trixie` (digest-pinned) while `rust-toolchain.toml` pins `1.100.0`; if the image's rustc differs, rustup downloads 1.100.0 at build time (needs egress) or the digest must be refreshed. Record `rustc --version` from the build log.
* No auth-svc compose overlay exists (audit F-X/ops); images alone do not make a deployable stack.

## 3. Source-level checks that protect the image contract (executed, passing)

a. **email-worker builds with SMTP by default.** Defect found 2026-11-25: the Dockerfile built without `smtp-lettre`; the binary then compiled but **refused to start** (`mail::build_transport`). Fixed three ways:
   `Cargo.toml` `default = ["smtp-lettre"]`; the Dockerfile passes `--features smtp-lettre` explicitly (so removing it from the default set cannot silently reproduce the bug); and a unit test
   `smtp_lettre_is_a_default_feature` asserts both strings. `cargo check -p email-worker` passes with default features, `--no-default-features` and `--all-features`; the feature-off build is tested to refuse to start
   (`a_build_without_smtp_refuses_to_start`) and the default build to create a transport (`a_build_with_smtp_starts_a_transport`). `Cargo.lock` is identical across the three configurations.
b. **auth-svc font reaches the build.** `captcha_image.rs` embeds `auth-svc/assets/fonts/DejaVuSans-Bold.ttf` with `include_bytes!`. `Dockerfile.dockerignore` whitelists `rust-services/**` and excludes only `tests`, `**/*.pem`, `**/*.key`, `.env*`; a `.ttf` is not excluded, so the file is in the context. (The new `crates/bliss-kafka/tests/data/test-ca.pem` fixture is excluded, correctly: only tests use it.)
c. **Graceful shutdown (ws-gateway).** Test `shutdown::tests::pending_until_a_real_sigterm_arrives_then_completes`: the future is pending without a signal, completes on a real SIGTERM.

## 4. Build commands (run from the repository root on the builder)

```bash
git rev-parse HEAD > BUILD_REV && sha256sum rust-services/Cargo.lock > BUILD_LOCK.sha256     # record what is being built
export DOCKER_BUILDKIT=1
for svc in auth-svc billing-svc doc-converter email-worker integrations-svc messaging-svc notification-svc sticky-relay sticky-svc task-svc telemetry-svc ws-gateway; do
  docker build --progress=plain -f rust-services/$svc/Dockerfile -t $svc-rust:dev . 2>&1 | tee build-$svc.log || { echo "FAILED $svc"; break; }
done
# doc-converter variants (see its Dockerfile header): default libreoffice runtime, or a slim runtime for the parity stack
docker build -f rust-services/doc-converter/Dockerfile --build-arg RUNTIME_BASE=libreoffice -t doc-converter-rust:dev .
docker images --digests | grep -- '-rust:dev'
```

Expect each build to end with `Finished release` and a size in the tens of MB (the `libreoffice` variant of doc-converter is much larger). Keep every `build-<svc>.log`.

## 5. Post-build verification (per image; all must pass)

```bash
IMG=auth-svc-rust:dev
docker run --rm --entrypoint id $IMG                                  # uid=10001(app): NOT root
docker inspect -f '{{.Config.User}} {{.Config.Healthcheck.Test}} {{.Config.ExposedPorts}}' $IMG   # ws-gateway will show no healthcheck/ports (known)
docker run --rm --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges --entrypoint /app/${IMG%%-rust*} $IMG --help 2>&1 | head -3   # starts read-only (config error is fine, a crash on write is not)
# signal handling: start (with the service's required env on an isolated network), then stop and time it
docker run -d --name sigtest --network <isolated-net> -e ... $IMG && sleep 5 && time docker stop -t 15 sigtest
docker inspect -f '{{.State.ExitCode}}' sigtest                       # expect 0 (or 143), and a stop well under 15 s: a 10 s+ stop means SIGTERM was ignored
```

Service-specific:

* **email-worker**: run it with a minimal env and confirm the log does **not** contain `built without the default \`smtp-lettre\` feature` or `refusing to start` for SMTP reasons (it will still fail for other missing settings; that is fine). With a loopback Mailpit on the isolated network (`SMTP_HOST`, `SMTP_PORT=1025`) it must start the transport.
* **auth-svc**: `curl http://<ip>:8001/auth/captcha` from a container on the same isolated network must return `200` JSON with `captchaId`, `captchaImage` (`data:image/png;base64,...`), `expiresIn` and `Cache-Control: no-store`; decode the PNG and confirm 300x90.
* **ws-gateway**: also run `delivery-svc` and `outbox-redrive` from the same image (`docker run --entrypoint /app/delivery-svc ...`); add a healthcheck in the compose overlay until F-D1 is fixed.
* **doc-converter**: the parity scripts (`doc-converter/tests/parity/run-*.sh`) already drive its image.

## 6. Pass criteria

All 12 builds succeed with `--locked` (no lock rewrite: re-run `sha256sum -c BUILD_LOCK.sha256` afterwards), every image runs non-root, starts on a read-only root filesystem with a tmpfs `/tmp`, and stops on SIGTERM promptly. Only then may "Docker builds" move from BLOCKED to PASS, and only for the images actually built.
