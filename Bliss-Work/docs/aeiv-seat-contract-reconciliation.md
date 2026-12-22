# AEIV ⇄ BlissWork seat-purchase contract reconciliation — BlissWork side verified, AEIV side NOT verified

Read-only audit. No code, migration, configuration, database or production change was made; nothing deployed, committed or pushed.

## 0. What could and could not be audited

| Artefact | Result |
|---|---|
| BlissWork `docs/aeiv-seat-purchase.md` and its implementation (auth-svc `routes/billing.py`, `billing/snapshot_rules.py`, `billing/events.py`, `billing/reconcile.py`, `config.py`, migration `0046`, tests) | **Read and verified against source** (every BlissWork cell below cites what the code does). |
| AEIV `docs/blisswork-integration/ADD_SEATS.md` and AEIV's implementation | **Not available.** Searched this host (all of `/`, `/home/*`, archives, backups, tarball listings, `docker ps -a`): no AEIV repository, no `ADD_SEATS.md`, no occurrence of `additional_qty` or `change_payment` outside the BlissWork repo. Earlier sessions recorded the same (AEIV contract / hand-off documents are not on this VM). |

Consequence: **every "AEIV" cell is UNVERIFIED**, and no mismatch with AEIV can be asserted or ruled out from evidence. The only AEIV-side fact I have is your statement that AEIV already uses `additional_qty`. Section 3 is a *proposed* canonical contract built from the BlissWork implementation plus that fact; it becomes the agreed contract only once AEIV's source is compared against it (checklist in §6). Please supply AEIV's `ADD_SEATS.md` and the relevant source (token verifier, checkout, webhook emitter, event/snapshot serializers, Razorpay capture path) and §2 can be completed field by field.

## 1. The `additional_qty` vs `requested_seats` mismatch — resolved

BlissWork currently uses four names for one number, none of them `additional_qty`:

| Where | Name today |
|---|---|
| browser → BlissWork `POST /auth/billing/handover` body | `requested_seats` |
| hand-over token claim to AEIV | `requested_quantity` (plus `current_quantity`, `target_quantity`) |
| `change_payment` event field from AEIV | `seats_added` |
| DB `subscription_seat_requests` / status API | `requested_seats` / `requestedSeats` |

**Resolution: `additional_qty` everywhere on the AEIV⇄BlissWork wire** (token claim *and* `change_payment` field), as you asked. No compatibility reason to keep BlissWork's names was found: the feature is unreleased, nothing is deployed, AEIV has not shipped against BlissWork's names, and the sole consumer of `requested_quantity` / `seats_added` is BlissWork's own tests. The browser→BlissWork body and DB column are internal; renaming them to `additional_qty` is recommended for one vocabulary but is not a wire matter and can be a later cleanup (BlissWork-side only; the status DTO field `pendingSeatRequest.requestedSeats` is a client contract and should change together with the web client). If AEIV already uses a *different* name in `change_payment` than in the token (e.g. `additional_qty` in the token but `seats_added` in the event), that must be settled from AEIV's source; the proposal below uses `additional_qty` in both.

## 2. Field-by-field compatibility table

Legend — BlissWork column: verified from source. AEIV column: **UNVERIFIED** (no source). "Canonical" is the proposal.

### 2.1 Hand-over token (BlissWork → AEIV)

| # | Field | BlissWork today (verified) | AEIV | Canonical | Change |
|---|---|---|---|---|---|
| 1 | `purpose` | `"add_seats"` (checkout/manage unchanged) — `routes/billing.py` | UNVERIFIED (user cites AEIV "purpose"/"intent" only via `ADD_SEATS.md`) | `"add_seats"` | confirm AEIV accepts it; BlissWork chose a new value on purpose so an old AEIV rejects rather than starts a second subscription |
| 2 | `aeiv_subscription_id` | present, from stored row under row lock | UNVERIFIED | `aeiv_subscription_id` | confirm name; AEIV must add seats to *this* subscription and refuse any other |
| 3 | quantity to add | `requested_quantity` | UNVERIFIED; user says `additional_qty` | **`additional_qty`** | **BlissWork rename** |
| 4 | other quantities | `current_quantity`, `target_quantity` (informational) | UNVERIFIED | `current_qty`? — decide; keep informational only, AEIV must recompute from its own subscription | decide naming with AEIV; BlissWork never relies on echoed values for authority |
| 5 | token identity | `jti` (uuid4 hex, 32 chars) = checkout request id; single token row in `billing_handover_tokens` | UNVERIFIED (does AEIV store/echo `jti`? enforce single use?) | `jti` = checkout request id | AEIV must echo it as `checkout_request_id`; AEIV should reject a replayed `jti` |
| 6 | org binding | `org_id`, `org_name`, `admin_user_id`, `admin_email`, `iat`, `exp` (600 s), `return_url`; `kid` + HMAC (`aeiv-session-v1.`) | UNVERIFIED | unchanged | AEIV must key its subscription lookup on `org_id`+`aeiv_subscription_id` together and refuse mismatch |

### 2.2 Confirmation event (AEIV → BlissWork) — `subscription.updated`

| # | Field | BlissWork requires (verified) | AEIV | Canonical |
|---|---|---|---|---|
| 7 | envelope | `id` `evt_…`, `type`, `data`; signature `t=,v1=` over `t.raw_body`, ±300 s, key id | UNVERIFIED | unchanged (already agreed for other events) |
| 8 | event type | only `subscription.updated` may carry `change_payment` (else `conflict`) | UNVERIFIED (could AEIV emit `subscription.seats_added`?) | `subscription.updated` |
| 9 | snapshot | full existing snapshot: `organization_ref`, `aeiv_subscription_id`, `status:"active"`, `grants_access:true`, `plan_type`, `sku`, `quantity` (= new total), `currency`, `amount_minor`, `period_start`, `period_end`, `next_billing_date`, `cancel_at_period_end`, `version` (> last) | UNVERIFIED | unchanged |
| 10 | `payment` object | must be absent when `change_payment` present | UNVERIFIED | absent |
| 11 | `change_payment.reference` | Razorpay id, regex `^pay_[A-Za-z0-9]{1,60}$` (configurable) | UNVERIFIED | `pay_…` |
| 12 | `.status` | exactly `"captured"` | UNVERIFIED (Razorpay says `captured`; AEIV may say `paid`/`verified`) | `"captured"` |
| 13 | `.amount_minor` | int > 0 | UNVERIFIED (minor units? total charged vs. proration?) | int > 0, minor units, **the amount actually captured for the seats** |
| 14 | `.currency` | 3-letter upper; = snapshot `currency`; = currency already on ledger | UNVERIFIED | ISO-4217 upper |
| 15 | `.checkout_request_id` | 32 lowercase hex = hand-over `jti` | UNVERIFIED | echo of token `jti` |
| 16 | `.seats_added` | int ≥ 1; must equal request's quantity | UNVERIFIED; user: `additional_qty` | **`additional_qty`** |
| 17 | `.previous_quantity` | optional int; if present must equal BlissWork's stored seats | UNVERIFIED | **required** (stronger arithmetic check; AEIV always knows it) |
| 18 | `.new_quantity` | int; = snapshot `quantity` = stored + `additional_qty` | UNVERIFIED | required |
| 19 | `.invoice_number` | optional string | UNVERIFIED | optional |
| 20 | `.paid_at` | **not read** (ignored) | UNVERIFIED | optional, informational |
| 21 | unknown extra fields | ignored | — | allowed (forward compatible) |

### 2.3 Validation rules, idempotency, behaviours

| # | Topic | BlissWork (verified) | AEIV | Canonical / change |
|---|---|---|---|---|
| 22 | reference uniqueness | rejected if `payment_reference` exists in `subscription_payments` for **any** subscription, or equals `last_payment_reference`; plus unique ledger `(sub, ref)` and unique index on request `payment_reference` | UNVERIFIED | AEIV: one Razorpay payment ↔ one request; never re-send an old reference |
| 23 | arithmetic | stored == `previous_quantity` (if sent); stored + `additional_qty` == `new_quantity` == snapshot `quantity`; must raise capacity; ≤ `AEIV_MAX_SEATS` | UNVERIFIED (AEIV seat ceiling previously reported 1000 monthly / 175 annual vs BlissWork 10 000) | resolve the ceiling: BlissWork should not accept more than AEIV sells; align `AEIV_MAX_SEATS` |
| 24 | subscription | verified-paid, same `aeiv_subscription_id`, `active` + `grants_access`; wrong id → conflict | UNVERIFIED | same |
| 25 | plan / period / renewal | `plan_type`, `period_start` (→ `period_end`), `next_billing_date` must equal stored; any change → conflict | UNVERIFIED (does AEIV re-anchor `period_start`, extend `period_end` or move `next_billing_date` when adding seats / prorating?) | AEIV must leave all three untouched; if AEIV prorates by re-anchoring, the contract must change |
| 26 | correlation | request must exist, same org + subscription, `pending`, seats match; row locked `FOR UPDATE`; closed `applied` in same txn | UNVERIFIED (does AEIV persist the request id with the Razorpay order/notes?) | AEIV must carry `jti` through order → payment → event |
| 27 | atomicity / replay | event id PK dedup; version ordering (`stale`); apply in one txn; failure → `failed` + worker retry w/ back-off; feed forward-walk + replay window re-reads; concurrent duplicates → one `processed`, one `conflict` | UNVERIFIED (retry/ordering, does AEIV re-send with same `evt_` id and never mutate payload?) | AEIV: immutable payload per event id; `version` strictly increasing per subscription |
| 28 | pull / reconcile | refresh and billing-sync pull `GET /subscriptions/{org}` and apply as synthetic `snap_<sub>_<version>` `subscription.updated`; **BlissWork only treats the result as the seat confirmation if the pulled snapshot itself carries `change_payment`**. Otherwise a higher quantity without evidence is recorded `processed`/"pending" (when a request is pending) | UNVERIFIED — **open question**: does AEIV's pull snapshot (or `/events`) include `change_payment` for the latest seat change? | AEIV must either include the last unconsumed `change_payment` in the snapshot or guarantee the event is retrievable from `/events?organization_ref=` — otherwise a missed webhook is recovered only via the event feed |
| 29 | complimentary | live grant → every AEIV event `conflict` (never converted); hand-over refused 409 `COMPLIMENTARY_ACTIVE` | UNVERIFIED | AEIV must not sell seats to an org it was told is complimentary (it cannot know; BlissWork refuses at hand-over) |
| 30 | trial | hand-over refused 409 `SEAT_PURCHASE_UNAVAILABLE`; stray event → `change_payment on a subscription that has no verified payment` conflict | UNVERIFIED | same |
| 31 | lapsed | hand-over refused (status must be ACTIVE/RENEWAL_DUE); a confirmation for a payment already taken still applies capacity (no access restored) | UNVERIFIED | AEIV should refuse checkout for non-active subscriptions; BlissWork still safe if it does not |
| 32 | cancelling (`cancel_at_period_end`) | hand-over refused; a confirmation with `cancel_at_period_end:true` is not specially rejected by the seat rules | UNVERIFIED | AEIV should refuse; BlissWork gap noted in §4 |
| 33 | ordinary `subscription.updated` | unchanged: no `change_payment` → existing logic (cancel toggle, decreases, renewals with `payment`) | UNVERIFIED | unchanged |
| 34 | legacy seat path | **still present, default ON**: higher quantity + new `payment.reference` (no period extension) is accepted; `AEIV_SEAT_INCREASE_REQUIRES_CHANGE_PAYMENT=true` closes it | UNVERIFIED (does AEIV rely on it?) | **remove** after AEIV confirms it emits `change_payment` for every seat purchase (§4) |
| 35 | response codes | always HTTP 200 for signed events (semantic problems stored `conflict`); 401 bad signature; 503 cannot store | UNVERIFIED | unchanged |

## 3. Proposed canonical contract (pending AEIV confirmation)

**Hand-over** — `purpose:"add_seats"` token, claims: standard set + `aeiv_subscription_id`, `additional_qty`, `jti` (= checkout request id), informational `current_qty`/`target_qty` (names to be agreed). AEIV adds `additional_qty` seats to that subscription only, on a fresh Razorpay payment whose order/notes carry `jti`.

**Confirmation** — signed `subscription.updated`, new `version`, otherwise identical snapshot (same period, plan, `next_billing_date`, status active, no `payment`), `quantity` = new total, and:

```json
"change_payment": {
  "reference": "pay_…",            "status": "captured",
  "amount_minor": 1770,             "currency": "USD",
  "checkout_request_id": "<jti>",   "additional_qty": 5,
  "previous_quantity": 10,          "new_quantity": 15,
  "invoice_number": "INV-1",        "paid_at": "…Z"
}
```

Rules: as §2.2–2.3 rows 7–35, with `additional_qty` replacing `seats_added`/`requested_quantity`, `previous_quantity` mandatory, and the legacy path removed. Idempotency key = `evt_` id; business idempotency = `reference` (once ever) and `checkout_request_id` (once). Any violation: stored `conflict`, nothing applied, HTTP 200, platform alert.

## 4. Required changes in BlissWork (not made — read-only task)

1. Rename token claim `requested_quantity` → `additional_qty` and `change_payment.seats_added` → `additional_qty` (`routes/billing.py`, `snapshot_rules._change_payment_evidence`/`ChangePaymentEvidence`, `events._seat_purchase_problem`, tests, `docs/aeiv-seat-purchase.md`); optionally rename the internal body field/DB column/status DTO at the same time (web client + `Subscription.tsx` + i18n).
2. Make `previous_quantity` required (currently optional).
3. Remove the legacy payment-reference-only seat increase (item 10): delete the non-strict branch in `events._apply` and the `aeiv_seat_increase_requires_change_payment` flag (make strict unconditional), after AEIV confirms. Update the existing tests that pin it (`test_security_seats_rise_only_with_a_new_payment_never_from_a_plain_snapshot`, `test_aeiv_billing::test_missed_webhooks_are_recovered…`, `test_aeiv_feed_recovery`, `test_aeiv_interop IOP-04c/IOP-10`, `test_aeiv_deletion`) and the simulator, whose active snapshots auto-attach a fresh `payment` to every version. Keep renewals-with-more-seats (period extension + `payment`) working.
4. Reject a seat confirmation whose snapshot has `cancel_at_period_end:true`, or decide it is acceptable (item 32).
5. Decide pull-path behaviour with AEIV (item 28): if AEIV's snapshot carries `change_payment`, BlissWork already applies it; if not, document that the event feed/webhook is the only confirmation channel.
6. Align `AEIV_MAX_SEATS` with AEIV's real ceiling.
7. Not yet implemented and noted: no notification on seat grant; Rust auth-svc lacks all of this.

## 5. Required changes in AEIV — cannot be determined from evidence

AEIV's source was not available, so no AEIV defect can be claimed. If AEIV currently behaves as the proposal assumes, none are needed; the §6 checklist is what must be confirmed or changed there. Likely areas, each to be verified in AEIV source: accept `purpose:"add_seats"` and `additional_qty`; add seats to the supplied subscription rather than creating one; thread `jti` into the Razorpay order/notes and emit it as `change_payment.checkout_request_id`; emit `change_payment` (not a bare `payment`) on `subscription.updated` with the fields above; never alter `period_start/period_end/next_billing_date/plan_type` for a seat purchase; include the event in `/events?organization_ref=` and keep payloads immutable; refuse checkout for trial, lapsed or cancelling subscriptions; honour the seat ceiling.

## 6. AEIV verification checklist (to complete once source is available)

For each of rows 1–35: the exact AEIV field name, JSON type, required/optional, and the code location that produces/validates it. In particular: `additional_qty` in token **and** event? `purpose` vs `intent`; status vocabulary (`captured` vs other); amount semantics (captured amount vs price delta; GST/tax); whether `period_end` moves on a seat purchase (proration); whether pull snapshot exposes `change_payment`; event ordering/`version` bump; retry cadence; whether AEIV can emit `subscription.updated` for a seat purchase *twice* (re-send with new `evt_` id).

## 7. Cross-system interoperability tests needed

1. Contract fixture: one JSON golden hand-over token and one golden `subscription.updated` (+ negative variants) committed in **both** repos and verified by each side's validator (BlissWork `snapshot_rules`, AEIV serializer) — replaces the BlissWork-only simulator as the source of truth.
2. Token round trip: BlissWork-minted `add_seats` token verified by AEIV's real verifier (signature, `exp`, `jti` single use, org + subscription binding, `additional_qty` bounds).
3. Real AEIV staging → BlissWork staging webhook with a seat purchase: applied once; re-delivery, out-of-order version, same `reference` in a new event, wrong `jti`, other org, changed period, changed renewal date, quantity arithmetic errors, non-captured status, wrong currency/amount ⇒ all refused.
4. Recovery: drop the webhook; billing-sync feed read applies it; pull snapshot behaviour per item 28.
5. Negative product paths: trial, complimentary, lapsed, cancelling subscriptions.
6. Legacy-path removal: AEIV's non-seat events (renewal, cancel toggle, decrease) still apply; a bare payment-reference seat increase is refused.
7. Clock/drift: ±300 s signature tolerance and the 600 s token TTL vs a slow Razorpay checkout (request validity is not time-bounded on BlissWork's side).

## 8. Outstanding Razorpay live-validation requirements

None of this has run against Razorpay (BlissWork never talks to it; AEIV does): (a) test-mode and then live captured payment for a seat purchase end to end; (b) confirm the `pay_` id in the event is the **captured** payment id, not an order/invoice id; (c) `amount_minor` equals Razorpay's captured amount in the currency actually settled (USD vs INR conversion, tax); (d) payment-captured vs authorised-only (auto-capture setting, delayed capture, `payment.captured` webhook before AEIV emits); (e) failed / abandoned / pending-then-captured payments, and refund/chargeback after seats were granted (BlissWork records `subscription.refunded` only; seats are not revoked automatically — owner policy needed); (f) duplicate Razorpay webhook delivery and AEIV's own idempotency; (g) partial payment or payment-link retry producing a second `pay_` for one request; (h) proration/period semantics on live subscriptions; (i) key rotation (`AEIV_EVENT_SECRETS` multi-key) during a purchase; (j) production secrets/timers: BlissWork prod currently lacks AEIV secrets and the billing-sync timer (earlier audit), so no live purchase can complete there.

## 9. Bottom line

The BlissWork half is implemented and simulator-tested; the `additional_qty` rename, a mandatory `previous_quantity` and removal of the legacy path are the BlissWork changes to make. A genuine "one agreed contract" requires AEIV's source and `ADD_SEATS.md`, which are not on this host — so mismatches with AEIV are **unknown**, not absent.
