# Incident report — 2026-11-25: edge stall, desktop refresh `unknown`, migration-lock failure

Status: investigation complete; **nothing deployed**. Changes are uncommitted working-tree edits.
Companion document: [production deployment plan](2026-11-26-rollout-plan.md).

## 1. Summary

| # | Symptom | Root cause | Confidence | Changed in this work |
|---|---|---|---|---|
| 1 | `query:settings:*` FAILED after ~30 s; `/auth/*`, tasks, sticky, ws 503s, 11:56–12:04 UTC | The Caddy **process was CPU/memory-starved by its cgroup caps** (0.5 CPU / 128 MiB in committed compose). A starved Caddy cannot complete its own upstream lookups, so `dynamic a` fails and requests hang until the client's 30 s abort. Not a Docker DNS fault, not a host fault. | High for mechanism (reproduced); the burst that tipped it over was not identified | Nothing in Caddy. Resource-limit proposal in §3 |
| 2 | Desktop `/auth/refresh` 401, auth-svc `code: "unknown"`, `source: body` (×3) | A refresh token the database has never seen. The desktop API origin flipped `app.blissworknetwork.com` → `communication.rnrtechs.com` → `app.blissworknetwork.com` across builds on 2026-11-25, and the on-disk token mirror was **not bound to an origin**, so a token from the other deployment was sent to this one. A second path (undecryptable mirror read back as text) was also fixed. | Medium-high (fits timing and DB facts; no client-side capture) | Origin-bound mirror + token-shape check + rejection diagnostics |
| 3 | auth-svc-1 and billing-svc-1 crashed once at 11:10–11:11 | The boot-time migration advisory lock **never locked anything** in six Python services. | Confirmed (reproduced 15/15) | Lock fix in six `db.py` files + tests |
| 4 | `nav:settings:firstRequest SLOW after 469187ms` | Measurement artifact: a query began ~8 min after the rail click on an idle screen. | Confirmed | navPerf stale-click guard |

There is **no navigation-preferences API**. `query:settings:projects|tasks|directory` are ordinary
queries (keys `projects`, `tasks`, `directory`) that ran while the Settings module was active.

## 2. Edge stall (items 1 and the 30 s failures)

### Evidence
- Caddy errors began ≤ 11:55:49 and ended 12:04:06: `dial tcp: lookup nginx: i/o timeout`,
  `failed getting dynamic upstreams … lookup <svc>: operation was canceled`, then
  `no upstreams available`. Failed requests lasted 18–64 s (the client's abort).
- **Only Caddy** logged DNS-class errors. No other container did, in the same window.
- Host was healthy: sar 96–97 % idle, no iowait/memory pressure, no NIC errors, conntrack 149/262144,
  journald heartbeat (351 beats) with no gap > 15 s, no OOM, dockerd not restarted.
- Caddy's own healthcheck (`wget 127.0.0.1:2019/config/` every 10 s) fell from 6 to 3–4 logged
  calls/min during the window, i.e. even loopback admin calls were slow: the **process** was starved.
- Caddy cgroup counters (cumulative since 11:12): CPU throttled in 5,128 of 14,161 periods (203 s),
  `memory.events max` = 1,560,714, file-cache refaults 84 M, CPU-pressure stall 105 s, memory stall 50 s.
- Limits: committed `docker-compose.prod.yml` gives Caddy **0.5 CPU / 128 MiB**; the live container
  shows 1 CPU / 512 MiB with a 163 MiB peak, so the limits were raised in place after the event
  (inferred from the mismatch; there is no `docker update` record). Caddy's `automaxprocs` therefore ran
  with `GOMAXPROCS=1`.
- The existing uncommitted compose diff already reaches the same conclusion in a comment ("pinned at a
  128M cgroup limit and thrashing in kernel reclaim").

### Sandbox experiments (throwaway network, same Caddy image `caddy-waf:3d28c0ce`, no prod contact)
1. **Resolver stalled** (fake DNS that stops answering; prod's `dynamic a` settings): every probe hung
   for the full 12 s client wait. Caddy does **not** serve the last-known-good upstreams once the 2 s
   `refresh` expires. Recovery was immediate when DNS answered again.
2. Same test with `dial_timeout 1s` added: **identical** (hung 12 s). The option is accepted by v2.11.4 but
   does not bound the lookup, which runs on the request's own context.
3. **CPU starvation with healthy DNS**: front capped at 0.1 CPU, 150 concurrent clients, 25 s. Caddy was
   throttled in 257 of 333 periods and logged the production signature
   (`failed getting dynamic upstreams … lookup svc: operation was canceled`, `no upstreams available`)
   although DNS was never faulty. (Client-visible success stayed high in the sandbox; the point is that
   the error class appears from starvation alone.)

### Conclusion on the question "explicit resolvers and bounded DNS timeouts?"
**Not appropriate.** Docker's embedded resolver (127.0.0.11) is already what Caddy uses; naming it
changes nothing and couples the config to an address. `dial_timeout` does not shorten the hang
(experiment 2). Neither addresses the cause (experiment 3). Raising timeouts is also ruled out.

### What was not determined
What traffic burst starved Caddy at ~11:55. No per-minute container metrics exist (no cAdvisor/Prometheus
in this stack), and Caddy's access log did not record durations. Recommendation: add container-level
metrics so the next occurrence is attributable.

## 3. Proposal for Caddy / compose (NOT applied)

No change to `infra/caddy/Caddyfile.internal`. Proposed compose change for review (supersedes the
"remove all caps" approach for the edge, which is the part the evidence supports):

```yaml
# caddy
deploy:
  resources:
    limits: { cpus: "2.00", memory: 1024M }   # was 0.50 / 128M in HEAD
    reservations: { cpus: "0.50", memory: 256M }
```

- **Validation so far:** the Caddyfile is unchanged and was exercised in the sandbox; the compose snippet
  has not been run through `docker compose config` against the live `.env` (a deploy-plan step).
- **Risks:** (a) the pending working-tree diff removes caps from Postgres, Redis, LiveKit and others.
  Host memory readings in this session varied (14.1 GiB at 12:45, 39.3 GiB later, per `free`); confirm the
  VM size before treating "the VM is the boundary" as true. (b) A 2-CPU Caddy raises Go's `GOMAXPROCS`
  and GC concurrency; watch memory. (c) Coraza loads one CRS copy per `coraza_waf` block, so memory scales
  with the number of blocks.
- **Rollback:** `docker compose up -d caddy` with the previous compose file, or
  `docker update --cpus 1 --memory 512m task-board-prod-caddy-1` (the in-place values currently live).

## 4. Desktop refresh `unknown`

### Facts
- auth-svc rejections 11:00–12:15: `unknown`/body ×3 (11:39, 12:06, 12:13), `reused`/cookie ×2 (11:55, 12:14).
- `unknown` means the token hash is **absent** from `refresh_tokens`. The table is small and intact
  (165 rows since 2026-10-27, 7 users, 38 families); the prune job only deletes rows 24 h past expiry, so
  pruning cannot explain it. A spent token would read `reused`.
- `PROD_ORIGIN` in the desktop build: `app.blissworknetwork.com` (4235c3d6, 11-12) →
  `communication.rnrtechs.com` (ac10fa2f, 11-25 04:27) → `app.blissworknetwork.com` (14801cce, 11-25 10:12).
  Those are different deployments with different databases.
- `session.bin` (the encrypted mirror) survives upgrades and stored the bare token with no origin.
- `readMirror` also returned the file's raw bytes as a "token" if decryption threw (safeStorage locked or
  profile changed), which also yields `unknown`.
- The `reused`/cookie rejections are the web client (Edge) and are the existing, correct reuse detection.

### Changes (`apps/desktop`, `packages/app`)
- `shared/refresh-cookie.ts`: `encodeMirror` / `decodeMirror` (versioned envelope with origin),
  `looksLikeRefreshToken` (shape check, not a length match).
- `main/session-token.ts`: mirror is written as an envelope and read only for the current origin; a mirror for
  another origin, garbage, or an unknown version reads as "no mirror", so the origin-scoped cookie jar is
  used. Legacy bare tokens are still honoured. Terminal handling of `unknown` is **unchanged** (errors are
  not suppressed).
- `lib/refresh.ts`: on any rejection, log `[auth] refresh rejected status= code= source=body|cookie ms= terminal=`
  (never the token). This is what will confirm or refute the origin theory on the next occurrence.

### Not proven
No client-side capture exists, so the origin-change explanation is an inference from timing plus DB facts.
Users already holding a foreign legacy token will still get one `unknown` and must sign in once.

## 5. Migration 0035 concurrent execution

### Evidence
- auth-svc-1 and -2 both logged `running_migration 0035` at 11:10:52.880 (same millisecond). auth-svc-1 died with
  `UniqueViolationError … pg_type_typname_nsp_index` (classic `CREATE TABLE IF NOT EXISTS` race) and
  restarted; billing-svc-1 died at 11:11:01 with `DuplicateColumnError support_donations.payment_provider`.
- Cause: `engine.begin()` under SQLAlchemy's asyncpg adapter does not open the real transaction until the
  first statement goes through the adapter. The lock was taken on the raw driver connection first, so it ran
  in asyncpg's implicit transaction and was released at the end of its own statement. The intended
  serialisation never existed in auth, task, telemetry, integrations, sticky and billing. email-worker
  (explicit `conn.transaction()`) and the Rust runner (`begin()` then lock) are correct.

### Reproduction (disposable Postgres 17, real service images, no prod DB)
- Pre-fix pattern: 0 advisory locks visible, **15/15** concurrent rounds failed with the production error.
- Fixed pattern: lock visible in `pg_locks`, 0 errors.
- Each of task, billing, telemetry, integrations, sticky: 3 concurrent `run_migrations()` on an empty DB →
  original `UniqueViolationError`, patched 0 errors with the full ledger written.

### Fix
In each `app/db.py`, the lock is now `await conn.execute(text("SELECT pg_advisory_xact_lock(...)"), {"k": KEY})`
through SQLAlchemy, so the transaction exists and the lock lives until commit; the raw `apg` statements run
inside it. Behaviour change to be aware of: a boot with unapplied migrations now runs them in **one**
transaction (as the original docstring intended), so a failing migration rolls the whole boot back instead of
leaving earlier files applied. No shipped migration contains top-level transaction control or
`CONCURRENTLY`; the full auth-svc suite (38 files) applied under the new runner in the test below.

## 6. Test results

| Area | Command / method | Result |
|---|---|---|
| Desktop mirror/cookie helpers | `vitest run src/shared/refresh-cookie.test.ts` (apps/desktop) | **19 / 19 pass** |
| navPerf | `vitest run` (packages/app, scratch install, threads pool) | **7 / 7 pass**; new test fails without the fix |
| refresh, outcome, queryPerf, retryPolicy | same | **54 / 54 pass** before the new tests; `refresh.outcome.test.ts` **16 / 16** with 3 new; the 2 log-asserting tests **fail on the original `refresh.ts`** |
| Auth-svc migration lock | `pytest tests/integration/test_migration_lock.py` in the service image, disposable Postgres | original code **4 failed**; patched **4 passed** |
| Other five services | scripted concurrent boot (not added to their test suites) | original fails, patched 0 errors, ledger complete |
| Type check | `tsc --noEmit` packages/app (scratch) | 1 error, in `InviteImportDialog.test.tsx` (not touched by this work) |
| Caddy | sandbox experiments in §2 | as described |

### Not verified
- Full `packages/app` suite: did not finish in 450 s; not claimed. Lint not run.
- The Electron packaged app, session restore across a real restart, safeStorage behaviour per OS: not run
  (no desktop client available; `session-token.ts` itself needs Electron and has no unit test beyond the
  extracted helpers).
- The five non-auth Python services have no committed regression test for the lock; only the scripted check.
- Rust services and the web bundle were not built. Nothing was deployed.
- Backend suites other than the new migration tests were not run.
- JS tests ran in a scratch copy under `~/.cache` (removed) with `--ignore-scripts`; secrets were excluded.

## 7. Files changed

- `apps/desktop/src/main/session-token.ts`, `apps/desktop/src/shared/refresh-cookie.ts`, `…/refresh-cookie.test.ts`
- `packages/app/src/lib/refresh.ts`, `navPerf.ts`, `navPerf.test.ts`, `refresh.outcome.test.ts`
- `services/{auth,task,telemetry,integrations,sticky,billing}-svc/app/db.py`
- `services/auth-svc/tests/integration/test_migration_lock.py` (new)
- This report and the rollout plan. Other modified files in the working tree belong to other work.

## 8. Remaining issues
1. Identify the burst that starved Caddy (needs container metrics).
2. Confirm the origin theory with the new `[auth] refresh rejected …` log after a rollout.
3. Add the lock regression test to the other five services.
4. Review the pending compose diff for the host-size assumption (§3).
5. Out of scope, observed: `AUDIT_ARCHIVE_DATABASE_URL` unset warning in auth-svc.
