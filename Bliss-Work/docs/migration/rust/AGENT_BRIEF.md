# Shared brief for implementation agents (source-only phase)

You are one of several agents completing the BlissWork Python/Go -> Rust migration in a **writable working copy**. Read this
whole file first, then your own assignment (given in your prompt). Work behaviourally: the legacy implementation is the
specification; line counts are not a metric; previous status reports may be stale, so inspect the actual source.

## Paths

* Working copy root: `/home/blisswork/work/rust-migration-wc` (call it `$WC`). Layout: `$WC/Bliss-Work/rust-services` (Rust workspace),
  `$WC/Bliss-Work/services/<svc>` (LEGACY Python/Go/Node services and `migrations/` = the behavioural reference),
  `$WC/Bliss-Work/docs/migration/rust` (migration docs: `MIGRATION_STATUS.md`, per-service reports, `OWNER_DECISIONS_REGISTER.md` (section "Merged record: Owner decisions the migration needs"),
  `decisions/` packets, `analysis/`), `$WC/Bliss-Work/infra/observability` (alert rules), `$WC/Bliss-Work/docs/architecture/rust-target`.
* **Never write outside your assigned directories inside `$WC`.** Never touch `/home/blisswork/projects`, `/home/blisswork/handoff`
  (immutable snapshot) or anything else on the machine.

## Hard restrictions (the host is PRODUCTION)

* **No `cargo`, `rustc`, `rustup`, no compilation, no tests, no `docker`/`docker compose`, no builds.** No network access. No
  commits/pushes, no git state changes. Do not run, start or connect to any service, database, Redis or Kafka.
* Never read `.env*`, `keys/`, or any secret/credential file. Never print secrets.
* You may read files and run read-only shell tools and `python3 -I` for pure file analysis. You write source and docs with the file tools.
* Everything you write is **uncompiled and untested**. Put a `STATUS: written without a compiler; never compiled or executed.`
  line in each new module's header doc. Never claim anything compiles, passes, or matches the legacy behaviour. You may say
  "intended to match legacy `file:line`".

## Conventions (read these before writing code)

1. Read `rust-services/README.md`, `rust-services/Cargo.toml` (`[workspace.dependencies]`), and at least one finished service end to end
   for the pattern: `sticky-svc` (small, Kafka consumer + outbox), `task-svc` and `integrations-svc` (larger). Read the shared crates you
   will use: `bliss-config`, `bliss-error` (pydantic/FastAPI-compatible error shapes), `bliss-auth` (JWT/JWKS, `verify_bearer[_with_claims]`),
   `bliss-authz` (authorization-version guard), `bliss-internal-auth` (shared-secret constant-time check), `bliss-db` (tenant/system scope,
   FORCE RLS, `Tx`), `bliss-crypto` (envelope encryption, blind index), `bliss-redis`, `bliss-kafka` (`Consumer`, `Producer`, `stuck::StuckTracker`),
   `bliss-outbox` + `bliss-outbox-worker` (transactional outbox: advisory-lock single drainer, ack before mark published, 600 attempts /
   1 MiB quarantine), `bliss-observability`, `bliss-http-metrics`.
2. Hard-won rules (do not regress):
   * `bliss_http_metrics::instrument(router)` must be the LAST (outermost) `.layer` so 401/429 from auth/rate-limit middleware are counted.
   * One `StuckTracker` per consumer task, created OUTSIDE the reconnect loop; call `on_shutdown()` only on deliberate stop (alert has `for: 30m`).
   * `bliss-authz` `GuardOptions::new` already emits `authz_check_total`; keep Python `RearmOnReject` policy where the legacy service is Python.
   * Offsets are committed after the whole batch is handled; on a transient failure seek every partition back to the batch start.
   * Broker acknowledgement precedes marking an outbox row published.
   * Timestamps are cast/formatted by PostgreSQL (`to_char`, `::timestamptz`), because the workspace deliberately has no chrono/time dependency
     (owner decision D-C1 is open). Do not add a date-time crate.
   * sqlx is built without `chrono`/`json` features. Tenant data access goes through `bliss-db` (`Tenant` scope; `System` only for the cross-org workers
     the legacy design justifies).
   * Reproduce legacy HTTP contracts exactly: routes, methods, status codes, `{"detail": ...}` shapes, pydantic 422 shapes and validation ORDER, security
     headers, CORS, JSON key names and null/omit rules, Python `isoformat` timestamps. Unknown path -> 404 JSON, wrong method -> 405 JSON as the legacy framework does.
   * Do not invent event schemas, Kafka topics, consumer groups, tables or auth contracts: copy the legacy ones and cite where.
3. **Dependencies:** use only external crates that are ALREADY in `rust-services/Cargo.lock` (check `[workspace.dependencies]` and existing
   manifests for versions and features). **Do not edit** `rust-services/Cargo.toml`, `rust-services/Cargo.lock` or any shared crate under `crates/`.
   If you need a shared-crate change, a new external crate, or a new workspace member/dependency edge, write it in your `REQUESTS.md`
   (see below); the lead applies them. For your OWN service manifest you may add `path` dependencies on shared crates and already-locked crates,
   and you MUST list every dependency name you add or remove in `REQUESTS.md` under `## LOCK-EDITS` (the lead hand-edits `Cargo.lock`).
4. New services: copy the layout of an existing service (`Cargo.toml` with `version/edition/rust-version/publish.workspace = true` and
   `[lints] workspace = true`, `src/lib.rs`, `src/main.rs`, `tests/`, `Dockerfile` modelled on the sibling services' Dockerfiles, optional `deploy/`).
   Binary + library split so logic is unit-testable.

## Owner decisions (never decide; never invent an answer)

Open: D-01 billing isolation, D-02 email/notification isolation, BW2-03 messaging auth/crypto, D-06 rate-limit bucket compatibility with slowapi,
D-T1 timezone library/recurrence, D-C1 chrono policy, D-I1..D-I10 integrations, region-bridge migrate-or-retire. Packets with evidence and
recommendations are in `docs/migration/rust/decisions/` and `OWNER_DECISIONS_REGISTER.md` (section "Merged record: Owner decisions the migration needs"): read the ones that touch you.
Rule: implement everything that does not depend on a decision, **faithfully reproducing legacy behaviour** (which is the conservative default and is
not a choice among the options). Isolate decision-dependent parts behind a clearly named boundary (trait/module/config flag), implemented to
legacy behaviour where legacy behaviour exists, and record the exact blocked functionality and the decision needed. Do not add features the
legacy service lacks (e.g. no rate limiter where legacy has none; no RLS policy migration; no new auth scheme).
Do not leave a whole service untouched because one feature is blocked.

## Method

1. Inspect the COMPLETE legacy implementation of your entry. Enumerate: HTTP routes, internal routes, Kafka consumers/producers (topics, groups, event
   schemas), workers, scheduled jobs, CLI/entrypoints, tables and migrations, Redis keys/TTLs, external integrations, config/env vars, metrics, logging.
2. Write the map into your service doc (`docs/migration/rust/<svc>-migration.md`, your file only): legacy file -> Rust file, status per item.
3. Compare with any existing Rust source for the entry; find every missing behaviour; implement it. Write unit tests alongside (unexecuted) for the pure logic;
   PostgreSQL-dependent behaviour may have `#[ignore]`d tests following the sibling services' `tests/common` + `run-postgres-tests.sh` pattern (write, don't run).
4. Prioritise: security and data-integrity behaviour first, then routes by traffic importance, then operational endpoints/metrics.
5. Do not polish already-correct code. Do not remove working functionality.

## Deliverables (all inside your assigned directories)

* Source and tests as above.
* `docs/migration/rust/<svc>-migration.md`: legacy map, implemented/blocked/remaining table, differences, uncompiled-file list, owner-decision blockers.
* `rust-services/<your dir>/REQUESTS.md` with sections: `## LOCK-EDITS` (dependency names added/removed per package), `## SHARED-CRATE-REQUESTS`,
  `## NEW-CRATES-NEEDED`, `## QUESTIONS`. (Create it even if empty.)
* Your final message (the Agent result) must be a concise report (max ~700 words): files created/changed (paths), legacy routes/consumers/workers/jobs mapped
  and which are implemented / blocked / remaining, cross-service contract observations (topics, groups, claims, Redis keys, headers), owner-decision
  blockers with exact blocked functionality, and an honest statement that nothing was compiled or tested. If the work is too large for one pass, finish
  coherent vertical slices and say precisely what remains, ordered by priority.
