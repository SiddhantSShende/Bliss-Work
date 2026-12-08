# billing-svc decommissioning: decision closure and final release readiness

Date: 2026-12-07 · Host: `Blisswork-prod` (read-only inspection only) · Branch `Prod-Sid` @ `aa98ba6f` (local, unpushed; `origin/Prod-Sid` = `56f4525a`)
Companion to `BILLING_SVC_DECOMMISSIONING_REPORT.md` (implementation record). Corrections to that report are in section 11.

## 0. Verdict

**PARTIALLY READY for review. NOT ready to push.**

* The decommissioning change itself is complete, consistent and test-clean at source level (section 6). Nothing it touches is used by production: billing-svc served **0 non-health requests in ~46 h**, every credit/purchase/ledger table is empty, and the Kafka topic has never carried a message.
* It cannot be released **by itself**. A push to `Prod-Sid` auto-deploys the whole of `HEAD`, and two things make that unsafe today, neither caused by this change (section 8.5): (a) `docker-compose.prod.yml` is being edited by another session right now and contains a large amount of unrelated uncommitted work; (b) the first deploy would also ship the HEAD auth-svc, which suspends an expired-trial org within seconds while AEIV secrets are absent.
* Four decisions are the owner's, not mine (section 10). The most important is business confirmation that the prepaid-credit product is abandoned. I recommend retiring it; I have not assumed it.

## 1. Restrictions observed

No commit, push, merge, stash, reset, staging, deploy, container restart/recreate/stop, migration, database write, row/table/database/image/volume/topic deletion, or new environment file. Production reads used `PGOPTIONS="-c default_transaction_read_only=on"` and counted rows; no personal or payment values were read into this report. No file from another session was edited. Details in section 12.

## 2. Phase 1: the prepaid-credit product

**Question: is anything still depending on it?**

| Area | Finding | Evidence |
|---|---|---|
| Public API | Nothing calls it. billing-svc: 0 requests other than `/readyz` in ~46 h (both replicas, ~16.1k health lines each). Caddy access logging is off, so the edge proves nothing; the service's own access log is the evidence. | `docker logs` of `task-board-prod-billing-svc-1/-2` |
| Web / mobile client | None after this change. `billingClient.ts`, `OperatorPricing`, `VITE_BILLING_BASE` removed; `tsc` clean in all three packages; vitest shared 302, app 2785, web `prodCsp` 27, all green. Dead i18n strings (`billing` namespace) and a mobile `require` remain, harmless. | section 6 |
| auth-svc → billing-svc | Only `BILLING_INTERNAL_BASE` (removed from compose) and the exemption check, which is billing-svc calling auth-svc (section 4). | grep |
| Admin dashboard | **Still reads billingdb directly**: Python `app/admin/{billing,db,alerts,routes}.py`; Rust `admin_ops.rs`, `admin_reads.rs`, `adminsrc.rs`; UI `OverviewSection` ("Credits purchased"), `RevenueCreditsSection`, `ProductSections`. They read tables, not billing-svc, so they keep working (and show zeros). | read in this session |
| Notifications | `MEMBERSHIP_GRACE_STARTED`, `MEMBERSHIP_SUSPENDED`, `MEMBERSHIP_LOW_BALANCE` kinds and their Go/Rust consumer code remain. Nothing can produce them. | section 5 |
| Subscriptions (AEIV) | **No dependency.** `auth-svc/app/billing/*` touches billingdb only through the backup gate's `REQUIRED_DATABASES`. auth-svc, Rust auth-svc and all migrations have zero diff. | `git diff` empty for those trees |

**Question: does any org have historical balances or financial records?** No. Production `billingdb` (17 tables): `billing_accounts`, `credit_ledger`, `credit_purchases`, `credit_packages`, `org_membership_billing`, `org_billing_state`, the renewal-run tables, `fx_rate_cache`, `platform_operators` and `outbox` are all **0 rows**. The other eight databases have no credit-like columns. There is nothing for accounting to depend on.

**Question: are the pricing rows config or commercial commitments?** Seed config. `billing_pricing` has 14 rows, every `updated_at` = 2026-11-12 13:10, every `updated_by` NULL. No platform operator has ever existed, so no human ever edited them. They include `usd_to_inr_rate_source = "unconfigured"` and `cashfree_enabled = false`. They were never published to a customer by this product (the pricing UI is operator-only and no operator exists). They are retained untouched (billingdb is not modified).

**Question: does removal affect subscriptions?** No (above). A separate, pre-existing problem makes subscriptions non-operational (no AEIV secrets, timers or backups, see `SUBSCRIPTION_OPERATIONAL_AUDIT_2026-12-07.md`); this change neither causes nor cures it.

**Side finding for the owner.** The admin "trials" metric (`app/admin/billing.py`, `trial_summary`) counts *credit-product* trials (`cycle_status='trial'`) from billingdb. It is not an AEIV subscription-trial count and is permanently 0/unavailable. Anyone reading it as subscription health is misled.

**Recommendation.** Retire the credit product. All evidence says it never ran in production. Per your instruction I do not treat that as settled: **explicit business confirmation is required** that (a) no pre-launch commitment to credit pricing exists outside this repository, (b) no customer was promised credits, and (c) the credit-based admin surfaces (revenue/credits tiles, exemptions UI) may be retired in a later change. Until then keep everything that is kept today (source, billingdb, topic, consumers, admin readers).

## 3. Phase 2: historical donation records

Inspected read-only; nothing exported, copied or modified. **No personal or payment value appears below** (no amounts, names, emails, gateway or payment references).

**Records.** Database `billingdb`, table `support_donations`, **2 rows**.

| Row (id prefix) | status | created (UTC) | last updated (UTC) | gateway order id | gateway payment id | user id | org id |
|---|---|---|---|---|---|---|---|
| `01a1a16b…` | pending | 2026-11-03 12:38:27 | 2026-11-25 11:11:01 | absent | absent | present | present |
| `01a1f8ef…` | pending | 2026-11-20 12:29:58 | 2026-11-25 11:11:01 | absent | absent | present | present |

Both are abandoned checkouts: never paid, no gateway order or payment ever attached, `completed_at` unset. The shared `updated_at` equals the time migration `0011_donations_via_aeiv.sql` was applied (`schema_migrations`, 2026-11-25 11:11:01), so that migration, not a user action, last touched them. `support_donation_transitions`: 0 rows (1 foreign key to the table above).

**Fields (22 columns).** `id, user_id, org_id, amount_usd, amount_inr_paise, fx_rate, status, idempotency_key, receipt, gateway_order_id, gateway_payment_id, created_at, completed_at, payment_provider, currency, amount_minor, aeiv_order_id, aeiv_version, payment_reference, amount_refunded_minor, updated_at, last_synced_at`. `user_id`, `org_id`, `idempotency_key` and `receipt` are not null on every row; `amount_minor` is generated.

**Other places donation data could live.** auth DB (`authdb`): `billing_events WHERE event_type LIKE 'donation.%'` = **0**; `billing_handover_tokens WHERE purpose='donation'` = **0**. `support_donation_refunds`, `_disputes`, `_provider_events` **do not exist** in production: billingdb is at migration **0011**; `0012`/`0013` are unapplied. (Migration 0014 is deferred in `aa98ba6f`, so a deploy no longer drops these rows.)

**Existing tool.** `tools/donation-archive/` (`inventory → export → verify → readback → remove → restore`). It already provides: REPEATABLE READ read-only export, JSONL+gzip data, per-table digests, `SHA256SUMS`, a source-to-archive map, a data dictionary, row-for-row compare with the locked source, an in-memory read-back, and a gated remove. It handles absent tables (`table_absent`, `donation_archive.py` ~L813), but **that path has not been exercised against the production schema (0011)**, only against disposable PostgreSQL. I did not run `export` or `remove`.

**Archival procedure (proposed; every step needs your explicit authorisation, none was run).**

1. *Decide first* (section 10): destination, encryption method, signer, retention period, second-copy location, named operators.
2. *Destination.* A new directory outside the repository, web roots and compose bind mounts, on a volume that is not the Postgres data volume, owner = one operator account, mode `0700` (files `0600`).
3. *Inventory* (read-only): `python3 tools/donation-archive/donation_archive.py inventory --billing-dsn … --auth-dsn …`. Expect: `support_donations` = 2, transitions = 0, auth `donation.%` events = 0, handover tokens = 0, refunds/disputes/provider-events absent. Any other count stops the procedure.
4. *Export* (read-only transaction): `… export --out <dir> …` produces `<DA-id>/{donation_archive.jsonl.gz, source_to_archive_map.jsonl.gz, manifest.json, data_dictionary.json, DATA_DICTIONARY.md, SHA256SUMS}`. The manifest records the source database names (`billingdb`, `authdb`), UTC export time, tool/Python/asyncpg versions, per-table source/archived counts and digests, and the schema fingerprint.
5. *SHA-256.* `cd <DA-id> && sha256sum -c SHA256SUMS`; record the hash of `SHA256SUMS` itself out-of-band (outside the archive directory).
6. *Verify completeness.* `verify --archive <dir>` (no DB) then `verify --archive <dir> --billing-dsn … --auth-dsn …` (row-for-row against the source) and `readback --archive <dir>`. Evidence of completeness = counts equal (2/0/0/0), digests equal, read-back digests equal, no duplicate archive ids.
7. *Encrypt at rest.* The tool does not encrypt. Either store on an encrypted volume or encrypt with the organisation's backup mechanism (`scripts/backup-db.sh` uses `BACKUP_ENCRYPTION_KEY`; see `docs/BACKUPS.md`). No key is created here.
8. *Sign.* Detached signature of `manifest.json` by a data-protection-owner key (none identified in the repository).
9. *Second copy + restore test.* One offline/off-host copy; then `restore` into a **disposable** database and `verify` again (never into production). Repeat at the DB restore-test cadence.
10. *Access control.* Named operators only; read access logged by the host; never place in tickets, chat or logs.
11. *Retention.* **Unresolved.** The repository states only the 14-day *backup* retention (`BACKUP_KEEP_DAYS`), which does not govern a permanent archive. No legal or policy period is documented, and none is invented here.
12. *Only after* steps 4-9 pass and you authorise it: `remove` is a separate, destructive decision (dry-run first) and is **not** needed for this release. billingdb is retained.

**Important gap.** The earlier subscription audit found **no scheduled backups on this host** (only a one-off 2026-11-25 copy). If that is still true, these 2 rows currently have no independent copy. An authorised export (steps 2-9) before the first deploy would remove that single point of failure at zero production risk. (Not re-verified in this session.)

## 4. Phase 3: auth-svc exemptions (feature retained, nothing removed)

**What it is.** Admin-granted free access ("credit waivers"): table `admin_exemptions` (migrations 0023/0027/0028), permission `exemptions:manage`, precedence feature > module > user > workspace, status computed live (revoked/expired/exhausted/scheduled/active), optional per-use consumption counted atomically.

**Where it exists.**

| Layer | Items |
|---|---|
| Python auth-svc | `app/admin/exemptions.py` (logic), `routes.py:908` `POST /admin/v1/exemptions/check` (admin), `internal.py:25` `POST /internal/v1/admin/exemptions/check` (internal token), CRUD routes, `schemas.py`, `audit.py`, `alerts.py` |
| Rust auth-svc | `src/exemptions.rs`, `routes/admin.rs`, `routes/admin_reads.rs`, `routes/mod.rs:239` (`check_exemption_internal`), `admin_ops.rs`. (`routes/internal.rs:17` has a stale "not ported yet" comment; the route is in fact registered.) |
| Admin UI | `ExemptionsSection` (nav label "Backend-enforced credit waivers."), plus mentions in Overview, People, Ops sections; `AdminDashboard.test.tsx` |
| Tests | `test_admin_access_control`, `test_admin_success_paths`, `test_owner_invariants_db`, integration `conftest.py` (all in the 564-pass auth-svc run) |
| Docs | Module docstring ("the contract a credit-enforcement service should call"); the governance doc's "exemption" wording is unrelated trigger terminology |

**Callers.** Exactly one machine caller existed: **billing-svc** (`app/exemptions.py:37` → internal endpoint; used by `ledger.py` and `renewal.py`; Rust twin `rust-services/billing-svc/src/exemptions.rs:48`; its own `tests/test_exemption_enforcement.py`). Searches of every auth-svc module outside `admin/` (Python) and every Rust module other than the admin routes found **no other call** to `effective_exemption`/`check_exemption*`. `app/billing/*` (AEIV subscriptions, state machine, entitlement, scheduler, deletion) contains **0 references** to "exempt". Complimentary subscriptions are a separate mechanism (`app/billing/complimentary.py`, `jobs/grant_complimentary.py`, Rust `complimentary.rs`) with no link to `admin_exemptions`. Other hits for the word are unrelated: CAPTCHA platform exemptions (`captcha_exempt_platforms`), a comment in task-svc availability, a messaging test.

**Production use.** `admin_exemptions` **0 rows**; **0** admin audit rows mentioning exemptions. It has never been used.

**Conclusion.** Not obsolete in code: the admin surface, endpoints, RBAC and tests are live and consistent in both runtimes. But its *only machine consumer was billing-svc*, so after this change it enforces nothing; it is a policy store with no enforcement point. It is coupled to the credit product, **not** to AEIV subscriptions. Recommendation: keep it exactly as is until the owner decides the credit product's fate; if the product is retired, retire the exemptions feature together with the admin credit readers in one separate, reviewed change. Admin-UI wording ("Backend-enforced") overstates reality today and should be revisited then.

## 5. Phase 4: Kafka `billing.events.v1` and notifications

* **Producer.** Only billing-svc's outbox (0 rows, never produced anything). Topic `billing.events.v1`: 12 partitions, sum of end offsets **0**.
* **Consumer.** Only the group `notification-svc` (Go, deployed; image `3d28c0ce`): state Stable, 2 members, assigned on all four topics (task, auth, messaging, billing events), 12 partitions each, **lag 0**. No other group reads this topic. The Rust notification-svc port (`topics.rs`) exists but is not deployed.
* **Does removal change consumer startup?** No. The topic still exists and the consumers still subscribe; nothing in this change touches either.
* **AEIV notices are independent.** They arrive on `auth.events` (type `billing.notice`) → `billingnotice.go` → kind `SUBSCRIPTION_NOTICE`. Credit events arrive on `billing.events.v1` → `billing.go` → `MEMBERSHIP_*`. Separate topics, separate code paths.
* **Missing-topic behaviour (corrected).** The deployed Go consumer has a guard (`topics.go` `resolveSubscription`, commit `7ce8f244`, in image `3d28c0ce`): a topic the broker lacks is **dropped from the subscription with a loud ERROR**, and `watchMissingTopics` restarts the process when it appears. So deleting the topic would **not** silently stop all notifications on the deployed build. Verified: unit tests `TestSplitSubscribableDropsOnlyTheMissingTopic` and `…NeverReturnsAnEmptySubscription` pass (section 6); the broker-backed tests (`TestResolveSubscriptionAgainstARealBroker`, `TestWatcherRestartsOnceAMissingTopicAppears`) **skip without Kafka and were not run**; runtime topic deletion was not tested; production notification-svc logs contain 0 "topics missing" lines. The earlier "silently stops ALL notifications" statement (create-topics.sh comment, my first report, memory note) is true only without that guard.
* **Decision.** Do not remove the topic or the consumers now. The reason is defence in depth and the untested removal path (Go + Rust consumers, Rust equivalent not deployed, broker-backed tests not run here), not a certain outage. Safe order when the owner decides: remove consumer code in Go and Rust, verify on a host with a broker, deploy, observe, and only then delete the topic.

## 6. Phase 5: outstanding validation

All results are from this session. "Pre-existing" = same result on the unmodified base.

| # | Item | Result | Class |
|---|---|---|---|
| 1 | Backup-verifier tests with real artifacts, isolated | `scripts/ci/backup-restore-selftest.sh`: **45 passed, 0 failed**, ~6 min. Disposable Postgres 17 on an internal network, real `backup-db.sh` and `restore-test.sh`, auth-svc verifier + deletion executor against the real artifacts (uid 10001, read-only mount): `test_backup_real_artifacts.py` **7 passed** (these were the 7 skips in my earlier 564/7 run). It leaves nothing behind (0 containers, 0 networks, 0 volumes) and writes no env file; it copies scripts into a temp repo. | Verified |
| 2 | Go tests, pinned toolchain | `go.mod` says `go 1.26`; local image `golang:1.26` = go1.26.11; offline (`--network none`, `GOPROXY=off`, module cache mounted read-only). `notification-svc`: `consumer`, `db`, `httpapi`, `outbox`, `push` **ok**. Broker/DB-backed tests (`TestBillingEvent_*`, `TestBillingNotice_*`, real-broker topic tests) **SKIP** without their services. No Go source is changed by this work, so this is a no-regression check, not a feature test. | Verified (partial: skips) |
| 3 | Rust builds/tests | **Not run.** No Rust file is modified (billing-svc Rust untouched, auth-svc Rust zero diff), so the change cannot alter a Rust build; `rust:1.90-slim` and the pinned toolchain exist locally, but this host was powered off by the hypervisor twice under Rust load and is the production host. Needs a non-prod host. | Gap (low risk) |
| 4 | Image build verification | **Not run** (do not build on prod). Substitutes: `docker buildx build --check` of `apps/web/Dockerfile` reports the **same 2 `SecretsUsedInArgOrEnv` warnings before and after** (baseline `HEAD` copy compared); `docker compose config --quiet` exit 0 in both base and registry modes, **0 billing-svc references** in the resolved config (re-run after the other session's latest edit at 05:24); 4 Caddyfiles validate in disposable `caddy` containers; `promtool` valid. | Gap (a real `vite build` and image build remain) |
| 5 | Frontend browser tests | **Not run.** No Playwright or browsers are installed here (no config, no `ms-playwright` cache). jsdom/vitest suites pass (section 6). | Gap |
| 6 | Jenkins image-map failures | `scripts/check-jenkins-images.mjs`: **4 problems, identical on base and after**: `messaging-svc` and `notification-svc` Dockerfiles `COPY services/shared/workermetrics[/go.mod]`, but neither `paths` list (nor `GLOBAL_PATHS`) covers it. Effect: a change confined to `workermetrics` would not trigger those two images' rebuild. Fix is two `paths` entries each; not made (unrelated, needs approval). | Pre-existing |
| 7 | `restore-test.sh` memory flag | `scripts/restore-test.sh:131` starts the scratch restore container with `--memory 2g`. `check-resource-policy.py` forbids explicit caps (the 2026-11-26 policy removed them), so it is the 1 failure of 18. The file is unmodified by this work. The flag only bounds a disposable `--network none` scratch Postgres; it ran fine in the self-test. Fix = delete `--memory 2g`; not made. | Pre-existing |
| 8 | Root-owned `.vite-temp` | `apps/web/node_modules/.vite-temp` is `root:root`, created 2026-12-05 07:24 (by a root-run process that day; cause not investigated). Makes `vitest`/`vite` fail with `EACCES` for the normal user. Workaround used: `--configLoader runner`. Fix needs `sudo chown`/remove; not done. | Pre-existing |

Other results (R5, unchanged and still valid): `node --test scripts/ci/*.test.mjs` 66/66; `check-rust-first.sh` guard passes (self-test 23/23); `tsc --noEmit` clean for shared/app/web; eslint on changed TS clean; auth-svc sandbox 571 tests, 564 passed, 0 failed (7 skipped, now covered by item 1); two `test_org_lifecycle_purge_race` tests fail only when run alone (order-dependent, pre-existing).

**Regressions found: none.** Three tests and one guard failed *because of* the change and were fixed within it (3 `pipeline.test.mjs` release tests that named billing-svc, repointed to telemetry-svc; the stale Rust-first exception line).

## 7. Phase 6: concurrent-change protection

Nothing of another session was discarded, reset, stashed, staged or overwritten. Index is empty (`git diff --cached` = 0 files).

**Tracked tree: 36 entries. 35 are this work (31 M, 4 D); the 36th, `docker-compose.yml`, appeared during this session and is another session's** (the same compose consolidation; I did not touch it). One more exception exists at *hunk* level:

* `docker-compose.prod.yml` (**shared; modified by another session at 05:24 today, while I was working**): of its 13 hunks, **3 are mine** (billing-svc block → tombstone comment; `BILLING_INTERNAL_BASE` removed from auth-svc env; adjacent comment) and **10 are another session's** uncommitted work, now ~+500 lines: a two-mode nginx image/`WEB_DIST_TARGET` switch replacing `docker-compose.registry.yml`, the `LIVEKIT_CONFIG_FILE` mount, `networks: [taskboard, converter]`, and external-mailbox services "folded in from the former `docker-compose.extmail.yml`". I did not touch those and they are included in nothing I validated except the post-edit `compose config` (exit 0).
* `Makefile` (11 hunks): all 11 are mine (3 are comment/log-text edits that mention roles, not billing keywords).
* The other 33 files contain only decommissioning hunks.

**Untracked.** Mine: `BILLING_SVC_DECOMMISSIONING_REPORT.md`, `BILLING_SVC_FINAL_RELEASE_READINESS.md` (this file), `BILLING_SVC_ARCHITECTURE_REVIEW.md`, `SUBSCRIPTION_OPERATIONAL_AUDIT_2026-12-07.md`, `AEIV_FRIDAY_CONFIGURATION_RECONCILIATION_2026-12-07.md`, `services/billing-svc/DECOMMISSIONED.md`, `rust-services/billing-svc/DECOMMISSIONED.md`. Another session's: `docs/production-readiness-audit/` (touched within the last 6 h).

**Other work streams that overlap this change.**

* `~/projects/Bliss-Work-remediation.patch` (529 files, never applied) and the worktree `~/projects/Bliss-Work-validation` (branch `audit/remediation-validation`, 412 modified files) both modify **18 of my files**. `patch --dry-run` of the remediation patch over those 18: **13 apply cleanly, 5 have hunk conflicts** (nothing written, no `.rej`/`.orig`): `Makefile` (their `--no-recreate postgres` change in `deploy_provision_db`, which I rewrote), `apps/web/src/main.tsx`, `docker-compose.prod.yml` (3 hunks; they add `MIGRATIONS_*` env to billing-svc and a note that retiring the service is an owner decision, intent compatible), `docs/DEPLOY.md` (health-timeout text), `packages/shared/src/api/client.ts` (a note on the credit-purchase methods I deleted). That patch also edits billing-svc source, `docs/billing/DONATIONS.md` and `auth-svc/app/billing/events.py`.
* **Root `.github/workflows/ci.yml` (git root, outside this app dir) was not edited and still lists billing-svc** (I missed it in the first inventory): unit-test matrix (L281), integration matrix (L345), Trivy image-scan matrix (L614, which *builds* the billing-svc Docker image), pip-audit matrix (L668). Left alone because the validation worktree also modifies that file. Effect after release: CI keeps testing/scanning the retained source (harmless, wasted minutes), but if billing-svc source is ever deleted those jobs fail. `deploy-prod.yml` was read: no billing-svc reference.

## 8. Phase 7: release and rollback assessment

### 8.1 Exact change set (nothing committed)

35 tracked files, +241/−1031 lines (`git diff --stat`):

* **Removed from deployment:** `docker-compose.prod.yml` billing-svc service (tombstone comment left); `docker-compose.rust.d/billing-svc.yml` deleted; Makefile `DEPLOY_BUILT_SERVICES`, `DEPLOY_SHA_IMAGES`, `DEPLOY_HEALTH_SERVICES`, `DEPLOY_CORE_SERVICES`, `DEPLOY_CORE_HEALTH_SERVICES`; `deploy_provision_db` now only runs the read-only role preflight (`scripts/preflight-db-roles.sh`); `VITE_BILLING_BASE` edge guard removed; `Jenkinsfile` `IMAGES['billing-svc']`; Prometheus scrape job; `RUST_APPROVED_EXCEPTIONS.txt` stale line.
* **Routes removed/changed:** `/api/billing/*` in `Caddyfile`, `.internal`, `.internal.proposed`, `.waf` → `respond 404` (the `@rzdirect` deny and the AEIV webhook matcher are intact). Auth-svc env `BILLING_INTERNAL_BASE` removed (inert).
* **Web client:** `OperatorPricing` page and test, `billingClient.ts`, `VITE_BILLING_BASE`, related types/query keys/routes/titles/CSP test.
* **CI/build:** `pipeline.test.mjs` repointed (66/66); `apps/web/Dockerfile` drops the billing build arg/env.
* **Retained on purpose:** billing-svc source (Python + Rust, with `DECOMMISSIONED.md`), `billingdb` (17 tables; `support_donations` 2 rows; `billing_pricing` 14 rows; `schema_migrations` to 0011), deferred migration 0014, `billing.events.v1` topic, Go/Rust notification consumers, admin credit readers, exemptions feature, `BILLING_DATABASE_URL`/`BILLING_INTERNAL_*` settings, the `billing` i18n namespace, `create-billing-db.sh` (banner only), backup gate `REQUIRED_DATABASES` (billingdb stays backed up).

### 8.2 Retention requirements

* billingdb must **not** be dropped, recreated or pruned until the donation archive (section 3) exists, is verified and the retention owner has decided.
* The topic stays until consumers are removed and verified on a broker host.
* Old billing-svc images must be kept for rollback. Present now: `3d28c0ce` (running), `56f4525a`, `63ecf26b`, `latest`. `deploy_prune_old_images` iterates only managed images, so billing-svc images are **no longer auto-pruned**; they stay until someone removes them by hand.

### 8.3 First-deploy impact (predicted from source; not executed)

* `make prod-deploy` runs `compose up -d --remove-orphans`: **`billing-svc-1` and `billing-svc-2` are stopped and removed automatically** as orphans. No customer path uses them; the topic, database and volumes are untouched.
* Caddy config changes → the deploy's Caddy validation (disposable container) and reload. `/api/billing/*` returns 404 instead of proxying to a service that no longer exists.
* Prometheus config changes (job removed). No Prometheus is running on this host today (earlier audit).
* auth-svc is recreated (its env changed) and, because prod runs `3d28c0ce` while `HEAD` is newer, **the new auth-svc image ships all subscription changes since then**.
* The other session's compose hunks (nginx mode, LiveKit config path, extmail fold-in) would deploy in the same push.
* **Expected user impact of this decommission alone: none.**

### 8.4 Rollback

*What the deploy's automatic rollback will NOT do:* `deploy_rollback` resets to the previous commit, but the service lists were expanded from the *new* Makefile when the run started, so it does not restart billing-svc.

*Manual restore of billing-svc (do not execute without an approved incident):*
1. Code: revert the decommission commit, or restore from the pre-change `HEAD` the following files: `docker-compose.prod.yml` (service + env), `docker-compose.rust.d/billing-svc.yml`, `Makefile`, `Jenkinsfile`, 4 Caddyfiles, `prometheus.yml`, web client files, `RUST_APPROVED_EXCEPTIONS.txt`.
2. Images: tag `3d28c0ce` (the version that ran) is already local; no build needed.
3. Redeploy the reverted tree through the normal deploy (re-adds the service; `create-billing-db.sh` and the role preflight return in the Makefile; billingdb needs no change because it was never touched).
4. Verify: `/readyz` on both replicas, `docker compose ps`, Caddy route returns upstream not 404, notification-svc lag still 0.

No data rollback is needed: no data is changed by the decommission.

### 8.5 Risks not mitigable before deploy

1. **Shared compose file.** Another session's large uncommitted edit is mixed into the file I changed; it must be committed/reviewed by its owner, or the two changes separated, before any push. This is the main blocker to a clean release.
2. **Auto-deploy.** Pushing to `Prod-Sid` deploys immediately (no gate); no pre-flight on a non-prod host exists.
3. **Newer auth-svc rides along.** Expired-trial org (trial ended 2026-12-04, sole user is its org admin) is stored `TRIAL_ACTIVE` but computed `SUSPENDED` since 2026-12-06 10:30; the new image will suspend it within seconds and it cannot pay (AEIV secrets absent, handover 503). Separate decision; unrelated to billing-svc, but arrives with it.
4. **Unverified paths:** Rust builds/tests, Docker image builds, `vite build`, browser tests, broker-backed Go tests, the Rust notification-svc. All low-probability for this change but not demonstrated.
5. **Remediation patch conflicts** (5 files) will need hand-merging whenever that patch is applied.
6. **CI matrices** in the root `ci.yml` still reference billing-svc (cosmetic until the source is deleted).
7. **No backups / no archive** of the 2 donation rows (section 3).

## 9. Why PARTIALLY READY and not READY FOR REVIEW

The change itself would be READY FOR REVIEW: scope is minimal, reversible, verified at source level, and has no production data impact. It is "partially" because (a) release cannot be separated from another session's uncommitted compose rewrite and from the newer auth-svc that rides along, (b) several verification layers were impossible on this host (section 6), and (c) the product-abandonment confirmation and donation-retention decisions are open.

## 10. Unresolved decisions (owner)

| # | Decision | Needed by | My recommendation |
|---|---|---|---|
| D1 | Confirm the prepaid-credit product is abandoned (no external commitments to credit pricing or customers) | before any *further* removal (admin readers, exemptions, consumers, topic, billingdb) | Retire, in separate reviewed changes |
| D2 | Donation records: authorise export; choose location, encryption, signer, retention period, second copy, named operators | before first deploy ideally; mandatory before any billingdb change | Export now (read-only), keep billingdb |
| D3 | Exemptions feature: keep as a dormant policy store or retire with the credit product | with D1 | Keep until D1; retire together |
| D4 | Commit structure and push timing; who owns and commits the other session's compose rewrite; whether to merge with the remediation patch | before push | Separate commits; do not push until compose is clean |
| D5 | Newer auth-svc / expired-trial org / AEIV secrets | before push (per subscription audit) | Decide the org before the push |
| D6 | Provide a non-prod Go + Rust + image-build host and a browser test runner | to close section 6 gaps | Needed |
| D7 | Root `.github/workflows/ci.yml` matrices; Jenkins `workermetrics` paths; `restore-test.sh --memory 2g`; root-owned `.vite-temp` | when approved | Small, separate fixes |
| D8 | Kafka topic/consumer removal sequencing | after D1 | Consumer first, verified on a broker host, then topic |

## 11. Verification gaps (complete list)

Rust builds and tests · Docker image builds (including web) · `vite build` · browser/e2e tests · broker/DB-backed Go tests (skipped) · runtime topic-deletion behaviour · donation archive tool against the production (0011) schema · Razorpay dashboard and AEIV (not reachable from here) · `.github/workflows` execution · a real Jenkins run · production-side confirmation that no backup exists (taken from the earlier audit).

**Corrections to earlier artefacts:** `BILLING_SVC_DECOMMISSIONING_REPORT.md` item 1 said a missing topic "silently stops every notification"; a correction note (and the missing root `ci.yml`) is now appended there. The `infra/kafka/create-topics.sh` comment is left as is: it records the real 2026-10-21..11-20 incident that happened before the guard existed. The private memory note was corrected too.

## 12. Statement of actions

**No commit, push, merge, stash, reset, checkout of another branch, or staging was performed. No production deployment, container restart/recreate/stop, migration, environment-variable change, or database modification was performed. No billingdb, table, row, image, volume or Kafka topic was deleted.** Production was only read: row counts and presence checks through read-only transactions, container logs and status, Kafka metadata. The only things created were this report, the earlier reports and `DECOMMISSIONED.md` markers, and disposable test resources (a scratch Go cache, a disposable backup self-test stack) that were removed or were confined to the session scratchpad. No environment file was created by this work. Those four exist, plus a fifth, `.env.ws-load` (gitignored, created 2026-12-04 04:33, before this work), which I did not create, touch or delete; whether it should exist under the four-file rule is for you to decide. No AEIV subscription functionality was modified (auth-svc and Rust auth-svc have zero diff).
