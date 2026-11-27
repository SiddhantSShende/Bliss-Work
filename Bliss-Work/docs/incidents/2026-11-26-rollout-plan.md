# Production rollout plan — edge, migration lock, desktop/web auth diagnostics

**Not executed.** Requires explicit owner authorisation per step. Do not run any of this from the
prod host's shared checkout without the disk/CPU guardrails in `docs/DEPLOY.md`. Does not touch HAProxy
or OPNsense. Companion to the [incident report](2026-11-25-edge-stall-auth-refresh-migration-lock.md).

## 0. Preconditions
- [ ] The working tree is reviewed and committed on a branch separate from unrelated edits (compose,
      Prometheus rules, PasswordField/Workspace changes are other work).
- [ ] CI green on the new tests; run the new auth-svc migration test against a CI Postgres.
- [ ] Fresh `pg_dump` of `authdb`, `taskdb`, `billingdb`, `telemetrydb`, `integrationsdb`, `stickydb`
      (see `docs/BACKUPS.md`). No migration in this change alters schema, but the boot path does.
- [ ] Disk: > 20 % free on the VM; builds done off-host or `nice`/`ionice`d, never during peak.
- [ ] Confirm VM RAM (readings differed during the investigation) before any resource-limit change.

## 1. Order and rationale

| Step | Change | Why this order | Blast radius |
|---|---|---|---|
| 1 | Migration-lock fix, **one service at a time**: billing → sticky → telemetry → integrations → task → auth | Lowest-risk first; each service's boot is independent | Per service, rolling (2 replicas) |
| 2 | Edge resource limits (Caddy), if approved | Independent of 1; do outside peak | Brief Caddy restart if recreated |
| 3 | Web bundle (`refresh.ts` log, `navPerf`) | Frontend only, no API change | Static assets |
| 4 | Desktop installer (origin-bound mirror) | Needs a signed build; slowest to roll back | Per user, on update |

## 2. Step 1 — migration-lock fix
**Change:** `services/*/app/db.py` (six services), no SQL, no schema.
1. Build the image for one service; tag as in `make prod-deploy`.
2. Recreate **replica 1 only**; wait for `auth_svc_ready`-style readiness and `healthy`.
3. Expect log `migrations_complete … applied=0` (ledger already complete → a single SELECT; no DDL runs).
4. Recreate replica 2. Repeat for the next service.

**Verify:** `docker logs` shows `migrations_complete` with `applied=0`; no `Application startup failed`;
`/readyz` 200; `select count(*) from pg_locks where locktype='advisory'` is 0 at steady state.

**Behaviour change to communicate:** future boots with unapplied migrations run in one transaction and
roll back wholly on failure.

**Rollback:** redeploy the previous image tag for that service. The ledger is untouched, so no data step.

**Do not** run both replicas of a service from a fresh DB in the same instant as the *first* test of this
fix; the fix is what makes that safe, but stagger anyway for the first rollout.

## 3. Step 2 — Caddy resource limits (only if approved)
**Proposed:** Caddy `cpus 2.00`, `memory 1024M`, reservations `0.50 / 256M` (not "no caps").
Caddyfile unchanged.
1. `docker compose -f docker-compose.prod.yml config` with the real `.env`; diff against live.
2. Apply in a low-traffic window: `docker compose … up -d --no-deps caddy`. Certificates persist in the
   `caddy_data` volume (do not remove it).
3. **Verify:** Caddy `healthy`; HTTPS on 443 and the private `:8088` listener both answer; a request
   per backend route returns non-5xx; `cpu.stat nr_throttled` and `memory.events max` stop growing;
   `memory.peak` well under the limit.

**Rollback:** `docker update --cpus 1 --memory 512m task-board-prod-caddy-1` (instant, no restart) or
recreate from the previous compose file.

## 4. Step 3 — web bundle
Frontend build and static publish via the existing web deploy path. `refresh.ts` adds a console warning
line; `navPerf` changes timing attribution only. No API contract change.
**Verify:** sign in, force a refresh (clear access token), confirm no new console errors; with a revoked
session the console shows `[auth] refresh rejected status=401 code=… source=cookie` and no token.
**Rollback:** republish the previous bundle.

## 5. Step 4 — desktop installer
**Change:** token mirror becomes `{v:1, origin, token}`, bound to the API origin.
- **Upgrade path:** legacy bare-token mirrors are still read. A mirror from another origin is ignored.
- **Downgrade hazard:** a user who has run the new build and then installs an *older* build will have a JSON
  mirror that the old code reads as the token → `unknown` → forced sign-in. If rollback is needed, tell
  users to sign in again; it is not data loss.
- Roll out as the normal staged update (`docs/DESKTOP_RELEASE.md`); watch auth-svc `refresh_rejected`
  by `code` and `source` for 24 h. A drop in `unknown/body` supports the origin theory; no drop means the
  cause lies elsewhere and the new client log line identifies it.

## 6. Monitoring during and after
- auth-svc: `refresh_rejected` by `code`/`source`; `Application startup failed` count (target 0).
- Caddy: `no upstreams available`, `failed getting dynamic upstreams` (target 0); cgroup
  `nr_throttled` and `memory.events max` for caddy and nginx.
- Alert idea (not implemented): container CPU-throttle and memory-high ratio on the edge.

## 7. Go / no-go
Stop and roll back the current step on: any service failing readiness after step 1; any Caddy 5xx
burst after step 2; a rise in `refresh_rejected` terminal codes after step 4.

## 8. Explicitly out of scope
HAProxy, OPNsense, DNS/resolver configuration, any production data change, the Rust port, the pending
compose edits that remove other services' limits.
