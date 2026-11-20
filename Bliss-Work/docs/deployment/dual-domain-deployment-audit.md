# Dual-domain deployment audit

**Audience:** the BlissWork operator deciding how `app.blissworknetwork.com` and `communication.rnrtechs.com` are kept on one release.
**Purpose:** record what was verified about both domains, what could not be verified, and the decisions needed before a dual-domain release pipeline can be built.
**Last verified:** 2026-11-20, from the production VPS (`vps-5ac6bf98`). Read-only: no production configuration, container, DNS or secret was changed.
**Retire when:** section 9 is complete; fold the surviving facts into `DEPLOY.md` and `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` (per `DOCUMENTATION_STANDARDS.md` rule 2).

## 1. Headline finding

The two domains are **not** aliases and, from the evidence available, **not served by the same host**.

| | `communication.rnrtechs.com` | `app.blissworknetwork.com` |
|---|---|---|
| DNS | A `51.68.220.117`, AAAA `2001:41d0:801:2000::e41` | CNAME `rnrtechs.com` → A `183.82.156.92` (no AAAA) |
| Server | **This VPS** (OVH, `ens3` = 51.68.220.117) | A different machine or network edge. Not this VPS |
| Reachable from this VPS | Yes. HTTPS 200 | TCP 80 and 443 open. Port 80 returns `301 → https`. The TLS handshake is reset on 443 (`unexpected eof`, no certificate). Port 22 is closed or filtered |
| TLS cert | Let's Encrypt `CN=YE1`, valid 2026-11-06 → 2027-02-04 | Not observable from here |
| Serves the SPA | Yes (`/`, `/tasks` and `/index.html` all 200) | Not verifiable |
| Release | Compose stack on image tag `627ab5b2` | Unknown |

Evidence that this VPS does **not** serve `app.blissworknetwork.com`:

- Forcing the name at this VPS (`--resolve app.blissworknetwork.com:443:51.68.220.117`) fails with a TLS internal error. Caddy holds certificates only for `communication.rnrtechs.com` and `blisswork.rnrtechs.com` (`/data/caddy/certificates`).
- The Caddy log for the last 24 h contains no request with `Host: app.blissworknetwork.com`.
- `.env.prod` sets `DOMAIN=app.blissworknetwork.com`, so the Caddy `{$DOMAIN}` site block is configured for it. But the DNS record does not point here, so Caddy can never complete ACME HTTP-01 for that name. The block is dead config.

`183.82.156.92` also appears as the egress address of a desktop client (`@taskboard/desktop/0.3.29`) in this VPS's Caddy log, and it is the only source allowed to reach Postgres 5432 (`infra/host/db-allowlist.sh`). It is therefore a company or office network edge, consistent with the HAProxy/OPNsense setup you described.

**Consequence:** `app.blissworknetwork.com` is served from a machine this session has no route, credentials or SSH configuration for. Its release, images, database and environment cannot be audited from here.

## 2. Repository and deploy architecture (verified)

Monorepo `AE-4pvt/BlissWork`, deploy branch `Prod-Sid`. Two sub-projects: `Bliss-Work/` (the platform) and `Bliss-Website/` (marketing site at `blisswork.rnrtechs.com`).

**Frontend:** `apps/web` (Vite + React), plus `apps/desktop` (Electron) and `apps/mobile`. Shared code is in `packages/app` and `packages/shared`.

**Backend:** `auth-svc`, `task-svc`, `messaging-svc`, `notification-svc`, `integrations-svc`, `sticky-svc`, `telemetry-svc` and `billing-svc`, plus `ws-gateway`, `graph-gw`, `sticky-relay`, `email-worker` and `doc-converter`. They are written in Go, Python and Node. There is no Rust in the repo (no `Cargo.toml` and no `.rs` files outside `node_modules`).

**Edge:** Caddy with the Coraza WAF (`infra/caddy/Caddyfile.waf` is the mounted file) → nginx for static files → services. LiveKit and coturn run host-networked. Observability: Prometheus, Grafana, Loki, Tempo, Alertmanager and cAdvisor.

**Two deploy systems already exist:**

| System | Trigger | Builds | Deploys to |
|---|---|---|---|
| `.github/workflows/deploy-prod.yml` | CI success on `Prod-Sid` (`workflow_run`) or manual dispatch | **On the VPS**: SSH, then `make prod-deploy` fast-forwards git and builds images and the web bundle there | `VPS_HOST` (one host) |
| `Bliss-Work/Jenkinsfile` | Manual, with a `DEPLOY_TO_PROD` parameter | On a LAN build VM, pushed to a **private** registry at `192.168.30.118:5000` | `PROD_HOST=communication.rnrtechs.com` via SSH, then `make prod-deploy IMAGE_TAG=… REGISTRY=…` (registry mode) |

Both end in the same `make prod-deploy` machinery (guard, flock lock, health gate, browser smoke test, rollback to `.deploy/last-good`). There is **no deploy target for `app.blissworknetwork.com`** in any workflow, Makefile target or script.

**Migrations:** each service applies its own migrations at startup (task-svc in one transaction). Nothing runs migrations from CI. The repo records that migrations are verified on a scratch Postgres by hand.

## 3. Current deployment state (this VPS)

- Running images: `task-board/<service>:627ab5b2`, tag-pinned. `.deploy/last-good` = `627ab5b2`.
- Repo `HEAD` is `e210067e` ("ui changes"), one commit ahead. The working tree is clean. **The latest commit is not deployed.**
- Registry mode is not in use on this host. Images are local-only tags.
- Stale containers from other stacks are also running (`task-board-*` dev stack, `phase51-bench-pg`, `bw-msg-test-pg`, `admin-report-auth`). The dev `task-board-sticky-relay-1` is crash-looping. Those are out of scope here.

## 4. The frontend bundle baked in its domain (fixed in the repo, not yet deployed)

Before this work, `apps/web/Dockerfile` derived seven `VITE_*` service URLs from `ARG WEB_DOMAIN` at build time, so a bundle built for one domain could not serve another.

- The bundle deployed on this VPS (built by the on-host `web-builder`) contains `https://communication.rnrtechs.com` (9 references) and none for `app.blissworknetwork.com`.
- `.env.prod` on this VPS sets every `VITE_*` to `https://app.blissworknetwork.com/...`, so **the next on-host build from the current `.env.prod` would flip this host's bundle to call the other domain cross-origin.** The `.env.prod` values need to become origin-relative (section 8) before the next deploy.

The fix is in the repo: a `VITE_*` value starting with `/` is resolved against the page origin at startup (`apps/web/src/resolveBase.ts`), and the Dockerfile defaults are now relative. One image, one digest, now serves any domain whose edge routes `/api/*`, `/ws` and `/graphql` to the stack.

## 5. Configuration differences found

| Item | Value | Note |
|---|---|---|
| `.env` `DOMAIN` | `communication.rnrtechs.com` | Overridden by `.env.prod` |
| `.env.prod` `DOMAIN`, `WEB_ORIGIN`, `PUBLIC_BASE_URL` | `app.blissworknetwork.com` | **Disagrees with the deployed web bundle** and the live origin. The browser-facing origin here is `communication.rnrtechs.com`. See risk R2 |
| Cookies | `COOKIE_SECURE=true`, `SAMESITE=lax` | A single-site setting. Cross-domain use needs a deliberate review |
| LiveKit webhook URL | `https://app.blissworknetwork.com/api/messaging/livekit/webhook` (`infra/livekit/livekit.yaml`) | Points at the domain that is **not** served from this VPS. Per project memory, prod LiveKit webhooks are ON, so this needs checking |
| Desktop and mobile clients | `PROD_ORIGIN=communication.rnrtechs.com` hard-coded | The Caddy comment says shipped clients depend on it. It must stay live |
| Postgres, Redis, Kafka, LiveKit | All in this VPS's compose project | Unknown for the app domain's host |

Not determinable without access to the other host: its Docker images and digests, `.env` files, database (shared with this VPS or separate), Redis, auth provider, and deploy directory.

## 6. Risks

- **R1. No second target exists.** There is no mechanism that deploys any release to `app.blissworknetwork.com`. If a stack runs there, it is maintained by hand or by something outside this repo.
- **R2. Origin mismatch.** `.env.prod` declares `app.blissworknetwork.com` as the web origin and cookie and CORS origin, while the bundle served to browsers calls `communication.rnrtechs.com`. Cross-origin API calls from the app domain to this VPS would be blocked by CORS unless the app domain has its own backend. Not tested.
- **R3. Caddy cannot resolve DNS.** Inside `task-board-prod-caddy-1`, `acme-v02.api.letsencrypt.org` does not resolve (`/etc/resolv.conf` points at the host stub `127.0.0.53`). Caddy logs ACME/ARI failures. The current certificate expires **2027-02-04**; renewal normally starts about 30 days earlier. If DNS in the container stays broken, `communication.rnrtechs.com` loses TLS in early 2027. Not fixed here: it is production infrastructure.
- **R4. Web image is domain-specific**, so release identity cannot be "one image for both domains" (section 4).
- **R5. Registry is private.** `192.168.30.118:5000` is a LAN address and is unreachable from this VPS. The registry is not a distribution point for a second host unless that host is on the same LAN.
- **R6. Two deploy pipelines** (GitHub SSH build-on-host and Jenkins registry). Adding a second target to both would double the divergence.
- **R7. A credential-like string is committed in `INFRASTRUCTURE.md`** (line 11, in the middle of a sentence). It was not copied here. Treat it as exposed, rotate whatever it belongs to, and remove it from the file.
- **R9. The Docker daemon on this VPS cannot resolve DNS right now.** `sudo docker pull hello-world` fails with `lookup registry-1.docker.io on 127.0.0.53:53: write udp ...: permission denied`. `127.0.0.53` is the systemd-resolved stub, and the daemon (snap Docker) is denied UDP to it. Pulls and builds that need the network fail here until the daemon is given a reachable resolver. This is a pre-existing host problem and is not caused by this work, but it means `make prod-deploy` (and therefore `release-build`) may fail at its build step on this host. That step runs before any production service is touched. I did not change the daemon configuration.
- **R8. TLS over IPv6 from the VPS to itself fails** (`curl` without `-4` returns a TLS connect error; with `-4` it returns 200). The cause was not investigated.

## 7. Decisions (answered 2026-11-20)

1. `app.blissworknetwork.com` is HAProxy in front of a VM at `192.168.30.200`. (`docs/DEPLOY.md` also names `192.168.30.200` as the Windows desktop-build runner `blisswork-release`; whether the app stack runs on that same VM was not verified.)
2. That host is not reachable from this VPS (private LAN). Its deployment is therefore `manual` in `infra/deploy/targets.conf` until a reachable path (ssh or a pull) is provided.
3. One image must serve both domains.
4. The host that builds the release is the full app host for its domain; the other domain is a follower that gets the same images.
5. Build and deployment stay Makefile-based.

## 8. Target architecture (implemented in the repo, rehearsed, not yet run against production)

```
git commit on Prod-Sid
   └─ make prod-fetch release-build        build every image once, write manifest (image IDs)
        └─ make release-sync               for each target in infra/deploy/targets.conf, in order:
             ├─ local / ssh target         images placed on the host, then `make prod-deploy PRELOADED=1`
             ├─ manual target              bundle exported; operator runs the printed commands; the next run verifies it
             └─ verify over HTTPS          /healthz, TLS, /api/system/version, 7 backend /healthz versions, JWKS, /ws
        └─ .deploy/releases/<tag>/status.json   synchronized | partial | failed
```

See `dual-domain-cicd.md`, `dual-domain-operations.md`, `dual-domain-rollback.md` and `dual-domain-verification.md`.

Manual steps that remain: section 9.

## 9. Remaining actions (not done by this work)

1. Set the `VITE_*` lines in this VPS's `.env.prod` to origin-relative values (`/api/auth`, `/ws`, ...). It is a production env file and was not edited.
2. Set `WEB_ORIGIN` / `PUBLIC_BASE_URL` in each host's `.env.prod` to **that host's own** domain. auth-svc's CSRF guard accepts exactly one origin, so the domain a user browses must be the configured one.
3. Fix the Docker daemon resolver on this VPS (R9) and the Caddy container resolver (R3).
4. Provide a path to `192.168.30.200` (or run the manual commands there), then change its row in `infra/deploy/targets.conf` from `manual` to `ssh`.
5. Remove and rotate the credential-like string in `INFRASTRUCTURE.md` (R7).
6. Set the repository variable `RELEASE_MODE=sync` once items 1 to 4 are done.
