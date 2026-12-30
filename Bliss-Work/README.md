# Task-Board (BlissWork)

Team collaboration platform, shipped as a web app and an Electron desktop app
from one shared React codebase:

- **Messaging** — 1:1 DMs (reply / ignore / block), **channels**, a unified
  people-centric inbox, typing indicators and live presence.
- **Tasks** — assign → acknowledge → complete, with a timeline, allocator
  review, and **.xlsx export**. Desktop pins assigned tasks to the desktop as
  sticky notes that sit behind every app until you show the desktop.
- **Calls & file transfer** — WebRTC audio/video plus peer-to-peer file
  transfer (streamed to disk on desktop, coturn for NAT traversal).
- **External integrations** — connect Slack, Gmail and Teams
  with **your own** OAuth apps. The Hub surfaces only messages that *tagged you*,
  each with Claim (→ a task assigned to you) and Ignore.
- **Members & activity** — org admins change roles, suspend and remove members,
  and see each person's activity: sign-ins, online/idle/offline sessions, what
  they worked on, with charts and **.xlsx export**. Every member can see their
  own record. Channels have owners and admins who can add, remove and block.
- **Multi-org** — one login across several workspaces, with a top-bar switcher.
  Members can leave a workspace themselves from the Org page.

## Architecture

Microservices, database-per-service (PostgreSQL), Kafka event bus, Redis for
presence/cache, WebSocket gateway for realtime. React frontend shipped as both a
browser web app and an Electron desktop app from one shared codebase.

| Service | Lang | Port | Responsibility |
|---|---|---|---|
| `auth-svc` | Python/FastAPI | 8001 | orgs, users, invites, roles, EdDSA JWT + JWKS, `/directory` |
| `email-worker` | Python | — | invite/security mail, offline message/task notices, and outbound mail via the configured provider |
| `task-svc` | Python/FastAPI | 8002 | tasks + per-assignee state machine, `/tasks/sticky` |
| `notification-svc` | Go | 8003 | persistent notification inbox |
| `messaging-svc` | Go | 8004 | conversations, channels, messages, ignore/block, forward-tracking |
| `integrations-svc` | Python/FastAPI | 8005 | external platform connections, OAuth, webhooks, Hub mentions |
| `telemetry-svc` | Python/FastAPI | 8006 | member activity record: sessions, activity timeline, rollups, .xlsx export |
| `graph-gw` | Node/TS | 8007 | **optional** read-composition GraphQL gateway over the REST services — see [`docs/architecture/SERVICE_ARCHITECTURE.md`](docs/architecture/SERVICE_ARCHITECTURE.md) §5 |
| `sticky-svc` | Python/FastAPI | 8008 | durable record of which task notes belong on a desktop (reads `task.events.v1`) |
| ~~`billing-svc`~~ | Python/FastAPI | — | **Decommissioned** (legacy prepaid-credit ledger; no longer built or deployed, source retained). Subscriptions are `auth-svc` + AEIV — see [`docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md`](docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md) |
| `sticky-relay` | Go | — | desktop-note delivery watchdog; nudges clients to re-fetch a dropped `task.assigned` frame |
| `region-bridge` | Go | 8080 in-container (host 8009 in the dev compose `crossregion` profile; prod compose profile `crossregion`, opt-in) | cross-region event replication over NATS JetStream (replaces Kafka MirrorMaker2 for the WAN hop) |
| `doc-converter` | Python | 9000 | isolated LibreOffice sandbox that converts Office documents (DOC/DOCX/XLS/XLSX/PPT/PPTX) to a preview artifact |
| `ws-gateway` | Go | 8080 → host **8090** | WebSocket fan-out (consume-all-and-filter), WebRTC signaling, presence |
| `delivery-svc` | Go (second binary in the `ws-gateway` module) | — | routed fan-out; prod compose profile `routed`, opt-in (see `docs/OPERATIONS.md` §2) |

Clients connect to the WebSocket at `ws://localhost:8090/ws` (the gateway listens on
8080 inside the network; the host port is remapped to 8090 to avoid a common clash).
Postgres, Redis, and Kafka have **no** host port mappings — they're reached only over
the internal Docker network.

Infra (dev `docker-compose.yml`): PostgreSQL 17, Redis 7.4, Kafka 3.9 (KRaft), Mailpit; opt-in profiles `kms` (Vault), `crossregion` (NATS + region-bridge), `observability`, `ws-load`, `billing-staging`. Production (`docker-compose.prod.yml`) adds LiveKit, coturn, ClamAV and the observability stack.

### Binding conventions (see the design doc)

- Tenant id is **`orgId`** everywhere; every event carries an **`eventId`** (UUIDv7) for dedup.
- JWT is **EdDSA (Ed25519) via JWKS** — `auth-svc` is the sole issuer; every service verifies via cached JWKS. No HS256.
- Each service **derives `orgId`/`userId` from the verified JWT** — it never trusts `x-org-id` headers (mesh-less MVP).
- The **canonical event/WS contract** lives in [`packages/shared/src/types/events.ts`](packages/shared/src/types/events.ts).
- Transactional **outbox** + in-process poller per writing service; consumers dedup on `eventId`.

## Quick start

Requires Docker and Node **22.13+** (npm comes with Node; root `package.json` `engines.node` is `>=22.13.0`, `.nvmrc` is `22.13.0`, CI pins `22.13.0`. Corrected 2026-12-30: was "Node 20+").

```bash
npm install
make up            # generates keys + .env, builds & starts the stack, seeds demo data
# Windows (no make): npm run gen:keys && cp .env.example .env && npm run up && npm run seed

npm run web        # browser app at http://localhost:5173
npm run desktop    # Electron app with desktop sticky widgets

# `make demo` / `npm run demo` (a scripted message-ignore + task ack/complete run) no longer work:
#   the root `demo` script was removed in commit 3bcc7778, but the Makefile `demo` target still calls it.
```

Demo org `acme` with users **alice / bob / carol** (password `Passw0rd!`) is seeded.
Mailpit UI (captured invite emails): http://localhost:8025

### Shipping updates (production host)

The web app and backend are built by Docker on the production host via `make prod-deploy`; the desktop app is built separately (below). Corrected 2026-12-30: this section formerly said no CI service is involved. `.github/workflows/deploy-prod.yml` (outer repository root) SSHes to the host and runs `make prod-deploy` automatically after `ci.yml` succeeds on `Prod-Sid` — see `docs/DEPLOY.md` for the pipeline and the manual, CI-independent path.

```bash
# Web app + services. Rebuilds the browser bundle and rolls the services.
# (Also run automatically by deploy-prod.yml after CI passes on Prod-Sid.)
make prod-deploy

# Desktop app: Linux (AppImage + deb) AND Windows (.exe, built under Wine) inside a
# pinned builder image. Manual release from this VPS — full runbook, rollback and the
# 0.3.27 baseline are in docs/DESKTOP_RELEASE.md.
make desktop-build-local        # build + run every release check, NO publish
make desktop-release-local      # build + check + PUBLISH to the live /downloads feed (type RELEASE)
make desktop-verify-published   # read-only check of what the public feed serves
```

The compose `desktop-builder` profile has been retired. Do not use it: it bypasses the
pinned image and the packaged-binary release checks. A routine `make prod-deploy` never
builds the desktop app.

The version is derived from the **published feed**, not `package.json`, and the
patch is bumped automatically (`scripts/next-desktop-version.mjs`). electron-updater
only offers an update when the feed version is strictly greater than what the user
is running, and `package.json` has long sat behind the feed. Override with
`DESKTOP_VERSION=1.2.0` for a minor/major bump.

**macOS is the one platform this cannot build.** Apple requires a `.dmg` to be
produced and signed on macOS. Its feed is left untouched, so mac users stay where
they are rather than being pointed at something that isn't there. Build on a Mac
and publish with `bash scripts/publish-desktop.sh <dir>`.

## Features

- **Communication:** send a message → recipient sees Reply / Ignore. **Ignore** removes the
  conversation from **both** users' lists; **Reply** keeps it (and revives an ignored thread).
- **Task:** create a task (title + description) → assignees see Acknowledge / Ignore.
  **Acknowledge** notifies the sender and unlocks Complete / Leave; **Complete** notifies the
  sender. **Ignore** removes it from both views.
- **Desktop sticky widget:** assigned tasks pin to the desktop as frameless widgets that sit
  *behind* every application window — visible when the desktop is — with inline actions.

## Docs

The full index — architecture, deploy/operate, security, performance, Rust migration, billing, macOS, user manual and
per-component notes — is [`docs/README.md`](docs/README.md), which also holds the documentation standards. The ones you will reach for first:

| Doc | What it covers |
|---|---|
| [`docs/architecture/SERVICE_ARCHITECTURE.md`](docs/architecture/SERVICE_ARCHITECTURE.md) | Service inventory, communication and request paths; the GraphQL gateway (what it fronts, what it must never front, trusted documents) |
| [`docs/DEPLOY.md`](docs/DEPLOY.md) · [`docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`](docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) | The CI/CD pipeline, required secrets, manual deploy + rollback; the map of every deploy/release surface |
| [`docs/OPERATIONS.md`](docs/OPERATIONS.md) · [`docs/BACKUPS.md`](docs/BACKUPS.md) · [`docs/KEY-ROTATION.md`](docs/KEY-ROTATION.md) | Secrets, TLS, WAF rollout, call recording; backups and point-in-time recovery; key rotation |
| [`docs/SECURITY.md`](docs/SECURITY.md) | Security architecture and data protection, threat model (§10), compliance (§11) |
| [`docs/ENGINEERING_STATUS.md`](docs/ENGINEERING_STATUS.md) | What is verified, blocked or unresolved right now; technical debt |
| [`docs/TELEMETRY.md`](docs/TELEMETRY.md) | What the activity record collects, retention, the nightly jobs |
| [`docs/migration/rust/MIGRATION_STATUS.md`](docs/migration/rust/MIGRATION_STATUS.md) · [`rust-services/README.md`](rust-services/README.md) | Rust backend migration status (per service); Rust workspace build/test and shared crates |
| [`docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md`](docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md) | AEIV subscription/payment integration contract (donations are not supported: [`docs/billing/DONATIONS.md`](docs/billing/DONATIONS.md)) |
| [`docs/DESKTOP_RELEASE.md`](docs/DESKTOP_RELEASE.md) · [`docs/macos/MACOS_LINUX_APP_PACKAGING.md`](docs/macos/MACOS_LINUX_APP_PACKAGING.md) | Desktop release (Windows/Linux, signing, Microsoft Store); macOS packaging and release decision |
| [`docs/USER_MANUAL.md`](docs/USER_MANUAL.md) · [`docs/FEATURE_INVENTORY.md`](docs/FEATURE_INVENTORY.md) | User manual; feature inventory, FAQ, glossary, screenshot checklist |

## Layout

```
packages/{shared,ui,app}          apps/{web,desktop}
services/{auth-svc,email-worker,task-svc,notification-svc,messaging-svc,integrations-svc,telemetry-svc,ws-gateway,graph-gw,sticky-svc,sticky-relay,billing-svc,region-bridge,doc-converter,shared}
infra/{postgres,kafka,nginx,caddy,redis,nats,livekit,clamav,observability,systemd,host,deploy,policy}
docker-compose.yml (dev) · docker-compose.prod.yml (prod) · docker-compose.rust.d/<service>.yml (Rust-first deploy fragments)
rust-services/                    Rust port of the backend, service by service (legacy Go/Python in services/ stays the reference) — see rust-services/README.md
apps/mobile/                      React Native mobile app — see apps/mobile/README.md
scripts/   (seed.ts, gen-keys.ts, wait-for.sh, smoke-web.mjs, security-authz.ts)
Makefile   (make prod-deploy — production deployment, see `make help`)
```

Source files target 250 lines or fewer, split by single responsibility; a few older files still exceed this and are tracked for cleanup.

**Last verified:** 2026-12-30 against the tree (HEAD 275ae9a5): service directories and ports in `docker-compose.yml`/`.env.example`, Makefile targets named above (all exist, including `demo`, which still calls the removed root `demo` script), `package.json` scripts and engines, `scripts/` files, workflow names at the outer repository root, and doc links. Not run: the quick start, seed data and desktop release commands.
