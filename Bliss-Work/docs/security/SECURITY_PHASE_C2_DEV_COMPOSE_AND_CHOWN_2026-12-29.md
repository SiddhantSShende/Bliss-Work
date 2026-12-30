# Phase C2 — dev/test compose hardening and `COPY --chown` removal (2026-12-29)

Written by the coordinator: the implementing agent (container hardening) was stopped by a VM restart before reporting. I audited its working-tree changes afterwards and fixed one regression.

## Dockerfiles: `COPY --chown` removed (kics "Chown Flag Exists")
- Go service images (messaging, notification, region-bridge, sticky-relay, ws-gateway) and graph-gw: application files are now root-owned and not writable by uid 10001 (`/app` itself stays owned by `app`); Python service images already used a different pattern and are unchanged.
- **Verified after the restart, one build at a time** (`docker build` then run with `--user 10001 --cap-drop ALL --read-only --tmpfs /tmp --security-opt no-new-privileges`): auth-svc, billing-svc, email-worker, integrations-svc, sticky-svc, task-svc, telemetry-svc, graph-gw, messaging-svc, notification-svc, region-bridge, sticky-relay, ws-gateway all BUILD_OK and reach their own startup/config check (messaging/notification/region-bridge/sticky-relay print their `... is required` config errors; ws-gateway starts; graph-gw reaches its config check; the Python services start uvicorn and only fail later on missing DB). Binaries show `0:0` ownership (root-owned, executable). graph-gw `node_modules` is now root-owned; tsx's cache goes to the OS temp dir (tmpfs); the container only reached its config check, so a tsx run that actually writes there was not exercised.
- **Not built/started:** the Rust service Dockerfiles (`rust-services/*/Dockerfile`, 12 edits: same removal of `--chown` on the binaries and `/migrations`) — FIXED_NOT_TESTED.
- The same pass pinned `pip==26.1.2` in the Python Dockerfiles (version exists on PyPI; images build; whether it changes the venv's bundled pip was not examined).
- Not touched: `infra/caddy/Dockerfile` (needs the operator migration), `infra/postgres/Dockerfile`, `rust-services/docker/toolchain.Dockerfile`, `apps/web/Dockerfile`.

## Dev/test compose (`docker-compose.yml`, `docker-compose.redrive.yml`, `infra/livekit/.livekit-test-override.yml`)
- cap_drop ALL / no-new-privileges / healthchecks added on the dev services (vault minimal caps `IPC_LOCK, SETFCAP, SETUID, SETGID` were found by dropping each capability; postgres/redis/clamav sets reuse the production-proven sets).
- **Regression found and fixed by me:** the livekit override repeated the base messaging-svc `security_opt`, and `docker compose -f docker-compose.yml -f infra/livekit/.livekit-test-override.yml config` failed with `security_opt items at 0 and 1 are equal`. The duplicate keys were removed from the overlay (they are inherited); the merged model now validates for all three overlay combinations (`config -q` rc=0).
- **Not verified:** the dev stack was not re-run end to end after the restart. Rows are FIXED_NOT_TESTED (62 compose rows) — the resolved model contains the setting, nothing more.

## Remaining
Production-compose profile-only and one-shot services (cadvisor, kafka-init, web-builder, nats*, livekit-egress), apt/apk pinning (owner policy), Caddy root (operator migration), and the two shell-less observability images without a healthcheck: see the residual-blockers report.
