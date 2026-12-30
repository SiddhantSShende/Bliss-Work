# Security Infrastructure Hardening Report — 2026-12-29

> **r1 record (kept because the ledger evidence column cites this path).** Superseded by the r2 pass: the "app tier lacks no-new-privileges (EPERM)" statement below did not reproduce and was reversed, and stateful/edge services were hardened and tested in disposable containers (not deployed). Current state: [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) section 4.3 and [SECURITY_RISK_REGISTER.md](SECURITY_RISK_REGISTER.md) section 6.

All edits are in the working tree; **none deployed**. Running containers are unchanged until an operator redeploys.

## Applied
| Item | Change | Verification |
|---|---|---|
| apps/web Dockerfile | pre-created + chowned nginx cache dirs and pid file so the non-root image can start | built and run; uid 101; HTTP 200 |
| docker-compose.prod.yml | `cap_drop: [ALL]` + `security_opt: [no-new-privileges:true]` on prometheus, alertmanager, grafana, loki, tempo, otel-collector, pushgateway, kafka-exporter, redis-exporter, postgres-exporter | started in disposable project; 9/10 up, kafka-exporter exit explained (no Kafka) |
| docker-compose.yml (dev) | Grafana anonymous role Admin→Viewer | config edit only, stack not started |
| Go Dockerfiles ×5 | digest-pinned base moved to Go 1.26.12 | images built |
| Resolved compose model | 15 app-tier services already `cap_drop: ALL` + `read_only` | `docker compose config` |

## Pre-existing uncommitted infrastructure changes also in the tree (from earlier phases; reviewed here, not tested here)
- `infra/nginx/default.conf` now `listen 8080` and all four Caddyfiles proxy to `nginx:8080`, so the pull-mode image can run non-root.
  - **Defect found by the independent reviewer and fixed this session:** `Makefile` `deploy_verify_nginx_bundle` probed `127.0.0.1` (port 80) inside the nginx container and would have failed every deploy. Now `127.0.0.1:8080`. (Makefile was clean in git; edit is one line; `make -n` still parses. The deploy path itself was not run.)
  - **Deploy ordering:** nginx and Caddy must change together. If nginx picks up the new config before Caddy is reloaded onto `nginx:8080` (or the reverse), the SPA, `/downloads` and `/api/system/version` return 502 until both are aligned. The running nginx bind-mounts `default.conf`, so a restart for any reason would pick up port 8080 immediately; Caddy still points at `:80`.
- `infra/postgres/Dockerfile` (`USER postgres`) and `rust-services/docker/toolchain.Dockerfile` (`USER 1000:1000`): non-root runtime changes, **not built or run** in this session. Existing root-owned data volumes or init steps needing root could break the postgres image. See blocker B15.

## Deliberately not changed
- **App tier lacks `no-new-privileges`**: on this host it makes `execve` fail with EPERM; documented, not forced.
- **Stateful/edge services** (postgres, redis, kafka, caddy, coturn, livekit, livekit-egress, clamav, cadvisor, nginx, nats×3, web-builder, kafka-init): hardening would recreate live containers → needs an operator maintenance window (BLOCKED_EXTERNAL).
- **Caddy non-root migration**: needs separate approval; Phase 10 package exists.
- Base images are all digest-pinned (checkov CKV_DOCKER_7 on doc-converter is a false positive: `RUNTIME_BASE` defaults to a pinned stage alias).
- apt/apk/pip package-version pinning (~86 hadolint DL3008-type findings) and kics "Healthcheck Not Set" (36 prod) left OPEN as owner decisions (reproducibility vs. security-patch uptake).
- Dev compose well-known dev tokens are loopback-only; prod compose has only `IMAGE_TAG:-dev` defaults.
