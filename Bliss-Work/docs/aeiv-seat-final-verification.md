# AEIV–BlissWork additional-seat purchase: final verification (read-only)

Date: 2026-12-22 (run 09:00–09:30 UTC). Nothing was modified, deployed, migrated, committed or pushed. No Razorpay credential was used. The only file written in the repo is this report.

## 0. Verdict

**NOT VERIFIED END TO END. BlissWork's half is verified; AEIV's half could not be.**

The brief says both repositories now implement the canonical contract. The AEIV source on this machine does not. The only AEIV source here is `AEIV_SEAT_CONTRACT_SOURCE.zip` at the repo root, and it is the archive taken *before* AEIV's implementation:

- It extracts byte-identically to the copy analysed earlier today (`diff -r` empty; 77 manifest hashes matched).
- Its manifest says "base commit `6834b84…`, working tree, uncommitted, archived 2026-12-22 07:56".
- It contains no `checkout_request_id` anywhere, no `additional_qty` in the emitted `change_payment`, and no reading of `X-BlissWork-Event-Status`. `grep` finds each of these absent.

I cannot reach the other VM, so every AEIV-side finding below is about that archived pre-implementation source. It says nothing about the code the AEIV session finished afterwards. To verify AEIV's implementation, a fresh archive with a new `MANIFEST.md` is needed. AEIV's own test suite also cannot run from this partial archive (78 files, no `package.json` or lockfile, no database setup).

## 1. Contract compatibility matrix

Legend: **MATCH** = source on both sides agrees. **GAP** = archived AEIV source differs. **BW-only** = checked on BlissWork only.

| # | Item | BlissWork (current tree) | AEIV (archived, pre-implementation) | Status |
|---|---|---|---|---|
| 1 | `purpose: add_seats` | minted; `billing_handover_tokens` CHECK allows it | `session.ts` `needed:"add_seats"`; wrong purpose refused | MATCH |
| 2 | `subscription_id` | `sub_…` id, claim minted | required, `^sub_[0-9A-HJKMNP-TV-Z]{26}$` | MATCH |
| 3 | `additional_qty` (token) | int 1..1000, `StrictInt` | int 1..1000 | MATCH |
| 4 | URL `/billing/blisswork/add-seats` | `{page}/add-seats` | route `app/billing/[platform]/add-seats` | MATCH |
| 5 | Token exp/iat | TTL 600 s | verifier requires `exp-iat ≤ 600` | MATCH |
| 6 | Token signature | HMAC-SHA256 `"aeiv-session-v1."+payload`, first of `AEIV_API_SECRETS` | same scheme, zod schema | MATCH (earlier cross-run with AEIV's real verifier: canonical token ACCEPTED, old claim set `malformed`, checkout token `wrong_purpose`; token minter unchanged since) |
| 7 | Org / subscription binding | `org_id` UUID; handover row stores org + subscription | subscription must exist, be BlissWork's and belong to `org_id` (seats.ts, preflight and again under lock) | MATCH (source read) |
| 8 | Event `subscription.updated` | only type accepted to carry `change_payment` | same rule in `eventProblems` | MATCH |
| 9 | `change_payment.reference` | `pay_…` pattern | `RAZORPAY_PAYMENT_ID` | MATCH |
| 10 | `status: captured` | required | always `"captured"` | MATCH |
| 11 | `amount_minor` | int ≥ 1 | int ≥ 1 | MATCH |
| 12 | `currency` | 3 upper letters, equals ledger | same | MATCH |
| 13 | `operation_id` | `^chg_[0-9A-HJKMNP-TV-Z]{26}$`, stored, unique | same pattern | MATCH |
| 14 | `checkout_reference` | `^ord_…{26}$`, stored | same pattern | MATCH |
| 15 | `paid_at` | ISO UTC `Z`, stored | `order.paidAt.toISOString()`; AEIV's own report: this is AEIV's record time, not Razorpay `captured_at` | MATCH, but not bank time |
| 16 | `invoice_number` | string or null, optional | string or null | MATCH |
| 17 | `previous_quantity` | int ≥ 1, must equal stored `member_limit` | int ≥ 1 | MATCH |
| 18 | `new_quantity` | int, must equal snapshot `quantity` | same | MATCH |
| 19 | `additional_qty` (in `change_payment`) | **required** | **not emitted** | **GAP** |
| 20 | `checkout_request_id` | **required**, 32 hex, must equal pending request id | **not emitted; no field stores the token `jti`** | **GAP** |
| 21 | Invariant `new = previous + additional_qty` | enforced (`previous_quantity + additional_qty != new_quantity` ⇒ refused) | AEIV checks only `new > previous` and `new == snapshot qty`; cannot check `additional_qty` | **GAP** (AEIV side) |
| 22 | `period_start` / `period_end` | on the snapshot, not in `change_payment`. Must equal the stored period (`same_period`), `next_billing_date` unchanged, plan unchanged | snapshot fields, ISO or null; apply blocks if the period rolled over between payment and update | MATCH on snapshot. Note: AEIV builds the event from the live subscription row, so a deferred emission after a rollover could carry the next period; BlissWork would refuse that as a conflict |
| 23 | Seat ceiling | 1000 per plan (`AEIV_MAX_SEATS_MONTHLY/ANNUAL`, default 1000) | `MAX_SEATS = 1000` both plans | MATCH. The "175 annual" figure in older notes is in neither code base |
| 24 | Golden vectors byte-for-byte | `tests/fixtures/aeiv_seat_contract_vectors.json`, sha256 `317a6d5a74ef03d89ab9ebca65d9b282c6c8e5b4dfe44c11b48848c7566bd1df` | **no counterpart file in the archive** | **NOT COMPARABLE** |

Cross-check I ran: BlissWork's real `snapshot_rules.check` (stdlib-only, loaded directly) against the exact `change_payment` that AEIV's own test pins as its emission (`seats.test.ts:558`, ten keys):

| Case | Result |
|---|---|
| A) AEIV archived emission as pinned | **refused**: `checkout_request_id is missing or malformed` |
| B) A + `additional_qty` only | **refused**: `checkout_request_id` missing |
| C) A + `checkout_request_id` only | **refused**: `additional_qty must be a positive integer` |
| D) A + both (= golden vector) | accepted |
| E) golden, `additional_qty` 4 | refused (arithmetic) |
| F–J) golden with status `authorized`, `order_…` reference, lower-case currency, `amount_minor` 0, malformed `checkout_request_id` | each refused with its own reason |

Conclusion: with the archived AEIV emission, a real purchase would be paid and then refused by BlissWork as a conflict.

## 2. Event delivery

Archived AEIV `dispatch.ts` (what exists, lines 38-41, 69-71, 146-148): `classify()` returns `delivered` for **any 2xx**, `dead` for 400/401/410/413/422, otherwise `retry`. Headers are never read. BlissWork answers a *conflicted* event with HTTP 200, so **this AEIV source would record a refused seat purchase as successfully delivered.** That is the exact failure the brief asks to rule out, and it is unresolved in the code I can see. If AEIV's finished implementation reads the header, I could not verify it.

BlissWork-side behaviour (`aeiv_webhook.py`, read plus the tests that exist):

| Scenario | BlissWork response | Test that pins it | Archived AEIV interpretation |
|---|---|---|---|
| Applied | 200, `processed` | yes (`test_aeiv_seat_purchase.py:874`) | delivered (correct only by accident) |
| Duplicate | 200, header = original stored status | yes (`:881`) | delivered |
| Stale | 200, `stale` | partly (`:879` accepts `stale` or `conflict`) | delivered |
| Conflict | 200, `conflict` | yes (`:877`) | **delivered (wrong)** |
| Rejected (bad signature) | 401, nothing stored | yes (existing webhook tests) | dead, parked |
| Orphaned | 200, `orphaned` | **no header test** | delivered |
| Processing failed | 200, `failed` (retried only by billing-sync) | **no header test** | delivered |
| Processing slower than 6 s | 200, `received` | **no test** | delivered |
| Empty / headerless response | n/a | n/a | delivered |
| Network timeout | AEIV side | AEIV: retry with back-off (about 4 days) | retry (correct) |
| Replay after correction | **cannot work for a `conflict`** (see below) | duplicate path tested | n/a |

Findings:

- **E-1 (AEIV, unresolved in visible code):** a 2xx with `X-BlissWork-Event-Status` of `conflict`, `orphaned`, `failed`, `stale` or `received` must not become `delivered`.
- **E-2 (BlissWork):** `processed` is overloaded. The same value is returned when seats were applied, and when the event was recorded but not applied: `not_entitled` (events.py:411), `expected_post_deletion` (:190-192), `already_deleted` (:265), and the snapshot-first `seat_purchase_pending` case. The detail never reaches the header, so a sender cannot distinguish "seats granted" from "processed, nothing granted". Recommend a distinct header value or a second header.
- **E-3 (both):** a `conflict` is terminal on BlissWork. `store_event` returns false for a known id, so neither AEIV's `platform-events:requeue` (same event id) nor a BlissWork feed pull re-applies it. There is no operator replay tool (`grep` found none). A paid purchase that conflicts for a fixable reason is recoverable only by hand-editing `billing_events`, or by AEIV emitting a *new* event id.
- **E-4 (BlissWork):** processing failures (`failed`) and `received` rows are retried only by the billing-sync timer, which is not installed on production (see section 4).

## 3. Payment and entitlement safety

Verified by BlissWork tests against the in-repo AEIV simulator (real PostgreSQL). Not a real AEIV or Razorpay run.

| Requirement | Evidence | Result |
|---|---|---|
| No seats before verified payment | payment-without-settlement test; trial-org confirmation refused | pass |
| No seats from a checkout return URL | return route grants nothing; only the signed webhook, feed or snapshot paths write entitlement | pass (code and test) |
| No seats from a snapshot alone | snapshot with higher quantity is `seat_purchase_pending` or `conflict`; `test_security_seats_never_rise_from_a_plain_snapshot_or_a_bare_new_payment_reference` | pass |
| No evidence-free positive quantity update | legacy path removed; bare increase ⇒ conflict, with or without a pending request | pass (mutation check earlier today: removing the refusal fails tests) |
| Duplicate payment reference cannot add seats | ledger and `last_payment_reference` checks | pass |
| One payment ⇒ one increase | operation-replay, duplicate-delivery and concurrent-delivery tests (`:462`, two `process_event` calls via `gather`) | pass |
| Period and renewal date unchanged | `same_period`, `next_billing_date` unchanged, plan unchanged, `cancel_at_period_end` refused | pass (BW). AEIV: apply blocks on period roll-over (seats.ts:500-514) and "renewal date does not move" (:552) per source |
| Recurring quantity scheduled for next cycle | **AEIV side only**: seats.ts schedules at Razorpay `cycle_end` and refuses a second purchase while a change is scheduled (:215-217) | source-read only; never exercised against Razorpay |
| Complimentary unaffected | complimentary tests green in the full run; complimentary grant live ⇒ confirmation conflict | pass |

Concurrency coverage is thin: one test (two simultaneous deliveries of the same confirmation). Not covered: two simultaneous handovers for one organisation, or a confirmation racing a supersede. The database enforces the single-apply guarantee (unique indexes, `FOR UPDATE`, row-count check), but no test races those.

## 4. Recovery

- **AEIV feed (archived source and `EVENT_FEED.md`):** commit-ordered, filterable by `organization_ref`, returns each event "byte-for-byte" as delivered, so `change_payment` is preserved. Cursors stay valid forever; I found no deletion of `outbox_events` anywhere in the archive (no retention limit). The pull snapshot does **not** carry `change_payment`. BlissWork handles that by recording a higher-quantity snapshot as `seat_purchase_pending` while a request is pending, and applying only when the feed event arrives (test: snapshot-first-then-feed).
- **BlissWork `billing_sync`:** forward pull plus replay window (`AEIV_FEED_LOOKBACK_MINUTES`, persistent `billing_feed_replay`), then per-organisation snapshot pulls, then retries of `received`/`failed` rows.
- **Production prerequisites (from the 2026-12-08 operational docs; production was not re-checked from here):** the `blisswork-billing-sync` timer is not installed and its unit files hard-code `/home/ubuntu/BlissWork/...` while the host user is `blisswork`; `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS` and `BLISSWORK_APP_URL` were absent from `.env.prod` on 2026-12-04, partly configured by 12-08; AEIV's own delivery timer `aeiv-platform-events.timer` was off. Without the timer, a missed webhook is never recovered and a `failed` row is never retried.

## 5. Test results

### BlissWork (`auth-svc`, sandbox: disposable network-isolated PostgreSQL 17 and Redis 7.4, run 09:13–09:23)

`python-svc-sandbox.sh auth-svc -o addopts= -q -rsfE`: **2071 passed, 1 failed, 7 skipped** (9 min 19 s).

- **Failed (1): `test_billing_sync_job.py::test_a_renewal_restores_the_organization_and_cancels_the_scheduled_deletion`.** Pre-existing and clock-dependent, not seat-related. The test hard-codes a renewal period of 2026-11-22 09:00 + 30 days, which ends **2026-12-22 09:00 UTC**; after that the subscription is `PAYMENT_PENDING`, not `ACTIVE` (`assert 'PAYMENT_PENDING' == 'ACTIVE'`). I reproduced the same failure on a pristine `git archive HEAD` export (none of the seat work present), so it is not caused by the changes. Fix: derive the dates from the current time. I did not edit the test.
- **Skipped (7), none counted as passed:** all in `test_backup_real_artifacts.py` (`REAL_BACKUP_DIR not set` ×6, `no real failed-restore set was produced` ×1). They are unrelated to seats; they need `scripts/ci/backup-restore-selftest.sh`.
- **Seat-specific modules** (`test_aeiv_seat_purchase.py` 97 tests, `test_seat_purchase_rules.py` with `test_snapshot_rules.py` 125 tests, interop, feed recovery, deletion, lifecycle): all passed in this run.
- **"Previously reported concurrency failure":** I found no concurrency failure in BlissWork's results. The only failure is the date test above. AEIV has `seats.concurrency.test.ts` and `feed.concurrency.test.ts`, but they need AEIV's repo and a database, and I have no record of which failure was reported there.
- **Web:** `billingHandover.test.ts` 11/11 passed (in a scratch tree, because the repo's `node_modules` is root-owned). The rest of the web suite was not re-run.
- **Rust auth-svc:** not changed and not run.

### AEIV

**Not run.** The archive is a partial source extract, with no dependencies or database setup. Nothing about AEIV's own tests (including their concurrency tests) is verified by me.

### Cross-system interoperability

| Check | Result |
|---|---|
| BlissWork token → AEIV real `session.ts` verifier (earlier today, current minter) | accepted; old claim set refused |
| AEIV archived `change_payment` → BlissWork real validator | **refused** (missing `checkout_request_id`, `additional_qty`) |
| BlissWork golden vector → BlissWork validator | accepted |
| BlissWork golden vector → AEIV's `eventProblems` | not run (module imports a database layer). By reading, it validates named fields and does not reject extras |
| Shared golden vectors byte-compared | not possible (no AEIV copy) |
| Real AEIV, real Razorpay (test mode or live) | **not run** |

## 6. Remaining defects and risks

| ID | Where | Severity | Item |
|---|---|---|---|
| R-1 | AEIV | blocking | Pre-implementation source does not emit `additional_qty` or `checkout_request_id`; nothing stores the token `jti`. Finished implementation unverified |
| R-2 | AEIV | blocking | 2xx treated as delivered; header ignored (E-1) |
| R-3 | BlissWork | high | `processed` ambiguous (E-2) |
| R-4 | both | high | A conflicted seat purchase is terminal and not replayable (E-3). Money taken, no seats, manual SQL only |
| R-5 | BlissWork | high | No kill switch: the add-seats action is gated only by entitlement (`_can_add_seats`), not by a feature flag, unlike other features |
| R-6 | prod | high | billing-sync timer absent and mis-pathed; AEIV secrets and delivery timer status unverified |
| R-7 | AEIV | medium | `plan()` can still announce a bare quantity change (their report's A3); `paid_at` is record time, not capture time; event period fields come from the live row at emission |
| R-8 | BlissWork | medium | Header tests missing for orphaned, failed, received, empty; thin concurrency tests; date-dependent test fails now |
| R-9 | docs | low | `docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md` still says "1000/175" and "AEIV has no seat-change operation" |
| R-10 | repo | low | `AEIV_SEAT_CONTRACT_SOURCE.zip` is untracked at the repo root: do not commit. The working tree also holds other sessions' uncommitted UI changes, so a blanket commit or push would ship them (Prod-Sid auto-deploys) |

## 7. Razorpay test-mode validation requirements (none performed)

1. Real hosted checkout in test mode: incremental order, capture, AEIV `verify` and webhook paths both reach settlement exactly once.
2. A real `payment.captured` for the seat order gives `change_payment.reference` that BlissWork accepts, and its amount equals the quoted prorated total including tax.
3. Razorpay subscription quantity update scheduled at `cycle_end`: next cycle bills the new quantity; current cycle shows no extra charge; a second purchase in the same cycle is refused.
4. UPI/eMandate/NACH and `authenticated` subscriptions rejected as AEIV documents (unconfirmed per AEIV's own report).
5. Failure paths: payment failed, payment captured but Razorpay update fails (no second charge, event only after confirmation), refund of a seat payment.
6. Webhook retry with a BlissWork 503 then 200 (one apply); 401 parks dead; requeue works.
7. Missed webhook recovered from the feed with the original `change_payment`, and with the snapshot arriving first.
8. Period roll-over between payment and apply; renewal date unchanged afterwards.
9. `paid_at` versus Razorpay `captured_at` difference tolerated.

## 8. Production migration and configuration prerequisites

BlissWork: auth-svc migration **0046** (new table, `add_seats` purpose CHECK, evidence columns; rollback `0046_..._down.sql` exists) must be applied before the receiver code that uses it. Migrations 0043–0045 sit before it in the tree; check the production ledger for them first. Set `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS`, `BLISSWORK_APP_URL`, optionally `AEIV_MAX_SEATS_MONTHLY/ANNUAL`. Install and path-fix the billing-sync timer. The running auth-svc image is older than this tree.

AEIV: deploy the finished emitter (not verifiable here), `BLISSWORK_TO_AEIV_SECRETS`, platform-events timer, Razorpay test then live keys.

## 9. Exact deployment order (recommended)

1. **Before anything:** get AEIV's finished source; commit the same golden-vector file to both repos and make both test suites assert it; fix R-2, R-3 and a replay path for R-4; add a feature flag for add-seats on BlissWork (R-5); fix the date-dependent test.
2. **Staging, both systems, Razorpay test mode:** run section 7 end to end.
3. **BlissWork production, prerequisites:** back up; confirm migrations 0043–0045 in the ledger; apply 0046; set the AEIV secrets; fix and install the billing-sync timer.
4. **BlissWork deploy (receiver first):** auth-svc, then web/app. A receiver ahead of AEIV is safe: it refuses unknown confirmations. Keep the add-seats flag **off**.
5. **AEIV deploy:** emitter with `additional_qty` and `checkout_request_id`, header-aware dispatch, `add-seats` route. Delivery timer stays off until step 6.
6. **Enable delivery** (AEIV platform-events timer); watch `billing_events` statuses and `X-BlissWork-Event-Status`.
7. **Enable add-seats on BlissWork** for one internal organisation; one real small purchase; verify the section 3 and 4 behaviours; then widen.
8. **Rollback:** flag off first; migration 0046 rollback only if no seat rows exist you need.
