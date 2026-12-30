# billing-svc: architecture decision, decommissioning record, deployment isolation and release readiness

**Audience:** engineers, operators and owners deciding what happens to the legacy `billing-svc`. **Purpose:** the single record for this service: is it needed (verdict and evidence), what was done to remove it from build, deploy, edge, CI and client, what is deliberately retained and why, how a production retirement is isolated from the rest of a release, rollback, and every owner decision still open. Code and config cite this file by path (`Makefile`, compose files, `.env.prod.example`, `scripts/create-billing-db.sh`, `services/billing-svc/.env.staging.example`, both `DECOMMISSIONED.md` notices, `docs/DEPLOY.md`, `docs/KEY-ROTATION.md`); **section 3.A and section 13 ("production decommission sequence") are cited by number: do not renumber them.**

Subscriptions are **not** billing-svc: they live in `auth-svc` and AEIV (see [AEIV_SUBSCRIPTION_INTEGRATION.md](AEIV_SUBSCRIPTION_INTEGRATION.md)). Donations were removed 2026-12-05 ([DONATIONS.md](DONATIONS.md); history only: [DONATION/](DONATION/README.md)).

## 0. Status at a glance

| Item | State |
|---|---|
| Architecture verdict (review, 2026-12-07) | **billing-svc is NOT REQUIRED as a separate microservice.** Conditional on owner confirmation D1 (the INR prepaid-credit product is permanently abandoned); no retirement record exists in the repository. |
| Release-readiness verdict (2026-12-07) | **PARTIALLY READY for review; NOT ready to push** at that date. Reasons were not the change itself but a shared uncommitted compose file edited by another session and a newer auth-svc that would ride along with any full deploy (section 15). |
| Tree (2026-12-30) | **Implemented / verified in the tree by reading it:** the decommission change is committed (`b99459f9`, 2026-12-08, branch `Prod-Sid`, an ancestor of `f47bfff4`). All billing-svc source, migrations, `billingdb` tooling, the Kafka topic and consumers are retained. The sources below describe the change as "uncommitted" because they pre-date that commit; read those words as historical. |
| Production (2026-12-30) | **Unknown from the tree.** `.deploy/last-good` reads `f47bfff4` (file dated 2026-12-24), a commit that contains the change, so a deploy of it is recorded; whether the two `billing-svc` containers are gone, `/api/billing/*` answers 404 and `billingdb` is intact was **not** inspected (documentation-only pass, no docker/DB access). **Unverified.** |
| Still open | Owner decisions D1-D8 (section 17); donation-row archive (section 6); notification-consumer and topic removal (section 9); root CI matrices still list billing-svc (section 8). |

Labels used below: **IMPLEMENTED** = in the tree; **TESTED** = a command was run and its result is in section 11 (source level / disposable containers only); **PENDING** = a production action that has not happened. Evidence labels from the review: **FACT** (seen in source or read from production), **INFER**, **UNVERIFIED**. All production numbers are dated 2026-12-07 read-only reads (`default_transaction_read_only=on`, `docker logs`, env **names** only; no secret value was printed).

---

## 1. Executive summary

* **billing-svc is not part of the supported architecture and no longer needs to run.** It is a prepaid-credit ledger (credit packages, INR purchases through Razorpay, per-membership monthly credit renewals, membership grace/suspension) with no callers, no traffic, no events and no business data. The word "subscription" occurs in its code once, in a comment (`app/config.py`).
* **IMPLEMENTED:** everything that made it *run, gate a deploy, be built, be routed, be scraped or be shown* was removed: compose service, Rust overlay, the five deploy lists and the health gate, per-deploy `billingdb` provisioning and role preflight, the edge-guard variable, the Jenkins image, the Caddy proxy (now a 404 tombstone in four Caddyfiles), the Prometheus scrape job, the web client, the operator-pricing page, `VITE_BILLING_BASE`, and a stale Rust-first policy exception.
* **Deliberately retained** (each with a removal condition, section 5): all billing-svc source (Python and Rust), `billingdb` and every migration, `billingdb` backups, the `billing.events.v1` topic and notification-svc consumers, the admin-dashboard credit readers, the exemptions feature, inert `BILLING_INTERNAL_*` config in auth-svc.
* **AEIV subscription architecture untouched:** `git diff` was empty for `services/auth-svc`, `rust-services/auth-svc` and every migration directory; 571 auth-svc subscription/deletion/backup tests ran in the sandbox: 564 passed, 7 skipped, 0 failed (the 7 skips were later run: section 11).
* **The first deploy of the change is itself the decommission:** `make prod-deploy` runs `compose up -d --remove-orphans`, which stops and removes the two replicas (section 8).
* **This does not make subscriptions operational** (that audit is a separate record: AEIV_SUBSCRIPTION_INTEGRATION.md, "Production-state record, 2026-12-07").

**Findings that changed the plan (not in the original brief):**

1. **The Kafka topic must stay while notification-svc subscribes to it.** `infra/kafka/create-topics.sh` records that a consumer group subscribed to a topic the broker lacks is handed empty assignments and silently stops creating every notification. **Correction 2026-12-07:** that total silent outage is the *pre-2026-11-20* behaviour. The deployed Go consumer (image `3d28c0ce`) drops a missing topic with a loud ERROR and keeps the others (`topics.go` `resolveSubscription`, commit `7ce8f244`). The decision to retain stands, on defence-in-depth grounds, not a certain outage (section 9).
2. **`scripts/ci/check-rust-first.sh` and three release tests encoded billing-svc.** After the compose change the Rust-first guard failed (stale exception) and 3 of 66 CI tests failed (assertions named `billing-svc`). Both fixed (section 11).
3. **The brief said auth-svc calls billing-svc for credit enforcement. The code does not.** `BILLING_INTERNAL_BASE`/`_TOKEN` are declared in auth-svc config (Python and Rust) and **read nowhere**; the only real coupling runs the other way (billing-svc calls auth-svc's exemption check, and billing-svc was its only caller).
4. **Caddy request logging is off**, so "0 edge hits" proves nothing; the valid evidence is billing-svc's own access log (section 3.0).
5. **A deploy's automatic rollback will not restart billing-svc** (service lists are expanded from the new Makefile); restoring it is an explicit action (section 14).
6. **A push to `Prod-Sid` auto-deploys the whole of `HEAD`** at one image tag; the retirement therefore cannot ship alone without a runtime-level procedure (section 15).
7. **The admin "trials" tile counts credit-product trials** (`cycle_status='trial'` in billingdb), not AEIV subscription trials; it is permanently 0/unavailable and misleading as subscription health (section 16).

---

## 2. Final architecture decision and the review behind it

| Brief's conclusion | Verdict | Evidence |
|---|---|---|
| billing-svc implements an obsolete prepaid-credit / credit-renewal system | **Confirmed** | `services/billing-svc/app/{ledger,renewal,membership_commitment}.py`; prod credit tables 0 rows |
| It does not own AEIV subscription management | **Confirmed** | `services/auth-svc/app/billing/events.py` and `rust-services/auth-svc/src/aeiv.rs` state "no network call ... no billing-svc involvement" (verified in the tree 2026-12-30); no auth-svc code path calls billing-svc |
| Subscription functionality exists in `auth-svc` | **Confirmed in source; not operational in prod at 2026-12-07** | `app/billing/*`, migrations 0033-0043 (later 0046-0047 for seat requests/attempts); operability record in the AEIV document |
| Migration 0014 disrupted the prod deploy | **Confirmed** | prod `support_donations` had 2 rows; 0014 `RAISE`s; fixed by `aa98ba6f` (section 7) |
| Keeping billing-svc creates unnecessary deploy dependencies | **Confirmed** | health gate, image build, DB provisioning, role preflight, edge guard, Caddy route, Prometheus job, Rust-first policy |

**Decision.** billing-svc is **decommissioned from deploy, edge, CI and client**. Its **data and source are kept** until the donation rows are archived and an observation window has passed; removal of the rest is staged (section 13), each step behind a condition that cannot be checked from the repository alone. The subscription system of record remains `auth-svc`; AEIV owns checkout, Razorpay and payment verification.

### 2.1 Premise correction and verdict evidence

billing-svc is *not* the subscription service. Evidence for "not required" (all FACT unless noted): it implements a different product (migration 0001, `app/*`); every subscription requirement is implemented and tested in auth-svc with its own tables and jobs; nothing calls its internal API (`/internal/v1/billing/*` has no caller anywhere); production `billingdb` held zero credit, ledger, purchase or membership rows (only 14 seed rows and 2 legacy donation rows, 2026-12-07); keeping it cost two rollbacks because its health is mandatory (2026-11-02 missing database; 2026-12-05 migration 0014; `docs/DEPLOY.md` records the first). Conditions: holds provided D1 is confirmed; removal is a staged project with enumerable coupling points, and must not touch the AEIV code that is also named "billing" inside auth-svc.

**Names that look like billing-svc but are the AEIV system and must not be removed:** `services/auth-svc/app/billing/*`, authdb `billing_*` tables (`billing_events`, `billing_notifications`, `billing_handover_tokens`, `billing_feed_checkpoints`, `billing_feed_replay`, `billing_sync_runs`), `scripts/billing-sync.sh`, `scripts/billing-deletion.sh`, `blisswork-billing-sync.timer`, rules `billing_sync.yml`/`billing_deletion.yml`, `BILLING_BACKUP_MANIFEST_*`, `BILLING_TRIAL_*`, the `/app/settings/billing` route.

### 2.2 Architecture at the review date (2026-12-07)

```
AEIV-billed subscriptions (ACTIVE; AEIV owns the money)
 Browser -> /app/settings/billing -> auth-svc /auth/billing/{status,handover,refresh}
   -> signed hand-over token -> AEIV checkout -> Razorpay -> AEIV
   <- signed webhook POST /v1/integrations/aeiv/billing/webhook ; signed pull GET /events, /subscriptions/{org}
 auth-svc (authdb): billing_events (inbox) -> snapshot_rules (payment evidence) -> organization_subscriptions,
   subscription_payments, subscription_transitions, complimentary_grants, billing_notifications,
   organization_deletion_jobs, aeiv_deletion_notices, billing_feed_checkpoints/replay, billing_sync_runs, billing_handover_tokens
 jobs (host timers -> docker exec): billing_sync (15 min), billing_deletion, purge_orgs
 outputs: Redis org-suspended flags -> shared authz guard + ws-gateway; auth.events "billing.notice" -> notification-svc/email-worker

Legacy credit system (separate, effectively idle)
 billing-svc x2 (billingdb) -- /api/v1/billing/* <- Caddy /api/billing/* <- only OperatorPricing.tsx (unlinked page)
   outbox -> Kafka billing.events.v1 -> notification-svc (passive consumer)
   /internal/v1/billing/* <- NOBODY calls it
   -> auth-svc /internal/v1/admin/exemptions/check   (billing -> auth direction only)
 auth-svc admin panel --read-only SQL--> billingdb (credit_ledger, credit_purchases, billing_accounts, org_membership_billing)
```
Target after retirement: auth-svc is the only subscription owner; `billing-svc`, `/api/billing`, `billing.events.v1` gone; `billingdb` dump retained as an archive; admin revenue/trial tiles re-sourced from authdb (`organization_subscriptions`, `subscription_payments`) **Proposed, not built**.

### 2.3 billing-svc responsibility inventory

Source: `services/billing-svc` (4,963 LOC app code, 13 live migrations + 1 deferred, 170 tests at review time). None of these needs its own service.

| Responsibility | Where | Used? | Duplicated elsewhere? |
|---|---|---|---|
| `GET /balance, /ledger, /balance/reconcile` | `routes/balance.py` | UI methods existed, no component called them; ledger 0 rows | no |
| Packages / pricing CRUD, `platform_operators` | `routes/packages.py`, `pricing.py` | only `OperatorPricing.tsx` (`/app/operator/pricing`, in no nav); `platform_operators` 0 rows so nobody could write | AEIV owns subscription prices |
| Purchase quote/create/retry/confirm | `routes/purchases.py`, `purchase_resolution.py` | **gated off** (`RAZORPAY_ENABLED=false`, `RAZORPAY_PURCHASES_ENABLED=false` by default); 0 purchases | no (the INR gateway is explicitly separate from AEIV) |
| Razorpay webhook receiver | `routes/razorpay_webhook.py` | 404 unless `RAZORPAY_DIRECT_WEBHOOK_ENABLED`; Caddy also 404s it; the merchant account's one registered webhook is AEIV's | no |
| Internal org/membership endpoints (`PUT /orgs/{id}/init`, `POST/DELETE /orgs/{id}/memberships/{user}`; 402 if credits short) | `routes/internal.py`, `membership_commitment.py` | **no caller anywhere**; 0 rows in `org_membership_billing`/`org_billing_state` | seats are enforced by auth-svc `entitlement.py` |
| Monthly renewal, grace, membership suspension | `renewal.py`, `jobs/run_renewals.py` | **never scheduled**; 0 runs | name collision only (AEIV grace/suspension is auth-svc `state_machine.py`) |
| Purchase reconciliation | `reconciliation.py`, `jobs/run_reconciliation.py` | only a *staging* timer exists | no |
| Outbox -> `billing.events.v1` | `outbox_poller.py` | poller ran; outbox empty; kinds `grace_started`, `suspended`, `low_balance` | no |
| Exemption check client | `exemptions.py` | calls auth-svc; fail-open | n/a |
| Boot-time migrations | `db.py` | ran every start; **cause of the 2026-12-05 rollback** (0014) | n/a |

Flags (names/defaults): `RAZORPAY_ENABLED=false`, `RAZORPAY_PURCHASES_ENABLED=false`, `RAZORPAY_DIRECT_WEBHOOK_ENABLED=false`, `BILLING_INTERNAL_TOKEN` (required in prod), `AUTH_INTERNAL_BASE/TOKEN`. No "renewals enabled" flag exists: the job is simply unscheduled. Live `.env.prod` values: UNVERIFIED (not read).

### 2.4 Database ownership matrix (production row counts, 2026-12-07)

| DB.table | Owner | Rows | Disposition |
|---|---|---|---|
| authdb `organization_subscriptions` | auth-svc | 2 | keep (system of record) |
| authdb `billing_events`, `subscription_payments`, `billing_notifications`, `billing_handover_tokens`, `organization_deletion_jobs`, `aeiv_deletion_notices`, `billing_feed_checkpoints`, `billing_feed_replay`, `billing_sync_runs` | auth-svc | 0 each | keep |
| authdb `subscription_transitions` / `complimentary_grants` | auth-svc | 1 / 1 | keep |
| authdb `orgs.plan` (0006) | auth-svc | n/a | ignored (documented retired); leave |
| billingdb `billing_accounts`, `credit_ledger`, `credit_packages`, `credit_purchases`, `credit_purchase_attempts`, `org_billing_state`, `org_membership_billing`, `billing_renewal_runs`, `membership_renewal_runs`, `org_low_balance_alert_state`, `fx_rate_cache`, `outbox`, `platform_operators` | billing-svc | **0 each**; auth-svc admin panel reads read-only | archive (empty) then retire |
| billingdb `billing_pricing` | billing-svc | 14 (seed) | archive |
| billingdb `support_donations` (+ transitions/refunds/disputes/provider_events in later migrations) | removed feature | 2 pending rows (donor data) | archive with owner decisions (section 6) |
| billingdb `schema_migrations` | billing-svc | ledger at 0011 | preserve in the archive dump |
| authdb donation tables / 0036 tokens | removed | dropped by auth 0043 | done |

Is anything in billingdb authoritative for subscriptions, payments or audit? **No** (FACT). Another service depends on billingdb only through the auth-svc admin dashboard (read-only, fail-soft) and the backup tooling (sections 3.B, 6).

### 2.5 Duplicated functionality

| Concern | billing-svc | auth-svc | Competing source of truth? |
|---|---|---|---|
| Renewal cycle | per-membership credit renewals (never ran) | AEIV period from signed events | no, the credit one is inert |
| Grace/suspension | membership grace (`grace_period_days`, 7) | org grace/suspension from `period_end` | **name collision**, no data overlap |
| Seat limits | role-based credit cost, 402 on shortfall (uncalled) | `member_limit` seat rule | no, only auth-svc is enforced |
| Money records | `credit_purchases` (empty) | `subscription_payments` | no |
| Billing notifications | `billing.events.v1` -> notification-svc | `billing.notice` on `auth.events` | separate topics |
| Razorpay | direct INR flow (flag-off; shared merchant account; AEIV owns the webhook) | none (AEIV only) | **latent hazard:** enabling the direct flow would open a second payment path on AEIV's merchant account |

### 2.6 Options compared

| Option | Verdict and reason |
|---|---|
| A. Keep billing-svc (restricted) | Rejected unless the owner revives the INR credit product (no repo document plans it): one more service, DB, role, two replicas, route, scrape job, CI lane for zero data; boot-time migrations already caused a rollback; extra internal-token surface; latent second Razorpay path; a crash-looping billing-svc rolled back unrelated releases twice. |
| **B. Subscriptions in auth-svc (status quo) and retire billing-svc** | **Chosen.** Needs no code moved; the work is retiring billing-svc and its coupling points. Single owner, one DB, seat and suspension checks stay in-process. |
| C. New subscription service | Rejected: no justification (logic is small, bound to org membership, RLS and the Redis flag in `authdb`; low volume; adds a cross-service hop on invite/member-add and distributed transactions for seat checks; highest migration risk). |

### 2.7 Risks and evidence gaps recorded at review

1. D1 (abandonment of the credit product) is assumed, not documented. 2. The 2 donor rows need owner decisions (section 6). 3. **UNVERIFIED:** Rust billing-svc and Rust notification-svc test bodies (names/config only were read). 4. **UNVERIFIED:** live `.env.prod`. 5. The subscription system was source-complete but not operationally proven on the production host (0 `billing_events`, `subscription_payments`, `billing_sync_runs`; no billing-sync/deletion/org-purge timers; one expired-trial organisation never advanced): recorded in the AEIV document, independent of billing-svc. 6. Facts about "what prod runs" came from containers and database, not `HEAD`: production ran `3d28c0ce`, `HEAD` differed (donation removal, migrations 0040-0043). 7. Running billing-svc `HEAD` 0012 would have added empty donation tables; removing the service made that moot.

---

## 3. Complete dependency inventory

Classification: **RN** remove now · **RT** retain temporarily · **RP** retain permanently · **XC** requires external confirmation. Statuses are as implemented in the tree; rows marked "(corrected 2026-12-30)" differ from the 2026-12-07 text.

### 3.0 Production evidence (2026-12-07; read-only)

| Check | Result | Caveat |
|---|---|---|
| Running replicas | `task-board-prod-billing-svc-1/-2`, image `3d28c0ce`, created 2026-12-05 07:21, healthy | |
| Requests served | 16,132 / 16,133 `GET /readyz` per replica, **0 other requests** | window = since start 2026-12-05 07:22, about 45-47 h; uvicorn access logging on |
| Edge traffic to `/api/billing` | **no inference possible** | Caddy logged 27,419 lines/7 d, **0 request access lines**: access logging is off |
| `billingdb` | 17 tables, all empty except `billing_pricing` 14, `support_donations` 2, `schema_migrations` 11; 3 foreign keys | exact `count(*)` for the key tables |
| Applied migrations | highest **0011**; 0012 and 0013 never applied | |
| Outbox | 0 rows (0 unpublished) | |
| `billing.events.v1` | 12 partitions, **sum of end offsets = 0** (never published) | `kafka-get-offsets.sh` inside the prod broker |
| Connections to `billingdb` | none standing in 3 samples (4 transient `billing_user` connections in one earlier sample) | readers attributed from code |
| `BILLING_DATABASE_URL` | set in `.env.prod` and inside running auth-svc | name only; value never printed |
| Kafka consumer group `notification-svc` | Stable, 2 members, assigned on all four topics (task, auth, messaging, billing events), 12 partitions each, **lag 0** | Go build deployed; Rust port not deployed |

### 3.A Runtime service

| Item | Reference | Finding | Class | Action |
|---|---|---|---|---|
| Compose service (2 replicas) | `docker-compose.prod.yml` `billing-svc:` | no service `depends_on` it; Caddy referenced it only via the Caddyfile upstream | RN | **IMPLEMENTED** removed; tombstone comment left (verified 2026-12-30) |
| auth-svc env | `BILLING_INTERNAL_BASE: http://billing-svc:8010` | no call site (Python or Rust auth-svc) | RN | **IMPLEMENTED** removed |
| Rust overlay | `docker-compose.rust.d/billing-svc.yml` | would define a half-service if named in `RUST_SERVICES` | RN | **IMPLEMENTED** deleted (absent 2026-12-30); naming it in `RUST_SERVICES` dies at the existing "overlay does not exist" check |
| Rust crate + workspace member | `rust-services/billing-svc`, `rust-services/Cargo.toml` (member still listed), `Cargo.lock` | not deployed; removal needs a Rust compile | RT | retained; `DECOMMISSIONED.md` |
| Staging stack | profile **`billing-staging`** of `docker-compose.yml` (services `billing-staging-postgres`, `billing-svc-staging`; own Postgres, no Kafka, Razorpay test mode), `infra/systemd/blisswork-billing-reconciliation-staging.{service,timer}`, `scripts/run-billing-reconciliation.sh`, `services/billing-svc/.env.staging.example` | isolated; no production data; not part of prod. **(corrected 2026-12-30: the standalone `docker-compose.billing-staging.yml` no longer exists; it was folded into `docker-compose.yml` by the compose consolidation, commit `b99459f9`. `.env.staging.example` still exists today although the consolidation had planned to remove it as a fifth env template; its variables were also folded into `.env.example` as placeholders.)** | RT | retained with the source; delete together |
| Compose composition | `scripts/check-resource-policy.py` globbed `rust.d/*.yml` over prod | would have broken had the overlay stayed | n/a | TESTED |

### 3.B Database

| Item | Finding | Class | Action |
|---|---|---|---|
| `billingdb` and role `billing_user` | 2 historical donation rows + 14 pricing seeds; a restore point | **RT** | **not touched** |
| Writers | billing-svc only (now off deploy) | n/a | n/a |
| Readers | auth-svc admin dashboard, read-only via `BILLING_DATABASE_URL`: `app/admin/{billing,db,alerts,routes}.py`; Rust `adminsrc.rs`/`admin_reads.rs`/`admin_ops.rs`; degrade to "unavailable", never zeros | RT | retained |
| Per-deploy provisioning | `Makefile deploy_provision_db` called `scripts/create-billing-db.sh` every deploy | RN | **IMPLEMENTED** call removed; script kept with a RETIRED banner (recreates an empty DB + role only if the service is restored) |
| Role preflight | `scripts/preflight-db-roles.sh` required `billingdb`/`billing_user` | RN | **IMPLEMENTED** entry removed; a deploy no longer fails if the database is absent |
| Fresh-volume init | `infra/postgres/init/01-create-databases.sql`, `02-create-roles.sh` | RT | retained (creates an empty DB on a new volume) |
| Backups | `scripts/backup-db.sh` (`DATABASES=` list), `scripts/restore-test.sh` (`DBS=`, `SERVICE_ROLES=`), `scripts/ci/backup-restore-selftest.sh`, `docs/BACKUPS.md` list `billingdb` | **RT** | retained: data not proven unneeded (2 donation rows) |
| Org-deletion backup gate | `services/auth-svc/app/billing/backup_verification.py` `REQUIRED_DATABASES` includes `billingdb`; pinned to the two scripts by a test | **RT** | **deliberately untouched**: part of the AEIV deletion safeguard. See "Obsolete coupling" in section 16 |
| Donation archive tooling | `tools/donation-archive/*` reads `services/billing-svc/{migrations,migrations-deferred}` | RT | retained; it is how 0014 gets applied |

### 3.C Migrations

| Item | Finding | Class |
|---|---|---|
| `migrations/0001-0013`, `rollback/*.sql` | history and checksums preserved; **zero migration files changed** | RP |
| `migrations-deferred/0014_remove_donation_schema.sql` | not seen by either runner (section 7) | RT |
| Runners | Python `db.py` globs `MIGRATIONS_DIR.glob("*.sql")` (non-recursive); Rust `bliss-db/src/migrate.rs` reads `*.sql` in one directory; both images `COPY .../migrations` only | nothing runs at boot any more |

### 3.D Reverse proxy and frontend

| Item | Finding | Class | Action |
|---|---|---|---|
| `/api/billing/*` proxy in 4 Caddyfiles (`Caddyfile`, `.internal` x2 site blocks, `.internal.proposed` x2, `.waf`) | proxied to `billing-svc:8010` | RN | **IMPLEMENTED** replaced by `handle /api/billing/* { respond 404 }` so a stale client gets a clean 404, not the SPA `index.html` (verified in all four files 2026-12-30) |
| `@rzdirect` deny (`*/webhooks/razorpay*` -> 404) | defence in depth: AEIV owns the one Razorpay webhook | **RP** | kept, comment reworded |
| AEIV webhook route `@aeivwebhook /api/v1/integrations/aeiv/billing/webhook` | not under `/api/billing` | **RP** | untouched, present |
| `OperatorPricing` route + page + test | reachable only by typing `/app/operator/pricing`; managed credit pricing/packages | RN | **IMPLEMENTED** deleted (absent 2026-12-30) |
| `BillingClient`, 13 `ApiClient.billing*` delegates, 7 `Billing*DTO`s, `qk.billing*`, `billingBase`, `VITE_BILLING_BASE` (web Dockerfile, `main.tsx`, `.env.prod.example`, Makefile edge guard) | only consumer was `OperatorPricing` | RN | **IMPLEMENTED** deleted (`billingClient.ts` absent 2026-12-30) |
| `Rail.tsx` "billing" indicator, `/app/settings/billing`, `Subscription` route | AEIV subscription status from auth-svc | **RP** | untouched |
| `billing` i18n namespace (7 locales) + mobile `i18n/index.ts` require | only `OperatorPricing` used it; held to parity by `check-locales` | RT | retained as dead strings |
| Admin UI Revenue/Credits/Trials/Currency, availability banners | read billingdb via auth-svc; "unavailable" if absent | RT | retained; one sentence in `OpsIntegrationsSection.tsx` corrected ("AEIV owns checkout and Razorpay") |

### 3.E CI/CD and infrastructure

| Item | Class | Action |
|---|---|---|
| Makefile `DEPLOY_BUILT_SERVICES / DEPLOY_SHA_IMAGES / DEPLOY_HEALTH_SERVICES / DEPLOY_CORE_SERVICES / DEPLOY_CORE_HEALTH_SERVICES` | RN | **IMPLEMENTED** removed (no `billing` in the lists; verified 2026-12-30) |
| Container health gate | RN | follows from the lists |
| `Jenkinsfile` `IMAGES['billing-svc']` | RN | **IMPLEMENTED** removed; `Makefile.release` derives from `DEPLOY_SHA_IMAGES` |
| `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` `billing-svc` | RN | **IMPLEMENTED** removed (the guard called it a stale entry) |
| `scripts/ci/pipeline.test.mjs` | RN | **IMPLEMENTED** 6 assertions/fixtures repointed to `telemetry-svc`; `release-manifest.test.mjs` keeps `billing-svc` only as an arbitrary label in a self-contained fixture |
| `infra/observability/prometheus.yml` job `billing-svc` | RN | **IMPLEMENTED** removed |
| Alert rules | RP | none were billing-svc-specific; `billing_sync.yml`, `billing_deletion.yml`, `backup.yml` are AEIV/auth-svc and untouched; `eventpipeline.yml` comment corrected |
| systemd | n/a | no billing-svc unit installed on prod; staging units retained |
| `tools/dev/python-svc-sandbox.sh` lists billing-svc | RT | retained |
| Outer-repo `.github/workflows/ci.yml` (git root) | RT | **still lists billing-svc in 4 matrices** (unit tests, integration, Trivy image scan which *builds* the image, pip-audit; 2026-12-30). Harmless while the source exists; **breaks if the source is deleted**. Not edited by the decommission because another work stream rewrote the same file |
| Cargo workspace / lockfile | RT | untouched |

### 3.F Kafka, notifications and cross-service calls

| Item | Finding | Class |
|---|---|---|
| Producer of `billing.events.v1` | billing-svc outbox only (`outbox_poller.py`, `ledger.py`, `renewal.py`); no other producer | RN (disappears with the service) |
| Topic creation | `infra/kafka/create-topics.sh` (`create "billing.events.v1"`) | **RT**: comment updated; must stay until the consumer is removed |
| Consumers | Go `notification-svc/internal/consumer/{billing.go,topics.go}`, `internal/events/events.go` (`TopicBilling`); Rust `notification-svc/src/{consumer,events,topics}.rs` | **RT** |
| `GET /internal/v1/orgs/{id}/admins` in auth-svc | built for that consumer | RT |
| `auth.events` `billing.notice` (AEIV notices) | not billing-svc | **RP** |
| billing-svc -> auth-svc `POST /internal/v1/admin/exemptions/check` | `billing-svc/app/exemptions.py`; endpoint `auth-svc/app/admin/internal.py`; only caller is billing-svc | RT / **XC** (owner question on exemptions, section 16) |
| auth-svc inert config | `billing_internal_base/token` (`config.py:85-86`; Rust `config.rs`) | RT (inside the AEIV protection boundary). Production boot validation rejects a base without a token (`config.py:349`; corrected 2026-12-30: was `:300`) |

### 3.G Documentation, templates, secrets references

| Item | Action |
|---|---|
| `.env.prod.example` | **IMPLEMENTED** removed `VITE_BILLING_BASE`, `BILLING_INTERNAL_TOKEN`, `RAZORPAY_*` (read only by the retained staging stack); `BILLING_DATABASE_URL` kept and re-documented (auth-svc admin reads); real `.env.prod` untouched |
| `README.md`, `docs/DEPLOY.md`, `docs/KEY-ROTATION.md`, `docs/operations/memory-reservations.md` | corrected where they instructed a step that no longer exists (KEY-ROTATION: `BILLING_INTERNAL_TOKEN` has no reader, remove it from `.env.prod` once the decommission sequence in section 13 is complete) |
| `services/billing-svc/DECOMMISSIONED.md`, `rust-services/billing-svc/DECOMMISSIONED.md` | new notices (mention the `billing-staging` profile) |
| Dated audit/incident/evidence documents | left as historical record |

---

## 4. Files and services changed (decommission change set)

35 tracked files (31 modified, 4 deleted) + 2 new notices; 135 insertions, 1,025 deletions at 2026-12-07 (a later status read gave +241/-1031 after other sessions' edits entered the count). Services whose deployment changes: **billing-svc (removed)**, **caddy** (route), **web bundle** (client code removed), **prometheus** (config). No other service's code changed.

* **Deploy/compose:** `docker-compose.prod.yml`, `docker-compose.rust.d/billing-svc.yml` (deleted), `Makefile`, `Jenkinsfile`, `scripts/preflight-db-roles.sh`, `scripts/create-billing-db.sh` (banner only).
* **Edge/monitoring/Kafka:** `infra/caddy/{Caddyfile,Caddyfile.internal,Caddyfile.internal.proposed,Caddyfile.waf}`, `infra/observability/prometheus.yml`, `.../rules/eventpipeline.yml` (comment), `infra/kafka/create-topics.sh` (comment). `Caddyfile.internal.proposed` is another session's proposal (turns ACME off); only its billing route blocks and comments were changed.
* **Frontend:** deleted `packages/app/src/routes/OperatorPricing.{tsx,test.tsx}`, `packages/shared/src/api/billingClient.ts`; edited `packages/app/src/{App.tsx,platform.ts}`, `lib/{queryKeys.ts,runtime.tsx,routeTitles.test.ts}`, `features/admin/OpsIntegrationsSection.tsx`, `packages/shared/src/api/{client.ts,core.ts}`, `types/domain.ts`, `apps/web/{Dockerfile,src/main.tsx,src/prodCsp.test.ts}`.
* **Policy/tests/docs:** `RUST_APPROVED_EXCEPTIONS.txt`, `scripts/ci/pipeline.test.mjs`, `.env.prod.example`, `README.md`, `docs/DEPLOY.md`, `docs/KEY-ROTATION.md`, `docs/operations/memory-reservations.md`; new `services/billing-svc/DECOMMISSIONED.md`, `rust-services/billing-svc/DECOMMISSIONED.md`.

## 5. Files and components deliberately retained

| Retained | Why | Removal condition |
|---|---|---|
| `services/billing-svc/**`, `rust-services/billing-svc/**`, Cargo member | rollback source; donation archive tooling reads its migrations; the `billing-staging` profile builds it; Rust removal needs a compile | after section 13 step 9 |
| `billingdb`, role `billing_user`, init SQL, backup scripts, `REQUIRED_DATABASES` | 2 donation rows; restore point; AEIV deletion gate requires the full set | after archive + owner retention decision (and the lockstep backup-contract change in section 16) |
| Migrations 0001-0013, `migrations-deferred/0014`, `rollback/*` | history/checksums; 0014 applied by the archive tool; checksums file `py_migration_checksums.json` and `rust-services/crates/bliss-db/tests/migrate_pg.rs` depend on them | never rewrite; remove with `billingdb` |
| `billing.events.v1` topic + notification-svc consumers + auth-svc org-admins endpoint | removing the topic while subscribed risks notifications | after consumer removal is built and tested on a Go+Rust host, then the topic (section 9) |
| Admin credit/revenue/trial readers + UI; exemptions feature | graceful "unavailable"; owner may want them gone | owner decision D1/D3 |
| `billing` locale namespace, mobile require | dead strings only | with source removal |
| auth-svc `billing_internal_*` config; `/internal/v1/admin/exemptions/check` | inside the AEIV boundary; owner question on exemptions | owner decision |
| Staging profile, staging systemd units, reconciliation script, `.env.staging.example` | isolated; go with the source | with source removal |
| `@rzdirect` Caddy deny rule | defence in depth | keep |
| `scripts/create-billing-db.sh` | recreates an empty DB if the service is restored | with source removal |

## 6. Database preservation and the historical donation records

* **Nothing is dropped, altered or migrated.** `billingdb` stays on the Postgres volume, in the `backup-db.sh` set and in the deletion backup gate. A deploy no longer provisions or checks it, so it can exist untouched indefinitely without gating anything. It is dropped only after: archive verified, retention decided, observation window clean, and a restore test of the archive.
* **Donation records, read-only inspection 2026-12-07** (supersedes the "counts Unknown" in DONATIONS.md; no personal or payment values are recorded here). `billingdb.support_donations`: **2 rows**, both `pending`, created 2026-11-03 12:38:27 and 2026-11-20 12:29:58 UTC (ids `01a1a16b...`, `01a1f8ef...`), `updated_at` 2026-11-25 11:11:01 for both = the time migration 0011 was applied (so 0011, not a user, last touched them). Both are abandoned checkouts: never paid, no gateway order or payment id, `completed_at` unset. `user_id`, `org_id`, `idempotency_key`, `receipt` are non-null; `amount_minor` is generated. 22 columns: `id, user_id, org_id, amount_usd, amount_inr_paise, fx_rate, status, idempotency_key, receipt, gateway_order_id, gateway_payment_id, created_at, completed_at, payment_provider, currency, amount_minor, aeiv_order_id, aeiv_version, payment_reference, amount_refunded_minor, updated_at, last_synced_at`. `support_donation_transitions` 0 rows (1 FK to the table above). authdb: `billing_events WHERE event_type LIKE 'donation.%'` = 0; `billing_handover_tokens WHERE purpose='donation'` = 0. `support_donation_refunds/_disputes/_provider_events` **do not exist** in production (billingdb ends at 0011).
* **The 2 rows stay pending and unpaid; never mark them paid.** Owner decisions open (retention period, encryption/key custody, signing, archive location, second copy, named operators): the register and the tool procedure are in [DONATIONS.md](DONATIONS.md) ("Archive and schema-removal procedure") and [`tools/donation-archive/README.md`](../../tools/donation-archive/README.md) (`inventory -> export -> verify -> readback -> remove -> restore`); `remove --execute` is **not** to be run until those are decided.
* **Deltas to that procedure recorded here:** (a) expected `inventory` result on the production schema: `support_donations` 2, transitions 0, auth `donation.%` events 0, handover tokens 0, refunds/disputes/provider-events absent; any other count stops the procedure. (b) The tool handles absent tables (`table_absent`), but **that path has not been exercised against the production schema (0011)**, only against disposable PostgreSQL. (c) Record the hash of `SHA256SUMS` itself out of band (outside the archive directory); sign `manifest.json` detached with a data-protection-owner key (none identified in the repository); restore the archive into a **disposable** database and re-verify, never into production. (d) The tool does not encrypt; either an encrypted volume or the organisation's backup mechanism (`BACKUP_ENCRYPTION_KEY`, see [BACKUPS.md](../BACKUPS.md)). (e) Retention is **unresolved**: the only stated period is the 14-day *backup* retention (`BACKUP_KEEP_DAYS`), which does not govern a permanent archive; no legal period is documented and none is invented here.
* **Single point of failure (2026-12-07, from the AEIV operability audit; not re-verified):** no scheduled backups ran on the host (one-off dump 2026-11-25), so these 2 rows had no independent copy. An authorised export before the first deploy removes it at zero production risk. Before any production step also take `pg_dump` of `billingdb` with a checksum, stored off the Postgres volume (section 13 step 2).

## 7. Migration 0014 handling

* `aa98ba6f` (2026-12-05) moved `0014_remove_donation_schema.sql` to `services/billing-svc/migrations-deferred/`. **Keep it:** it keeps the destructive drop out of `migrations/` for any future restore, `tools/donation-archive` applies it from there, and its tests assert that layout.
* **Can a runner still execute 0014? No** (non-recursive glob / single-directory read; images copy `migrations` only). Verified by reading code, not by running a runner.
* After the decommission nothing runs billing-svc migrations at all. Prod was at **0011**; 0012 (drops and re-adds CHECK constraints on donation tables) and 0013 (outbox lease columns) were unapplied and contain no row-destroying statement; they would apply only if the legacy service were restored from the tree.
* The deploy that crash-looped (`56f4525a`, 2026-12-05) cannot recur from billing-svc: it is no longer deployed, with or without `aa98ba6f`.

## 8. CI/CD and deployment behaviour

* Deploy lists, health gate, image build/SHA list, `deploy_provision_db` (now only the read-only role preflight), edge guard: sections 3.E and 3.B.
* **Deploy behaviour to expect:** the first `up -d --remove-orphans` stops and removes `billing-svc-1/-2`; health gates stop waiting for them; Caddy is recreated with the tombstone (validated by `deploy_caddy_validate`, reproduced against all four files); the web bundle rebuilds without the billing client. Prometheus config loses the job (no Prometheus runs on the host). auth-svc is recreated (its env changed).
* **Image retention:** `deploy_prune_old_images` iterates only managed images, so existing `task-board/billing-svc:*` images (`3d28c0ce` running, `56f4525a`, `63ecf26b`, `latest` at 2026-12-07) are **no longer pruned**; they stay for rollback and consume disk until removed deliberately. Do not prune `3d28c0ce`.
* **Outer-repo CI** still builds/tests/scans billing-svc (section 3.E): cosmetic until the source is deleted.
* Two pre-existing CI findings at 2026-12-07 are, by reading the tree on 2026-12-30, **no longer present**: `check-jenkins-images.mjs` reported 4 problems because the messaging-svc and notification-svc image `paths` lacked `services/shared/workermetrics/` (both `paths` now contain it); `scripts/restore-test.sh` no longer passes `--memory 2g` (the resource policy forbids explicit caps). The checkers were **not re-run** (**Unverified**).

## 9. Kafka and notification impact

* **No effect on AEIV notifications by construction:** `auth.events`/`billing.notice` (kind `SUBSCRIPTION_NOTICE`, `billingnotice.go`) and the consumer group are untouched; credit events arrive on `billing.events.v1` (kinds `MEMBERSHIP_GRACE_STARTED`, `MEMBERSHIP_SUSPENDED`, `MEMBERSHIP_LOW_BALANCE`, `billing.go`), separate topics and code paths. Nothing can produce the credit kinds now.
* Producer gone; topic empty (all 12 offsets 0); consumer idle exactly as before.
* **Missing-topic behaviour (corrected 2026-12-07):** the deployed Go consumer drops a topic the broker lacks from the subscription with a loud ERROR, and `watchMissingTopics` restarts the process when it appears (`topics.go` `resolveSubscription`, commit `7ce8f244`). Unit tests `TestSplitSubscribableDropsOnlyTheMissingTopic` and `...NeverReturnsAnEmptySubscription` pass; the broker-backed tests (`TestResolveSubscriptionAgainstARealBroker`, `TestWatcherRestartsOnceAMissingTopicAppears`) **skip without Kafka and were not run**; runtime topic deletion was not tested; production notification-svc logs had 0 "topics missing" lines. The `create-topics.sh` comment ("silently stops all notifications") records the real 2026-10-21..11-20 incident that preceded the guard and is left as is.
* **Decision:** do not remove the topic or the consumers now (defence in depth; untested removal path in Go + Rust; Rust equivalent not deployed). **Required order when the owner decides:** remove consumer code in Go and Rust -> verify on a host with a broker -> deploy -> observe group healthy -> only then delete topic creation/topic. Never remove them in isolation.

## 10. AEIV subscription protection analysis

**Mechanical proof.** `git diff` was empty for `services/auth-svc`, `rust-services/auth-svc`, `services/*/migrations*`, `rust-services/*/migrations*`; nothing under `services/auth-svc/app/billing/*` was opened for edit.

| Capability | Owner (untouched) |
|---|---|
| Checkout hand-over; authenticated BlissWork->AEIV requests | `app/routes/billing.py`, `app/billing/aeiv_client.py`, `app/billing/signing.py` (`AEIV_API_SECRETS`) |
| Authenticated AEIV->BlissWork events; idempotency; replay protection | `app/routes/aeiv_webhook.py`, `app/billing/events.py`, `app/jobs/billing_sync.py` (`AEIV_EVENT_SECRETS`, inbox, feed checkpoints/replay) |
| Purchase confirmation / payment evidence | `app/billing/snapshot_rules.py` (migration 0041) |
| Activation, renewal, durations, start/expiry | `app/billing/{state_machine,lifecycle,policy}.py` |
| Purchased seats | `app/billing/entitlement.py` |
| Complimentary subscriptions | `app/billing/complimentary.py`, `app/jobs/grant_complimentary.py` (0034) |
| Expiry notices, grace, suspension | `app/billing/{scheduler,notify,suspension}.py`, `app/authz_publish.py` |
| Deletion eligibility, backup verification, destructive-operation safeguards | `app/billing/{deletion,backup_verification,aeiv_deletion_notice}.py`, `app/jobs/{billing_deletion,purge_orgs}.py` (0042) |
| Subscription history and audit | tables from migrations 0033-0043 |
| Frontend | `Subscription` route, `Rail` billing indicator, `useSubscription` |
| Monitoring | `billing_sync.yml`, `billing_deletion.yml`, `backup.yml` |
| Caddy | `@aeivwebhook` and its 1 MB cap |

**Behavioural proof (sandbox, disposable DB):** 571 tests in 33 files: 564 passed, 7 skipped, 0 failed; the 7 skips (`test_backup_real_artifacts.py`) were run afterwards (section 11, item 1). **What this does not prove:** that subscriptions work in production; at 2026-12-07 they could not (AEIV document, operability record), which is neither caused nor cured by this work.

## 11. Test commands and results (2026-12-07; run from `Bliss-Work/Bliss-Work`; source level and disposable containers only)

| # | Command | Result |
|---|---|---|
| 1 | `scripts/ci/backup-restore-selftest.sh` (disposable Postgres 17 on an internal network, real `backup-db.sh`/`restore-test.sh`, auth-svc verifier + deletion executor against the real artifacts, uid 10001 read-only mount) | **45 passed, 0 failed**, ~6 min; `test_backup_real_artifacts.py` **7 passed**; leaves 0 containers/networks/volumes, writes no env file |
| 2 | `docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml config --quiet` (base and registry modes) | exit 0; **0** `billing-svc` references |
| 3 | `caddy validate` (same invocation as `deploy_caddy_validate`, `--network none`) x4 files; `caddy adapt` of `Caddyfile.internal` | all valid; no `billing-svc` upstream; both `/api/billing/*` routes `static_response 404`; AEIV webhook matcher present |
| 4 | `promtool check config` (`prom/prometheus:latest`) | valid; 12 rule files (`v2.55.1` rejected an existing `fallback_scrape_protocol`: version mismatch, not this change) |
| 5 | `node infra/observability/tests/prometheus-discovery.node.mjs` | 1/1 |
| 6 | `node --test scripts/ci/{pipeline,release-manifest,check-prod-csp}.test.mjs` | **66/66** (63/66 before 3 fixtures were repointed) |
| 7 | `bash scripts/ci/check-rust-first.sh` and `.test.sh` | OK (12 services, 6 defaults, 6 exceptions); self-test 23/23 (22/23 before removing the stale exception) |
| 8 | `python3 scripts/check-resource-policy.py` | 17 pass, 1 fail then pre-existing (`restore-test.sh --memory 2g`, now absent: section 8) |
| 9 | `node scripts/check-jenkins-images.mjs` | 4 pre-existing problems, identical before/after (now believed fixed: section 8) |
| 10 | `tsc --noEmit` in `packages/shared`, `packages/app`, `apps/web`; `eslint` on changed files | clean before and after |
| 11-13 | `vitest run`: `packages/shared` 302/302; `packages/app` 2,785/2,785; `apps/web` `src/prodCsp.test.ts` 27/27 (needed `--configLoader runner` because root-owned `apps/web/node_modules/.vite-temp` caused `EACCES`; that directory is user-owned on 2026-12-30) | pass |
| 14 | `bash -n` on edited scripts; `make -pn` variable parse | OK; parsed deploy lists contain no `billing` |
| 15 | `tools/dev/python-svc-sandbox.sh auth-svc ...` 33 files | **571 tests: 564 passed, 7 skipped, 0 failed** |
| 16 | Go tests, `golang:1.26`, offline (`--network none`, `GOPROXY=off`, module cache read-only), `notification-svc` | `consumer`, `db`, `httpapi`, `outbox`, `push` **ok**; broker/DB-backed tests (`TestBillingEvent_*`, `TestBillingNotice_*`, real-broker topic tests) **SKIP** without services. No Go source changed: a no-regression check only |
| 17 | `docker buildx build --check` of `apps/web/Dockerfile` | same 2 `SecretsUsedInArgOrEnv` warnings before and after |

**Not run, and why:** any Rust build/test (no Rust file changed; this VM was powered off by the hypervisor under Rust load; needs a non-prod host); docker image builds (never build on this host); production `vite build`; browser/Playwright (none installed); Jenkins; any real deploy; billing-svc's own Python tests (service unchanged). Two `test_org_lifecycle_purge_race.py` tests fail with `CryptoError: cryptor not initialized` when run *alone* and pass in the full run (order-dependent, unrelated). **Regressions found: none**; 3 tests and 1 guard failed *because of* the change and were fixed within it.

## 12. Remaining blockers and external dependencies (2026-12-07; owner decisions are consolidated in section 17)

1. Owner sign-off that the INR prepaid-credit product is abandoned (D1; "unused for 45 h of logs and a database with no credit rows" is the evidence).
2. **Razorpay dashboard and AEIV** (unverifiable from the repository): that no webhook or integration points at BlissWork's `/api/billing/...` or `/webhooks/razorpay`; AEIV is stated to own the single registered webhook.
3. Disposition of the 2 donation rows (section 6).
4. A verification host with Go and Rust to remove the notification consumers, plus a non-prod build host for images/CI gates: **none exists** (docker context lists only the local daemon; no SSH config; `infra/deploy/targets.conf` lists an unreachable VPS and the production host's own target; no `gh`; no registry). A safe host needs 16+ GB RAM, 100+ GB disk, Docker, Go 1.26, Rust 1.90, Node, no route to production credentials, an isolated network.
5. `git push` to `Prod-Sid` auto-deploys (section 15); commit structure and push moment are the owner's.
6. Subscription operability is separate and still blocked (AEIV document); do not bundle it with a billing deploy.
7. The exemptions feature lost its only machine caller (D3).
8. The live web bundle keeps the old client until `web-builder` rebuilds it; harmless (the route only 404s).

## 13. Production decommission sequence (recommended; **none of it performed**)

Principle (from the review's staged strategy): each release removes *one layer*, keeps `billingdb` intact, and stays rollback-compatible with the previous image, because `deploy_rollback` does `git reset --hard` to the last-good SHA, so the previous tree must still be able to run against the current databases. The credit/purchase surface being flag-off means no payments are in flight. Independently of this sequence, the deploy-blocking migration problem is already fixed by `aa98ba6f` (0014 deferred); do not couple it to the removal.

0. Owner sign-off (section 12.1-2). Decide the commit/push approach; remember push = deploy.
1. **Re-verify evidence immediately before:** replica access logs (no non-readyz requests), `billingdb` row counts, outbox 0, `billing.events.v1` offsets 0, `kafka-consumer-groups` shows notification-svc assigned on all four topics.
2. **[AUTH] Back up first:** `pg_dump` of `billingdb` + `sha256`, stored off the Postgres volume; `tools/donation-archive export` + `verify` (not `remove`).
3. **Pin rollback artifacts [WRITE]:** `docker tag task-board/billing-svc:3d28c0ce task-board/billing-svc:pre-decommission` (record image IDs); confirm `.deploy/last-good`.
4. **Gate in CI** on a build host: the tests in section 11 plus a real image build and `caddy validate` with the candidate image.
5. **Deploy [AUTH]** with the normal `make prod-deploy` (clean tree): Caddy validated and recreated; `billing-svc-1/-2` removed by `--remove-orphans`; web bundle rebuilt. Subject to the isolation constraints in section 15 (a full deploy moves every service).
6. **Post-deploy checks:** `docker ps` shows no billing-svc; auth-svc and notification-svc healthy; `GET /api/billing/x` -> 404; `/app/settings/billing` renders the AEIV Subscription page; AEIV webhook route unchanged; notification-svc group still assigned on all four topics; a test notification still arrives.
7. **Observe 14 days.** Keep `billingdb`, the images and backups.
8. **Then, each its own reviewed change:** archive the donation rows (owner decisions) -> apply 0014 via the archive tool; remove notification consumers (Go + Rust, tested) -> drop the topic; remove inert auth-svc config and the exemptions endpoint if the owner agrees; remove admin credit analytics if wanted; change the backup contract in lockstep (section 16).
9. **Finally:** delete `services/billing-svc`, `rust-services/billing-svc`, the Cargo member, the staging profile/units/script, the locale namespace, `create-billing-db.sh`, the billing-svc entries in the outer-repo CI matrices; remove `.env.prod` leftovers (`BILLING_INTERNAL_TOKEN`, `RAZORPAY_*`, `VITE_BILLING_BASE`); only then consider dropping `billingdb`, after a restore test of the archive. Never drop `billingdb`/role in the same release as stopping the service.

## 14. Rollback

* **Before commit:** discard the working-tree changes (no other state). **After commit, repo only:** the decommission shipped inside `b99459f9`, a larger deployment-configuration consolidation, so do **not** `git revert` the whole commit: revert only the billing hunks listed in section 4 (and never reset).
* **After deploy, billing-svc wanted back:** revert the billing hunks and `make prod-deploy`; `task-board/billing-svc:*` images are still on the host, the database was never touched, so there is no data rollback. Run the **`3d28c0ce`** image: it applies no new migration. **Do not roll back with an image built from `HEAD`:** HEAD's billing-svc ships migrations 0012/0013 which would apply at boot and recreate donation-related Razorpay tables that the donation removal deliberately dropped from the product (and, because of `aa98ba6f`, never 0014).
* **Automatic rollback inside a failed deploy does not restart billing-svc:** `deploy_rollback` resets the checkout, but service lists were expanded from the new Makefile when the run started. Nothing depends on it, so this is acceptable.
* **Targeted restore of only billing-svc after a Level 1 removal (section 15) [WRITE, needs an approved incident]:** extract `git show <pre-change commit>:Bliss-Work/docker-compose.prod.yml` to a temp file, then `IMAGE_TAG=3d28c0ce REGISTRY_PREFIX=task-board docker compose -p task-board-prod --project-directory <app dir> --env-file .env --env-file .env.prod -f <temp file> up -d --no-deps billing-svc` (`--no-deps` prevents any other recreation); verify both replicas healthy, `/readyz`, `billingdb` `schema_migrations` still ending at 0011, Caddy route returns upstream not 404, notification-svc lag 0. After a Level 1a *stop* only: `docker start task-board-prod-billing-svc-1 task-board-prod-billing-svc-2` restores original containers and config in about 10 s.
* **Edge only:** revert the Caddy hunk (the deploy re-validates before recreating Caddy). **Frontend only:** revert and rebuild the web bundle.

---

## 15. Deployment isolation: why the retirement cannot ship alone, and the options (analysis of 2026-12-07; nothing executed)

### 15.1 How a deploy works (read from the Makefile and workflow, 2026-12-07)

* `.github/workflows/deploy-prod.yml` (outer repo) runs after the `CI` workflow succeeds on `Prod-Sid` (`workflow_run`), SSHes to **this host** and runs `make -C <this checkout> prod-deploy`. **The working tree is the production checkout**, so every uncommitted edit by every session sits in the deploy source.
* **Single tag, all services:** `deploy_run` sets `IMAGE_TAG = git rev-parse --short HEAD` (after `git fetch` + `merge --ff-only origin/Prod-Sid`), builds every `BUILT_SERVICES` image at that tag, `compose up -d --remove-orphans` over `CORE_SERVICES`, then recreates nginx and Caddy. There is no per-service tag. Rust-first default set: six services (doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker); auth-svc is blocked from Rust by a guard.
* **Therefore a push cannot leave auth-svc behind**, and any full deploy moves every service whose source changed since the running tag.

### 15.2 What was running, and why the newer auth-svc must not ride along (2026-12-07)

23 containers ran image tag `3d28c0ce` (`.deploy/last-good` was `3d28c0ce`). The `56f4525a` deploy of 2026-12-05 was rolled back but **its migrations had already applied** (authdb 0043, messagingdb 0051, telemetrydb 0015; billingdb 0011). Source delta between `3d28c0ce` and `HEAD` (6 commits): auth-svc 79 files (+7712/-1397), messaging-svc 52, ws-gateway 21, task-svc 18, telemetry-svc 10, integrations-svc 7, notification-svc 6, sticky-svc 4, shared libs 16, plus Rust crates. The live auth-svc's authz publisher flagged only *stored* statuses; `HEAD`'s is clock-aware (about every 20 s). An organisation whose trial ended 2026-12-04 was stored `TRIAL_ACTIVE` but computed `SUSPENDED` since 2026-12-06 10:30 and could not pay (AEIV secrets absent): the new image would flag it within seconds (AEIV document, "Production-state record, 2026-12-07"). That is why isolation had to be **runtime-level**; any approach that recreates auth-svc from `HEAD` was excluded. (Both facts are dated; by 2026-12-08 the running image had been replaced by `e280d680` and AEIV secrets were configured.)

### 15.3 Accidental barriers at 2026-12-07 (not designed gates; do not rely on them)

(1) `deploy_guard` refuses a dirty tree unless `DEPLOY_ALLOW_DIRTY=1` plus a release manifest (the tree had 69 modified files then; passes the moment everything is committed). (2) CI ran `node scripts/check-jenkins-images.mjs` without `continue-on-error` and reported 4 problems, so CI was probably red and `deploy-prod` skipped (from source only; GitHub run history not visible). (3) This host could not read `origin` (`Permission denied (publickey)`), so nothing here could push. Whether the deploy path's own `git fetch` could reach origin was unverified. Decision I5 (section 17): make the gate intentional.

### 15.4 Dependencies of billing-svc on and from other services

| Counterparty | Dependency | Effect of removing billing-svc |
|---|---|---|
| auth-svc runtime | `BILLING_INTERNAL_BASE` in compose; `BILLING_INTERNAL_TOKEN` in `.env.prod`; boot validation rejects a base without a token; no code path calls billing-svc over HTTP | none at runtime. **Coupling:** remove the BASE var and the TOKEN example/doc entries together |
| auth-svc data | `BILLING_DATABASE_URL` (admin dashboard reads billingdb); backup gate `REQUIRED_DATABASES` includes billingdb | none; billingdb stays |
| auth-svc exemptions | billing-svc was the only machine caller of `POST /internal/v1/admin/exemptions/check` | enforcement point gone; policy store remains (D3) |
| notification-svc | consumes `billing.events.v1` (lag 0, offsets 0) | none; topic and consumers stay |
| Postgres | role + `billingdb` created by `create-billing-db.sh` earlier; now only verified (and since not required) by preflight | none |
| Caddy | `/api/billing/*` upstream `billing-svc:8010` | a running Caddy keeps the old route; once billing-svc is gone it returns 502/503 instead of 404 until Caddy is recreated; no client calls it |
| Web bundle | old bundle contains the operator-pricing page (no operator exists) | old bundle keeps working |
| Prometheus/alerts | scrape job removed | no Prometheus runs on the host |
| CI | outer `ci.yml` matrices | keep testing retained source |
| Staging | `billing-staging` profile of `docker-compose.yml` | **source and Dockerfile must stay** |

### 15.5 Isolation options

| # | Option | Moves auth-svc? | Production action | Verdict |
|---|---|---|---|---|
| **0** | Repo-only: commit the change on a non-deploying branch; billing-svc keeps idling until the next full release (whose `--remove-orphans` removes it) | no | none | **Safest; retirement deferred** |
| **1** | Targeted retirement: 1a `docker stop` the two named containers (restart policy `unless-stopped`, verified: a manually stopped container stays stopped across daemon restarts), soak 24 h, 1b `docker rm`. No `compose up`, no Caddy change, no image change | no | stop/remove 2 idle containers | **Recommended, after approval** |
| 2 | Digest release manifest pinning every service to its current image (`make prod-deploy REGISTRY=... RELEASE_MANIFEST=...`) | no, in theory | | **Not available:** needs a registry (none) and `validate --commit HEAD`; Jenkins has never run |
| 3 | Add a per-service tag pin (`AUTH_SVC_IMAGE_TAG`) and make the Makefile skip pinned services | no | code change, then deploy | possible, changes the deploy machinery; not recommended now |
| 4 | Resolve the expired-trial organisation first, then deploy everything | yes | full release | a separate approval; isolates nothing |
| 5 | `make prod-deploy` after commit | **yes, and everything else** | full release | **Rejected** for this change |

**Level 1 procedure [AUTH] (not executed; each step needs approval).** Pre-checks (read-only): no non-health requests in billing-svc logs for 24 h; `outbox` 0 rows; topic offsets unchanged; deploy lock free (`flock -n` on `/tmp/blisswork-deploy.lock`; **do not** open `.deploy/deploy.lock` for writing: that created a stray empty file once and was removed); record `StartedAt` of all other containers. 1a **[WRITE]** `docker stop task-board-prod-billing-svc-1 task-board-prod-billing-svc-2`; soak 24 h watching auth-svc logs, admin dashboard, notification-svc lag (must stay 0). 1b **[WRITE]** `docker rm` the same two containers; images stay. Post-checks: every other container's `StartedAt` unchanged, health of the others, `docker compose ps` shows no billing-svc. Level 0/1 impact: services recreated 0; auth-svc, Caddy, database, topic, images, volumes untouched; customer impact none expected (0 requests in ~46 h); `/api/billing/*` returns 502/503 instead of reaching an idle service.

**Why a plain `compose up` is off the table before the full release:** by config-hash comparison against the running containers' labels (indicative, not validated: even the `3d28c0ce` compose file did not match 16 of 22 running containers because containers were recreated by hand on 2026-12-05 and `.env.prod` changed), **19 of 22 services would be recreated by any compose reconciliation at `HEAD`**, even with the image tag held. Use the Docker CLI by exact container name.

### 15.6 Boundary of the change set (verified in scratch, 2026-12-07) and patch-ordering lessons

Applied to a pristine export of `HEAD` in scratch (never in the repo), the billing-only change set: applied cleanly (35 files); `node --test scripts/ci/*.test.mjs` 66/66; `check-jenkins-images.mjs` same 4 pre-existing problems; `check-rust-first.sh` OK; `docker compose config` exit 0 with 0 billing references; **compose config-hash vs `HEAD`: only `billing-svc` and `auth-svc` differ** (auth-svc: the `BILLING_INTERNAL_BASE` line); 4 Caddyfiles valid with the running `caddy-waf:3d28c0ce` image (`--network none`). **Design choice recorded:** the change removes `BILLING_INTERNAL_BASE` from auth-svc's compose environment (the only reason auth-svc's config hash differs); the narrower variant (keep BASE) would leave `.env.prod.example`/`KEY-ROTATION.md` without the TOKEN while boot validation fails production boot when BASE is set without TOKEN, so a fresh install from the example would crash auth-svc. Coherence was preferred; recommendation: keep the full variant. **Lessons for any future split of shared files:** apply the other work stream's patch first, then this one (reverse order conflicts in `RUST_APPROVED_EXCEPTIONS.txt`); never use zero-context (`-U0`) patches (pure-insertion hunks misplace when line numbers shift; one landed 21 lines away); compare by compose config-hash, not by eye. The patch artefacts were kept outside the repository in `~/projects/Bliss-Work-isolation/`, which **no longer exists (2026-12-30)**; the change is now committed so they are unneeded.

### 15.7 Compose, CI and other work-stream implications (2026-12-07)

* Another session was collapsing the opt-in compose files into `docker-compose.yml`/`docker-compose.prod.yml`; their hunks and the billing hunks composed additively (their hunks changed only `clamav` and `messaging-svc`; the billing hunks only `billing-svc` and `auth-svc`). That consolidation is now committed (`b99459f9`).
* `~/projects/Bliss-Work-validation` (branch `audit/remediation-validation`, 6 rewritten workflows) and `~/projects/Bliss-Work-remediation.patch` (529 files, never applied) overlapped 18 of the billing files; `patch --dry-run`: 13 clean, 5 conflicting (`Makefile` `--no-recreate postgres` in `deploy_provision_db`, `apps/web/src/main.tsx`, `docker-compose.prod.yml`, `docs/DEPLOY.md`, `packages/shared/src/api/client.ts`). Neither workflow source still names billing-svc consistently (the validation `ci.yml` kept it in 3 matrices). Whether those artefacts still exist: **Unverified** (`~/projects/` listing on 2026-12-30 shows neither).
* **CI red root cause and verified fix (scratch, 2026-12-07):** add `services/shared/workermetrics/` to the `paths` of `messaging-svc` and `notification-svc` in the `Jenkinsfile`; `check-jenkins-images.mjs` then reported `OK - 15 images, 14 deployed names` and `pipeline.test.mjs` stayed 66/66. Both entries are present in the tree on 2026-12-30 (section 8).

### 15.8 Stale bind mounts (new finding of 2026-12-07; the running edge differed from `HEAD`)

The running Caddy mounted the **single file** `infra/caddy/Caddyfile.internal`, but its inode differed from the file on disk (the file was replaced after the container started): the container served a version **49 lines behind `HEAD`** (no `?token=` log redaction, no `@rzdirect` webhook deny, no 1 MB cap on the AEIV webhook, no `Cache-Control: no-store`). `caddy reload` would reload the stale view; the next Caddy recreate (part of every full deploy) activates those unrelated changes, so recreating Caddy for the tombstone alone was out of scope for Level 1. A full comparison of all 24 container/file single-file bind-mount pairs found only two stale: Caddy (49 lines) and `infra/nginx/default.conf` (22 lines: the `robots.txt`/`sitemap.xml` blocks). Both take effect at the next recreate of nginx/Caddy. **Missing upstream, tested (disposable `caddy-waf:3d28c0ce`, no network):** a `reverse_proxy` to an unresolvable `billing-svc:8010` does not stop Caddy starting; that path returns 502, unrelated paths still 200, a `respond 404` tombstone returns 404. The state on 2026-12-30 is **Unknown**; the mechanism (container inode vs host file after an in-place replace) is the lasting lesson: recreate the container after replacing a bind-mounted single file.

### 15.9 What a later full release does, and environment notes (2026-12-07)

A full release: `--remove-orphans` removes billing-svc if still present; recreates every service at the new tag; the new auth-svc suspends the expired-trial org (then); Caddy recreated with the stale-mount difference applied; web bundle rebuilt with all frontend changes; no schema migration pending except that billing-svc 0012/0013 never run. Env files: `.env.ws-load` was investigated (three keys, all redundant with `.env`) and then removed by the compose consolidation; the four-file env rule is `.env`, `.env.example`, `.env.prod`, `.env.prod.example` (plus the staging example above); `.env` and `.env.prod` were mode 0664 and `.env.prod` was set to 0600 on 2026-12-08 (AEIV document). A non-production environment for image-level verification **does not exist** (section 12.4).

---

## 16. Release-readiness findings, side findings and verification gaps (2026-12-07)

**Verdict: PARTIALLY READY for review, NOT ready to push.** The change itself is complete, consistent, reversible and test-clean at source level, with no production data impact; "partially" because release could not be separated from another session's uncommitted compose rewrite and the newer auth-svc, several verification layers were impossible on this host, and D1/D2 are open. Expected user impact of the decommission alone: **none**.

### 16.1 Phase findings

* **Prepaid-credit product:** nothing depends on it (sections 3.0, 3.D). `billing_pricing` has 14 rows, all `updated_at` 2026-11-12 13:10, `updated_by` NULL: seed config, never edited (no platform operator ever existed), never published to a customer; includes `usd_to_inr_rate_source = "unconfigured"` and `cashfree_enabled = false`; retained untouched. No organisation has historical balances or financial records; the other eight databases have no credit-like columns. **Recommendation: retire**, but business confirmation (D1) must cover: (a) no pre-launch commitment to credit pricing outside this repository, (b) no customer was promised credits, (c) the credit-based admin surfaces (revenue/credits tiles, exemptions UI) may be retired later.
* **Admin dashboard still reads billingdb directly** (Python `app/admin/{billing,db,alerts,routes}.py`; Rust `admin_ops.rs`, `admin_reads.rs`, `adminsrc.rs`; UI `OverviewSection` "Credits purchased", `RevenueCreditsSection`, `ProductSections`): they read tables, not billing-svc, so they keep working and show zeros.
* **Side finding for the owner:** the admin "trials" metric (`app/admin/billing.py` `trial_summary`) counts credit-product trials (`cycle_status='trial'`) from billingdb. It is not an AEIV trial count; anyone reading it as subscription health is misled.
* **Exemptions feature (auth-svc; retained, nothing removed).** Admin-granted free access ("credit waivers"): table `admin_exemptions` (migrations 0023/0027/0028), permission `exemptions:manage`, precedence feature > module > user > workspace, status computed live (revoked/expired/exhausted/scheduled/active), optional per-use consumption counted atomically. Python: `app/admin/exemptions.py`, `routes.py` `POST /admin/v1/exemptions/check` (admin), `internal.py` `POST /internal/v1/admin/exemptions/check` (internal token), CRUD routes, `schemas.py`, `audit.py`, `alerts.py`. Rust: `src/exemptions.rs`, `routes/admin.rs`, `routes/admin_reads.rs`, `routes/mod.rs` `check_exemption_internal`, `admin_ops.rs` (a stale "not ported yet" comment in `routes/internal.rs` is wrong: the route is registered). UI `ExemptionsSection` (label "Backend-enforced credit waivers."). **Exactly one machine caller existed: billing-svc** (`app/exemptions.py`, used by `ledger.py`/`renewal.py`; Rust twin `rust-services/billing-svc/src/exemptions.rs`). `app/billing/*` has 0 references to "exempt"; complimentary subscriptions are a separate mechanism with no link to `admin_exemptions`. Production use: `admin_exemptions` **0 rows**, 0 audit rows. **Conclusion:** live and consistent in both runtimes, but now a policy store with no enforcement point; coupled to the credit product, not AEIV. Keep until D1; if the product is retired, retire exemptions with the admin credit readers in one separate reviewed change; the UI wording "Backend-enforced" overstates reality.
* **Obsolete coupling: `billingdb` in the deletion backup set** (analysis of 2026-12-07). `backup_verification.REQUIRED_DATABASES` includes `billingdb` (pinned to `backup-db.sh` and `restore-test.sh` by a test). billing-svc has no `org.deleted` consumer (the services that erase org data on purge are messaging, notification, task, integrations, sticky, telemetry, email); billingdb holds no org rows. **Conclusion: obsolete for deletion safety** (the requirement proves the data being destroyed is recoverable; nothing in billingdb is destroyed or needed to recover an organisation) and a potential false block (a failed billingdb dump blocks every deletion). Removing it needs a **lockstep** change: verifier list, `backup-db.sh`, `restore-test.sh`, selftest and the pinning test together, with the verifier accepting both old (9-DB) and new (8-DB) manifests, and a fresh backup and restore-test existing before any deletion; until then deletion stays fail-closed. Side note (INFER): because billing-svc never erases org rows on purge, any future credit rows would outlive a deleted organisation (data-protection gap); today there are none. **Status: not done, deliberately; decision D8b.**
* **Outstanding validation, results in section 11.** Gaps that remain (complete list): Rust builds and tests; Docker image builds (including web); `vite build`; browser/e2e tests; broker/DB-backed Go tests (skipped); runtime topic-deletion behaviour; the donation archive tool against the production (0011) schema; Razorpay dashboard and AEIV (unreachable); `.github/workflows` execution; a real Jenkins run; the registry/release-manifest path.
* **Concurrent-change protection (historical):** the change was split by hunk from another session's compose consolidation and a remediation patch; nothing of another session was discarded, reset, stashed, staged or overwritten. The hunk-ownership tables of the isolation plan are obsolete now that both are committed; the lessons are in section 15.6.

### 16.2 Corrections to earlier artefacts (history)

(1) The first report said a missing topic "silently stops every notification": corrected in section 9 (applies only without the guard). (2) The first inventory missed the outer `ci.yml` matrices: added (section 3.E). (3) The first report listed `.env.staging.example` as retained although a second session was removing it; today it still exists (section 3.A). (4) The report and both `DECOMMISSIONED.md` notices were updated to mention the `billing-staging` profile. (5) A private memory note about the silent outage was corrected.

## 17. Owner decisions register (all open unless stated; 2026-12-07 recommendations)

| # | Decision | Needed by | Recommendation |
|---|---|---|---|
| D1 | Confirm the prepaid-credit product is abandoned (no external commitments to credit pricing or customers) | before any *further* removal (admin readers, exemptions, consumers, topic, billingdb) | Retire, in separate reviewed changes |
| D2 | Donation records: authorise export; location, encryption, signer, retention period, second copy, named operators | before first deploy ideally; mandatory before any billingdb change | Export (read-only) now, keep billingdb |
| D3 | Exemptions feature: dormant policy store or retire with the credit product | with D1 | Keep until D1; retire together |
| D4 | Commit structure and push timing; who owns the other session's compose rewrite; merge with the remediation patch | before push | Separate commits; do not push until compose is clean (the compose rewrite is now committed; the push-equals-deploy rule is unchanged) |
| D5 | Newer auth-svc / expired-trial organisation / AEIV secrets | before a full deploy | Decide the organisation first (AEIV document) |
| D6 | Provide a non-prod Go + Rust + image-build host and a browser test runner | to close section 11 gaps | Needed |
| D7 | Root `ci.yml` matrices; Jenkins `workermetrics` paths; `restore-test.sh --memory 2g`; root-owned `.vite-temp` | when approved | Small separate fixes; the last three appear done in the tree (section 8), the first is open |
| D8 | (a) Kafka topic/consumer removal sequencing; (b) removing `billingdb` from the deletion backup contract | after D1 | Consumer first, verified on a broker host, then topic; backup contract in lockstep (section 16.1) |
| I1 | Approve Level 0 only, or Level 0 then Level 1 (section 15.5) | runtime retirement | Level 1 after approval |
| I2 | Approve the change-set boundary incl. removal of auth-svc `BILLING_INTERNAL_BASE` (section 15.6) | any commit | keep the full variant (the change is committed) |
| I3 | Where the change lives: non-deploying branch vs `Prod-Sid` | avoiding auto-deploy | non-deploying branch (moot once on `Prod-Sid`; push = deploy) |
| I5 | Keep CI red as an accidental gate or add an explicit deploy approval step | deploy gating | explicit approval step |
| I6 | Caddy/nginx stale-mount differences: which differing lines to ship, when | full release | decide before any full release |
| I7 | A non-production build/test host | image-level verification | same as D6 |
| I8 | Env files: delete `.env.staging.example`; whether `.xcode.env` and the donation-monitor example fall under the four-file rule; `chmod 600` for `.env`/`.env.prod` (`.env.prod` done 2026-12-08) | env rule | owner call |
| I9 | Expired-trial organisation and AEIV secrets (separate release) | any full release | see AEIV document |

## 18. Actions not performed (2026-12-07 analysis passes) and known limitations

No commit, push, stage, stash, reset, checkout, merge or branch change; no deployment, no container start/stop/restart/recreate/remove; no migration; no database write (reads used `default_transaction_read_only=on`); no image, volume, topic or file deletion in production; no environment file created or edited; no AEIV subscription functionality modified. Read-only production inspection performed: `docker ps/inspect/logs`, `psql` read-only against `billingdb`/`authdb`, `kafka-get-offsets.sh` and consumer-group describe inside the prod broker, env variable **names**, `sha256sum`/`cat`/`stat` inside running containers, disposable `--network none` containers (Caddy, Prometheus, auth-svc sandbox, `golang:1.26`, the backup self-test stack; all `--rm` or removed). Known limitations: production state of the retirement after 2026-12-07 is Unknown; no Rust compile or image build was ever run for this change; the donation-archive path against the production schema is untested; the 2026-12-07 numbers are a snapshot.

---

## Related documentation

* [AEIV_SUBSCRIPTION_INTEGRATION.md](AEIV_SUBSCRIPTION_INTEGRATION.md): the subscription system of record, including the dated production-state records of 2026-12-07.
* [DONATIONS.md](DONATIONS.md), [DONATION/](DONATION/README.md), [`../../tools/donation-archive/README.md`](../../tools/donation-archive/README.md): donation removal, archive procedure, historical designs.
* [../BACKUPS.md](../BACKUPS.md): backup set, signed manifests, the subscription-deletion backup gate. [../DEPLOY.md](../DEPLOY.md), [../KEY-ROTATION.md](../KEY-ROTATION.md), [../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md): deploy flow and secrets.
* [`../../services/billing-svc/DECOMMISSIONED.md`](../../services/billing-svc/DECOMMISSIONED.md), [`../../rust-services/billing-svc/DECOMMISSIONED.md`](../../rust-services/billing-svc/DECOMMISSIONED.md): the notices beside the retained source.

## Former documents (merged here 2026-12-30; recoverable with `git show 275ae9a5:Bliss-Work/docs/billing/<name>` from the outer repository root; inner-repo-relative path `docs/billing/<name>`)

| Old path | Now in |
|---|---|
| `docs/billing/BILLING_SVC_ARCHITECTURE_REVIEW.md` | sections 2, 3.F, 16.1, 17 |
| `docs/billing/BILLING_SVC_DEPLOYMENT_ISOLATION_PLAN.md` | section 15 (options, Level 1, stale mounts), 14, 17 |
| `docs/billing/BILLING_SVC_FINAL_RELEASE_READINESS.md` | sections 6, 9, 11, 16, 17 |
| `docs/billing/SUBSCRIPTION_OPERATIONAL_AUDIT_2026-12-07.md`, `docs/billing/AEIV_FRIDAY_CONFIGURATION_RECONCILIATION_2026-12-07.md` | [AEIV_SUBSCRIPTION_INTEGRATION.md](AEIV_SUBSCRIPTION_INTEGRATION.md), "Production-state record" sections (they are about the subscription system, not billing-svc) |

All five were tracked in `275ae9a5` (added by `b99459f9`), so the commands above recover them.

## Last verified

2026-12-30, documentation-only pass against the working tree (no builds, tests, containers, databases or network): confirmed the decommission is committed (`b99459f9`, ancestor of `f47bfff4`; `.deploy/last-good` = `f47bfff4`); no `billing` in the Makefile deploy lists, `Jenkinsfile` or `prometheus.yml`; billing-svc absent from `docker-compose.prod.yml` (tombstone comment at the former service) and `docker-compose.rust.d/` has no `billing-svc.yml`; `/api/billing/*` tombstone in all four Caddyfiles; `OperatorPricing.*` and `billingClient.ts` absent; `RUST_APPROVED_EXCEPTIONS.txt` has no billing entry; `billing-staging` profile in `docker-compose.yml` and `.env.staging.example` present; `rust-services/Cargo.toml` still lists the member; migrations 0001-0013 and `migrations-deferred/0014` present; `REQUIRED_DATABASES` still includes `billingdb` and the backup scripts still list it; `infra/kafka/create-topics.sh` still creates `billing.events.v1`; notification-svc Go/Rust consumers and `resolveSubscription` present; auth-svc admin readers and exemptions code present; outer `ci.yml` still names billing-svc in 4 matrices; Jenkins `workermetrics` paths present; `restore-test.sh` has no `--memory`. All production facts (row counts, offsets, log counts, container states, image tags) are 2026-12-07 reads recorded by the former reports and were **not re-read**.
