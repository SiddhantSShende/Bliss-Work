# Phase B Validation — B14, B15, B16 (2026-12-29)

All tests ran in disposable containers/volumes/networks prefixed `bwb15`/`bwb16` and were removed afterwards (0 left). No live `task-board-prod-*` container, volume or network was touched; `.env.prod` was never printed.

## B14 — ws-gateway TB_ENV (RESOLVED, earlier claim withdrawn)
- Earlier reports said no compose file passes `TB_ENV` to ws-gateway so the Redis-TLS guard was inert. **That was wrong.** ws-gateway uses `<<: *svc-defaults`, which carries `env_file: .env.prod`, and `.env.prod` sets `TB_ENV=production`.
- Evidence: `docker compose -f docker-compose.prod.yml config --format json` on the real files: ws-gateway `TB_ENV=production`, auth-svc `TB_ENV=production`, `REDIS_TLS_SKIP_VERIFY` unset everywhere. (delivery-svc has no TB_ENV — it has no such guard.)
- New regression check `scripts/check-prod-compose-env.py`: resolves the model from a **temporary copy of the compose file with `.env.prod.example` as its `.env.prod`** (never the real secrets file; required-but-empty variables get synthetic placeholders), asserts `TB_ENV=production` for ws-gateway and auth-svc and that no service sets `REDIS_TLS_SKIP_VERIFY=1`. PASS. Negative control: with `TB_ENV=staging` in the example env the resolved ws-gateway value is `staging`, so the check would fail. (A first version read the real `.env.prod` through the services' `env_file:` entries and was not hermetic; the negative control exposed that.)
- Guard code: `go test ./internal/store` in golang 1.26.12 — 8 subtests + 3 parent tests PASS, 9 tests SKIP (need a live Redis). The misleading comment in `store.go` was corrected (comment only).

## B15 — non-root images on disposable volumes
**infra/postgres/Dockerfile (`USER postgres`)** — note: *not referenced by docker-compose.prod.yml* (prod runs the stock digest-pinned `postgres:17-alpine`; this image is a prepared pgBackRest artifact).
| Test | Result |
|---|---|
| image builds, `docker inspect` User | PASS, `postgres` |
| fresh named volume, init, server runs as uid 70, write + read | PASS |
| data dir ownership 70:70, writable | PASS |
| `docker stop` (SIGTERM) exit code, restart on same volume keeps data | PASS (exit 0, row survives) |
| data volume created by the *stock root-entrypoint image* (1000 rows) copied (`cp -a`) to a new volume, opened by the non-root image | PASS (count = 1000) |
| `pgbackrest version` as postgres | PASS (2.58.0) |
| bind-mounted data dir owned by root | **FAILS to start** (`chmod: … Operation not permitted`, rc=1); the stock image's root entrypoint chowns it and runs. Named volumes are unaffected. Documented in the Dockerfile |
Ownership requirement if activated: data dir must already be uid/gid 70. No migration needed for existing named volumes created by the stock image (they are 70:70).

**rust-services/docker/toolchain.Dockerfile (`USER 1000:1000`)** — used only via `tools/dev/cargo.sh` (always `--user $(id -u):$(id -g)`, which overrides) and ad-hoc `docker run`; not a base for doc-converter/sticky-relay (they build `FROM rust:trixie`). Tested with a derived image `FROM bliss-rust-toolchain-lean:1.100.0` + `USER 1000:1000` (the full image was not rebuilt: its `cargo install` stage takes very long and the `USER` line cannot affect earlier layers):
- bare `docker run`: uid 1000; `cargo`/`rustc` 1.100.0 run; `cargo new && cargo build` in `/tmp` succeeds; `/cargo` does not exist and `/work` is root-owned (so ad-hoc use needs mounts, as `cargo.sh` provides).
- documented wrapper `BLISS_RUST_IMAGE=<derived> tools/dev/cargo.sh metadata --locked --offline` rc=0.
- Incidentally: `cargo.sh` runs with `--security-opt no-new-privileges` and works here (see B4 work).

## B16 — nginx 8080 / Caddy upstream / Makefile probe
Disposable internal network `bwb16` (no outbound), stock pinned nginx image with the real `infra/nginx/default.conf` and a synthetic docroot, and the already-built `task-board/caddy-waf:f47bfff4` image with the real `Caddyfile.internal` (`DOMAIN=localhost`, caps dropped except NET_BIND_SERVICE):
- nginx answers on 8080; port 80 refused.
- The **real Makefile `deploy_verify_nginx_bundle` shell body, extracted programmatically from the Makefile**, passes against it; the same body with the old port (no :8080) fails with `nginx: GET / failed` (control).
- Caddy through `http://:8088`: `/` 200 (SPA), `/version.json` 200, `/assets/app.js` 200, `/downloads/test.bin` 200 — i.e. the `nginx:8080` upstreams work and the `/downloads` matcher reaches nginx.
- `caddy validate` of Caddyfile.internal: "Valid configuration". Caddyfile, Caddyfile.waf, Caddyfile.internal.proposed each contain 4 `nginx:8080` upstreams and no `nginx:80`.
- Pull-mode image (apps/web, non-root uid 101, 8080) was verified in Phase 11 with the same `default.conf`.
- NOT tested: the public TLS front (needs ACME / real DNS; the internal network cannot reach Let's Encrypt, and the `communication.rnrtechs.com` blocks use real domains). Only config validity and the upstream hop were tested.

### Production transition hazard and rollback (needs the owner's maintenance window)
- `make prod-deploy` runs `deploy_web_publish` (recreates nginx) → `deploy_wait_healthy nginx` → `deploy_caddy` (recreates Caddy). Between the first and the last step the running Caddy still targets `nginx:80`, so the app edge returns 502 for roughly the nginx health-gate time (seconds to tens of seconds). `make web-release` recreates nginx **alone** and would leave the edge broken until Caddy is recreated.
- Rollback: restore `infra/nginx/default.conf` (`listen 80`) **and** all Caddyfiles to the previous commit — note `Caddyfile.waf`, the documented rollback artifact, is itself now `nginx:8080`, so reverting only Caddy would not roll back — then recreate nginx and Caddy together.
- Not executed: no production nginx/Caddy was touched.
