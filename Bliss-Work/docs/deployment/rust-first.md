# Rust-first deploys, with a per-service Go/Python fallback

Audience: whoever runs `make prod-deploy` on the production VM.
Status date: 2026-11-25. Read section 4 before the first deploy.

## 1. What `make prod-deploy` does now

For each service in `RUST_SERVICES` it builds the **Rust** image
(`rust-services/<svc>/Dockerfile`) and runs it from
`docker-compose.rust.d/<svc>.yml`, layered over `docker-compose.prod.yml` under the
**same compose service name** as the Go/Python service (same env, network, replicas,
limits, Caddy upstream). Everything else deploys exactly as before.

Default `RUST_SERVICES`: `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`
(exactly the six already running Rust in production, `.deploy/rust-active`).
`auth-svc` and `billing-svc` are out because the BlissWork-owned donation flow exists only in Python — see `docs/operations/BLISSWORK_RUST_DONATION_PARITY_REPORT.md`.
`task-svc` and `notification-svc` are out (2026-11-28) until their differential run is clean, so a plain `make prod-deploy` can never switch a service to Rust by itself.
All four are approved exceptions in `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt`; opt in explicitly with `RUST_SERVICES="<default set> task-svc"`.
None of the services is fully parity validated (see `docs/migration/rust/RUST_MIGRATION_PARITY_REPORT.md`).

| Service | Rust image | Go/Python image (fallback) |
|---|---|---|
| doc-converter, integrations-svc, telemetry-svc, sticky-svc, email-worker | `task-board/<svc>-rust:<tag>` | `task-board/<svc>:<tag>` (Python) |
| auth-svc, billing-svc, task-svc, notification-svc | `task-board/<svc>-rust:<tag>` | `task-board/<svc>:<tag>` (Python; notification-svc is Go) |
| sticky-relay | `task-board/sticky-relay-rust:<tag>` | `task-board/sticky-relay:<tag>` (Go) |

Not Rust (still Go/Python): messaging-svc (Rust refuses to boot with `EXTMAIL_ENABLED=true`,
which `.env.prod` sets; external mail is not ported), ws-gateway (overlay and `ws-gateway healthcheck` added 2026-11-27 but never compiled or run, and it is a
singleton holding live websockets; opt in with `RUST_SERVICES="<defaults> ws-gateway"`), graph-gw (Node, retained by
decision), caddy. Section 4's reasoning for the other four (legacy deltas not ported) was
overtaken by commit b2accc77; its warning that nothing is parity validated still stands.

```
make prod-deploy                        # Rust for the default set
make prod-deploy RUST_SERVICES="a b"    # exactly these, in this rollout order
make prod-deploy RUST_SERVICES=none     # everything Go/Python (the old behaviour)
```

The deploy needs the usual gates plus, while the public name is forwarded by the
shared proxy: `DEPLOY_PUBLIC_IPS=183.82.156.92 make prod-deploy` (the edge guard refuses a
`DOMAIN` that does not resolve to an address on this host).

## 2. How the fallback works

| Failure | What happens |
|---|---|
| A Rust image does not **build** | That service is dropped from the Rust set, its Go/Python image is built instead, the deploy continues. Nothing running has been touched yet. |
| A Rust container is not **healthy** after rollout | Its log tail is printed, the Go/Python image is built and started in its place, the deploy continues. Other services are unaffected. |
| The Go/Python image also fails, or any other service fails | The existing full rollback to `.deploy/last-good`. |

Rust services roll **one at a time**, in `RUST_SERVICES` order, with `--no-deps`
(sticky-svc before sticky-relay, which depends on it).

Rollback restores exactly what the previous good deploy ran: its Rust services where the
`<svc>-rust:<prev-tag>` image is still on the host, Go/Python for the rest. The first
Rust deploy has no previous Rust state, so its rollback is entirely Go/Python
(`task-board/<svc>:63ecf26b` images are still on the host).

State files (git-ignored, in `.deploy/`):

- `rust-active`: services left on Rust by the last fully healthy deploy. `make prod`,
  `prod-up`, `prod-restart`, ... read it so they use the same definitions.
- `rust-disabled`: services pinned to Go/Python by an operator.

## 3. Day-two commands

```
make prod-rust-status                     # image + health of every service
make prod-fallback service=integrations-svc   # back to Go/Python NOW, and stay there
make prod-rust-enable service=integrations-svc # lift the pin; next prod-deploy rebuilds Rust
```

`prod-fallback` builds the Go/Python image at the live tag if it is not on the host (HEAD
must then be that commit), swaps only that service, waits for health, and records the pin.

## 4. What a health check cannot tell you (read this)

**Fallback is triggered by build failure and failed health, nothing else.** A Rust service
that starts, passes its health check and answers a request differently from the Go/Python
one will stay in service.

Validation level of the Rust services on 2026-11-25 (`docs/migration/rust/evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md`):

- unit tests: 1271 pass, 0 fail; `cargo deny` and `cargo audit` clean;
- **not done:** the 155 infrastructure tests (Postgres, Redis, Kafka), differential parity
  against the Go/Python services, real SMTP/Kafka TLS handshakes, the Redis-backed CAPTCHA
  store, OpenTelemetry export. No service is parity-validated.

Why six services are not in the default set: the Go/Python source moved on after the Rust
port was written. Verified by diffing the legacy tree the port was built against with the
current one:

| Service | Added to Go/Python since the port, absent from the Rust build |
|---|---|
| auth-svc (51 files) | complimentary subscriptions, billing sync, Aerion/donation handover, RBAC policy, migrations 0034-0038 |
| billing-svc (17) | donations via Aerion (migration 0011) |
| messaging-svc (38) | external mail (IMAP/SMTP), meeting limits, `call.ending_soon` |
| task-svc (3) | analytics `allTime` |
| notification-svc (4) | resolve/subscribe only to existing Kafka topics |
| ws-gateway (1) | `call.ending_soon` in the event contract |

The other six services have byte-identical legacy source, so the Rust port is a port of
what is actually deployed. Putting any of the six above into `RUST_SERVICES` would
silently remove those features in production; port the delta first.

Behaviour changes that are deliberate and documented (not regressions): DLQ records drop
e-mail fields (SEC-1); SMTP with credentials requires STARTTLS (SEC-2); `/auth/captcha`
and other Rust-only deviations are listed in the per-service migration reports.

## 5. Domains

- **Web app**: `https://app.blissworknetwork.com` (served by this VM through the shared
  proxy -> Caddy `:8088`). `.env.prod` already points `DOMAIN`, `WEB_ORIGIN` and every
  `VITE_*` URL at it.
- **Desktop app**: packaged builds now target `https://app.blissworknetwork.com`
  (`apps/desktop/src/shared/endpoints.ts`, API + `wss://.../ws`) and read their update
  feed from `https://app.blissworknetwork.com/downloads` (`apps/desktop/package.json`).
  Installers already in the field keep the old origin until they update.
- `communication.rnrtechs.com` currently resolves to the old VPS, not this VM. It is
  untouched by this change.
