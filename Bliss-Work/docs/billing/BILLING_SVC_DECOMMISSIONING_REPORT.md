# billing-svc decommissioning report

Date 2026-12-07 · host `Blisswork-prod` (this VM is production) · branch `Prod-Sid` @ `aa98ba6f` (local, **unpushed**; `origin/Prod-Sid` = `56f4525a`)

**Mode: source-only.** Everything below marked IMPLEMENTED is an **uncommitted working-tree change**. Nothing was committed, pushed,
merged, deployed, restarted, migrated or written to production. Three labels are used throughout and never mixed:

| Label | Meaning |
|---|---|
| **IMPLEMENTED** | edited in the working tree here |
| **TESTED** | a command was run here and its real result is in §11 (source-level / disposable containers only) |
| **PENDING** | a production action that has *not* happened |

Related reports (untracked, same directory): `BILLING_SVC_ARCHITECTURE_REVIEW.md`, `SUBSCRIPTION_OPERATIONAL_AUDIT_2026-12-07.md`,
`AEIV_FRIDAY_CONFIGURATION_RECONCILIATION_2026-12-07.md`.

---

## 1. Executive summary

* **billing-svc is not part of the supported architecture and no longer needs to run.** Verified again against the current tree and
  against production (read-only): it is a prepaid-credit ledger with no callers, no traffic, no events and no business data.
* **IMPLEMENTED:** everything that makes billing-svc *run, gate a deploy, be built, be routed, be scraped or be shown* was removed:
  the compose service, the Rust overlay, the five deploy lists and the health gate, the per-deploy `billingdb` provisioning and role
  preflight, the edge-guard variable, the Jenkins image, the Caddy proxy (now a 404 tombstone, four Caddyfiles), the Prometheus scrape
  job, the web client + operator-pricing page + `VITE_BILLING_BASE`, and a stale Rust-first policy exception.
* **Deliberately retained** (each with a removal condition, §5): all billing-svc source (Python + Rust), `billingdb` and every
  migration, backups of `billingdb`, the `billing.events.v1` topic and the notification-svc consumers, the admin-dashboard credit
  readers, and inert `BILLING_INTERNAL_*` config in auth-svc.
* **AEIV subscription architecture untouched:** `git diff` is empty for `services/auth-svc`, `rust-services/auth-svc` and every
  migration directory. 571 auth-svc subscription/deletion/backup tests ran in the sandbox: 564 passed, 7 skipped by design, 0 failed (§11).
* **Production: nothing done.** One consequence to know before any deploy: `make prod-deploy` runs `compose up -d --remove-orphans`, so
  **the first deploy of this tree will itself stop and remove the two billing-svc replicas.** The deploy *is* the decommission (§13).
* **This does not make subscriptions operational.** The separate audit found the AEIV secrets, timers and backups absent on prod; that is
  unchanged and is not fixed here (§12).
* **Not run (be honest about scope):** Go tests (no Go toolchain on this host), any Rust compile or test, docker image builds, a
  production `vite build`, Jenkins, `make prod-deploy`, any browser test. See §11.

### Findings that changed the plan (not in the brief)

1. **The Kafka topic must stay while notification-svc subscribes to it.** `infra/kafka/create-topics.sh` documents that a notification-svc
   group subscribed to a topic the broker lacks is handed empty assignments and **silently stops creating every notification** (tasks, DMs,
   meetings, and AEIV `billing.notice`). Removing the topic or the producer-side wiring without the consumer would have been the one change
   here that could disrupt AEIV notifications. Hence: topic and consumers retained (§9).
   **Correction 2026-12-07:** that silent total outage is the *pre-2026-11-20* behaviour that `create-topics.sh` records. The deployed Go consumer (image `3d28c0ce`) now drops a missing topic with a loud ERROR and keeps the others (`topics.go` `resolveSubscription`). The decision to retain is unchanged, but its basis is defence in depth, not a certain outage. See `BILLING_SVC_FINAL_RELEASE_READINESS.md` §5. The root `.github/workflows/ci.yml` (billing-svc in 4 matrices) was also missing from §3's inventory; see §7 there.
2. **`scripts/ci/check-rust-first.sh` and 3 release tests encode billing-svc.** After the compose change the Rust-first guard failed
   (stale `billing-svc` exception) and 3 of 66 CI tests failed (assertions named `billing-svc`). Both fixed (§8, §11).
3. **Brief said auth-svc calls billing-svc for credit enforcement.** The compose comment says so; the code does not. `BILLING_INTERNAL_BASE`
   and `_TOKEN` are declared in auth-svc config (Python and Rust) and **read nowhere**. The only real coupling between the two is the
   opposite direction: billing-svc calls auth-svc's exemption check, and its only caller was billing-svc (§3.F).
4. **Caddy request logging is off**, so "zero edge hits" proves nothing; I first reported 0 hits and corrected it. The valid evidence is
   billing-svc's own access log (§3.0).
5. **Automatic rollback inside a failed deploy will not restart billing-svc** (service lists are expanded from the new Makefile). Acceptable,
   but restoring it is an explicit action (§14).

---

## 2. Final architecture decision

| Brief's conclusion | Verdict | Evidence |
|---|---|---|
| billing-svc implements an obsolete prepaid-credit / credit-renewal system | **Confirmed** | `services/billing-svc/app/{ledger,renewal,membership_commitment}.py`; prod credit tables have 0 rows |
| It does not own AEIV subscription management | **Confirmed** | `services/auth-svc/app/billing/events.py:141` and `rust-services/auth-svc/src/aeiv.rs:805`: "no network call … no billing-svc involvement"; no auth-svc code path calls billing-svc |
| Subscription functionality exists in `auth-svc` | **Confirmed in source; not operational in prod** | `app/billing/*`, migrations 0033–0043; prod gaps are in the audit report |
| Migration 0014 disrupted the prod deploy | **Confirmed** | prod `support_donations` has 2 rows; 0014 `RAISE`s; fixed locally by `aa98ba6f` |
| Keeping billing-svc creates unnecessary deploy dependencies | **Confirmed** | health gate, image build, DB provisioning, role preflight, edge guard, Caddy route, Prometheus job, Rust-first policy |

**Decision.** billing-svc is **decommissioned from the deploy, edge, CI and client** now (this change). Its **data and source are kept**
until the donation rows are archived and an observation window has passed. Removal of the remaining pieces is staged (§13), each behind a
condition, none of which can be checked from this host alone. The subscription system of record remains `auth-svc`; AEIV remains
responsible for checkout, Razorpay and payment verification.

---

## 3. Complete dependency inventory

Classification: **RN** remove now · **RT** retain temporarily · **RP** retain permanently · **XC** requires external confirmation.

### 3.0 Production evidence (read-only; no writes, no restarts)

| Check | Result | Caveat |
|---|---|---|
| Running replicas | `task-board-prod-billing-svc-1/-2`, image `3d28c0ce`, created 2026-12-05 07:21, healthy | |
| Requests served | 16,132 / 16,133 `GET /readyz` (local health check) per replica, **0 other requests** | window = since start 2026-12-05 07:22 ≈ **45 h**, not longer; uvicorn access logging is on (the readyz lines prove it) |
| Edge traffic to `/api/billing` | **no inference possible** | Caddy logs 27,419 lines/7 d but **0 request access lines**: access logging is off |
| `billingdb` | 17 tables; all empty except `billing_pricing` 14, `support_donations` 2, `schema_migrations` 11; 3 foreign keys | exact `count(*)` taken for the key tables |
| Applied migrations | highest **0011**; 0012 and 0013 never applied on prod | |
| Outbox | 0 rows (0 unpublished) | |
| `billing.events.v1` | 12 partitions, **sum of end offsets = 0** (never published) | read with `kafka-get-offsets.sh` inside the prod broker |
| Connections to `billingdb` | none standing in 3 samples (4 transient `billing_user` connections in one earlier sample) | readers therefore attributed from code, not from connections |
| `BILLING_DATABASE_URL` | set in `.env.prod` and inside running auth-svc | name checked only; value never printed |

### 3.A Runtime service

| Item | Reference | Finding | Class | Action |
|---|---|---|---|---|
| Compose service (2 replicas) | `docker-compose.prod.yml` `billing-svc:` | no other service `depends_on` it; Caddy references it only via the Caddyfile upstream | RN | **IMPLEMENTED** removed, tombstone comment left |
| auth-svc env | `docker-compose.prod.yml` `BILLING_INTERNAL_BASE: http://billing-svc:8010` | no call site anywhere (Python or Rust auth-svc) | RN | **IMPLEMENTED** removed |
| Rust overlay | `docker-compose.rust.d/billing-svc.yml` | would define a half-service if named in `RUST_SERVICES` | RN | **IMPLEMENTED** deleted; `RUST_SERVICES` naming it now dies at the existing "overlay does not exist" check |
| Rust crate + workspace member | `rust-services/billing-svc`, `rust-services/Cargo.toml`, `Cargo.lock` | not deployed; removal needs a Rust compile I cannot run here | RT | retained, `DECOMMISSIONED.md` added |
| Staging stack | `docker-compose.billing-staging.yml`, `infra/systemd/blisswork-billing-reconciliation-staging.*`, `scripts/run-billing-reconciliation.sh`, `services/billing-svc/.env.staging.example` | isolated Razorpay-test-mode stack; not part of prod | RT | retained with the source; delete together |
| Compose composition | `scripts/check-resource-policy.py` globs `rust.d/*.yml` over prod | would have broken had the overlay stayed | — | TESTED |

### 3.B Database

| Item | Finding | Class | Action |
|---|---|---|---|
| `billingdb` and role `billing_user` | holds 2 historical donation rows + 14 pricing seeds; a restore point | **RT** | **not touched** |
| Writers | billing-svc only (now removed from deploy) | — | — |
| Readers | auth-svc admin dashboard (read-only, via `BILLING_DATABASE_URL`): `app/admin/{billing,db,alerts,routes}.py`, Rust `adminsrc.rs`/`admin_reads.rs`; degrade to "unavailable", never zeros | RT | retained |
| Per-deploy provisioning | `Makefile deploy_provision_db` called `scripts/create-billing-db.sh` every deploy | RN | **IMPLEMENTED** call removed; script kept with a RETIRED banner |
| Role preflight | `scripts/preflight-db-roles.sh` required `billingdb`/`billing_user` | RN | **IMPLEMENTED** entry removed; a deploy no longer fails if the database is absent |
| Fresh-volume init | `infra/postgres/init/01-create-databases.sql`, `02-create-roles.sh` | RT | retained (harmless; creates an empty DB on a new volume) |
| Backups | `scripts/backup-db.sh`, `restore-test.sh`, `scripts/ci/backup-restore-selftest.sh`, `docs/BACKUPS.md` list `billingdb` | **RT** | retained: data not proven unneeded (2 donation rows) |
| Org-deletion backup gate | `services/auth-svc/app/billing/backup_verification.py:55` requires all nine DBs incl. `billingdb` | **RT** | **deliberately untouched**: it is part of the AEIV deletion safeguard (§10) |
| Donation archive tooling | `tools/donation-archive/*` reads `services/billing-svc/{migrations,migrations-deferred}` | RT | retained; it is how 0014 gets applied |

### 3.C Migrations

| Item | Finding | Class | Action |
|---|---|---|---|
| `migrations/0001–0013`, `rollback/*.sql` | history and checksums preserved; **zero migration files changed** | RP | untouched |
| `migrations-deferred/0014_remove_donation_schema.sql` | not seen by either runner (§7) | RT | untouched |
| Runners | Python `db.py:57` `MIGRATIONS_DIR.glob("*.sql")`; Rust `bliss-db/src/migrate.rs:123-126` reads `*.sql` files in one dir; both images `COPY …/migrations` only | — | nothing runs at boot any more |

### 3.D Reverse proxy and frontend

| Item | Finding | Class | Action |
|---|---|---|---|
| `/api/billing/*` proxy, 4 Caddyfiles (`Caddyfile`, `.internal` ×2 site blocks, `.internal.proposed` ×2, `.waf`) | proxied to `billing-svc:8010` | RN | **IMPLEMENTED** replaced by `handle /api/billing/* { respond 404 }` so a stale client gets a clean 404, not the SPA `index.html` |
| `@rzdirect` deny rule (`*/webhooks/razorpay*` → 404) | defence in depth: AEIV owns the one Razorpay webhook | **RP** | rule kept, comment reworded |
| AEIV webhook route `@aeivwebhook /api/v1/integrations/aeiv/billing/webhook` | **not** under `/api/billing`; separate | **RP** | untouched, confirmed present in the adapted config |
| `OperatorPricing` route + page + test | reachable only by typing `/app/operator/pricing`; nothing linked to it; managed credit pricing/packages | RN | **IMPLEMENTED** deleted |
| `BillingClient`, 13 `ApiClient.billing*` delegates, 7 `Billing*DTO`s, `qk.billing*`, `billingBase` (platform/core/runtime), `VITE_BILLING_BASE` (web Dockerfile, `main.tsx`, `.env.prod.example`, `Makefile` edge guard) | no consumer other than `OperatorPricing`; the only UI consumer of billing-svc | RN | **IMPLEMENTED** deleted (leaving them would be dangling API calls to a 404) |
| `Rail.tsx` "billing" indicator, `/app/settings/billing`, `Subscription` route | **AEIV** subscription status from auth-svc, not billing-svc | **RP** | untouched |
| `billing` i18n namespace (7 locales) + `apps/mobile/src/i18n/index.ts` require | only `OperatorPricing` used it; also held to parity by `check-locales` and loaded by mobile | RT | retained as dead strings; removing widens the change into mobile and tooling |
| Admin UI: Revenue/Credits/Trials/Currency sections, availability banners | read billingdb via auth-svc; show "unavailable" if absent | RT | retained; one sentence in `OpsIntegrationsSection.tsx` corrected ("managed by billing-svc" → "AEIV owns checkout and Razorpay") |

### 3.E CI/CD and infrastructure

| Item | Class | Action |
|---|---|---|
| `Makefile` `DEPLOY_BUILT_SERVICES / DEPLOY_SHA_IMAGES / DEPLOY_HEALTH_SERVICES / DEPLOY_CORE_SERVICES / DEPLOY_CORE_HEALTH_SERVICES` | RN | **IMPLEMENTED** removed; parsed lists contain no `billing` (`make -pn`) |
| Container health gate | RN | follows from the lists |
| `Jenkinsfile` `IMAGES['billing-svc']` | RN | **IMPLEMENTED** removed; `Makefile.release` derives from `DEPLOY_SHA_IMAGES` |
| `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` `billing-svc` | RN | **IMPLEMENTED** removed (guard said "stale entry") |
| `scripts/ci/pipeline.test.mjs` | RN | **IMPLEMENTED** 6 assertions/fixture entries repointed to `telemetry-svc`; `scripts/ci/release-manifest.test.mjs` keeps `billing-svc` only as an arbitrary label in a self-contained fixture |
| `infra/observability/prometheus.yml` job `billing-svc` | RN | **IMPLEMENTED** removed |
| Alert rules | — | none were billing-svc-specific; `billing_sync.yml`, `billing_deletion.yml`, `backup.yml` are **AEIV/auth-svc** and untouched (**RP**); `eventpipeline.yml` comment corrected |
| systemd | — | no billing-svc unit is installed on prod; the staging units are retained with the source |
| `tools/dev/python-svc-sandbox.sh` lists billing-svc | RT | retained (source retained) |
| Cargo workspace / lockfile | RT | untouched |

### 3.F Kafka, notifications and cross-service calls

| Item | Finding | Class | Action |
|---|---|---|---|
| Producer of `billing.events.v1` | billing-svc outbox only (`outbox_poller.py`, `ledger.py`, `renewal.py`); `git grep` finds no other producer | RN | disappears with the service |
| Topic creation | `infra/kafka/create-topics.sh:90` | **RT** | retained; comment updated (must stay until the consumer is removed; finding 1) |
| Consumers | Go `notification-svc/internal/consumer/{billing.go,topics.go}`, `internal/events/events.go`; Rust `notification-svc/src/{consumer,events,topics}.rs` | **RT** | retained: topic never published (offsets 0), but removal needs Go tests (no Go here) and a Rust compile, and a wrong edit risks all notifications |
| `GET /internal/v1/orgs/{id}/admins` in auth-svc | built for that consumer | RT | retained with the consumer |
| `auth.events` `billing.notice` (AEIV notices) | not billing-svc | **RP** | untouched |
| billing-svc → auth-svc `POST /internal/v1/admin/exemptions/check` | `billing-svc/app/exemptions.py`; endpoint `auth-svc/app/admin/internal.py:25`; only caller is billing-svc | RT / **XC** | retained; whether the Super-Admin "exemptions" feature has any other purpose is an owner question |
| auth-svc inert config | `billing_internal_base/token` (`config.py:85-86,300-301`; `config.rs:44-45,146-147,284-286`) | RT | retained (inside the AEIV protection boundary; no behaviour) |

### 3.G Documentation, templates, secrets references

| Item | Action |
|---|---|
| `.env.prod.example` | **IMPLEMENTED** removed `VITE_BILLING_BASE`, `BILLING_INTERNAL_TOKEN`, `RAZORPAY_*` (read by nothing but the retained staging stack); `BILLING_DATABASE_URL` kept and re-documented (auth-svc admin reads); real `.env.prod` **untouched** |
| `README.md`, `docs/DEPLOY.md`, `docs/KEY-ROTATION.md`, `docs/operations/memory-reservations.md` | **IMPLEMENTED** corrected where they instruct or describe a step that no longer exists |
| `services/billing-svc/DECOMMISSIONED.md`, `rust-services/billing-svc/DECOMMISSIONED.md` | **IMPLEMENTED** new notices |
| Dated audit, incident and evidence documents (`docs/operations/*`, `docs/architecture/*`, `docs/migration/*`, `BLISSWORK_REMEDIATION/*`) | left as the historical record they are |

---

## 4. Files and services changed

35 tracked files (31 modified, 4 deleted) + 2 new notices; 135 insertions, 1,025 deletions. Services whose deployment changes: **billing-svc
(removed)**, **caddy** (route), **web bundle** (client code removed), **prometheus** (config). No other service's code changed.

* **Deploy / compose:** `docker-compose.prod.yml`, `docker-compose.rust.d/billing-svc.yml` (deleted), `Makefile`, `Jenkinsfile`,
  `scripts/preflight-db-roles.sh`, `scripts/create-billing-db.sh` (banner only)
* **Edge / monitoring / Kafka:** `infra/caddy/{Caddyfile,Caddyfile.internal,Caddyfile.internal.proposed,Caddyfile.waf}`,
  `infra/observability/prometheus.yml`, `infra/observability/prometheus/rules/eventpipeline.yml` (comment), `infra/kafka/create-topics.sh` (comment)
* **Frontend:** deleted `packages/app/src/routes/OperatorPricing.{tsx,test.tsx}`, `packages/shared/src/api/billingClient.ts`; edited
  `packages/app/src/{App.tsx,platform.ts}`, `packages/app/src/lib/{queryKeys.ts,runtime.tsx,routeTitles.test.ts}`,
  `packages/app/src/features/admin/OpsIntegrationsSection.tsx`, `packages/shared/src/api/{client.ts,core.ts}`,
  `packages/shared/src/types/domain.ts`, `apps/web/{Dockerfile,src/main.tsx,src/prodCsp.test.ts}`
* **Policy / tests:** `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt`, `scripts/ci/pipeline.test.mjs`
* **Docs / templates:** `.env.prod.example`, `README.md`, `docs/DEPLOY.md`, `docs/KEY-ROTATION.md`, `docs/operations/memory-reservations.md`
* **New:** `services/billing-svc/DECOMMISSIONED.md`, `rust-services/billing-svc/DECOMMISSIONED.md`

`Caddyfile.internal.proposed` belongs to another session's proposal (turns ACME off). Only its two billing route blocks and two
comments were changed; its ACME content is untouched.

## 5. Files and components deliberately retained

| Retained | Why | Removal condition |
|---|---|---|
| `services/billing-svc/**` (Python), `rust-services/billing-svc/**`, Cargo member | rollback source; donation archive tooling reads its migrations; Rust removal needs a compile | after §13 step 9 |
| `billingdb`, role `billing_user`, init SQL, backup scripts, `REQUIRED_DATABASES` | 2 donation rows; restore point; AEIV deletion gate requires the full set | after archive + owner retention decision |
| Migrations 0001–0013, `migrations-deferred/0014`, `rollback/*` | history/checksums; 0014 is applied by the archive tool | never rewrite; remove with `billingdb` |
| `billing.events.v1` topic + notification-svc consumers + auth-svc org-admins endpoint | removing the topic while subscribed silences all notifications | after consumer removal is built and tested on a Go+Rust host, then topic |
| Admin credit/revenue/trial readers + UI | graceful "unavailable"; owner may want them gone | owner decision |
| `billing` locale namespace, mobile require | dead strings only | with source removal |
| auth-svc `billing_internal_*` config; `/internal/v1/admin/exemptions/check` | inside the AEIV boundary; owner question on exemptions | owner decision |
| Staging compose, staging systemd units, reconciliation script | isolated; go with the source | with source removal |
| `@rzdirect` Caddy deny rule | defence in depth | keep |
| `scripts/create-billing-db.sh` | recreates an empty DB if the service is restored | with source removal |

## 6. Database preservation plan

* **Nothing is dropped, altered or migrated.** `billingdb` stays on the Postgres volume, in the nightly/`backup-db.sh` set, and in the
  deletion backup gate.
* **The 2 `support_donations` rows are preserved in place.** Owner decisions still open: retention period, encryption, signing, and where
  the archive lives. `tools/donation-archive` (`export` → `verify`) is the sanctioned path; `remove --execute` is **not** to be run until
  those are decided.
* **A deploy no longer provisions or checks `billingdb`**, so the database can exist untouched for as long as needed without gating anything.
* **No backups exist on prod today** (audit). Before the production step, take a `pg_dump` of `billingdb` with a checksum (§13 step 2).
* `billingdb` is dropped only after: archive verified, retention decided, observation window clean, and a restore test of the archive.

## 7. Migration 0014 handling

* **Reviewed `aa98ba6f`** (moves 0014 to `migrations-deferred/`). **Keep it.** It is still necessary after this decision: it keeps the
  destructive drop out of `migrations/` for any future restore of the service, `tools/donation-archive` applies it from there, and its
  tests assert that layout.
* **Can the runner still execute 0014?** No. Python `glob("*.sql")` is non-recursive; the Rust runner reads `*.sql` files in the one
  directory it is given; both Dockerfiles `COPY …/migrations` only. TESTED by reading code, not by running a runner.
* **After this change nothing runs billing-svc migrations at all.** Prod is at **0011**; 0012 (drops and re-adds CHECK constraints on
  donation tables) and 0013 (outbox lease columns) are unapplied and contain no row-destroying statement. They would apply only if the
  legacy service were restored from this tree.
* No migration, checksum or ledger row was changed. The deploy that crash-looped (`56f4525a`) cannot recur from billing-svc, because
  billing-svc is no longer deployed, **with or without** `aa98ba6f`.

## 8. CI/CD and deployment changes

* Deploy lists, health gate, image build/SHA list, `deploy_provision_db`, preflight, edge guard: §3.E, §3.B.
* `check-jenkins-images.mjs` check A (every deployed image is a key of `IMAGES`) passes; it reports 4 **pre-existing** unrelated problems
  (`messaging-svc`/`notification-svc` `services/shared/workermetrics` paths), identical before and after.
* **Deploy behaviour to expect:** the first `up -d --remove-orphans` stops and removes `billing-svc-1/-2`; health gates stop waiting for
  them; Caddy is recreated with the tombstone (validated by `deploy_caddy_validate`, reproduced here against all four files); the web
  bundle rebuilds without the billing client.
* **Image retention:** `deploy_prune_old_images` iterates only the managed image list, so existing `task-board/billing-svc:*` images are
  **no longer pruned** and stay on the host. Good for rollback; they consume disk until removed deliberately.

## 9. Kafka and notification impact

* **No effect on AEIV notifications** by construction: `auth.events` / `billing.notice` and the consumer group are untouched, the topic
  `billing.events.v1` still exists, and the consumer still finds all four topics.
* Producer gone; topic empty (all 12 offsets 0); consumer idle exactly as it is today.
* **Do not remove `billing.events.v1` creation or the consumer in isolation** (finding 1). Required order: consumer out of the
  subscription list (Go and Rust), tested, deployed, group observed healthy, *then* topic.

## 10. AEIV subscription protection analysis

**Mechanical proof.** `git diff` empty for `services/auth-svc`, `rust-services/auth-svc`, `services/*/migrations*`, `rust-services/*/migrations*`.
Nothing under `services/auth-svc/app/billing/*` was opened for edit.

**Allowlist: untouched, owned by `auth-svc`.**

| Capability | Owner (untouched) |
|---|---|
| Checkout handover; authenticated BlissWork→AEIV requests | `app/routes/billing.py`, `app/billing/aeiv_client.py`, `app/billing/signing.py` (`AEIV_API_SECRETS`) |
| Authenticated AEIV→BlissWork events; idempotency and replay protection | `app/routes/aeiv_webhook.py`, `app/billing/events.py`, `app/jobs/billing_sync.py` (`AEIV_EVENT_SECRETS`, inbox, feed checkpoints/replay) |
| Purchase confirmation / payment evidence | `app/billing/snapshot_rules.py` (migration 0041) |
| Activation, renewal, monthly/yearly durations, start/expiry | `app/billing/{state_machine,lifecycle,policy}.py` |
| Purchased seats | `app/billing/entitlement.py` |
| Complimentary subscriptions | `app/billing/complimentary.py`, `app/jobs/grant_complimentary.py` (0034) |
| Expiry notices, grace, suspension | `app/billing/{scheduler,notify,suspension}.py`, `app/authz_publish.py` |
| Deletion eligibility, backup verification, destructive-operation safeguards | `app/billing/{deletion,backup_verification,aeiv_deletion_notice}.py`, `app/jobs/{billing_deletion,purge_orgs}.py` (0042) |
| Subscription history and audit | tables from migrations 0033–0043 |
| Frontend | `Subscription` route, `Rail` billing indicator, `useSubscription` |
| Monitoring | `billing_sync.yml`, `billing_deletion.yml`, `backup.yml` |
| Caddy | `@aeivwebhook` and its 1 MB cap |

**Behavioural proof (sandbox, disposable DB).** 571 tests across 33 files (AEIV billing/deletion/notice/feed/replay/interop/payment
verification, lifecycle, seats, complimentary, suspension, org deletion, purge, backup verification, state machine, signing, expiry and
evidence): **564 passed, 7 skipped, 0 failed**. The 7 skips are all `test_backup_real_artifacts.py` (needs artifacts from
`scripts/ci/backup-restore-selftest.sh`), so **the backup verifier was not exercised against real artifacts here.**

**What this does not prove.** Nothing here shows subscriptions work in production; they currently cannot (no AEIV secrets, no timers, no
backups, running auth-svc older than HEAD). That is the audit's finding and is not changed by, or caused by, this work.

## 11. Test commands and actual results

| # | Command (run from `Bliss-Work/Bliss-Work`) | Result |
|---|---|---|
| 1 | `docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml config --quiet` | exit 0; resolved config contains **0** `billing-svc` |
| 2 | `docker run --rm --network none … caddy validate` (same invocation as `deploy_caddy_validate`) ×4 files | all 4 exit 0 |
| 3 | `caddy adapt` of `Caddyfile.internal` | no `billing-svc` upstream; both `/api/billing/*` routes = `static_response 404`; AEIV webhook matcher present |
| 4 | `promtool check config` (`prom/prometheus:latest`, `--network none`) | valid; 12 rule files; 0 failures (`v2.55.1` rejects an existing `fallback_scrape_protocol` field: version mismatch, not this change) |
| 5 | `node infra/observability/tests/prometheus-discovery.node.mjs` | 1/1 |
| 6 | `node --test scripts/ci/{pipeline,release-manifest,check-prod-csp}.test.mjs` | **66/66** (63/66 before I repointed 3 fixtures my change had broken) |
| 7 | `bash scripts/ci/check-rust-first.sh` and `.test.sh` | OK (12 services, 6 defaults, 6 exceptions); self-test **23/23** (22/23 before removing the stale exception) |
| 8 | `python3 scripts/check-resource-policy.py` | 17 pass, **1 fail, pre-existing**: `scripts/restore-test.sh:131` uses `--memory 2g` (file unmodified by me); every compose composition passes |
| 9 | `node scripts/check-jenkins-images.mjs` | 4 problems, **pre-existing and identical before/after**, none about billing |
| 10 | `tsc --noEmit` in `packages/shared`, `packages/app`, `apps/web` | clean at baseline (before edits) and clean after |
| 11 | `vitest run` `packages/shared` | 42 files, **302/302** |
| 12 | `vitest run` `packages/app` | 252 files, **2,785/2,785** |
| 13 | `vitest run --configLoader runner src/prodCsp.test.ts` in `apps/web` | 27/27. Default invocation fails with `EACCES` writing root-owned `apps/web/node_modules/.vite-temp` (pre-existing environment issue; I did not touch it) |
| 14 | `eslint` on changed `.ts/.tsx` | exit 0 |
| 15 | `bash -n` on edited scripts; `make -pn` variable parse | OK; parsed deploy lists contain no `billing` |
| 16 | `tools/dev/python-svc-sandbox.sh auth-svc …` 33 files | **571 tests: 564 passed, 7 skipped, 0 failed**; no tracebacks. (Run with `-q` stacked on the script's own, which suppressed pytest's summary line; counts are from the complete progress output.) |

**Not run, and why:** Go tests (no Go toolchain here); any Rust build or test (source-only policy, and this VM has been powered off under
Rust load); billing-svc's own Python tests (the service is unchanged); docker image builds (never build on this host); production `vite
build`; Jenkins; `make prod-deploy` or any real deploy; browser/Playwright; `scripts/ci/backup-restore-selftest.sh`.
**Earlier note:** two `test_org_lifecycle_purge_race.py` tests fail with `CryptoError: cryptor not initialized` when run *alone*; they pass
inside the full run above, so this is test-order dependent. It is not related to this work.

## 12. Remaining blockers and external dependencies

1. **Owner sign-off** that the INR prepaid-credit product is abandoned (the brief asserts it; I could only show it unused for 45 h of logs,
   and a database with no credit rows).
2. **Razorpay dashboard and AEIV (unverifiable from here):** that no webhook or integration points at BlissWork's `/api/billing/...` or
   `/webhooks/razorpay`. AEIV is stated to own the single registered webhook.
3. **Disposition of the 2 donation rows** (retention, encryption, signing, archive location).
4. **A verification host with Go and Rust** to remove the notification consumers; none exists. There is also no non-prod build host for
   the images/CI gates.
5. **`git push` to `Prod-Sid` auto-deploys.** The change set is uncommitted and `aa98ba6f` is unpushed; commit structure and the push
   moment are the owner's.
6. **Subscription operability is separate and still blocked** (secrets, timers, backups, expired-trial org). Do not bundle it with this deploy.
7. **Exemptions feature** (auth-svc) lost its only machine caller: owner to say whether it has a future.
8. **Pre-existing issues surfaced, not fixed:** `check-jenkins-images` ×4, `restore-test.sh --memory`, root-owned `.vite-temp`.
9. **Web bundle:** the live bundle keeps the old client until `web-builder` rebuilds it; harmless (the route only 404s).

## 13. Recommended production decommission sequence (none of it performed)

0. Owner sign-off (§12.1–2). Decide the commit/push approach; remember push = deploy.
1. **Re-verify evidence immediately before:** replica access logs (no non-readyz requests), `billingdb` row counts, outbox 0, `billing.events.v1` offsets 0, `kafka-consumer-groups` shows notification-svc assigned on all four topics.
2. **Back up first:** `pg_dump` of `billingdb` + `sha256`, stored off the Postgres volume; run `tools/donation-archive export` + `verify` (not `remove`).
3. **Pin rollback artifacts:** `docker tag task-board/billing-svc:3d28c0ce task-board/billing-svc:pre-decommission` (and record image IDs); confirm `.deploy/last-good`.
4. **Gate in CI** on a build host (§12.4): the tests in §11, plus a real image build and `caddy validate` with the candidate image.
5. **Deploy** with the normal `make prod-deploy` (clean tree). Expected: Caddy validated and recreated; `billing-svc-1/-2` removed by `--remove-orphans`; web bundle rebuilt.
6. **Post-deploy checks:** `docker ps` shows no billing-svc; auth-svc and notification-svc healthy; `GET /api/billing/x` → 404; `/app/settings/billing` renders the AEIV Subscription page; AEIV webhook route unchanged; notification-svc group still assigned on all four topics; a test notification still arrives.
7. **Observe 14 days.** Keep `billingdb`, the images and backups.
8. **Then, each its own change:** archive the donation rows (owner decisions) → apply 0014 via the archive tool; remove notification consumers (Go + Rust, tested) → drop the topic; remove inert auth-svc config and the exemptions endpoint if the owner agrees; remove admin credit analytics if wanted.
9. **Finally:** delete `services/billing-svc`, `rust-services/billing-svc`, Cargo member, staging compose/systemd/script, locale namespace, `create-billing-db.sh`; remove `.env.prod` leftovers (`BILLING_INTERNAL_TOKEN`, `RAZORPAY_*`, `VITE_BILLING_BASE`); only then consider dropping `billingdb`, after a restore test of the archive.

## 14. Rollback plan

* **Before anything is committed:** discard the working-tree changes; there is no other state.
* **After deploy, billing-svc wanted back:** `git revert` the decommission commit and `make prod-deploy`; `task-board/billing-svc:*` images are still on the host (no longer pruned), the database was never touched, so there is no data rollback. Running the **3d28c0ce** image applies no new migration; running **HEAD's** image would apply 0012/0013 (non-destructive) and, because of `aa98ba6f`, never 0014.
* **Automatic rollback inside a failed deploy run does not restart billing-svc.** `deploy_rollback` resets the checkout, but the service lists were expanded from the new Makefile when the run started (the code says so), so billing-svc is not in them. Nothing depends on it, so this is acceptable; restoring it is the explicit step above.
* **Edge only:** revert the Caddy hunk; the deploy re-validates the file before recreating Caddy.
* **Frontend only:** revert and rebuild the web bundle.

## 15. Actions not performed

No commit, push, merge, tag, deploy or release. No production migration. No production database write, delete or `billingdb` change; the
donation rows are untouched. No container restart, recreate or stop (production containers were only inspected). No `.env.prod` change. No
change to any subscription record, entitlement, organisation or lifecycle state. No change to `services/auth-svc`, `rust-services/auth-svc`
or any migration. No Go, Rust or image build. No other session's work removed or overwritten (working tree was clean apart from untracked
reports; other worktrees were not touched). No timers installed. `git` index left unstaged (an intent-to-add and a staged delete made while
working were reverted).

**Read-only production inspection that *was* performed (for transparency):** `docker ps/inspect/logs`; `psql` with
`default_transaction_read_only=on` against `billingdb`; `kafka-get-offsets.sh` inside the prod broker; environment variable *names*
checked, no values read. Disposable `--network none` containers were used for Caddy, Prometheus and the auth-svc sandbox.

---

## Final diff summary

```
37 files: 31 modified, 4 deleted, 2 new notices (135 insertions, 1,025 deletions)
deleted : docker-compose.rust.d/billing-svc.yml
          packages/app/src/routes/OperatorPricing.{tsx,test.tsx}
          packages/shared/src/api/billingClient.ts
removed : billing-svc from compose, 5 Makefile deploy lists, Jenkins IMAGES, 4 Caddyfiles' proxy (→404), Prometheus job,
          deploy-time billingdb provisioning + role requirement, VITE_BILLING_BASE, web billing client, Rust-first exception
untouched: services/auth-svc, rust-services/auth-svc, every migration, billingdb, notification-svc, the Kafka topic
```


---

## Update 2026-12-07 (isolation review)

* billing-svc is **not deployed in production's compose any more**, but it still runs in two other places: the two production containers (still up, deliberately left running until an approved retirement) and, on a developer or staging host only, the isolated Razorpay test-mode stack that another session moved into the `billing-staging` profile of `docker-compose.yml` (own Postgres, no Kafka, no production data). The source, Dockerfile and migrations therefore **must stay**.
* `services/billing-svc/.env.staging.example` is not retained by design: the other session is removing it (only four env files are permitted) and folded its variables into `.env.example` as placeholders. It still existed when this note was written.
* Deployment isolation analysis: `BILLING_SVC_DEPLOYMENT_ISOLATION_PLAN.md`.
