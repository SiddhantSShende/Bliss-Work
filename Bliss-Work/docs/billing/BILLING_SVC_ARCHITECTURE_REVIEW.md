# Is billing-svc necessary? Architecture review

Date: 2026-12-07. Repo HEAD `aa98ba6f` (local, unpushed) on `Prod-Sid`; production runs images `3d28c0ce`.
Mode: investigation only. No source change, no migration, no commit/push/deploy, no production write. The only production access was read-only `SELECT`s (`default_transaction_read_only=on`) and `docker logs`/`env` name listings (values never printed; `.env.prod` and `keys/` not read).

Evidence labels: **FACT** = seen in source or read from prod; **INFER** = my inference; **UNVERIFIED** = not established.

---

## 0. Headline

**The premise needs one correction before anything else.** billing-svc is *not* the subscription service. It is an older **prepaid-credit** system (credit ledger, credit-package purchases through Razorpay INR, per-membership monthly credit renewals, grace/suspension of *memberships* when credits run out). The word "subscription" does not occur in its code except one comment (`services/billing-svc/app/config.py:110`). Every subscription responsibility on your list (AEIV hand-over, signed events, payment evidence, lifecycle, seats, complimentary grants, expiry notices, grace, suspension, deletion with backup gates, AEIV deletion notice) is already implemented in **auth-svc** (`services/auth-svc/app/billing/*`, 3,086 lines, plus migrations 0033–0042).

**Verdict: BILLING-SVC IS NOT REQUIRED AS A SEPARATE MICROSERVICE** (for the subscription architecture there is nothing to consolidate: it is already in auth-svc). Details and conditions in section L.

---

## A. Current architecture

```
                        AEIV-billed subscriptions (ACTIVE, owns the money)
 Browser ── /app/settings/billing ──► auth-svc /auth/billing/{status,handover,refresh}
                                           │ signed hand-over token
                                           ▼
                                  AEIV checkout ─► Razorpay ─► AEIV
                                           │ signed webhook  POST /v1/integrations/aeiv/billing/webhook
                                           │ signed pull     GET  /events?after=…  /subscriptions/{org}
                                           ▼
   auth-svc  (authdb)  billing_events (inbox) ─► snapshot_rules (payment evidence) ─► organization_subscriptions
                       subscription_payments, subscription_transitions, complimentary_grants,
                       billing_notifications, organization_deletion_jobs, aeiv_deletion_notices,
                       billing_feed_checkpoints/replay, billing_sync_runs, billing_handover_tokens
   jobs (host timers → docker exec): billing_sync (15 min), billing_deletion, purge_orgs
   outputs: Redis org-suspended flags ─► shared authz guard (every service) + ws-gateway;  auth.events "billing.notice" ─► notification-svc/email-worker

                        Legacy credit system (separate, effectively idle)
   billing-svc ×2 (billingdb) ── /api/v1/billing/* ◄─ Caddy /api/billing/* ◄─ only OperatorPricing.tsx (unlinked page)
        │  outbox ─► Kafka billing.events.v1 ─► notification-svc (passive consumer)
        │  /internal/v1/billing/*   ◄── NOBODY calls it
        └─► auth-svc /internal/v1/admin/exemptions/check   (billing → auth direction only)
   auth-svc admin panel ──read-only SQL──► billingdb (credit_ledger, credit_purchases, billing_accounts, org_membership_billing)
```

## B. billing-svc responsibility inventory

Source: `services/billing-svc` (4,963 LOC app code, 13 live migrations + 1 deferred, 170 tests). Image `3d28c0ce` runs 2 replicas.

| Responsibility | Where | Used? (FACT unless noted) | Owner of the domain | Duplicated elsewhere? | Needs own service? |
|---|---|---|---|---|---|
| `GET /balance, /ledger, /balance/reconcile` | `routes/balance.py` | UI methods exist, **no component calls them**; prod ledger has 0 rows | credits (legacy) | no | no |
| Packages / pricing CRUD, `platform_operators` | `routes/packages.py`, `pricing.py` | Only `OperatorPricing.tsx` (route `/app/operator/pricing`, not linked in any nav); `platform_operators` has 0 rows so nobody can write | credits (legacy) | AEIV owns prices for subscriptions | no |
| Purchase quote / create / retry / confirm | `routes/purchases.py`, `purchase_resolution.py` | **Gated off**: `RAZORPAY_ENABLED=false`, `RAZORPAY_PURCHASES_ENABLED=false` by default (`config.py:68,71`); 0 purchases in prod | credits (legacy); the INR gateway is explicitly *separate* from AEIV (`docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md:45`) | no (AEIV does checkout for subscriptions) | no |
| Razorpay webhook receiver | `routes/razorpay_webhook.py` | Returns 404 unless `RAZORPAY_DIRECT_WEBHOOK_ENABLED`; Caddy also 404s it. The merchant account's one registered webhook is AEIV's | credits (legacy) | no | no |
| Internal org/membership endpoints (`PUT /orgs/{id}/init`, `POST|DELETE /orgs/{id}/memberships/{user}`; 402 if credits short) | `routes/internal.py`, `membership_commitment.py` | **No caller anywhere** (see F). 0 rows in `org_membership_billing`/`org_billing_state` | credits (legacy) | seats are enforced by auth-svc `entitlement.py` | no |
| Monthly renewal, grace, suspension of *memberships* | `renewal.py`, `jobs/run_renewals.py` | **Never scheduled** (no timer/script/compose entry); 0 runs | credits (legacy) | name collision only: AEIV grace/suspension lives in auth-svc `state_machine.py` | no |
| Purchase reconciliation job | `reconciliation.py`, `jobs/run_reconciliation.py` | Only a *staging* timer exists, not installed in prod | credits (legacy) | no | no |
| Outbox → Kafka `billing.events.v1` | `outbox_poller.py` | Poller runs; outbox empty; kinds: grace_started, suspended, low_balance | credits (legacy) | no | no |
| Exemption check client | `exemptions.py` | Calls auth-svc; fail-open | credits (legacy) | n/a | no |
| Boot-time migrations | `db.py` | Runs every start; **the cause of the 2026-12-05 rollback** (0014) | — | — | — |
| Donation tables (`support_donation*`, 0010–0012) | migrations only | Feature removed from source in `dd0a302e`. 2 pending rows remain (USD 1.00, 5.00; 2026-11-03/20) | removed feature | — | no |

Flags that gate it (names/defaults): `RAZORPAY_ENABLED=false`, `RAZORPAY_PURCHASES_ENABLED=false`, `RAZORPAY_DIRECT_WEBHOOK_ENABLED=false`, `BILLING_INTERNAL_TOKEN` (required in prod), `AUTH_INTERNAL_BASE/TOKEN`. There is no "renewals enabled" flag: the job simply is not scheduled. **UNVERIFIED**: live `.env.prod` values (not read).

## C. auth-svc subscription inventory (already present)

| Requirement | Implementation (FACT) |
|---|---|
| AEIV checkout hand-over | `routes/billing.py` `POST /auth/billing/handover` (org admin only, signed token, audited in `billing_handover_tokens`) |
| Authenticated payment confirmation | `routes/aeiv_webhook.py` (signed), `billing/signing.py`, `aeiv_client.py` signed pull |
| Payment evidence | `billing/snapshot_rules.py`; migration 0041 `subscription_payments` (unique per subscription+payment ref), `payment_verified_subscription_id`; `AEIV_REQUIRE_PAYMENT_EVIDENCE` default true; reference must match `^pay_…` |
| Activation/renewal/state | `state_machine.py` (pure resolver from stored facts + clock), `lifecycle.recompute`, `events.py` (inbox, version check, out-of-order safe) |
| Monthly / annual, seat counts | `plan_type IN ('trial','monthly','annual')`, `member_limit` (≤100000 check), `entitlement.py` (`active_members + pending_invites <= member_limit` under row lock) |
| Complimentary | `billing/complimentary.py`, `jobs/grant_complimentary.py`, migration 0034 (CHECKs force amount 0, NOT_REQUIRED, no auto-renew; one active grant per org) |
| 3-day expiry notice | `Policy.renewal_reminder_days=3`; `notify.py` dedup ledger `billing_notifications` |
| 7-day grace / 2-day suspension | `Policy.recovery_hours=48` → `suspend_at = end+48h`; `deletion_days=7` → `delete_at = end+7d`; warning 24 h before |
| 15-minute sync | `jobs/billing_sync.py` (advisory lock, inbox retry, feed pull with checkpoints/replay, pull-before-suspend safety, lifecycle tick); unit `infra/systemd/blisswork-billing-sync.timer` |
| Suspension enforcement | `authz_publish.py` sets Redis org flags (clock-aware even if the tick lags); `suspension.py` limits suspended-org admins to billing endpoints; shared guard in other services |
| Deletion scheduling + safeguards | `organization_deletion_jobs`; `deletion.py` executor: eligibility under lock, AEIV re-verification, signed backup + restore evidence (`backup_verification.py`), re-check inside the destructive txn; dry-run default |
| Purge / org-purge | `jobs/purge_orgs.py` (crypto-shred + `org.deleted`), `aeiv_deletion_notice.py` + migration 0042 durable notice to AEIV |
| Audit | `subscription_transitions`, `billing_events`, `subscription_payments`, audit chain |
| Isolation / RBAC | `apply_org_isolation()` RLS on every subscription table; `require_org_admin` on hand-over/refresh |

All eighteen regression requirements in section 7 of the brief map to this code. **None touch billing-svc.**

## D. Database ownership matrix

| DB.table | Owner | Rows in prod (2026-12-07) | Consumers | Disposition |
|---|---|---|---|---|
| authdb.organization_subscriptions | auth-svc | 2 | auth-svc, authz publisher | **keep** (system of record) |
| authdb.billing_events | auth-svc | 0 | webhook/sync | keep |
| authdb.subscription_payments | auth-svc | 0 | entitlement, deletion gate | keep (payment history) |
| authdb.subscription_transitions | auth-svc | 1 | audit | keep |
| authdb.complimentary_grants | auth-svc | 1 | resolver | keep |
| authdb.billing_notifications / billing_handover_tokens / organization_deletion_jobs / aeiv_deletion_notices / billing_feed_checkpoints / billing_feed_replay / billing_sync_runs | auth-svc | 0 each | sync, deletion | keep |
| authdb.orgs.plan (0006) | auth-svc | — | ignored (documented as retired) | leave |
| billingdb.billing_accounts, credit_ledger, credit_packages, credit_purchases, credit_purchase_attempts, org_billing_state, org_membership_billing, billing_renewal_runs, membership_renewal_runs, org_low_balance_alert_state, fx_rate_cache, outbox, platform_operators | billing-svc | **0 each** | billing-svc; auth-svc admin panel reads (read-only) | archive (empty) then retire |
| billingdb.billing_pricing | billing-svc | 14 (seed) | billing-svc, OperatorPricing | archive |
| billingdb.support_donations (+ transitions/refunds/disputes/provider_events) | removed feature | 2 pending rows (donor data) | none | **archive with owner decisions** (`tools/donation-archive`), see K |
| billingdb.schema_migrations | billing-svc | ledger at 0011 | migration runner | preserve in the archive dump |
| authdb donation tables / 0036 tokens | removed | already dropped by 0043 | — | done |

Is anything in billingdb authoritative for subscriptions, payments or audit? **No** (FACT: every credit/ledger/purchase table is empty). Does another service depend on billingdb? Only the auth-svc admin dashboard (read-only, fail-soft) and the backup tooling (section F).

## E. Duplicate functionality

| Concern | billing-svc | auth-svc | Competing source of truth? |
|---|---|---|---|
| Monthly cycle / renewal | per-membership credit renewals (never run) | AEIV period from signed events | No: the credit one is inert |
| Grace and suspension | membership grace (`grace_period_days`, 7) | org grace/suspension from `period_end` | **Name collision**, no data overlap |
| Seat/entitlement limits | role-based credit cost, 402 on shortfall (uncalled) | `member_limit` seat rule | No: only auth-svc is enforced |
| Money records | `credit_purchases` (empty) | `subscription_payments` | No |
| Billing notifications | `billing.events.v1` → notification-svc | `billing.notice` on `auth.events` | Separate topics, no overlap |
| Razorpay | direct INR flow (flag-off, shared merchant account, AEIV owns the webhook) | none (AEIV only) | **Latent hazard**: enabling the direct flow would open a second payment path on AEIV's merchant account |

## F. Cross-service dependency report (what breaks if billing-svc is removed)

Functional code: **nothing.**
- Server-side callers of `/internal/v1/billing/*`: **none**. auth-svc keeps only config (`billing_internal_base/token`, `config.py:85-86`; Rust `config.rs`). Its client was deleted (test `test_aeiv_non_subscription_events.py` asserts it is gone); at the live image `3d28c0ce` its only use was the donation flow. `docker-compose.prod.yml:843-845` still sets `BILLING_INTERNAL_BASE`, with a stale "credit enforcement" comment (audit finding PY-02).
- No org-create, member-add, invite, MFA, entitlement or messaging gate depends on it (entitlement comes from auth-svc and the Redis flag).

Soft couplings (degrade gracefully):
1. auth-svc admin panel reads billingdb (`admin/db.py`, `admin/billing.py`, `admin/routes.py` credits/trials/currency/ledger CSV, alert checks `failed_payments`/`credit_spike`; Rust twins in `adminsrc.rs`, `admin_reads.rs`). Missing DB ⇒ `available:false`; CSV/credits/trials/currency endpoints answer 503. These tiles show credits/trials from the *legacy* model, not the AEIV subscription. Frontend: `Revenue{Credits,Trials,Currency}Section.tsx`.
2. notification-svc consumes `billing.events.v1` (Go `consumer.go:93`, Rust `consumer.rs`); a missing topic is dropped from the subscription with a log (`topics.go`/`topics.rs`).
3. Hidden operator page `packages/app/src/routes/OperatorPricing.tsx` + `BillingClient` in `packages/shared`.

Hard operational couplings (would fail a deploy or block deletion if removed carelessly):
- `Makefile:409-413` (`DEPLOY_*` lists include billing-svc; its health is mandatory, so a failing billing-svc causes rollback: this is how the 2026-12-05 and the 2026-11-02 rollbacks happened, `docs/DEPLOY.md:611`).
- `deploy_provision_db` (`Makefile:1252-1270`), `scripts/create-billing-db.sh`, `scripts/preflight-db-roles.sh:53`, `infra/postgres/init/01-create-databases.sql`, `02-create-roles.sh`: a missing billingdb aborts deploy.
- **Backup/deletion gate**: `backup_verification.py:53-55` `REQUIRED_DATABASES` includes `billingdb`; a manifest without it ⇒ `backup_incomplete` ⇒ org deletion blocked. Pinned to `scripts/backup-db.sh:40` and `restore-test.sh:43` by a test.
- `infra/caddy/Caddyfile*`: `/api/billing/*` route blocks (3 files + `.proposed`); Prometheus job `billing-svc` (`prometheus.yml:145`); Jenkinsfile image map; `.github/workflows/ci.yml` matrices (pytest, integration, Trivy, pip-audit); `tools/dev/python-svc-sandbox.sh`; `rust-services/Cargo.toml` member and `docker-compose.rust.d/billing-svc.yml` (Rust port exists, pinned off); `rust-services/crates/bliss-db/tests/migrate_pg.rs` and `data/py_migration_checksums.json`.
- Reverse direction: billing-svc → auth-svc `/internal/v1/admin/exemptions/check`; that endpoint's only caller is billing-svc (dead if billing-svc goes; the admin exemptions UI/API stays).
- Env/secrets: `BILLING_INTERNAL_TOKEN`, `BILLING_DATABASE_URL`, `BILLING_DB_PASSWORD`, `VITE_BILLING_BASE`, `RAZORPAY_*`; `docs/KEY-ROTATION.md:75`.

Caution on names: many things called "billing" are the AEIV system inside auth-svc and **must not be removed**: `app/billing/*`, authdb `billing_*` tables, `scripts/billing-sync.sh`, `billing-deletion.sh`, `blisswork-billing-sync.timer`, `billing_sync.yml`/`billing_deletion.yml` rules, `BILLING_BACKUP_MANIFEST_*`, `BILLING_TRIAL_*` settings, `/app/settings/billing`.

## G. Options compared

| Criterion | A. Keep billing-svc (restricted) | B. Subscriptions in auth-svc (status quo) + retire billing-svc | C. New subscription service |
|---|---|---|---|
| What it would own | Nothing independent is left: credits are unused and flag-off | Everything (already there) | Same code, moved out of auth-svc |
| Simplicity | One more service, DB, role, 2 replicas, Caddy route, scrape, CI lane for zero data | Fewest moving parts | Adds a service and a cross-service hop in the access path |
| Domain ownership | Competes for the word "billing" with the real system | Single owner; BlissWork is the record of subscriptions | Clean on paper, no gain: the resolver, seat lock, RLS, and Redis flag all need `authdb` atomically |
| DB complexity | 2 DBs, 2 migration runners; **boot-time migration risk already caused a rollback** | 1 DB | 2 DBs plus distributed transactions for seat checks |
| Ops/deploy | Mandatory health-gate member; DB provisioning step; backup list | Removes all of those | Same as A, plus new ones |
| Performance | n/a | Seat and suspension checks stay in-process | Adds latency to invites and member add |
| Security | Extra internal-token surface; a latent second Razorpay path on AEIV's account | Smaller surface | Same as A |
| Fault isolation | A crash-looping billing-svc rolls back unrelated releases (happened twice) | Removes that failure mode; auth-svc already critical | Same coupling risk as A |
| Testing | 170 tests for an unused domain | Removes that load | Needs new contract tests |
| Migration risk | None now | Decommissioning has real, enumerable steps (J) | Highest: moves the money-adjacent logic that works |
| Scalability | Irrelevant: no data | Subscriptions are per-org, low-volume; the lifecycle is a 15-min batch job | No benefit at this scale |

Recommendation: **B**. Note that "B" requires no code to move: the work is to retire billing-svc and its coupling points. Option C has no justification (subscription logic is small, tightly bound to org membership and RLS in authdb, and low volume). Option A is only defensible if the owner wants the INR credit-purchase product revived, which no document in the repo plans (see K-1).

## H. Target architecture

```
 Browser ─► auth-svc  (subscription domain: authdb)  ◄── signed webhook / pull ── AEIV ◄─ Razorpay
               │  Redis org-suspended flags ─► every service (authz guard) / ws-gateway
               │  auth.events billing.notice ─► notification-svc / email-worker
               └─ host timers: billing-sync (15 min), billing-deletion, org-purge
 (billing-svc, billingdb, /api/billing, billing.events.v1: gone; billingdb dump retained as an archive)
 auth-svc admin dashboard: revenue/trial tiles re-sourced from authdb (organization_subscriptions, subscription_payments)
```

## I. Everything affected (decommission scope, not an instruction to start)

Services: billing-svc ×2 (Python), `rust-services/billing-svc` (+ overlay), notification-svc consumer for `billing.events.v1` (Go + Rust), auth-svc admin reads and `/internal/v1/admin/exemptions/check`.
Tables: all `billingdb` tables (section D). No authdb table is affected.
APIs: `/api/v1/billing/*`, `/internal/v1/billing/*`, `/webhooks/razorpay`, Caddy `/api/billing/*`.
Workers/jobs: outbox poller, `run_renewals`, `run_reconciliation` (+ staging timer/compose).
Migrations: billing 0001–0013 and deferred 0014 (stay in git history and the archive; checksums file `py_migration_checksums.json`; `migrate_pg.rs` test).
Frontend: `OperatorPricing.tsx`, `BillingClient`, `billingBase`, `VITE_BILLING_BASE`, `qk.billing*`, i18n `billing.json`, admin `Revenue*` sections (re-source rather than delete).
Ops: Makefile lists, `deploy_provision_db`, preflight, backup/restore scripts, `REQUIRED_DATABASES`, Prometheus job, Jenkinsfile, CI matrices, compose service, `BILLING_*`/`RAZORPAY_*` env, docs (`README.md:40` wrongly says billing-svc handles "subscriptions and billing").

## J. Safe decommissioning strategy (if you decide to proceed; nothing here has been run)

Principle: each release removes *one layer*, keeps `billingdb` intact, and stays rollback-compatible with the previous image (`deploy_rollback` does `git reset --hard` to the last-good SHA, so the previous tree must still be able to run against the current databases).

0. **Unblock the current deploy first, independently.** Commit `aa98ba6f` (0014 deferred) lets the pending release deploy with billing-svc intact. Do not couple it to the removal.
1. **Archive** (read-only on prod, with owner sign-off): encrypted `pg_dump` of billingdb (includes `schema_migrations`), plus the donation archive via `tools/donation-archive` (export, verify). Decide the 2 donation rows (K-2). Keep the dump and the migration files.
2. **Release N: remove coupling that does not need billingdb.** Remove `OperatorPricing` route, `BillingClient`, `VITE_BILLING_BASE` and the Caddy `/api/billing/*` blocks; re-source admin tiles to authdb (or hide them); drop `BILLING_INTERNAL_BASE` from auth-svc compose. billing-svc still runs.
3. **Release N+1: change backup contract in lockstep.** Remove `billingdb` from `REQUIRED_DATABASES`, `backup-db.sh`, `restore-test.sh`, selftest and the pinning test at once. **Check first** that the verifier accepts both old (9-DB) and new (8-DB) manifests, and that a fresh restore-test and backup exist before any deletion. Until then, deletion stays fail-closed.
4. **Release N+2: stop the service.** Remove billing-svc from the five `DEPLOY_*` lists, compose, Prometheus job, Jenkins/CI matrices, `deploy_provision_db`/preflight; stop the notification-svc subscription *in the same release* as removing the topic creation in `infra/kafka/create-topics.sh`. Leave `billingdb`, the role and the dump in place (rollback to N+1 images must still find the database).
5. **Later (owner decision, a separate reviewed change)**: drop `billingdb`/role after N+2 has been stable for a retention period. Never in the same release as step 4.

Rollback compatibility: steps 2–4 only remove consumers of billing-svc; the old image can be restored because `billingdb` stays. The credit/purchase surface being flag-off means no payments are in flight.

## K. Risks, missing evidence, and unresolved decisions

1. **Owner decision: is the INR credit-purchase product permanently abandoned?** Repo docs treat it as "legacy" and AEIV as the only commercial authority, but I found no explicit retirement record. Everything above assumes abandonment.
2. **The 2 donor rows** (retention, encryption, signing) are an owner decision. Removing the service does not decide them; deferral (`aa98ba6f`) keeps them untouched.
3. **UNVERIFIED: Rust billing-svc and notification-svc test bodies**: I read file names and configuration only.
4. **UNVERIFIED: live `.env.prod`** (flags and AEIV settings): not read, by design. What I could check on the running auth-svc container (env **names** only) showed `AEIV_BILLING_ORIGIN` but **no `AEIV_EVENT_SECRETS`/`AEIV_API_SECRETS`**, so AEIV signed events/pulls cannot be accepted by the running image.
5. **Subscription system is source-complete but not operationally proven on this production host** (FACT from read-only queries, which matters more than the billing-svc question):
   - `billing_events`=0, `subscription_payments`=0, `billing_sync_runs`=0: no AEIV payment or sync has ever been recorded here.
   - `systemctl list-timers` shows **no** `blisswork-billing-sync`, `billing-deletion` or `org-purge` timers (only vm-memory and certbot); `infra/systemd/` has the units, installed by hand.
   - One organisation is stored `TRIAL_ACTIVE` with `trial_ends_at = 2026-12-04 10:30 UTC` (now 2026-12-07). By the state machine it is past `suspend_at` (end + 48 h = 2026-12-06 10:30) and `delete_at` is 2026-12-11. The stored status was never advanced because the tick does not run. The Redis suspension flag follows the clock (`authz_publish.py:131`), so the org may already be blocked, but **I could not confirm** (Redis requires a password I did not use). Permanent deletion cannot happen meanwhile: the executor is unscheduled and fails closed without signed backup evidence. This is not a billing-svc issue, but it affects "expiry notifications / suspension" actually working today, and needs your attention.
   - The other org is ACTIVE via one complimentary grant (annual, expires 2027-11-23), unaffected.
6. The audit register already flags this (PY-02); `README.md` and compose comments are stale and contradict the code.
7. Prod used `3d28c0ce` images; HEAD source differs (donation removal, migrations 0040–0043). Facts about "what prod runs" come from the container and DB, not HEAD.
8. The new migration 0012 (donation tables) will be applied to prod if billing-svc runs the pending release, adding empty tables. Removing billing-svc makes that moot.

## L. Final verdict

**BILLING-SVC IS NOT REQUIRED AS A SEPARATE MICROSERVICE.**

Evidence:
- It implements a different product (prepaid credits), not subscriptions. FACT: `services/billing-svc/app/*`, migration 0001.
- Every subscription requirement is implemented and tested in auth-svc with its own tables and jobs (section C). FACT.
- Nothing calls billing-svc's internal API; no non-credit feature depends on it (section F). FACT (my grep plus an independent sweep).
- Production billingdb holds zero credit, ledger, purchase or membership rows; only 14 seed rows and 2 legacy donation rows. FACT (read-only counts, 2026-12-07).
- Keeping it has already cost two rollbacks (2026-11-02 missing DB, 2026-12-05 migration 0014) because its health is mandatory.

Conditions on the verdict: it holds provided the owner confirms the credit-purchase product is dead (K-1). Its removal is a staged project with real coupling points (J), not a one-line deletion, and it must not touch the AEIV code that is also named "billing" inside auth-svc. Separately, the operational wiring of the AEIV subscription system on this host (section K-5) needs attention regardless of what happens to billing-svc.

---

> **Superseded 2026-12-30.** The content of this review is merged into [BILLING_SVC_DECOMMISSIONING_REPORT.md](BILLING_SVC_DECOMMISSIONING_REPORT.md) (sections 2, 3.F, 16.1, 17). This file is retained, unchanged above this line, only because `docs/security/ledger/` (SECURITY_MASTER_LEDGER_2026-12-29*.csv and dispositions/agent_s_secrets.jsonl) cites it by path and line (`:132`). Delete it once that ledger is regenerated or repointed; recovery: `git show 275ae9a5:Bliss-Work/docs/billing/BILLING_SVC_ARCHITECTURE_REVIEW.md`.
