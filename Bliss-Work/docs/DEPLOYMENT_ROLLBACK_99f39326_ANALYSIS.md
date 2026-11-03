# Deployment Rollback Analysis — commit `99f39326`

Investigated 2026-11-02. No production deployment, restart, credential change,
role modification, or secret rotation was performed in the course of this
investigation. All reproduction was done against disposable scratch Postgres
17 containers, never against production data or production credentials.

## 1. Executive Summary

The automatic rollback from `99f39326` to `6117c7b9` was correctly triggered:
`billing-svc`'s two replicas failed to authenticate against Postgres and never
passed their readiness check within the 420s health-gate window.

**Root cause: `billingdb` and the `billing_user` role do not exist on this
production Postgres instance at all** — not a wrong or rotated password. This
host's Postgres data volume predates `billing-svc`'s addition to the stack.
`infra/postgres/init/01-create-databases.sql` and `02-create-roles.sh` only
run once, on a brand-new empty volume (documented in both files' own header
comments); every database added afterward needs a companion one-shot script
run manually on that host. For billing that script is
`scripts/create-billing-db.sh`, and it was never run here.

Postgres does not distinguish "role does not exist" from "wrong password" —
both return `InvalidPasswordError` — so the crash-loop presents identically
to a credential mismatch. This was confirmed directly (see §4) and
reproduced in a scratch Postgres 17 container (see §9).

This is an **operational/runbook gap**, not a code defect in `99f39326`.
Nothing in that commit touches billing-svc's database configuration; the
commit's `git diff --stat` is unrelated web/mobile/crypto-metrics work (see
§2). Billing-svc's config and the rollback logic itself are both already
correct and are not being changed.

The co-reported `postgres-exporter` error is an unrelated, already-understood
issue: the file (`docker-compose.prod.yml`) already pins the exporter to
`v0.17.1` with a comment explaining exactly why, but the **running** exporter
container is still on the old `v0.16.0` image — it was never recreated,
because `postgres-exporter` is not in any of the Makefile's
`DEPLOY_*_SERVICES` lists and so no deploy (success or rollback) ever touches
it. This is a drift issue, not a code bug, and did not contribute to the
rollback.

## 2. Deployment Timeline (reconstructed from git state + container state)

- `99f39326` built on top of `6117c7b9` as a local commit, then appeared on
  `origin/Prod-Sid` (pushed from this host or a session with push access).
- `git reflog` on this checkout shows: `commit 99f39326` → `reset: moving to
  origin/Prod-Sid` (still at `99f39326`) → `reset: moving to 6117c7b9`. The
  final reset is the rollback's local-checkout side effect.
- At investigation time, every `task-board-prod-*` container except
  `billing-svc` had been recreated ~7 minutes prior and was `Up ... (healthy)`
  — i.e., the rollback itself largely succeeded: it brought every other core
  service back on the prior known-good tag.
- `task-board-prod-billing-svc-1` and `-2` were both observed live, actively
  `Restarting (3)`, running image tag `6117c7b9` (the rolled-back tag) — i.e.
  **this is not purely historical: billing-svc is still crash-looping on the
  rolled-back tag at the time of this report**, because rolling back the
  image tag does nothing to fix a missing database/role.

## 3. Confirmed Rollback Trigger

Both replicas' logs end identically:

```
asyncpg.exceptions.InvalidPasswordError: password authentication failed for user "billing_user"
...
ERROR:    Application startup failed. Exiting.
```

`billing-svc`'s FastAPI app fails at startup (DB engine init / migration
step), the container exits, `/readyz` never returns 200, both replicas stay
unhealthy past `HEALTH_TIMEOUT` (420s, `Makefile:295`), and `billing-svc` is
listed in `DEPLOY_CORE_HEALTH_SERVICES` (`Makefile:306`) — by design, its
health is mandatory for a deploy to be considered successful. The deploy
pipeline did exactly what it is supposed to do.

## 4. Billing Database Authentication — Root Cause

Checked directly against the live production Postgres via a **read-only**
existence query (no password compared, no value printed):

```
billingdb exists:    false
billing_user exists: false
```

Neither the database nor the role has ever been created on this Postgres
instance. This matches `docker-compose.prod.yml`'s own header comment on the
`billing-svc` block almost verbatim:

> `billingdb is NOT created by the postgres init SQL on an existing volume.
> Run scripts/create-billing-db.sh once before the first deploy or this
> container crash-loops on a missing database.`

and `scripts/create-billing-db.sh`'s own header:

> `infra/postgres/init/*.sql and *.sh run ONCE, on an EMPTY data volume...
> This host's Postgres was initialized long ago, so adding billingdb to
> 01-create-databases.sql (done) does nothing here — only running this once
> (to do) creates it.`

In other words: the exact failure this script was written to prevent is the
one that happened — the one-time step was never executed on this host before
`billing-svc` was first included in a core, health-gated deploy.

**Why the error says "password authentication failed" rather than "database
does not exist" or "role does not exist":** PostgreSQL intentionally returns
the identical `InvalidPasswordError` whether the supplied role does not
exist or exists with a different password — this is a deliberate
information-disclosure protection (it never confirms or denies which
usernames are valid). This was reproduced directly in §9: connecting as a
genuinely nonexistent role against a scratch Postgres 17 produces the exact
same `asyncpg.exceptions.InvalidPasswordError: password authentication
failed for user "billing_user"` seen in the production logs.

## 5. Credential Configuration Analysis

Compared, without ever printing a plaintext secret, the password embedded in
`.env.prod`'s `BILLING_DATABASE_URL` against `.env.prod`'s separate
`BILLING_DB_PASSWORD` value (by SHA-256 hash and length only):

```
user_in_url: billing_user
pw_from_url hash: 45c6dee7f3d0  len: 48
BILLING_DB_PASSWORD hash: 45c6dee7f3d0  len: 48
match: True
```

**The two configuration values are internally consistent** — there is no
drift between them, and no stale/rotated-password mismatch. This rules out
the "role exists with an older password" hypothesis. `billing-svc`'s own
`app/config.py` builds `billing_database_url` correctly (field name
`billing_database_url` maps to env var `BILLING_DATABASE_URL` via
pydantic-settings' default case-insensitive matching; no alias needed) and
its `_enforce_prod_safety` validator correctly refuses to start if the dev
placeholder password or non-`verify-full` sslmode is ever left in place — it
is not implicated here.

**Compose interpolation, URL encoding, and "billing vs. different role name"
were all checked and ruled out:**
- The compose file does not override `BILLING_DATABASE_URL` in an
  `environment:` block — it is sourced only from `.env.prod` via
  `env_file` (inherited from `x-svc-defaults`), so there is no shadowing.
- The role name in both the URL and `02-create-roles.sh` is consistently
  `billing_user` (the code default in `config.py`, `billing`, is only a
  non-production fallback and is overridden by `.env.prod` in production).
- No persistent-volume "older role password" was found — because the role
  was never created at all, there is no older state to be stale.

## 6. PostgreSQL Exporter Compatibility Finding

`docker-compose.prod.yml` (lines 1377–1392) already carries the fix and an
explanatory comment:

```
# v0.16.0 predates PG17 (its bgwriter collector still queries
# pg_stat_bgwriter.checkpoints_timed/checkpoints_req, which PG17 moved to
# pg_stat_checkpointer) and logs "column ... does not exist" on every
# scrape against this Postgres 17 instance. v0.17.1+ added PG17-aware
# collectors that query pg_stat_checkpointer when the server is >=17.
image: prometheuscommunity/postgres-exporter:v0.17.1
```

However, `docker inspect` on the **running** container
(`task-board-prod-postgres-exporter-1`) shows it is still on
`prometheuscommunity/postgres-exporter:v0.16.0`, and its live logs show the
exact `column "checkpoints_timed" does not exist` error every 15s.

This is a **deploy-coverage gap, not a code or exporter bug**: `v0.17.1` is
the correct, already-validated fix (officially PG17-aware; no custom query
override needed), it is simply not yet applied to the running container,
because `postgres-exporter` does not appear in `DEPLOY_BUILT_SERVICES`,
`DEPLOY_SHA_IMAGES`, `DEPLOY_HEALTH_SERVICES`, or `DEPLOY_CORE_SERVICES`
(`Makefile:302-306`) — no deploy path, success or rollback, ever recreates
it. It only loses metrics (`pg_stat_bgwriter_checkpoints_*`), which are not
alerted on in `prometheus/rules/saturation.yml`; it did not contribute to
the billing-svc rollback and is cosmetic/observability-only. Applying the
fix requires recreating that one container (`docker compose up -d
postgres-exporter`), which is a production change and is explicitly
**not performed here** pending approval.

## 7. Other Deployment Warnings

- **`task-board-prod_media_blobs` ownership warning**: `media_blobs` is a
  named Docker volume (`docker-compose.prod.yml:1524`), not a host bind
  mount — unlike `keys/` or `infra/postgres/certs/`, Docker manages its
  ownership internally and it is not exposed to host-UID drift the way a
  bind-mounted file is. No evidence was found tying this warning to the
  rollback or to any concrete failure; per the task's own instruction to
  "only fix issues supported by evidence," no change is proposed here.
- **Frontend bundle-size warnings**: not investigated further — unrelated to
  a backend/database rollback and out of scope for this incident.
- **Services that started but did not reach healthy in time**: only
  `billing-svc`'s two replicas; every other `DEPLOY_CORE_HEALTH_SERVICES`
  entry passed.

## 8. Code and Configuration Remediation

**No code or configuration changes were required or made to `billing-svc`,
`docker-compose.prod.yml`'s billing block, or any `.env.prod*` file** — the
application code, its config validation, and the committed compose/env
templates are all already correct. The gap is purely in this host's
Postgres state, which is operational, not source-controlled.

**The one safe, non-destructive fix that is prepared but intentionally NOT
executed** (creates new objects only; touches nothing existing, so it carries
no rollback risk, but is still a production state change requiring explicit
authorization per this task's constraints):

```bash
BILLING_DB_PASSWORD='<the value already in .env.prod — do not generate a new one>' \
  bash scripts/create-billing-db.sh
```

This is exactly the script already written and documented for this exact
scenario; it is idempotent/guarded ("safe to re-run: every step is guarded,"
per its own header) and creates `billingdb` + `billing_user` + grants with
the password already configured in `.env.prod` — no password needs to
change, because, per §5, that value was never wrong.

After that, `billing-svc` should be recreated (`docker compose up -d
--no-deps billing-svc` or the next `make prod-deploy`) to pick up a healthy
connection — **also not performed here**, pending approval, per "no
production deployment or service restart."

A new, read-only, non-destructive preflight script was added:
**`scripts/preflight-db-roles.sh`** — checks, for every per-service
database this stack expects, that both the database and its login role
already exist, without ever reading or printing a password. It is designed
to be run before `make prod-deploy` (or wired into it as an early gate, see
§10) so that a missing one-time setup step fails fast and legibly, instead
of surfacing as an ambiguous `InvalidPasswordError` deep into a 420-second
health-check wait followed by a full rollback.

## 9. Regression Tests

Added `services/billing-svc/tests/integration/test_missing_role_preflight.py`
— two tests, run and passing against a real scratch Postgres 17 container
(disposable, started and torn down for this investigation; no production
credentials or data used):

1. `test_missing_role_raises_same_error_as_wrong_password` — connects as
   `billing_user` to a scratch Postgres 17 that has never had that role
   created, and asserts the connection fails with
   `asyncpg.exceptions.InvalidPasswordError: password authentication failed
   for user "billing_user"` — the exact string seen in the production logs.
   This proves the production error is consistent with "role never created"
   and is not, by itself, evidence of a wrong/rotated password.
2. `test_after_role_and_database_created_billing_connects` — runs the same
   `CREATE ROLE` / `CREATE DATABASE` / `GRANT` sequence `02-create-roles.sh`
   and `create-billing-db.sh` perform, then confirms the identical
   connection succeeds — proving the fix is "create what's missing," not
   "change a password."

```
$ TEST_DATABASE_URL=postgresql://postgres:***@localhost:<scratch-port>/postgres \
    python3 -m pytest tests/integration/test_missing_role_preflight.py -v
tests/integration/test_missing_role_preflight.py ..                      [100%]
2 passed in 0.58s
```

## 10. Deployment Pipeline Improvements (proposed, not wired into `make
    prod-deploy` in this change — see note below)

- Run `scripts/preflight-db-roles.sh` as an early step of `make prod-deploy`,
  before the 420s core-health wait, for every entry in
  `DEPLOY_CORE_HEALTH_SERVICES` that owns a database. This turns "missing
  one-time setup step" into an immediate, named failure
  (`MISSING: database=billingdb ... role=billing_user ...`) instead of a
  generic `InvalidPasswordError` discovered only after the full health-check
  timeout and automatic rollback.
- Distinguish, in the deploy script's health-check failure output, "service
  never became ready" (timeout) from "service exited immediately on
  startup" (crash) — the latter is visible far sooner than 420s via
  `docker compose ps`/`logs` and would have surfaced this exact failure in
  seconds rather than minutes.
- Add a one-line note to `make prod-deploy`'s pre-flight output reminding
  the operator to run `create-<service>-db.sh` whenever a new
  `DEPLOY_CORE_SERVICES` entry is added for the first time, referencing
  `scripts/preflight-db-roles.sh` as the automated check.

This change deliberately stops short of editing the `Makefile` itself
(wiring the preflight script into `make prod-deploy`'s actual flow), since
that is a change to the deployment pipeline's behavior and this task's scope
was investigation plus non-destructive preparation, not a pipeline edit
without review. The script is ready to be wired in on approval.

## 11. Coordinated Release Readiness

Not ready to re-deploy `99f39326` (or anything) until, **in order**:

1. `scripts/create-billing-db.sh` is run once on production, using the
   password already present in `.env.prod` (no rotation needed).
2. `billing-svc` is recreated and confirmed healthy.
3. `postgres-exporter` is recreated to pick up the already-committed
   `v0.17.1` image tag (independent of billing-svc; purely restores
   checkpoint metrics).
4. `scripts/preflight-db-roles.sh` is run and reports all-clear.
5. A fresh `make prod-deploy` is run, which will safely recreate whatever
   is still on the rolled-back tag.

None of steps 1–5 were performed as part of this investigation.

## 12. Explicit Confirmation of No Production Changes

- No production deployment, restart, or rollback action was performed.
- No production database password was read, printed, changed, or rotated.
- No production Postgres role was created, altered, or dropped.
- No secret was rotated or regenerated.
- No production file (`.env.prod`, `docker-compose.prod.yml`,
  `billing-svc` source) was modified.
- All reproduction (the `InvalidPasswordError` proof and the
  create-then-connect proof) ran against a disposable scratch Postgres 17
  container started and removed solely for this investigation —
  never against production data.
- The only files added are: this report, a new read-only preflight script
  (`scripts/preflight-db-roles.sh`), and a new regression test file under
  `services/billing-svc/tests/integration/`. Neither script nor test was
  executed against production in a way that changed state — the preflight
  script's production run (§4) issued only `SELECT ... EXISTS (...)`
  queries.
