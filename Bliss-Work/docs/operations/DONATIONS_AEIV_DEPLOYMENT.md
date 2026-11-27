# Donations via AEIV (hosted checkout): deployment checklist

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/operations/AEIV_DONATION_STAGING_RELEASE_REPORT.md` | [AEIV donation staging release report](#merged-record-aeiv-donation-staging-release-report) | `a3974475294e663b` |


For the infrastructure owner. **Nothing here has been deployed or run against Razorpay (live or test mode).**
Everything below is verified only against in-repo simulators and a scratch Postgres; staging verification
with AEIV in Razorpay test mode is still required (section 8).

Donations (Settings -> Donate to BlissWork) are "Design 1":

```
browser            BlissWork                                         AEIV                       Razorpay
 amount ─────────► billing-svc: pending donation (UUID, USD cents)
 Continue ───────► auth-svc: live member? own pending donation? read amount FROM billing-svc,
                   sign a 10-minute hand-over token (purpose "donation", the SAME signer as checkout/manage)
 redirect ◄──────  https://aeivinternational.com/billing/blisswork/donate?session=<token>
 ────────────────────────────────────────────────────────────────►  hosted page, one order for the signed amount
                                                                      ◄──────── card / PayPal ────────►
                                                                      payment verified by AEIV with Razorpay
 auth-svc  /api/v1/integrations/aeiv/billing/webhook  ◄── signed donation.* event (the ONE public receiver)
   verify HMAC + timestamp, store in the durable inbox, answer 2xx, then forward to billing-svc
 billing-svc applies the snapshot by version ─► donation shows paid / refunded / disputed
```

BlissWork never creates a Razorpay order, holds a Razorpay key, loads Razorpay Checkout, or marks a donation paid
from a redirect. The return from AEIV only shows "waiting for confirmation" until a signed event (or the
billing-sync pull) says otherwise. The contract is AEIV's `donations.md` ("BlissWork donations (AEIV side): the contract").

## 1. What is where

| Piece | Service | File |
|---|---|---|
| Donation record, history, guards (rate limit, one open donation), USD cap | billing-svc | `app/routes/donations.py`, `app/donation_queries.py` |
| Apply an AEIV snapshot (version order, refund monotonic, mismatch refusal) | billing-svc | `app/donation_sync.py` via `app/routes/internal_donations.py` |
| Hand-over token + route | auth-svc | `app/billing/donation.py`, `app/routes/billing_donation.py` (`POST /auth/billing/donations/handover`) |
| The one public webhook + durable inbox | auth-svc | `app/routes/aeiv_webhook.py`, `app/billing/events.py` (`billing_events`) |
| auth-svc -> billing-svc client | auth-svc | `app/billing/billing_svc_client.py` |
| AEIV pull client (`GET /donations/{id}`, events feed) | auth-svc | `app/billing/aeiv_client.py`, `app/billing/reconcile.py` |
| Reconciliation (the existing 15-minute timer) | auth-svc | `app/jobs/billing_sync.py` (`_donation_steps`), `infra/systemd/blisswork-billing-sync.*` |
| UI | web/desktop | `packages/app/src/features/SettingsSupport.tsx`, `lib/billingHandover.ts` |

There is **no** second webhook, no second timer, and billing-svc holds **no AEIV secret**.

## 2. Configuration (variable NAMES only; never commit or print values)

**BlissWork auth-svc** (`.env.prod`; the compose `auth-svc` service reads the whole file):

| Variable | Required | Notes |
|---|---|---|
| `AEIV_API_SECRETS` | yes | `kid:secret,...` (>= 32 chars). BlissWork -> AEIV: signs hand-over tokens and pull calls (the FIRST signs). AEIV's name for the same value: `BLISSWORK_TO_AEIV_SECRETS` |
| `AEIV_EVENT_SECRETS` | yes | AEIV -> BlissWork: every listed key is accepted for event signatures. AEIV's name: `AEIV_TO_BLISSWORK_SECRETS` |
| `AEIV_API_BASE`, `AEIV_BILLING_PAGE_URL`, `AEIV_BILLING_ORIGIN` | defaults are correct | `https://aeivinternational.com/billing/api/integrations/blisswork`, `.../billing/blisswork` (the page is `<page>/donate`), `https://aeivinternational.com` |
| `BLISSWORK_APP_URL` | yes | public https app URL: the donation `return_url` is built from it (`<url>/app/settings?donation=return`); give AEIV the same value |
| `BILLING_INTERNAL_BASE` | set in `docker-compose.prod.yml` (`http://billing-svc:8010`) | without it donations are "unavailable" |
| `BILLING_INTERNAL_TOKEN` | already in `.env.prod` | shared with billing-svc; auth-svc refuses to start in production if the base is set and the token is not |
| `DONATIONS_ENABLED` | optional (default `true`) | set `true` to allow new donation records and hand-over tokens; `false` disables only those creation paths |
| `DONATION_RECONCILE_MIN_AGE_MINUTES` (5), `DONATION_RECONCILE_MAX_AGE_DAYS` (30), `DONATION_RECONCILE_BATCH` (200) | optional | which pending donations billing-sync asks AEIV about |
| `AEIV_FEED_LOOKBACK_MINUTES` (120, 5-10080) | optional | how far behind the events feed's head the late-replay pass re-reads. Redundancy only on AEIV's commit-ordered feed (their migration 0007); cannot be switched off (section 6) |

**BlissWork billing-svc**: `BILLING_INTERNAL_TOKEN` (existing), `DONATIONS_ENABLED` (optional; default `true`, set to the same value as auth-svc), and optional `DONATION_MAX_PER_HOUR` (10), `DONATION_OPEN_MINUTES` (30),
`DONATION_MAX_USD` (5000). billing-svc needs **no** `AEIV_*` variable and **no** Razorpay variable for donations; a
leftover `AEIV_*` value is ignored.

**AEIV** (its own `.env`, from its contract): `BLISSWORK_INTEGRATION_ENABLED=true` (while not `true` its donation page,
order route and pull API all answer 404), `PAYMENTS_ENABLED=true`, `BLISSWORK_TO_AEIV_SECRETS`, `AEIV_TO_BLISSWORK_SECRETS`,
`BLISSWORK_APP_URL`, optionally `BLISSWORK_RETURN_ORIGINS`, and its event target `BLISSWORK_WEBHOOK_URL` =
`https://<BlissWork host>/api/v1/integrations/aeiv/billing/webhook` (the existing subscription URL, **not** a donation-specific one).

**Staging setup.** Use staging-only origins, credentials and signing keys. Set `DONATIONS_ENABLED=true` on both BlissWork services
and `BLISSWORK_INTEGRATION_ENABLED=true` on AEIV. Use AEIV's Razorpay test credentials only. Do not copy production secrets or use
the AEIV integration flag as a kill switch: turning that flag off also removes the pull API required for reconciliation.
BlissWork's independent `DONATIONS_ENABLED=false` switch refuses new donation records and hand-over tokens but deliberately leaves
the signed webhook, billing-sync event feed and donation reconciliation configured.

Populate the staging secret store with these names (the angle-bracket values are operator-supplied placeholders, not literal values):

```dotenv
# auth-svc staging
DONATIONS_ENABLED=true
AEIV_API_BASE=<AEIV-provided-staging-api-base>
AEIV_BILLING_PAGE_URL=<AEIV-provided-staging-page-base>
AEIV_BILLING_ORIGIN=<AEIV-provided-staging-origin>
AEIV_API_SECRETS=<staging-kid>:<staging-blisswork-to-aeiv-secret>
AEIV_EVENT_SECRETS=<staging-kid>:<staging-aeiv-to-blisswork-secret>
BLISSWORK_APP_URL=https://<staging-app-host>
BILLING_INTERNAL_BASE=http://billing-svc:8010
BILLING_INTERNAL_TOKEN=<shared-staging-internal-token>

# billing-svc staging
DONATIONS_ENABLED=true
BILLING_INTERNAL_TOKEN=<same-shared-staging-internal-token>

# AEIV staging (configure only on AEIV)
BLISSWORK_INTEGRATION_ENABLED=true
PAYMENTS_ENABLED=true
BLISSWORK_TO_AEIV_SECRETS=<same-staging-blisswork-to-aeiv-secret>
AEIV_TO_BLISSWORK_SECRETS=<same-staging-aeiv-to-blisswork-secret>
BLISSWORK_APP_URL=https://<staging-app-host>
BLISSWORK_WEBHOOK_URL=https://<staging-app-host>/api/v1/integrations/aeiv/billing/webhook
```

The AEIV service must provide the staging hostnames and credentials; the repository defaults use the live AEIV origin and are not a
staging configuration. Store all real secret values only in the approved environment secret stores.

To pause new donations, set `DONATIONS_ENABLED=false` in **both** auth-svc and billing-svc. Keep `AEIV_API_SECRETS`,
`AEIV_EVENT_SECRETS`, `BILLING_INTERNAL_BASE` and `BILLING_INTERNAL_TOKEN` configured. This does not stop existing donation history,
signed webhook processing, refund/dispute events or billing-sync reconciliation, and does not change subscription processing.
Tokens already issued remain valid until their short expiry (at most 15 minutes); AEIV remains the authority for any checkout already
started.

Today `.env.prod` on this host has **none** of the `AEIV_*` / `BLISSWORK_APP_URL` values, so Donate shows "temporarily
unavailable" and creates nothing. Do not set them until AEIV has the contract deployed and verified (section 8).
A malformed value never stops billing-svc; auth-svc reports `billing_sync ... aeiv: not_configured` rather than failing.

`DONATION_MAX_USD` is an **owner decision**: the contract allows $1,000,000.00, but the card limit AEIV reported
(INR 5 lakh, roughly USD 5,500, not yet raised) is lower, and a larger amount only fails at checkout. The default (5,000)
is deliberately below it; donors above it get a clear "the largest donation we can accept online is $X" message.

## 3. Database migrations (additive; never run against production from a laptop)

| Service | File | What | Rollback |
|---|---|---|---|
| billing-svc | `migrations/0011_donations_via_aeiv.sql` | new columns on `support_donations` (provider, currency, generated `amount_minor`, `aeiv_order_id`, `aeiv_version`, `payment_reference`, `amount_refunded_minor`, ...), wider status check, `support_donation_transitions` audit table (FK to `support_donations`), indexes; relaxes INR/fx NOT NULL | `rollback/0011_donations_via_aeiv_down.sql` (refuses once any AEIV-owned donation exists: then fix forward) |
| auth-svc | `migrations/0036_donation_handover_tokens.sql` | `billing_handover_tokens.donation_id` (no foreign key: the donation lives in billing-svc's database) + purpose check widened to `donation` | `rollback/0036_donation_handover_tokens_down.sql` |
| auth-svc | `migrations/0037_aeiv_feed_checkpoints.sql` | new table `billing_feed_checkpoints` (the events-feed forward read's own progress) | `rollback/0037_aeiv_feed_checkpoints_down.sql` |
| auth-svc | `migrations/0038_aeiv_feed_replay_state.sql` | new single-row table `billing_feed_replay` (the late-replay pass's own progress) | `rollback/0038_aeiv_feed_replay_state_down.sql` |

**How they are applied.** Nobody runs them by hand: each service applies its pending `migrations/*.sql` **at startup**, in one
transaction under an advisory lock, and records them in its `schema_migrations` ledger (file name + checksum). So the first new
auth-svc replica to boot applies 0036, 0037 and 0038 together; the replica still on the old release ignores the new columns and
tables and keeps running during the roll. billing-svc does the same with 0011. A migration that fails rolls the whole batch back and
the service does not start.

**Database role.** The migration runs as the service's own database role, which owns its tables and schema
(`infra/postgres/init/02-create-roles.sh`: `auth_user` for authdb, `billing_user` for billingdb). No separate
GRANT is needed and none is issued (0037 and 0038, like 0035, carry none); the new tables are owned by that role. A role that
does not own `billing_handover_tokens` / `support_donations` cannot run 0036 / 0011.

**Idempotence.** 0036, 0037 and 0038 can be applied twice. **0011 cannot**: its `ADD COLUMN`, `CREATE INDEX` and `CREATE TABLE`
carry no `IF NOT EXISTS`, so a second run fails with `column "payment_provider" already exists`. That is harmless while the ledger
holds its checksum (it is skipped), but never edit 0011 after it has been applied (the changed checksum would make the next boot
re-run it and fail); add a new migration instead.

**Existing rows are preserved** (checked on a scratch Postgres: apply, rollback, re-apply, with legacy rows and the real migrator):
direct-Razorpay donations keep `payment_provider = 'razorpay'`, stay in the donor's history, and are never touched by AEIV events;
the legacy Razorpay webhook (`app/routes/razorpay_webhook.py`) still settles `razorpay` rows only. Handover tokens, `billing_events`
and complimentary grants (including the RNR GRC Dev team's) are not touched by 0036-0038. An old replica's writes
(`checkout`/`manage` tokens, donations without the new columns) are still accepted by every new constraint.

**Before the first deploy, read-only, on the production databases** (the numbers this document assumes were not confirmed against production):

```sql
-- authdb
SELECT filename FROM schema_migrations ORDER BY filename DESC LIMIT 3;                 -- newest should be 0035
SELECT org_id, seats, status, expires_at, revoked_at FROM complimentary_grants;       -- note the RNR GRC Dev team grant; must be identical afterwards
-- billing database
SELECT max(filename) FROM schema_migrations;                                            -- newest should be 0010
SELECT id, status, amount_usd FROM support_donations;                                   -- the legacy direct-Razorpay rows
```

## 4. Deployment order (do not reorder)

0. **Tree and branch.** `make prod-deploy` refuses a dirty tree or any branch but `Prod-Sid` (`deploy_guard`). Commit the work first;
   `DEPLOY_ALLOW_DIRTY=1` bypasses the guard but labels the images with the wrong commit: do not use it for this.
1. **AEIV** ships and verifies its side first: the hosted donation page, the order route, the pull API (`/events`, `/donations/{id}`,
   `/subscriptions/{org}`), event delivery to the existing webhook, **and its migration 0007 (the commit-ordered events feed)**, in Razorpay test mode.
   Readiness check from outside: an unsigned `GET <AEIV_API_BASE>/events` must be refused as unauthorised (expected 401/403), **not 404** (on 2026-11-24 every BlissWork route
   and the donation page answered 404: not deployed, or `BLISSWORK_INTEGRATION_ENABLED` off). Do not continue while it answers 404; confirm the exact refusal code with AEIV. The late-replay pass is only redundancy once 0007 is live.
2. **billing-svc** (migration 0011 + code): adds the internal routes auth-svc will call. Roll before auth-svc so an event never reaches a billing-svc that cannot apply it.
3. **auth-svc** (migrations 0036-0038 + code + `BILLING_INTERNAL_BASE`): the hand-over and event forwarding. Then set the `AEIV_*` secrets and `BLISSWORK_APP_URL`
   (recreate auth-svc and billing-svc: `make prod-deploy`; both `.env` and `.env.prod` are needed). `BLISSWORK_APP_URL` must be the public https URL that reaches
   this host, and AEIV's `BLISSWORK_WEBHOOK_URL` must be built from it.
4. **Clients** (web, then desktop): they call both services, so they go last. An old client keeps working (it shows no new UI).
5. **Alerting before any money moves** (section 7): reload Prometheus so `donations.yml` and `billing_sync.yml` are loaded, and run the production Alertmanager config with a real receiver.
6. **Billing-sync**: install nothing new; the existing `blisswork-billing-sync.timer` runs the donation step on its next run. Verify: `docker exec <auth-svc> python -m app.jobs.billing_sync --check`,
   then the newest `billing_sync_runs` row (`aeiv: ok`, `feed.incomplete: false`). Expect `degraded` runs while a first sync catches up (section 6).
7. **End-to-end in Razorpay test mode** (section 8) before production traffic.

Doing 3 before 2 is safe but visible: donation events are stored (and AEIV answered 2xx), forwarding fails, and they are
retried by billing-sync once billing-svc is up; the hand-over answers 502 until then.

## 5. Rollback

Roll back by **switching Donate off, not by reverting billing-svc**, once any AEIV-owned donation exists.

1. Set `DONATIONS_ENABLED=false` in auth-svc and billing-svc and recreate them: new donation records and hand-over tokens are refused.
   Keep the AEIV secrets, `BILLING_INTERNAL_BASE` and `BILLING_INTERNAL_TOKEN`; removing them would stop reconciliation or webhook
   forwarding and could also affect subscription reconciliation. Keep the new billing-svc.
2. **Schema.** 0036-0038 can be left in place (the old release ignores them) or rolled back with their `rollback/` scripts in reverse order (0038, 0037, 0036),
   then delete their `schema_migrations` rows. The 0036 rollback deletes only donation hand-over audit rows. **Never run the 0011 rollback once an AEIV-owned donation exists**
   (it refuses, and dropping the columns would destroy the only record of what AEIV reported).
3. **Application versions.** The previous auth-svc runs fine on the new schema. The previous **billing-svc does not**, once an AEIV-owned donation exists: AEIV rows have
   `amount_inr_paise` NULL (0011 relaxes it) and the old `donation_queries.py` does `int(row.amount_inr_paise)`, so reading such a donation (`GET /donations/{id}`, the donor's history)
   fails with a 500. Before the first AEIV donation, reverting billing-svc is safe. After it, fix forward.
4. Donation events that arrive while Donate is off stay in `billing_events` as `received`/`failed` and are applied when you switch it back on.

## 6. Reconciliation (the existing billing-sync, every 15 minutes)

`app/jobs/billing_sync.py` now also: asks billing-svc for donations still `pending` older than `DONATION_RECONCILE_MIN_AGE_MINUTES`
(and younger than the max age), `GET`s AEIV's `/donations/{id}` for each (signed; 401/429/5xx stop the pass and turn the
run `degraded`, a 400 skips that donation, 404 means the donor never reached AEIV), and hands each authoritative snapshot
to billing-svc, which applies it by version exactly like a webhook. Missed events (refunds, disputes) are replayed from the
shared events feed. The pull has its **own checkpoint** (`billing_feed_checkpoints`: one row per pulled page, written in the same
transaction as the page's events), which webhooks never move; each run reads forward from it and also re-reads the window back to
the checkpoint recorded `AEIV_FEED_LOOKBACK_MINUTES` ago. AEIV's feed is commit-ordered (their migration 0007), so an event that commits late is
served after our checkpoint and the forward read finds it; the replay is redundancy. The replay is a persistent pass (`billing_feed_replay`, one row,
advanced in the transaction that stores each page): a run that spends its 10-page budget leaves the pass where it is and the next run resumes it.
Cursors are AEIV event ids (`^evt_[0-9A-HJKMNP-TV-Z]{26}$`), sent exactly as stored; `next_cursor` is the last event's id. A cursor AEIV refuses
(`400 invalid_cursor` or `unknown_cursor`) restarts the read from the beginning (deduplicated); any other 400 is an error. A run that spends a
page budget (20 forward / 10 replay) while AEIV still has pages is `degraded` (`aeiv: feed_incomplete`, exit 1) with its progress saved; it turns `ok`
once a run reaches the end of both. A first sync of a large feed therefore shows `degraded` for several 15-minute runs. Counters:
`billing_sync_runs.stats.feed` (`pages`, `late`, `cursor_resets`, `forward_pages`, `forward_complete`, `replay_pages`, `replay_complete`,
`replay_passes_finished`, `incomplete`); with the commit-safe feed `late > 0` is unexpected (log `aeiv_feed_late_events`) and `cursor_resets > 0` means
AEIV refused our cursor (`aeiv_feed_cursor_refused`): both are worth telling AEIV. Results: `billing_sync_runs.stats.donations`
(`checked`, `applied`, `still_pending`, `not_started`, `unapplied`, `errors`, `stopped`) and Pushgateway metrics
`blisswork_billing_sync_donations_*`, `blisswork_billing_sync_donation_events_attention`, and for the feed and every event kind `blisswork_billing_sync_feed_{incomplete,pages,forward_pages,replay_pages,late,cursor_resets}` and `blisswork_billing_sync_events_attention` (conflict/orphaned/failed events of the last 7 days, subscription or donation). A donation problem never stops
subscription reconciliation or the lifecycle tick. Health: `docker exec <auth-svc> python -m app.jobs.billing_sync --check`.

## 7. Monitoring

Rules to validate with `promtool check rules` and `promtool test rules` (catalogue in
`docs/OBSERVABILITY-ALERTS.md`). Those Prometheus checks were not run during this staging preparation:

* `infra/observability/prometheus/rules/donations.yml`: `DonationSnapshotMismatch` (critical), `DonationEventsNeedAttention`, `DonationReconcileErrors`, `DonationReconcileUnapplied`, `BillingSyncStalled`, `DonationCreationRateLimited`.
* `infra/observability/prometheus/rules/billing_sync.yml`: `BillingFeedIncomplete` (1 h), `BillingFeedCursorRefused`, `BillingFeedLateEvents`, `BillingSyncDegraded` (1 h), `BillingEventsNeedAttention` (any event kind, 30 min),
  `AeivWebhookSignatureRejections` (more than 3 in 15 min), `AeivWebhookUnavailable` (critical, any 503 to AEIV).
  There is no BlissWork-side "dead letter": AEIV parks a delivery it cannot place (a 401, or 503s past its retries) on **its** side as `[billing][ALERT]`; BlissWork sees that as the webhook counters above and recovers the event through the feed pull.

**These alert nobody today.** (1) Prometheus runs the configuration it started with: the rule files are already in its mounted rules directory,
but it has not loaded them. It is not started with `--web.enable-lifecycle`, so reload with `docker kill -s HUP <prometheus container>` (or recreate it), then check
`GET /api/v1/rules` lists `billing-sync-feed`, `aeiv-webhook` and the donation group. (2) The running Alertmanager mounts the **dev** `alertmanager.yml` (a webhook to an OpenTelemetry dev sink);
`alertmanager.prod.yml` is valid but unused and needs the `webhook_url` secret file. Fix both before any donation is taken.

## 8. Staging verification (required before production; none done)

Against AEIV with Razorpay **test mode**: a donation end to end (hand-over, hosted page, test card), the signed `donation.paid`
reaching the webhook, a partial and a full refund, a dispute, a missed webhook recovered by billing-sync, a token replayed for a
different donation (AEIV answers 409), an over-limit amount, a donor returning without paying (stays pending, never "confirmed").
Also verify that setting `DONATIONS_ENABLED=false` in both BlissWork services returns 503 for a new donation and hand-over while
existing donation history, a paid event, a pulled refund/dispute, a pending-donation snapshot and subscription hand-over/reconciliation
continue to work. Re-enable it only for the remaining staging checkout tests.

For each fresh staging database, start the services and verify auth-svc records migrations 0036, 0037 and 0038 in
`schema_migrations`, with `billing_feed_checkpoints` and `billing_feed_replay` present; restart auth-svc and confirm the ledger skips
them. Repeat for billing-svc migration 0011. In a controlled AEIV test stub, make `/events` return 401, 404, 429, 500 and 503 in
separate runs; in every case the forward checkpoint and replay position must remain unchanged, and a later successful run must
recover the page. These are service/test-environment checks, not production migrations.

Run the focused integration tests from each service directory:

```sh
pytest -m integration tests/integration/test_donation_flow.py \
  tests/integration/test_aeiv_feed_donation_events.py \
  tests/integration/test_aeiv_feed_recovery.py \
  tests/integration/test_aeiv_feed_replay.py \
  tests/integration/test_aeiv_observability.py
pytest -m integration tests/integration/test_donations.py \
  tests/integration/test_donation_events.py \
  tests/integration/test_migrations.py
```

Before any money moves, also verify that Prometheus `/api/v1/rules` lists the donation, `billing-sync-feed` and `aeiv-webhook`
groups and that the production Alertmanager configuration is loaded with its real receiver. The current production deployment is
not ready for this step (section 7).

Also verify with AEIV: its `test-vectors.json` donation vectors (`donation_session_token`, `donation_event_delivery`,
`api_request_get_donation`) reproduce against `app/billing/donation.py` + `signing.py` (that file is not in this repository, so
this was **not** done), that `organization_ref` is the BlissWork org UUID in donation events, and the Razorpay origin/limit settings.

## 9. Donation release decisions and known limits

- **Accounting (owner decision for this release)**: donations have no GST and no sales invoice. BlissWork stores donation records and
  status/history only; do not generate or imply a sales invoice or change subscription invoicing/tax handling. The AEIV-side contract
  reference still labels its accounting decision `proposed_pending_accountant_review`; the AEIV owner must align and verify that
  implementation before staging.
- **Provider limit**: see `DONATION_MAX_USD` above.
- **Currency**: USD only; card, or PayPal where AEIV's Razorpay account has it. The UI says so and never implies UPI, INR or net banking.
- **Data AEIV retains**: the signed token carries the organisation name and the donor's account e-mail (AEIV stores them with the donation and does not prune them); no retention period is defined here. BlissWork stores no donor e-mail, name or message for donations.
- **Disputes**: AEIV's reconciliation does not recover a missed *dispute* webhook (disputes are webhook-driven only). BlissWork's pull API returns AEIV's state, so a dispute AEIV never recorded cannot be recovered from BlissWork; mitigation is operational: watch the Razorpay dashboard for disputes and AEIV's `[billing][ALERT]` lines, and ask AEIV to re-deliver or correct (do not invent an endpoint).
- **Who may donate**: any live member of the organisation (not only admins), for their own pending donation. Restricting it to admins is a one-line change in `routes/billing_donation.py` if the owner decides so.
- A donation started but never paid has no AEIV events: it stays `pending` (and stops being polled after `DONATION_RECONCILE_MAX_AGE_DAYS`).


---

## Merged record: AEIV donation staging release report

> **Former file:** `docs/operations/AEIV_DONATION_STAGING_RELEASE_REPORT.md` (last modified 2026-11-25, SHA-256 `a3974475294e663b…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Status: NOT READY for staging sign-off or production release.** The release contract, scope, switch behavior and staging procedure are
documented. Source review and focused unit checks are complete; database-backed integration, Prometheus rule validation and AEIV staging
verification remain outstanding.

### Owner-approved release contract

- BlissWork redirects donors to AEIV-hosted checkout. AEIV is the only payment authority.
- BlissWork owns donation records, history and donation status; donation status does not grant entitlements.
- Subscription checkout, subscription reconciliation and complimentary grants remain unchanged.
- Disputes remain webhook-only in this release. Do not add a dispute pull endpoint.
- Donations have no GST and no sales invoice. Do not change subscription tax or invoice behavior.
- Desktop, mobile, unrelated i18n, external-mail, messaging and other feature work is excluded.

### Worktree isolation

The initial worktree contained **177 changed entries**. It includes donation work alongside unrelated desktop, mobile, i18n, external-mail,
messaging, member-management and other changes. No original entry was discarded, stashed, staged, committed or reverted. No production
configuration was changed, and no production migration, deployment or push was run.

The current worktree is still shared and dirty; this report is a scope boundary, not a clean release branch or patch. Do not deploy from
it. A clean release tree still needs to be assembled from donation-only hunks, with mixed-purpose files reviewed rather than copied whole.
The final worktree contains 178 changed entries: the original 177 plus this report; none are staged.

Donation release candidates in the existing worktree:

| Area | Candidate surfaces |
|---|---|
| Auth/webhook/reconciliation | `services/auth-svc/app/billing/aeiv_client.py`, `events.py`, `reconcile.py`, `billing_svc_client.py`, `donation.py`; `app/jobs/billing_sync.py`; `app/routes/aeiv_webhook.py`, `billing_donation.py`; migrations and rollbacks 0036-0038 |
| Donation records/snapshots | `services/billing-svc/app/donation_queries.py`, `donation_sync.py`, `donation_metrics.py`; donation, confirmation and internal donation routes; migration 0011 and its guarded rollback |
| Web flow/contracts | `packages/app/src/features/SettingsSupport.tsx`, `SettingsDonationParts.tsx`, `settingsSupportValidation.ts`, `packages/app/src/lib/billingHandover.ts`; shared billing API and donation types |
| Operations/tests | `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`; donation and billing-sync Prometheus rules/tests; auth-svc and billing-svc donation/feed integration tests |

These are candidates, not an instruction to include every change in each file. In particular, do not include the unrelated changes under
`apps/desktop`, `apps/mobile`, external-mail, messaging, or unrelated locale strings. Donation-specific UI/localization must be separated
from other changes before any release packaging. Mixed changes in shared auth, billing, settings and observability files also require
hunk-level review.

### Verification results

| Requirement | Result | Evidence / remaining check |
|---|---|---|
| Checkout authority and ownership | Source review supports the approved flow: the browser receives a signed donation hand-over; billing-svc creates and owns the pending record; only verified AEIV events or snapshots apply status. | See `services/auth-svc/app/routes/billing_donation.py` and `services/billing-svc/app/donation_sync.py`. Real AEIV checkout is not tested. |
| Migrations 0036, 0037, 0038 and startup | All three files are in the auth-svc `migrations/` scan. The runner sorts `*.sql`, uses a transaction advisory lock and ledger, and auth-svc calls it during service lifespan. 0036-0038 are additive/idempotent; rollback scripts are outside `migrations/`. | Verified by source inspection in `services/auth-svc/app/db.py` and `app/main.py`. Applying/restarting against scratch Postgres was not completed. |
| Billing migration 0011 and automatic startup | billing-svc startup calls its migration runner, which scans sorted `migrations/*.sql`; 0011 adds donation state/audit fields and preserves legacy Razorpay rows. | Source inspected. Scratch-database migration test remains blocked. |
| Feed checkpoint safety for AEIV 401/404/429/500/503 | `_walk` only enters the page-storage/checkpoint transaction after a successful feed response and usable page. These statuses propagate as `AeivError`; only cursor-specific 400s use the reset path. A recovery test now covers all five statuses and verifies the old cursor remains and the next successful run resumes. | Test added in `tests/integration/test_aeiv_feed_recovery.py`; database-backed run blocked. |
| Webhooks, reconciliation, refunds and disputes with new donations disabled | Added independent `DONATIONS_ENABLED` gates to auth-svc hand-over availability and billing-svc new-record creation. The webhook, event feed, donation snapshot reconciliation, existing-history and internal snapshot paths are not gated. The integration test exercises paid, partial-refund, dispute, pending-snapshot reconciliation and subscription hand-over with the switch off. | Implementation in auth-svc/billing-svc config and donation routes; integration test added but not run. Use this flag on both services to pause new donations. Do **not** disable AEIV's global integration flag or remove AEIV/internal credentials; those break pull reconciliation or event forwarding. |
| Subscription behavior and complimentary grants | No subscription or complimentary-grant schema/logic is changed by the donation gate. The billing-sync donation step remains separate from subscription reconciliation and the lifecycle tick. Existing regression tests cover subscription events and a complimentary grant surviving donation reconciliation. | Source inspected; real-Postgres regression tests remain unrun. |
| Old billing-svc rollback hazard | Operational instructions now say to keep the new billing-svc after any AEIV-owned donation exists and fix forward. Migration 0011's rollback explicitly refuses when AEIV rows exist; it must not be used to erase AEIV status/refund history. | See `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`, rollback section. |
| Prometheus rules/producers | Donation snapshot/rate metrics and billing-sync feed/reconciliation metrics have producers; the existing observability tests assert billing-sync series and webhook rejection counters. The rules and rule tests are present in the worktree. | Two focused metric-producer tests passed. `promtool` is unavailable here, so rule syntax/test files were not checked; staging rule loading/Alertmanager routing is unverified. |
| GST / sales invoice | Documentation now reflects the owner decision: no GST and no sales invoice for donations; subscription invoicing is untouched. No donation GST/invoice producer was found in the inspected service/app surfaces. | The AEIV-side reference `donations.md` still carries `proposed_pending_accountant_review`; the AEIV owner must align its external implementation/status before staging. |
| Staging configuration/instructions | Placeholder-only staging settings and test steps are in `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`. They require staging-only origins/secrets and AEIV Razorpay test credentials. | AEIV must provide the staging endpoints, test credentials and matching signing keys. No real values were written. |

### Checks run

- Focused donation-token contract tests: **23 passed**.
- Focused billing-sync metric producer tests: **2 passed**.
- Auth-svc availability-gate runtime check with its service interpreter: **passed**.
- Billing-svc flag type/runtime check: **passed**.
- Pylance syntax checks: **no syntax errors** in the changed Python sources and tests. Existing unused-`principal` diagnostics in the route files are unrelated to this change.
- VS Code test discovery found no matching test items.
- Database-backed integration suites did not complete: the billing-svc run reached test setup and the local Docker API returned permission denied for `/var/run/docker.sock`; no `TEST_DATABASE_URL` was configured. The first auth-svc invocation used the root venv and failed collection on missing service dependencies. Using the auth service venv allowed the focused unit tests above to run, but the full DB-backed suite was not rerun because Docker access is denied.
- Prometheus rule tests were not run because `promtool` is unavailable.
- No request was made to AEIV staging or production; no database was migrated.

### Staging procedure and remaining blockers

1. Assemble a clean, isolated release tree containing only reviewed donation hunks. Preserve the unrelated work in the existing worktree; do not deploy from the shared dirty tree.
2. Obtain AEIV staging base/page/origin URLs, staging-only matching signing keys, webhook configuration and Razorpay test credentials. Have the AEIV owner align the stale accounting status with the approved no-GST/no-sales-invoice decision. Confirm AEIV has deployed the donation page, order route, pull API and commit-ordered events feed before enabling BlissWork.
3. Use `DONATIONS_ENABLED=true` only in staging for the end-to-end test. Verify the fresh-database migration ledger and schema after service startup, then restart and verify migrations are skipped. Do not run these checks against production.
4. Run both focused integration suites from their service roots with a scratch Postgres (`TEST_DATABASE_URL` pointing only to that scratch database, or the test-container environment when available). Verify the five feed HTTP failures do not move checkpoints; then verify successful retry, webhook delivery, refund/dispute feed recovery and switch-off behavior.
5. Install/use `promtool` in the staging/CI validation environment. Check and test both donation and billing-sync rule files, confirm `/api/v1/rules` contains the expected groups, and verify Alertmanager uses the approved staging receiver.
6. Preserve the webhook-only dispute policy. Monitor AEIV's dispute/webhook delivery and reconcile missed recorded events only through the existing shared feed; BlissWork cannot recover a dispute AEIV never recorded.
7. Before a production release (not authorized by this task), perform read-only checks of current schema versions and legacy donations/grants. Do not roll back billing-svc after an AEIV-owned donation exists; keep the new service and fix forward.

Until blockers 1-5 are closed and the external staging flow is verified, this release is **not staging-sign-off ready**. Production remains explicitly out of scope.
