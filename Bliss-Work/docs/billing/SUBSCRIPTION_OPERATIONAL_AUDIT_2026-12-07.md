# Subscription system: operational state audit (production)

Date: 2026-12-07 ~04:50 UTC. Host `Blisswork-prod`, repo `Bliss-Work` at `aa98ba6f` (local, unpushed).
Scope: does the subscription architecture *operate* in production, not only exist in source.
Method: read-only. SELECT-only SQL (`default_transaction_read_only=on`), `docker exec` of read-only Python/`env` name listings, `docker cp` of the running image's code to a scratch directory, `docker logs`, `systemctl list-*`. Tests ran only in the disposable, network-isolated sandbox (`tools/dev/python-svc-sandbox.sh`). No secret value was printed or stored. No timer, container, migration, subscription state, commit, push or deploy was touched.

Labels: **FACT** = observed in production or source. **INFER** = reasoned from facts. **UNVERIFIED** = could not be established.

---

## 0. The finding that changes everything: production runs a different auth-svc than the source

Production auth-svc runs image `task-board/auth-svc:3d28c0ce` (built 2026-11-25). The repo HEAD differs materially. FACT (files extracted from the running container and compared with `git diff 3d28c0ce HEAD`):

| Capability | Running image (3d28c0ce) | Repo HEAD |
|---|---|---|
| Payment-evidence rule (`snapshot_rules.py`, migration 0041 logic) | **absent** | present |
| Deletion executor (`billing/deletion.py`, `jobs/billing_deletion.py`) | **absent** | present |
| Backup verification gate (`backup_verification.py`) | **absent** | present |
| AEIV deletion notice (`aeiv_deletion_notice.py`) | **absent** | present |
| Redis suspension flag follows the clock | **no: stored status only** (`authz_publish.py:119-141`) | yes: stored status OR clock |
| Renewal reminder | 7 days (`policy`: `renewal_reminder_days=7`) | 3 days (approved rule) |
| Donation hand-over code | present (`billing_donation.py`) | removed |
| Expiry (48 h), deletion (7 d), trial (7 d) values | same | same |

The production database, however, is already at the HEAD schema for auth (migrations 0040-0043 were applied during the rolled-back deploy of 2026-12-05). So production runs older code on a newer schema.

Everything below says which of the two applies.

---

## Phase 1: AEIV integration

### 1.1 Credentials: where configured, and can the running service reach them

FACT:
- The only mechanism is environment variables `AEIV_EVENT_SECRETS` (events AEIV signs) and `AEIV_API_SECRETS` (hand-over tokens and pull calls). `config.py:98-99`, `env_file=None`, no `_FILE` variant, no Docker secrets (the node is not a swarm manager), no `/run/secrets`.
- Searched every source the code could use: running container environment (names), `.env.prod` (names only; `AEIV_BILLING_ORIGIN` and `AEIV_BILLING_PAGE_URL` are present, the two secret variables are **not in the file at all**, mtime 2026-12-05 07:04), `docker-compose.prod.yml` (no AEIV secret entry), mounts of the auth-svc container (`./keys` read-only, DB CA only; `./keys` holds the JWT pair only), other compose files, host `/etc/blisswork`, `/run/secrets`, `/opt/blisswork` (absent).
- Inside both replicas, the application's own parser reports: `event secrets parsed: 0`, `api secrets parsed: 0`, `aeiv_client.is_configured(): False`.
- Conclusion: **the AEIV secrets exist in no configuration source on this host.** (Your caution was right to ask; I checked every mechanism rather than only `env`.)

### 1.2 Consequences in the running image (FACT from code + counts)

| Path | Behaviour with no secrets |
|---|---|
| `POST /v1/integrations/aeiv/billing/webhook` (reachable: Caddy `@aeivwebhook` route present in the live Caddyfile) | logs `aeiv_event_secrets_missing`, answers **503** `unavailable` (so AEIV would retry, then park). Nothing is stored. |
| `POST /auth/billing/handover` (the "Subscribe" button) | **503** `billing is not configured on this server` (`BILLING_NOT_CONFIGURED`). No admin can reach AEIV checkout. |
| Pull reconciliation / `POST /auth/billing/refresh` | not run / `not_configured` |
| Deletion gate 2 (HEAD only) | `aeiv_credentials_missing` blocks deletion |

Evidence of past activity: 0 rows in `billing_events`, `subscription_payments`, `billing_handover_tokens`, `billing_feed_checkpoints`, `billing_feed_replay`; 0 log lines mentioning AEIV in either replica; 0 edge hits on the webhook path in 7 days. **No AEIV event, payment or hand-over has ever reached this production.**

### 1.3 Do authentication, persistence, retry, idempotency and activation work as designed?

Source review plus disposable-environment tests (HEAD code; about 350 tests across 16 files (pytest printed progress dots only, no totals line); **all pass except 2**; the 2 failures are `test_org_lifecycle_purge_race.py::test_request_delete_still_works_when_nothing_races_it` and `::test_cancel_delete_still_works_when_nothing_races_it`, both `CryptoError: cryptor not initialized` in test setup, reproducible alone; the race-protection tests in that file pass. INFER: harness initialisation, not a product defect; UNVERIFIED whether it is a sandbox-only artefact).

| Question | Result | Evidence |
|---|---|---|
| Event signature verified correctly | Yes. HMAC-SHA256 over `t.raw_body`, `kid` lookup, ±300 s tolerance, constant-time compare, malformed headers cannot raise | `signing.py`; `test_bad_signatures_get_401_and_store_nothing` |
| Payment confirmations persisted | Yes, stored first (`INSERT ... ON CONFLICT DO NOTHING` into `billing_events`), then processed; a store failure answers 503 so AEIV retries; a processing failure answers 200 and the worker retries | `aeiv_webhook.py`; `test_store_failure_answers_503_but_processing_failure_answers_200` |
| Failed events retried | Yes, by `billing_sync` step 2 (`received`/`failed` rows with back-off) | `jobs/billing_sync.py`; `test_missed_webhooks_are_recovered_through_the_event_feed` |
| Duplicates idempotent | Yes, by event id, by `(subscription, payment_reference)` unique key, by version ordering | `test_duplicate_event_is_a_noop_200`, `test_the_same_payment_delivered_under_a_new_event_id_is_recorded_once` |
| Activation after confirmation | Yes (monthly and annual, seats from the verified snapshot) | `test_a_valid_signed_payment_confirmation_activates_and_records_the_payment`, `test_annual_confirmation_sets_a_year_and_the_seat_count` |
| Unpaid / unverified grants nothing | Yes, in HEAD only | `test_grants_access_without_payment_evidence_grants_nothing` |

So the HEAD code passes its own contract tests. It has never run against a real AEIV delivery in this production, and **the running image does not have the payment-evidence rule**. UNVERIFIED: AEIV's side (whether a webhook URL and signing keys are registered at AEIV for this host); the only way to know is AEIV or a signed test event, which I did not send.

---

## Phase 2: Lifecycle automation

### 2.1 Where each job runs, and what is installed

| Job | Designed as | Installed in production? |
|---|---|---|
| billing-sync (15 min: inbox retry, AEIV pull, lifecycle tick, flags) | host systemd timer `blisswork-billing-sync.timer` → `scripts/billing-sync.sh` → `docker exec <auth-svc> python -m app.jobs.billing_sync` | **No** |
| billing-deletion (permanent deletion executor) | script only, `scripts/billing-deletion.sh`; the script says "NOT installed by anything"; **no systemd unit exists for it** (`ls infra/systemd`) | **No** (and code absent from the running image) |
| org-purge (daily 05:00 UTC) | `blisswork-org-purge.timer` → `scripts/purge-orgs.sh` | **No** |
| nightly backup 02:30, restore-test 03:30, offsite | `blisswork-backup.timer`, `blisswork-restore-test.timer` | **No** |

FACT for "no": `systemctl list-unit-files` shows only `blisswork-vm-memory.{service,timer}` among BlissWork units; `systemctl list-timers --all` (21 timers) has no billing, purge or backup entry; user timers: only `launchpadlib-cache-clean`; user crontab empty; `/etc/cron.d`, `cron.daily`, `cron.hourly` have only OS entries; no scheduler container runs (31 containers listed; none is a scheduler); `journalctl -u 'blisswork-*'` shows only vm-memory. UNVERIFIED: root's crontab (`/var/spool/cron/crontabs` is permission-denied for me; I did not use sudo).

### 2.2 Alternative or internal schedulers

FACT: `app/main.py` starts exactly two background tasks (`authz_publisher.run`, `audit_archive.run`) in the live image and in HEAD. There is **no in-app lifecycle scheduler**. The authz publisher does run every ~20 s in production, but in the live image it only republishes flags from the *stored* status, which nothing updates.

### 2.3 Required properties (HEAD code, tests in sandbox; not exercised in production because nothing runs)

| Property | Result | Evidence |
|---|---|---|
| Failures logged and retried | Yes; non-zero exit turns the unit red; run row `ok/degraded/failed/abandoned` | `billing_sync.py`; `test_a_failing_tick_is_recorded_and_exits_nonzero` |
| Missed executions recovered | Yes: `Persistent=true`, status derived from facts + clock, feed checkpoints | `test_a_run_that_was_missed_is_fully_recovered_by_the_next_one` |
| Concurrent execution prevented | Yes: `pg_try_advisory_lock`; crashed run marked abandoned | `test_a_second_concurrent_run_is_refused_by_the_database_lock`, `test_a_crashed_run_is_marked_abandoned_by_the_next_one` |
| Idempotent | Yes | `test_repeating_a_run_changes_and_duplicates_nothing` |
| Health check | `python -m app.jobs.billing_sync --check` (exit 0 iff a tick completed within 45 min) | `billing_sync.py:239-249` |

### 2.4 Defects that would break the documented install on THIS host (FACT)

1. All unit templates hard-code `/home/ubuntu/BlissWork/Bliss-Work`, `/home/ubuntu/bliss-backup-key.txt` and `Requires=snap.docker.dockerd.service`. This host's user is `blisswork`, the repo is `/home/blisswork/projects/Bliss-Work/Bliss-Work`, and Docker is the apt `docker.service` (active; `snap.docker.dockerd` inactive/absent). `sudo cp infra/systemd/blisswork-billing-sync.*` per the README would install units that fail. Only the backup timers have a renderer (`install-backup-timers.sh`, which states this exact problem).
2. `scripts/billing-sync.sh` finds auth-svc by compose labels and works here (I confirmed it resolves `task-board-prod-auth-svc-1/2`). `compose ps` in `compose-job.sh` (used by `purge-orgs.sh`, `billing-deletion.sh`) also works here (lists services).
3. The units also expect `BACKUP_DIR=/var/backups/blisswork`, `/etc/blisswork/backup-signing/manifest-ed25519.pem`, `/etc/blisswork/backup.key` (all missing; see 4.4).

---

## Phase 3: The expired trial organisation

Facts (read-only; identifiers shortened):

| Item | Value |
|---|---|
| Org `01a21c8e…` stored status | `TRIAL_ACTIVE`, plan `trial`, `trial_ends_at` 2026-12-04 10:30:08 UTC, no subscription, no complimentary grant |
| Calculated by the live resolver, now | `SUSPENDED`, `access=False` since **2026-12-06 10:30:08**; `delete_at` 2026-12-11 10:30:08 |
| Users | 1, the `org_admin` (no members) |
| Redis `orgsusp:*` keys | **none** (scanned through the auth-svc's own connection; `authz:ready` present) |
| `subscription_transitions` for it | none |
| `billing_notifications` ledger / `billing.notice` events ever emitted | 0 / 0 (outbox has 86,310 rows, none are billing notices) |
| The other org | `ACTIVE`, complimentary annual grant to 2027-11-23, 8 active users; computed `ACTIVE`; consistent |

Discrepancy table for the expired org:

| Layer | Says | Why |
|---|---|---|
| Stored status | TRIAL_ACTIVE | nothing writes it (no billing-sync) |
| Calculated entitlement | SUSPENDED / no access | pure resolver over facts + clock |
| `GET /auth/billing/status` | the computed state (resolved per request) | `entitlement.get_entitlement` |
| Redis flag, therefore the shared guard in every service, ws-gateway and the auth-svc suspended-org middleware | **not blocked** | the **live** publisher flags only stored `SUSPENDED/DELETION_PENDING/DELETED` |
| New sessions / refresh | blocked for non-admins by a clock-based check (`service.org_subscription_blocks`, called at lines 732 and 905), but this org has no non-admin; **admins are exempt by design** | design: the admin must reach the subscription page |
| Actual access (INFER; no authenticated request was made) | **full access for its admin on every service** | flag absent, admin exempt, no confinement middleware active |
| Can the admin pay? | **No** | hand-over answers 503 (no AEIV secrets) |
| Expiry notices | **none sent** (trial-final-day, trial-expired) | notices fire only inside `lifecycle.recompute`, called only by billing-sync and event application |

Other points asked:
- *Entitlement middleware independently checking expiry*: only the two session-creation checks above and the `/auth/billing/status` read. Per-request enforcement everywhere else is the Redis flag. The infra README's statement "entitlement is still correct (it is derived on read)" is therefore **inaccurate for enforcement** in the running image.
- *Cached entitlements bypassing suspension*: access tokens live 300 s, flags 10 min TTL, the guard fails **open** if Redis is unavailable (`authz_version.org_suspended`). A flagged org can keep a valid token up to 5 minutes. The client caches (`useSubscription`) are display only.
- *Desktop and mobile*: `apps/desktop`, `apps/mobile` and `apps/web` share `packages/app` and `packages/shared`; enforcement is entirely server-side (there is no client-side `ORG_SUSPENDED` interceptor), so they behave the same as the web client. No client-specific bypass found. UNVERIFIED by a live client.
- *Admin notifications*: none generated (above). The pipeline after generation (auth.events to notification-svc/email-worker) was not tested.

**What will happen the moment anything starts the lifecycle** (INFER from live `scheduler._one`, `lifecycle.recompute`): with AEIV unconfigured, the scheduler skips its "ask AEIV first" safety (`ask_aeiv=False`), so the first billing-sync tick moves this org to `SUSPENDED`, sends the trial-expired and suspended notices, and creates a deletion job (which nothing in the live image executes). The admin would be confined to billing endpoints, where checkout answers 503. The same happens within ~20 s of deploying HEAD's auth-svc (its publisher follows the clock). This org has been in policy violation since 2026-12-06 10:30 UTC.

---

## Phase 4: Deletion safety

### 4.1 In production today
FACT: the running image has **no billing-driven deletion code**. `organization_deletion_jobs` is written by `lifecycle._sync_deletion_job` but nothing in that image reads it. `jobs/purge_orgs.py` handles only user-requested deletions (`orgs.delete_requested_at`); it is not scheduled; there are 0 orgs with a deletion request and 0 deleted. **Premature or unverified deletion cannot occur in production today** (safe by absence). `organization_deletion_jobs` has 0 rows.

### 4.2 HEAD design, verified by reading `deletion.py` and by the sandbox tests
Dry run by default; four gates: (1) eligibility under the subscription and job row locks: pending job, org not already deleted, no live complimentary grant, resolver says `DELETION_PENDING`, `now >= delete_at` (7 days after period end), **payment-verified paid history required (never-paid trials are `SKIPPED:trial_only_organisation`)**, no unapplied AEIV event; (2) AEIV re-verification (credentials present, authenticated, valid, same org, not older than stored; any failure blocks); (3) signed backup + isolated-restore evidence, bound by hash, newer than suspension, recent, all nine databases + globals, this org recovered in the restore test; (4) a destructive transaction that re-takes the locks, re-runs gate 1, re-checks the backup is not older than suspension and that evidence is not older than 300 s, and re-validates the artefacts; a failure rolls back the whole transaction including the AEIV deletion notice. Blocks are recorded with reasons, retried every run, and alerted from the 3rd consecutive block. Concurrent runners delete each org once. Sandbox: all `test_aeiv_deletion*`, `test_deletion_safety*` tests pass (about 30 tests covering each block reason).

Result: HEAD cannot delete prematurely or without verified backup evidence **in the tested paths**. In production it cannot currently pass gate 2 or gate 3 anyway (no AEIV secrets, no backup mount or signing key; see 4.4). The expired trial org, never paid, is excluded from this path altogether.

### 4.3 Is `billingdb` in the deletion backup set a necessary dependency?
`backup_verification.REQUIRED_DATABASES` includes `billingdb` (pinned to `backup-db.sh:40` and `restore-test.sh:43` by a test).
- FACT: billing-svc has no `org.deleted` consumer (grep over Python and Rust sources). The services that erase org data on purge (messaging, notification, task, integrations, sticky, telemetry, email) consume it; billing does not. The deletion transaction destroys authdb rows and crypto-shreds keys.
- FACT: billingdb holds no org rows (all credit tables 0; only 2 legacy donation rows).
- Conclusion: **it is an obsolete coupling for deletion safety.** The backup requirement exists to prove the data being destroyed is recoverable; nothing in billingdb is destroyed or needed to recover the organisation. It is a conservative "all databases" rule and a potential false block (a failed billingdb dump blocks every deletion). Removing it needs the lockstep change listed in the earlier review (verifier list, backup, restore-test, selftest, pinning test), accepting old and new manifests.
- Side note (INFER): because billing-svc never erases org rows on purge, any future credit rows would outlive a deleted organisation (a data-protection gap). Today there are none.

### 4.4 Backup status (FACT)
- No backup timer, no restore-test timer, no signing key (`/etc/blisswork/backup-signing` absent), no encryption key (`/etc/blisswork/backup.key`, `/home/ubuntu/bliss-backup-key.txt` absent), no `BACKUP_DIR` entry in `.env.prod`, no `/backups` mount in the running auth-svc.
- `/var/backups/blisswork` exists (root:root 0700, created 2026-10-27, directory mtime unchanged since). Contents unreadable without sudo (UNVERIFIED), but an unchanged mtime means nothing has been added at its top level since creation.
- The only database dumps found: a one-off `~/rnr-backups/dst-20261125T094737Z/*.dump` (2026-11-25, all nine DBs). It is not in the signed-manifest format and cannot satisfy the verifier.
- `./keys/backup-manifest-ed25519.pub.pem` (referenced by compose) does not exist.
- Impact beyond subscriptions: **production has no scheduled backups at all** (INFER from the missing timer; UNVERIFIED if another mechanism exists off-host, e.g. a hypervisor snapshot).

---

## Phase 5: Recovery plan (plan only; nothing executed)

Order matters. Steps 1-2 must precede any timer, because the first tick suspends the expired trial org and the admin then cannot pay.

| # | Component | What is required | Notes |
|---|---|---|---|
| 0 | **Owner decisions** (before anything) | (a) How to treat the expired trial org: allow time/convert, grant a complimentary period, or accept suspension. (b) Confirm the intended deployment target: the code that must run is HEAD (or newer), not `3d28c0ce`. | The state-machine policy (suspend 48 h after end) has already been exceeded for 1 day |
| 1 | **AEIV credentials** | Obtain from AEIV: event-signing secrets (`kid:secret`, ≥32 chars each) and API secrets; register `https://app.blissworknetwork.com/api/v1/integrations/aeiv/billing/webhook` at AEIV; set `BLISSWORK_APP_URL` | Put in `.env.prod` as `AEIV_EVENT_SECRETS`, `AEIV_API_SECRETS` (the only supported mechanism); recreate auth-svc containers; verify with `aeiv_client.is_configured()` and a signed test event from AEIV. Never log values. |
| 2 | **Deploy HEAD auth-svc** (the pending release, after approval) | Image from HEAD; `.env.prod` unchanged except step 1; migration state already at 0043 | Brings payment-evidence, clock-aware flags, 3-day reminder, deletion code. Consequence: the expired trial org is flagged within ~20 s. Do after step 0(a). |
| 3 | **billing-sync timer** | Rendered unit with this host's paths: `User/WorkingDirectory=/home/blisswork/projects/Bliss-Work/Bliss-Work`, `Requires=docker.service` (not snap), `ExecStart=…/scripts/billing-sync.sh`; `OnCalendar=*:00/15 UTC`, `Persistent=true`, `TimeoutStartSec=600` | Needs: docker group (blisswork is a member), healthy auth-svc, DB advisory lock (auth DB role). No new secrets. Health: `docker exec task-board-prod-auth-svc-1 python -m app.jobs.billing_sync --check`. First run: check `billing_sync_runs`. |
| 4 | **Monitoring** | Prometheus + Alertmanager + Pushgateway are **not running** (no such containers); the rules (`billing_sync.yml`, `billing_deletion.yml`, `backup.yml`) cannot fire | Until deployed, use `--check` plus `journalctl -u blisswork-billing-sync` from a cron/uptime check |
| 5 | **Backups** (also required for 6-7) | `/etc/blisswork/backup.key` (root 0600, copy kept off-host), Ed25519 manifest signing key on the host (private, root) and its public half at `./keys/backup-manifest-ed25519.pub.pem`, `BACKUP_DIR`, `BACKUP_READ_GID` group for auth-svc, off-site target; install via `infra/systemd/install-backup-timers.sh` (it renders host-correct units; dry run first); `docker-compose.prod.yml` bind mount of `/backups` into auth-svc | Run one backup and one restore-test manually and verify evidence before 6 |
| 6 | **org-purge timer** (user-requested deletions) | Rendered unit as step 3 with `ExecStart=…/scripts/purge-orgs.sh`, 05:00 UTC, strictly after backup (02:30) | Not billing-related, but currently no erasure request would ever complete (0 pending) |
| 7 | **billing-deletion** | A rendered unit/timer does not exist; write one only after 1, 2, 5 are proven; keep `BILLING_DELETION_EXECUTE` off until dry runs report `would_delete` only for intended orgs | The code supplies fail-closed gates; run dry-run first for several nights |
| 8 | **Related timers listed as not installed** | `blisswork-redact-expired-secrets` (billing notices carry recipient emails), `prune-event-tables`, `refresh-token-prune`, `restore-test` | Per `infra/systemd/README.md` |

Rollback of any timer: `systemctl disable --now <timer>`; stored status goes stale again and nothing is lost.

---

## Phase 6: Final report

1. **AEIV integration**: **NOT OPERATIONAL.** No secrets in any configuration source; webhook answers 503, checkout hand-over answers 503; never received an event. Code (HEAD) verified by tests; running image lacks the payment-evidence rule.
2. **Lifecycle scheduler**: **NOT RUNNING.** No timer, cron or in-app scheduler; `billing_sync_runs` = 0.
3. **Expired trial organisation access**: stored TRIAL_ACTIVE, computed SUSPENDED since 2026-12-06 10:30 UTC, **no Redis flag, admin has effectively full access** (INFER, no live login attempted); it also cannot buy.
4. **Expiry notifications**: **NONE sent** (0 in ledger and outbox); and the running image would use a 7-day reminder, not the approved 3.
5. **Suspension**: designed and tested, **not enforced in production** (flag derives from stored status only in the running image).
6. **Deletion pipeline**: not running; running image has no deletion executor; safe by absence. HEAD's design is fail-closed and tested.
7. **Backup verification**: **NOT OPERATIONAL.** No scheduled backups, no signing/encryption keys, no mount, no public key file; only a one-off 2026-11-25 dump.
8. **Exact missing infrastructure**: AEIV secrets and AEIV-side webhook registration; HEAD auth-svc deployment; billing-sync, org-purge, backup, restore-test, billing-deletion timers (host-correct units); backup encryption/signing keys, backup mount and key file; Prometheus/Alertmanager/Pushgateway; off-site backup target.
9. **Recovery steps**: section 5, in order 0 to 8.
10. **Risks**:

| Severity | Risk |
|---|---|
| Critical | Production has no automated backups or restore tests (platform-wide, beyond subscriptions) |
| High | No customer can subscribe or pay: AEIV not configured (revenue and the only route out of a lapsed trial) |
| High | Lifecycle never runs: expired trial org retains full access; no notices; a policy bypass that grows with every org whose trial ends |
| High | Deploying HEAD auth-svc will instantly flag the expired trial org with no way to pay (needs step 0 first) |
| Medium | Running code is older than the database schema and than the audited source (RS-01 style drift); the README's "derived on read" claim is false for enforcement |
| Medium | Repo systemd templates cannot be installed as written on this host (paths, snap Docker) |
| Medium | No monitoring stack: all billing/backup alert rules are inert |
| Medium | org-purge not scheduled: user-requested deletions never complete (none pending) |
| Low | `billingdb` backup requirement is an obsolete coupling that can falsely block deletion |
| Low | 2 sandbox tests fail on cryptor initialisation (harness) |

11. **Release-readiness verdict: NOT READY** for the subscription system as an operating production feature. The code in HEAD is substantially complete and its tests pass (all but 2 of about 350 in the disposable environment), but the production environment lacks every operational dependency (AEIV credentials, schedulers, backups, monitoring). Promoting HEAD alone changes behaviour (suspension takes effect) without giving users a way to pay. The current release (the billing 0014 fix, `aa98ba6f`) is independent of this and can be assessed on its own merits, but do not treat it as activating subscriptions.

### Not verified (and why)
Authenticated end-to-end request as the expired org's admin (would create a session; not done); AEIV-side registration; notification/email delivery after a notice is generated; root crontab and the contents of `/var/backups/blisswork` (need sudo; not used); Rust auth-svc (blocked from deployment by the Makefile guard); live `.env.prod` values (only variable names and set/empty presence were checked).
