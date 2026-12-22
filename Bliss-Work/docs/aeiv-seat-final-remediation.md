# AEIV ↔ BlissWork add-seats integration: final remediation (BlissWork repository)

Date: 2026-12-22. Branch `Prod-Sid`, HEAD `c5bc9849`; **everything below is uncommitted, undeployed, and was never run against a real AEIV or Razorpay.**
Baseline before editing: `docs/aeiv-seat-remediation-baseline.md`. Handoff for the AEIV repository: `docs/aeiv-seat-aeiv-handoff.md`.

## 0. Verdict

| Question | Answer |
|---|---|
| Is BlissWork's half done and tested? | **Yes**, against real PostgreSQL and the in-repo AEIV simulator (section 10). |
| Is AEIV's half verified? | **No.** The only AEIV source on this machine is the pre-implementation archive (base `6834b84`, archived 2026-12-22 07:56). AEIV runs on another VM; this session worked only in the BlissWork repository, as instructed. No AEIV code was written or copied here. |
| Cross-system verified? | **Partly.** BlissWork-minted tokens → AEIV's *real* verifier: yes (15 variants). AEIV's real emitter → BlissWork's real receiver: **not possible** (AEIV's implemented emitter is not here); BlissWork's validator was run against the exact `change_payment` AEIV's own test pins. |
| Can Razorpay test-mode validation begin? | **Not yet.** It needs AEIV's half deployed to a test environment (acknowledgement handling, `additional_qty`, `checkout_request_id`, `period_start/period_end`). BlissWork is ready for it. |
| Is production deployment safe? | **No.** Separate gate: needs the test-mode validation, reviewed migrations 0046/0047, installed timer, owner authorisation. The flag defaults off, so deploying BlissWork alone would not expose the feature. |

## 1. Initial defects (from the baseline and the previous verification)

B-1 the acknowledgement header said `processed` when nothing was granted, and had no `applied`/`duplicate`; B-2 a refused event was terminal and AEIV's requeue of the same id was deduplicated, with no operator reprocess and no attempt history; B-3 no feature flag; B-4 `change_payment` carried no period; B-5 a stale seat purchase vanished as "stale"; B-6 an exact replay of an applied purchase under a new event id raised a conflict alert; B-7 the date-dependent test `test_a_renewal_restores…` failed from 2026-12-22 09:00 UTC; B-8 thin header/concurrency coverage; and, found while testing, B-9 a timing flake in my own earlier test `test_a_checkout_request_issued_for_another_organisation_is_refused`.

## 2. Files inspected

BlissWork: `app/billing/{events,snapshot_rules,reconcile,signing,entitlement}.py`, `app/routes/{aeiv_webhook,billing}.py`, `app/jobs/{billing_sync,prune_event_tables}.py`, `app/config.py`, migrations 0033/0037/0046, `infra/systemd/*billing-sync*`, `install-reconcile-timers.sh`, `scripts/billing-sync.sh`, `.env.prod.example`, `docker-compose.prod.yml` env wiring, all seat tests and fixtures. AEIV (archived, read-only): `session.ts`, `blisswork/{session,seats,events,dispatch}.ts`, `dispatch.ts`, `feed.ts`, `seats.test.ts`, `EVENT_FEED.md`, `ADD_SEATS.md`, their own `RECONCILIATION_REPORT.md`.

## 3. Files modified or created (all uncommitted)

Code: `services/auth-svc/app/billing/events.py`, `app/billing/snapshot_rules.py`, `app/config.py`, `app/routes/aeiv_webhook.py`, `app/routes/billing.py`; **new** `app/jobs/billing_event_recovery.py`.
Migrations: **new** `migrations/0047_billing_event_attempts.sql` (+ `rollback/0047_…_down.sql`). 0046 (`subscription_seat_requests`, earlier session, never applied to production) is unchanged in this pass.
Tests: **new** `tests/integration/test_aeiv_seat_recovery.py` (56 tests); changed `tests/integration/test_aeiv_seat_purchase.py` (100 tests), `tests/test_seat_purchase_rules.py`, `tests/fixtures/aeiv_seat_contract_vectors.json`, and `tests/integration/test_billing_sync_job.py` (one test, see 10.3).
Config/docs: `.env.prod.example` (`AEIV_ADD_SEATS_ENABLED=false`), `docs/aeiv-seat-purchase.md`, this report, the baseline, the AEIV handoff. Other sessions' uncommitted changes (UI, locales, `docs/UI_GEOMETRY_REFINEMENT.md`) were not touched. `AEIV_SEAT_CONTRACT_SOURCE.zip` is untracked at the repo root and must not be committed.

## 4. Canonical contract

Handover token (`purpose: add_seats`): claims exactly `v, kid, purpose, org_id, org_name, admin_user_id, admin_email, jti, iat, exp, return_url, subscription_id, additional_qty`; `jti` = the checkout request id; TTL 600 s; destination `/billing/blisswork/add-seats`; no obsolete aliases. The token has **no `iss`/`aud`**: the audience is implied by the key id and secret (`kid` + HMAC), by `purpose`, and by the org/subscription binding. Recorded as a design fact, not changed.

`subscription.updated` + `change_payment` (BlissWork requires every field except `invoice_number`): `reference` (`pay_…`), `status: "captured"`, `amount_minor` (int > 0), `currency`, `checkout_request_id` (= jti, 32 hex), `operation_id` (`chg_<ULID>`), `checkout_reference` (`ord_<ULID>`), `paid_at` (ISO UTC; AEIV's recording time, not Razorpay's capture time), `invoice_number` (string or null), `previous_quantity`, `additional_qty`, `new_quantity`, **`period_start`, `period_end` (new)**. Invariants: `new = previous + additional_qty = snapshot.quantity`; `previous_quantity` = stored member limit; the period equals the snapshot's period and the paid period BlissWork stores (a later period is refused, so a deferred emission cannot substitute it); subscription, organisation, pending request, currency and ledger all match; payment reference and operation id unused. No evidence-free positive quantity path exists.

## 5. Event acknowledgement (implemented in BlissWork)

HTTP stays 200 with `{"received": true}` for every stored event (a 4xx would park it as dead on AEIV). `X-BlissWork-Event-Status` is always one of the six below; `X-BlissWork-Event-Outcome` carries a reason code for diagnostics. Mapping is one function, `events.ack_status`.

| Status | Meaning | Sender behaviour |
|---|---|---|
| `applied` | accepted; for a `change_payment` event, **the seats were granted by this very delivery** | delivered |
| `duplicate` | already applied (re-delivery, exact replay under a new event id, superseded/stale ordinary event) | delivered |
| `received` | stored, not applied yet (processing exceeded the 6 s budget, or a pulled snapshot showing a pending purchase) | keep pending |
| `conflict` | refused (mismatch). For a seat event also any final outcome that did not grant seats | park; recoverable (section 6) |
| `orphaned` | no matching organisation | park and alert |
| `failed` | BlissWork's own failure | retry |

Further: an unidentifiable signed body answers `failed`/`unidentifiable`; an unknown internal status is reported `failed`, never success; a **stale event carrying a never-applied seat purchase is a `conflict`**, not `duplicate`; an **exact replay** (same operation, payment, checkout request, organisation, subscription) is `duplicate` with nothing granted, while a known operation under another payment or request is still a `conflict`. The vocabulary and sender rules are also in the shared vector file (`acknowledgement` section) for AEIV to assert.
**AEIV must read this header** (handoff section B). The archived AEIV dispatcher treats any 2xx as delivered and would record a conflict as delivered; whether AEIV's finished code fixes that was **not verified**.

## 6. Replay and recovery design

* Business idempotency is by the operation's own keys (payment reference, `operation_id`, request status), not by delivery ids, so a delivery id changing can never double-grant.
* `events.reprocess(event_id, source, actor, reason)` re-evaluates a `conflict`/`orphaned`/`failed` event against its **original stored payload** under the same locks and rules. It creates no payment, no event id, no reference. Each attempt is recorded in the new `billing_event_attempts` (who, why, previous status/error, result, times). A concurrent attempt waits on the row lock, finds the event in progress and does nothing. A process that dies mid-attempt leaves the attempt unfinished and the event `received`, which the existing worker (`process_pending`) completes.
* Operator tool (run inside an auth-svc container): `python -m app.jobs.billing_event_recovery list | show EVENT_ID | reprocess EVENT_ID --actor NAME --reason "WHY"`; exit 0 applied/duplicate, 3 still refused, 2 nothing to do. No HTTP endpoint was added.
* AEIV's requeue of the **same event id** now works for a **seat purchase**: a refused one is re-evaluated once, throttled to once a minute; a `received`/`failed` one is finished. Ordinary events keep their old behaviour (a re-delivery never re-evaluates them; an operator can still reprocess).
* Pruning: `prune_event_tables` touches only the `outbox`; `billing_events` is never pruned, so refused events stay recoverable.
* **Limits:** recovery cannot fix a conflict whose cause is not in BlissWork's state, e.g. a purchase naming a request BlissWork never issued (that needs a refund or a new, correct AEIV event); and a stale-version conflict is flagged and alerted but cannot be forced in (the version moved on). Both are documented as permanent in tests.

## 7. Feed and missed-webhook recovery

AEIV's feed returns each event byte-for-byte (so `change_payment` is preserved), is commit-ordered, filterable by organisation, and its cursors do not expire; I found no deletion of its outbox rows in the archived source (source-read plus its `EVENT_FEED.md`; not exercised). AEIV's pull snapshot never carries `change_payment`; BlissWork records a higher-quantity snapshot as pending and applies seats only from the feed event (tested, including snapshot-first-then-feed, replay and concurrent feed/webhook). A feed event cannot grant seats twice (unique keys; tested). **Timer:** `blisswork-billing-sync.{service,timer}` exist only in `infra/systemd/`; this host has only `blisswork-vm-memory.timer`. `install-reconcile-timers.sh` (dry run, changed nothing) renders correct paths (`/home/blisswork/projects/Bliss-Work/Bliss-Work`; this corrects my earlier note that the units hard-code `/home/ubuntu`: the installer rewrites them). Not installed, not activated; I could not inspect logs or alerts for a job that has never run. `.env.prod` now contains the names `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS`, `AEIV_BILLING_ORIGIN`, `AEIV_BILLING_PAGE_URL`, `BLISSWORK_APP_URL` (names only; values never read). Running auth-svc image is `c5bc9849` (no seat code).

## 8. Feature flag

`AEIV_ADD_SEATS_ENABLED`, default **false** (code and `.env.prod.example`). Off: the `add_seats` handover returns **403 `ADD_SEATS_DISABLED`** (server-side; nothing minted or stored), and `canAddSeats` is false so the UI action disappears. Unaffected: other hand-over purposes, ordinary subscription management, reconciliation (`/refresh`), and the receiver, which still reconciles a purchase that was already paid. Donations untouched. Enable/disable: set the variable in the host's `.env.prod`, then recreate auth-svc; no compose change is needed (env comes from `env_file`). Tested on and off, including a purchase paid after the flag was switched off.

## 9. Security findings and cross-system results

* **Verified (BlissWork tests):** signature failures store nothing (401); constant-time HMAC (existing, `signing.verify_event_signature`); token expiry/TTL; org and subscription binding; amount, currency and arithmetic; checkout-request correlation; no seats from browser redirects or snapshots; duplicate/concurrent delivery grants once; hostile payloads (non-object `change_payment`, bool/float/string quantities, 10 000-character and injection-shaped references, negative/float amounts, unicode currency, offset timestamps, path-shaped request ids, shouted status) are refused and change nothing (15 cases). Mutation checks: removing the flag check, the seat-success rule, or the redelivery recovery each fails tests.
* **Cross-system, token direction (real AEIV `session.ts` + `blisswork/session.ts` from the archive, fresh tokens from BlissWork's real `mint_handover_token`, claim key set asserted equal to the golden vector):** canonical token ACCEPTED (`subscription_id`, `additional_qty` read correctly); `additional_qty` 1000 accepted; refused: TTL 601 (`lifetime_too_long`), expired, `additional_qty` 0/1001/2.5/missing, missing or malformed subscription id, non-UUID org, non-hex jti, old alias claims, checkout purpose, extra price claim (`malformed`), wrong secret (`bad_signature`).
* **Cross-system, event direction (BlissWork's real validator vs the `change_payment` AEIV's own test pins):** refused for missing `checkout_request_id`; adding `additional_qty` + `checkout_request_id` is still refused for missing periods; the golden vector (all fields) is accepted; a later period is refused. So the archived AEIV emission would be paid and then refused (fail closed).
* **Not verified:** AEIV's real emitter, dispatcher, feed server and settlement against BlissWork's real receiver; the golden-vector file byte comparison with AEIV's copy (none exists there; BlissWork's SHA-256 is `2034fa1be2f887e434d646ab27190e626eb0b8565b7b9e09dc8bd59125904e54`); logging review of AEIV. No secrets or full tokens are logged by the new BlissWork code (outcome codes and event ids only).

## 10. Test results (exact)

### 10.1 BlissWork `auth-svc`, sandbox (disposable network-isolated PostgreSQL 17 + Redis 7.4), final run on the finished code
**2139 passed, 0 failed, 7 skipped** (9 min 13 s). Skipped (not counted as passed): 7 in `test_backup_real_artifacts.py` (`REAL_BACKUP_DIR` not set / no real failed-restore set), unrelated to seats.
Seat-specific: `test_seat_purchase_rules.py` + `test_snapshot_rules.py` (unit, no database); `test_aeiv_seat_purchase.py` 100 and `test_aeiv_seat_recovery.py` 56 (real PostgreSQL, simulator-driven); feed recovery, interop, deletion, lifecycle regressions all pass. Web: `billingHandover.test.ts` 11/11 (scratch tree; the repo's `node_modules` is root-owned); the rest of the web suite was not run (no web change this pass). Rust auth-svc: not changed, not run. Lint/type-check: not run for Python (no configured linter run); `check-migrations.mjs` passes.
### 10.2 AEIV
**Not run.** Partial archive without dependencies or database setup. TypeScript compilation, Vitest, the PostgreSQL suite, dispatcher, feed, settlement, Razorpay verification, concurrency and recovery suites on AEIV are all **not run**.
### 10.3 Intermittent and date-dependent failures
* Date test: `test_a_renewal_restores_the_organization_and_cancels_the_scheduled_deletion` hard-coded a period ending 2026-12-22 09:00 UTC (reproduced on a pristine `git archive HEAD`); fixed by anchoring that one test's dates to the real clock. No other test was changed to obtain a green run.
* Flake in my own test (B-9): it built organisation B's confirmation with organisation A's period start, which only matched when both were created in the same wall-clock second; with the new period rule it surfaced as a failure on a second boundary. Fixed to use B's own period start; the other multi-organisation tests were checked and already do.
* The "concurrency failure" mentioned earlier did not occur in any BlissWork run; BlissWork's concurrency tests (two deliveries of one confirmation, 4 simultaneous recoveries, feed/webhook race, restart recovery) pass. One of them changed meaning: the second delivery is now a harmless `duplicate`, not a conflict.

## 11. Compatibility matrix

| Contract area | BlissWork | AEIV | Cross-system verified |
|---|---|---|---|
| Handover claims | implemented, pinned by golden vector | archived source accepts exactly these | **Yes** (real minter → real verifier, 15 variants) |
| Checkout URL | `/billing/blisswork/add-seats` | route exists in archive | Source match only |
| Payment evidence | all fields incl. periods required | emits 10 of 14 fields (no `additional_qty`, `checkout_request_id`, `period_*`) | **No**: AEIV's implemented emitter not available; archived shape is refused |
| Request correlation | request id = jti, must match | jti not persisted/emitted in archive | No |
| Quantity arithmetic | enforced | partial (`new > previous`, `new == snapshot`) | Validator-side only |
| Event acknowledgement | six statuses + outcome header | archived dispatcher ignores headers | **No** |
| Duplicate handling | tested (event id, replay, concurrent) | not verified | No |
| Conflict recovery | operator tool + redelivery, attempts audited | requeue (same id) exists | No (BlissWork side only) |
| Event feed | missed-webhook recovery tested vs simulator | preserves evidence per source/doc | Source read only |
| Feature flag | implemented, tested | n/a | n/a |
| Renewal scheduling | BlissWork keeps period/renewal unchanged | schedules at `cycle_end` (source) | **No** (never run against Razorpay) |

## 12. Razorpay test-mode readiness

Not ready until AEIV's half exists in a test environment. Checklist (test keys only, no real customers): 1 checkout creation from a real BlissWork token; 2 incremental payment; 3 payment verification; 4 Razorpay webhook (and a duplicate one); 5 event delivery with the header read; 6 BlissWork confirmation (`applied`); 7 member limit +N once; 8 duplicate event → `duplicate`; 9 failed delivery (BlissWork 503 → retry, 401 → park); 10 conflict then correction then requeue or `reprocess`, one increase; 11 recurring quantity scheduled at `cycle_end`, no second charge, a second purchase refused in the same cycle; 12 renewal bills the new quantity, renewal date unchanged; 13 UPI/eMandate/NACH and `authenticated` refused as AEIV documents; 14 period roll-over between payment and apply; 15 `paid_at` vs Razorpay `captured_at` tolerated.

## 13. Remaining limitations and defects

1. AEIV's half is unverified and, per its archive, unimplemented (R-1/R-2). 2. Section 6 limits (requests BlissWork never issued, stale-version conflicts) need a refund or a new correct AEIV event. 3. `applied` for a seat event means "granted by this delivery"; for ordinary events it means "finally decided" (detail in the outcome header). 4. Receiver and flag are source/simulator-tested only; the Rust auth-svc is unchanged and would need the same rules before activation. 5. `docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md` still carries stale statements (1000/175 ceiling; "AEIV has no seat-change operation"); not edited. 6. No Python lint run. 7. No notification is sent when seats are added (owner decision).

## 14. Production prerequisites

AEIV: its implementation deployed to a test environment and Razorpay test-mode validation passed. BlissWork: a reviewed apply of **0046 then 0047** (both additive; check the production ledger first; rollbacks in `rollback/`), image rebuilt from a **clean, reviewed commit** (the working tree also holds other sessions' UI changes and `Prod-Sid` auto-deploys on push), AEIV secrets confirmed correct, install and monitor the billing-sync timer (`sudo infra/systemd/install-reconcile-timers.sh --apply`, owner-authorised), keep `AEIV_ADD_SEATS_ENABLED=false` until test-mode passes. Nothing here was applied.

## 15. Rollback

Set `AEIV_ADD_SEATS_ENABLED=false` and recreate auth-svc (stops new purchases at once; paid ones still reconcile). Roll back 0047 (loses only the attempt history) and 0046 (drops pending requests; capacity already granted stays) by hand with the previous release. Recommended deployment order: AEIV test-environment half → test-mode validation → BlissWork migrations + image with the flag **off** → timer → AEIV production half and delivery timer → enable the flag for one internal organisation → widen.
