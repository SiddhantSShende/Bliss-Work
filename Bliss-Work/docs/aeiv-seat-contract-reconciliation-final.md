# AEIV ⇄ BlissWork additional-seat contract: canonical wire contract and reconciliation

**Audience:** engineers and architects on either side of the AEIV ⇄ BlissWork billing integration; whoever owns the AEIV repository.
**Purpose:** the single authoritative statement of the additional-seat wire contract (hand-over token and `change_payment` confirmation, section 3), how it was reconciled against AEIV's source, what each side must change, and which cross-system tests and Razorpay validations are still owed.
**Status (2026-12-30):** BlissWork's half (B1–B7 below) is **Implemented / verified** against the in-repo simulator and real PostgreSQL, and against AEIV's real token verifier (archived source); committed in `d8386099` (2026-12-22). **Nothing was run against a real AEIV or Razorpay.** AEIV's half (section 7.1) is **Unverified**: the only AEIV source ever available is a pre-implementation archive. Deployment of the seat code to production: **Unverified** (the feature flag defaults off, see `aeiv-seat-purchase.md`).
**Related:** operator document `aeiv-seat-purchase.md`; implementation, acknowledgement, recovery and verification record `aeiv-seat-final-remediation.md`; spec for the AEIV repository `aeiv-seat-aeiv-handoff.md`; general integration `billing/AEIV_SUBSCRIPTION_INTEGRATION.md`.

Section numbers 3, 3.1 and 3.2 are cited from source code and tests (`routes/billing.py`, `tests/integration/test_aeiv_seat_purchase.py`, `tests/fixtures/aeiv_seat_contract_vectors.json`): do not renumber them.

Legend: **MATCH** = identical in source on both sides · **MISMATCH** = source on both sides disagrees · **AEIV-ONLY / BW-ONLY** = exists on one side only · **UNVERIFIED** = cannot be established from source.

## 0. Findings of the reconciliation (historical, 2026-12-22 morning) and current state

*Historical finding, against BlissWork before B1–B7 and AEIV's pre-implementation archive:* **the two implementations did not interoperate.**

1. **AEIV rejected BlissWork's token.** BlissWork sent `aeiv_subscription_id` and `requested_quantity`; AEIV requires `subscription_id` and `additional_qty`; its schema fails to parse → `401 session_invalid`. BlissWork also sent the user to the bare billing page, not AEIV's `/billing/blisswork/add-seats`.
2. **BlissWork rejected AEIV's confirmation.** BlissWork required `change_payment.checkout_request_id` (32-hex, the token `jti`) and `change_payment.seats_added`; AEIV emitted neither (it emits `operation_id`, `checkout_reference`, `paid_at`, `previous_quantity`, `new_quantity`). Every real seat event would be stored as `conflict`, nothing granted, platform owner alerted. Because BlissWork answered `200` for a semantic conflict, AEIV marked it delivered and the event id was terminal (fixed since: conflicts are recoverable, see `aeiv-seat-final-remediation.md` section 6).
3. **Money safety was intact in both directions.** Every mismatch failed *closed*. No path in either source applied an unverified quantity increase (section 6).
4. **Recovery:** AEIV's pull snapshot does not preserve `change_payment`; its event feed does (verbatim stored payload, original event id). BlissWork therefore recovers a missed webhook correctly only via the feed; a snapshot alone is "pending" (section 6).

`additional_qty` was adopted as the canonical quantity name; evidence for another name: none (section 2).

**Current state (2026-12-30):** B1–B7 are done in BlissWork, so mismatches 3, 4, 5, 10, 11, 22, 24 below are closed on BlissWork's side. What remains is AEIV's half: until AEIV emits `additional_qty`, `checkout_request_id` and the period fields, and reads `X-BlissWork-Event-Status`, a real AEIV confirmation is a BlissWork `conflict` (fail closed, nothing granted).

### What was inspected, and how it was verified (2026-12-22)

| Item | State |
|---|---|
| AEIV archive `AEIV_SEAT_CONTRACT_SOURCE.zip` (was untracked at the BlissWork repo root; **not present there on 2026-12-30**; it must never be committed) | Extracted to a scratch directory outside both repos; **all 77 SHA-256 prefixes in `MANIFEST.md` matched; 0 missing, 0 unlisted files**; a second extraction was byte-identical (`diff -r` empty). Manifest: base commit `6834b84c`, **working tree, uncommitted**, branch `feat/blisswork-billing-donations`, archived 2026-12-22 07:56; migration `0013_seat_changes.sql` applied nowhere. It predates AEIV's implementation of `checkout_request_id`, `additional_qty` in `change_payment`, `period_*` in `change_payment` and header-aware dispatch (grep finds none). AEIV runs on another VM and could not be read or changed. |
| AEIV `ADD_SEATS.md`, `RECONCILIATION_REPORT.md` | Read, then checked against AEIV code; where they differ, the code is what this document reports. The report's claims A2, A3, A5, A6 were confirmed against code (A2 no `additional_qty`; A3 legacy increase; A5 `paid_at` is `markPaid`'s own `new Date()`; A6 URL). Its BlissWork column was built from the **Rust** `aeiv.rs`, which is not the receiver that implements AEIV events (the Python `auth-svc` is; `rust-services/` contains no `change_payment`/`add_seats` code, re-grepped 2026-12-30): every "BW code today" cell in it describes the wrong implementation. |
| Not in the archive (**UNVERIFIED**) | AEIV's bare `/billing/[platform]` page behaviour with an `add_seats` token; `deploy.sh`; any outbox retention/pruning job; `vectors.test.ts`/`test-vectors.json` (deliberately excluded); real Razorpay behaviour (everything mocked, per AEIV `ADD_SEATS.md` section 9). |
| Method | Static source comparison; no test of either repository was run for the reconciliation itself (test results: `aeiv-seat-final-remediation.md` section 10). |

## 1. Source-verified facts

### AEIV (archived pre-implementation source; file:line references are to the archive)

| Area | Fact | Source |
|---|---|---|
| Token | `purpose:"add_seats"` with **required** `subscription_id` (`^sub_[0-9A-HJKMNP-TV-Z]{26}$`) and `additional_qty` (int 1..1000), plus base claims. Schema is non-strict (unknown claims stripped, not refused) but **a missing required claim is `malformed`**. | `lib/integrations/session.ts:64-74` |
| Token strictness | `org_id` UUID, `jti` hex 8–64, `exp-iat ≤ 600`; HMAC-SHA256 over `"aeiv-session-v1." + payload`; skew `iat ≤ now+60`. | `session.ts:102,154-157`, `blisswork/session.ts:9-36` |
| Checkout URL | `/billing/blisswork/add-seats?session=` (page) and `POST /billing/api/payments/razorpay/subscription/add-seats {session}`. | `app/billing/[platform]/add-seats/page.tsx`, `…/add-seats/route.ts` |
| Binding | Subscription must exist, be BlissWork's and have `externalRef === org_id` (else `404 subscription_not_found`); no live complimentary grant (`409`); `active`, not `cancelAtCycleEnd`, linked to Razorpay, already announced; total ≤ 1000; ≥ 24 h left; Razorpay pre-flight (active, same quantity, nothing scheduled, not UPI/eMandate/NACH). | `seats.ts:156-186,205-235` |
| Token spend | `(kid,jti)` recorded in `handover_token_uses` when the buyer presses Pay (not on page view); same token + same terms = reload; anything else `409 token_replayed`. **`jti` is not stored on the seat change**; only `handover_token_uses.subject = seat_change.id`. | `seats.ts:274-299,396-400` |
| Price | `min(fullCycle, max(MIN_CHARGE_MINOR=100, round(unit_gross × seats × remaining/period)))`; server-computed; Razorpay order echoed and compared. | `seats.ts:108-141,405-413` |
| Settlement | Ordinary one-time `orders` row settled by `markPaid`; `markSeatChangePaidIn` in the same transaction; **not** counted as a billing cycle. | `seat-settlement.ts`, `events.ts:430` |
| Recurring quantity | Razorpay `subscriptions.update(quantity, schedule_change_at:"cycle_end")`, then `fetchScheduledChange` must show the new quantity; AEIV's `subscriptions.qty`/`amount_minor` raised in one transaction; `currentStart/currentEnd/nextChargeAt` untouched. | `seats.ts:509-565`, `razorpay.ts:320-329` |
| Event | `subscription.updated` written **inside the applying transaction** via `syncSubscriptionEvents`; snapshot = current row with `quantity`/`amount_minor` overridden to the purchase; no `payment`; `change_payment` = `{reference,status:"captured",amount_minor,currency,operation_id,checkout_reference,paid_at,invoice_number,previous_quantity,new_quantity}`. **No `additional_qty` / `seats_added` / `checkout_request_id`, no period fields.** | `events.ts:93-111,486-505` |
| Event validation | `eventProblems` refuses to write a `change_payment` that violates: `pay_` reference, `captured`, amount ≥ 1, currency = snapshot, `chg_`/`ord_` id shapes, ISO `paid_at`, `new > previous`, `new == quantity`. A violating event is **not written** (alert + audit; retried at the next sync). | `events.ts:399-416,636-649` |
| Delivery | Signed `X-AEIV-Signature t=…,v1=…`, `X-AEIV-Key-Id`, `X-AEIV-Event-Id`; per-customer ordering (lane); back-off 1,5,15,60,180,360,720,1440 min (about 4 days); 11 attempts then parked dead; `400/401/410/413/422` parked immediately; **any `2xx` = delivered and response headers are never read**; `requeue` re-sends with the same id. | `dispatch.ts:22-31,38-41,69-71,78-103,146-180` |
| Feed | `GET …/events?after=<evt id>&organization_ref=&limit≤200`: **the stored outbox payload, verbatim**, ordered by commit (`feed_seq`), cursor = last event id; cursors never expire; no deletion of `outbox_events` found in the archive (source read plus `EVENT_FEED.md`; not exercised). | `routes.ts:28-68` |
| Snapshot | `GET …/subscriptions/{org}`: `version = eventSeq`; **`change_payment` is never set**; `payment` is attached only if the latest *billing-cycle* charge equals the current recurring `amount_minor` and currency (so **never right after a seat purchase**); seat orders are excluded. | `entitlement.ts:107-108`, `events.ts:181-207,286-294` |
| Complimentary | Live grant ⇒ AEIV refuses the purchase; complimentary events carry `source:"complimentary"`, no payment, no `change_payment`. | `seats.ts:179-182`, `events.ts:136` |
| Evidence-free increase on AEIV | `plan()` still announces a quantity change that no seat purchase explains as a bare `subscription.updated` (`qtyChanged && freshSeats.length === 0`); a test pins it. | `events.ts:507-510`, `seats.test.ts:800` |
| Seat ceiling | Sold maximum **1000 total** on both plans (`MAX_SEATS`, catalogue `maxQuantity:1000`); the snapshot validator allows 1–10000. The "175 annual" figure in older notes is in neither code base (`billing/AEIV_SUBSCRIPTION_INTEGRATION.md` attributes it to an AEIV order-value cap of USD 4,200 before GST, AEIV-reported and not seen in the archived source). | `seats.ts:47`, `catalog.ts:220,243`, `events.ts:338` |
| `ADD_SEATS.md` section 8 | Describes BlissWork's Rust receiver, not the Python `auth-svc`. | doc vs tree |

### BlissWork before B1–B7 (the state the section 4 "BlissWork" columns describe)

Hand-over: `POST /auth/billing/handover {purpose:"add_seats", requested_seats}` created a `subscription_seat_requests` row (`request_id = jti`) and signed a token with `aeiv_subscription_id, current_quantity, requested_quantity, target_quantity`; URL was the **bare** `aeiv_billing_page_url?session=`; eligibility paid, not complimentary, status ACTIVE/RENEWAL_DUE, not `cancel_at_period_end`, `member_limit < AEIV_MAX_SEATS` (default 10000; API accepted up to 100000). `change_payment` required `reference`, `status=="captured"`, `amount_minor>0`, `currency`, `checkout_request_id`, **`seats_added`**, `new_quantity ≥ 2`, optional `previous_quantity`. A higher quantity with a new `payment.reference` and no period extension was accepted unless `AEIV_SEAT_INCREASE_REQUIRES_CHANGE_PAYMENT` was true (default false). Recovery machinery (unchanged since): `billing_sync` (systemd timer every 15 min + 2 min after boot, **not installed on production**): event retry → `pull_feed` (forward + replay window, events stored under their original `evt_` ids, deduplicated, applied through the same path) → `pull_snapshot` per organisation; `POST /auth/billing/refresh` pulls the snapshot only.

## 2. `additional_qty` vs `requested_seats`: resolution

**Decision: `additional_qty` is canonical, on the wire, in both the token claim and `change_payment`.**

- AEIV already used `additional_qty` in its token schema, route, page, tests and doc; it names the *delta*, unlike `requested_seats` / `requested_quantity`, which could be read as a new total.
- Neither side had a compelling reason to keep another name. BlissWork's names were used only by its own browser↔server API, DB column and tests; AEIV never received `requested_seats`; neither side was deployed with the other's names.
- AEIV must not accept both spellings (two parsers is an ambiguity/downgrade surface); BlissWork must not send the old claim names.
- BlissWork used four names for one number before the change: browser body `requested_seats`, token claim `requested_quantity` (+ `current_quantity`, `target_quantity`), event field `seats_added`, DB column/status DTO `requested_seats`/`requestedSeats`. The wire names are now `additional_qty`; the browser body field `requested_seats`, the DB column and `pendingSeatRequest.requestedSeats` **remain** BlissWork-internal (a client contract; rename together with the web client if one vocabulary is wanted; not a wire matter).
- The subscription claim follows the same rule: AEIV's `subscription_id` is canonical in the token; `aeiv_subscription_id` remains the *event/snapshot* field. `current_quantity`, `requested_quantity`, `target_quantity` were read by nobody and were dropped.
- BlissWork chose the new `purpose` value `add_seats` on purpose so that an old AEIV rejects the token rather than starting a second subscription.

## 3. Canonical contract

*Implemented in BlissWork and pinned by `services/auth-svc/tests/fixtures/aeiv_seat_contract_vectors.json` (SHA-256 `2034fa1be2f887e434d646ab27190e626eb0b8565b7b9e09dc8bd59125904e54`, re-computed 2026-12-30; an earlier version of the file, before the period fields were added, had `317a6d5a74ef03d89ab9ebca65d9b282c6c8e5b4dfe44c11b48848c7566bd1df`). AEIV has no counterpart file; the AEIV half is unconfirmed. If this section and the compact summary in `aeiv-seat-final-remediation.md` section 4 differ, this section wins.*

### 3.1 Hand-over (BlissWork server → browser → AEIV)

URL: `<AEIV_BILLING_PAGE_URL>/add-seats?session=<token>` (default page `https://aeivinternational.com/billing/blisswork`). Token: `v1.<b64url JSON>.<b64url HMAC-SHA256("aeiv-session-v1." + payload part)>`, key = first of `AEIV_API_SECRETS`, TTL 600 s. Claims are **exactly** these (no price, no total, no other quantity, no obsolete aliases):

| Claim | Type / rule |
|---|---|
| `v` | `1` |
| `kid` | 1–32 chars, key id |
| `purpose` | exactly `"add_seats"` (no second discriminator) |
| `org_id` | UUID of the BlissWork organisation; must equal the subscription's stored organisation |
| `subscription_id` | `sub_<26-char Crockford ULID>`, the subscription BlissWork stored from events as `aeiv_subscription_id` |
| `additional_qty` | integer 1..1000: seats to **add**, never the new total; AEIV also enforces stored qty + `additional_qty` ≤ 1000 |
| `org_name`, `admin_user_id`, `admin_email` | as every token |
| `jti` | hex 8–64 (BlissWork: uuid4 hex, 32); **= BlissWork's seat-request id = the checkout request id**; one purchase per `(kid,jti)`; AEIV echoes it as `change_payment.checkout_request_id` |
| `iat`, `exp` | `exp − iat ≤ 600`; `iat ≤ now + 60`; `exp > now` |
| `return_url?` | https, origin on AEIV's allow-list |
| forbidden | `order_ref`, `sku`, donation claims ⇒ malformed (AEIV); unknown informational claims are dropped, not authority |

Design fact (not changed): the token has **no `iss`/`aud`**; the audience is implied by the key id and secret (`kid` + HMAC), by `purpose`, and by the org/subscription binding.
**Seat ceilings** (AEIV catalogue `maxQuantity`): 1000 total on a monthly and on an annual subscription (`AEIV_MAX_SEATS_MONTHLY`, `AEIV_MAX_SEATS_ANNUAL`, default 1000 each, used by `canAddSeats` / `maxAdditionalSeats` / `SEAT_LIMIT_EXCEEDED` and to refuse a confirmation past the ceiling); `AEIV_MAX_SEATS` (default 10000) remains only the sanity bound for a quantity inside any snapshot. The request body's `requested_seats` is capped at 1000.

### 3.2 Confirmation (AEIV → BlissWork)

Same envelope and signing as every event (`id: evt_<ULID>`, `type`, `api_version:"1"`, `created_at`, `data`), headers `X-AEIV-Signature t=…,v1=…`, `X-AEIV-Key-Id`, `X-AEIV-Event-Id`; BlissWork answers `200` for any stored event, `401` bad signature, `503` cannot store. The `200` body is `{"received": true}`; what became of the event is in the `X-BlissWork-Event-Status` header (`aeiv-seat-final-remediation.md` section 5).

`type = "subscription.updated"`; `data` = the full snapshot **as of the purchase**: `organization_ref`, `aeiv_customer_id`, `aeiv_subscription_id`, `status:"active"`, `grants_access:true`, `plan_type`, `sku`, `quantity` = new total, `currency`, `amount_minor` = new **recurring** per-cycle amount, `period_start`/`period_end`/`next_billing_date` **unchanged**, `cancel_at_period_end:false`, `version` (strictly greater than the last), **no `payment`**, plus `change_payment` (every field required except `invoice_number`):

| `change_payment` field | Type | Meaning | Status 2026-12-22 |
|---|---|---|---|
| `reference` | string `^pay_[A-Za-z0-9]{1,60}$` (`AEIV_PAYMENT_REFERENCE_PATTERN`) | Razorpay id of the **captured** incremental payment (new, never seen before on any subscription) | existing on both sides |
| `status` | `"captured"` (only value accepted) | AEIV fetched the payment from Razorpay and verified it captured for this order's amount/currency | existing on both sides |
| `amount_minor` | int ≥ 1 | what was paid **now** for the extra seats, tax included (not the recurring amount) | existing on both sides |
| `currency` | ISO-4217 upper, = snapshot `currency` = currency already billed on this subscription | | existing on both sides |
| `additional_qty` | int ≥ 1 | seats bought; `new_quantity − previous_quantity` | ★ **AEIV adds**; BlissWork renamed from `seats_added` |
| `previous_quantity` | int ≥ 1 | seats before; must equal BlissWork's stored `member_limit` | existing on AEIV; BlissWork made it **required** |
| `new_quantity` | int | seats after; `== data.quantity` | existing on both sides |
| `checkout_request_id` | 32-hex = the token `jti` of the request that created the purchase | correlates the confirmation to BlissWork's request | ★ **AEIV adds** (needs storage, section 7.1 A2) |
| `operation_id` | `chg_<ULID>` | AEIV's seat-purchase id; applied at most once | AEIV-only today; BlissWork **stores** it |
| `checkout_reference` | `ord_<ULID>` | AEIV order for invoice/refund reference | AEIV-only today; BlissWork stores it |
| `paid_at` | ISO-8601 UTC | when **AEIV recorded** the capture (not Razorpay's capture time); audit only | AEIV-only; BlissWork stores it |
| `invoice_number` | string \| null (optional) | | existing on both sides (null = absent) |
| `period_start`, `period_end` | ISO-8601 UTC | the billing period the purchase was made in; must equal the snapshot's period and the paid period BlissWork stores (a later period is refused, so a deferred emission cannot attach the next period) | **added by the final remediation (B-4)**; ★ AEIV adds, built from the purchase's period, not the live row |

```json
"change_payment": {
  "reference": "pay_Abc123", "status": "captured",
  "amount_minor": 708, "currency": "USD",
  "checkout_request_id": "<jti, 32 hex>",
  "operation_id": "chg_<ULID>", "checkout_reference": "ord_<ULID>",
  "paid_at": "2026-12-10T09:15:00.000Z", "invoice_number": "AEIV/2026-27/00042",
  "previous_quantity": 10, "additional_qty": 3, "new_quantity": 13,
  "period_start": "2026-12-01T09:00:00.000Z", "period_end": "2026-12-31T09:00:00.000Z"
}
```

No alias is accepted for another spelling (`seats_added`, `requested_quantity`, …): a missing canonical field makes the event invalid.

Arithmetic (both sides): `new_quantity == previous_quantity + additional_qty == data.quantity`; BlissWork additionally: `previous_quantity == stored member_limit`, `additional_qty == the request's requested seats`, capacity rises. AEIV additionally: `data.amount_minor == unit_gross × new_quantity`.

Rules: reference used at most once ever; `checkout_request_id` closes its request at most once; `operation_id` unique; period, plan and `next_billing_date` identical to stored; status `active`; no `payment` object; only on `subscription.updated`. Any violation: BlissWork stores `conflict`, applies nothing, answers `200`, alerts the platform owner; AEIV never writes a violating event (it holds it and alerts). The rule-by-rule list with where each is enforced is in `aeiv-seat-purchase.md` ("What BlissWork checks").

### 3.3 Recovery (canonical)

A pull snapshot is **state, not evidence**: it may confirm a quantity AEIV already shows, but BlissWork raises capacity only from a signed or feed-delivered event that carries `change_payment`. The event feed delivers the verbatim stored payload under the original `evt_` id; feed and webhook converge through the shared inbox (unique event id). A snapshot showing a higher quantity while a request is pending is recorded as *pending*, never applied, never a conflict. After the next renewal the snapshot's own `payment` evidences the new quantity through the ordinary renewal rule.

## 4. Field-by-field compatibility (BlissWork columns describe BlissWork before B1–B7)

### 4.1 Hand-over token

| # | Item | BlissWork (before) | AEIV | Result | Action (status) |
|---|---|---|---|---|---|
| 1 | Token format, signing domain, HMAC | `v1.<payload>.<sig>`, `"aeiv-session-v1."` | same | **MATCH** | — |
| 2 | `purpose` value | `"add_seats"` | `"add_seats"` (enum literal) | **MATCH** | — |
| 3 | Subscription claim | `aeiv_subscription_id` | `subscription_id` **required** | **MISMATCH** (blocking) | BW rename: **done** |
| 4 | Seats-to-add claim | `requested_quantity` | `additional_qty` **required** int 1..1000 | **MISMATCH** (blocking) | BW rename, cap 1000: **done** |
| 5 | Extra informational claims | `current_quantity`, `target_quantity` | not read (stripped) | **MISMATCH** (harmless) | BW remove: **done** |
| 6 | Org binding claim | `org_id` UUID | `org_id` UUID, must equal subscription's stored org (`404` otherwise) | **MATCH** | — |
| 7 | `jti` | uuid4 hex (32) | hex 8–64 | **MATCH** | — |
| 8 | Expiry | `exp = iat + 600` | `exp − iat ≤ 600`, `iat ≤ now+60` | **MATCH** | — |
| 9 | Replay | `billing_handover_tokens` row per jti | `(kid,jti)` spent when Pay is pressed; reload = same purchase; else `409 token_replayed` | **MATCH (compatible)** | — |
| 10 | Checkout URL | bare `aeiv_billing_page_url?session=` | `/billing/blisswork/add-seats` | **MISMATCH** (bare-page behaviour with an `add_seats` token **UNVERIFIED**: file not in archive) | BW builds `/add-seats`: **done** |
| 11 | Seat ceiling | `AEIV_MAX_SEATS` default 10000; API up to 100000 | stored qty + add ≤ **1000**; `additional_qty` ≤ 1000 | **MISMATCH** | BW ceiling 1000 per plan: **done** |
| 12 | `return_url` | `…/app/settings/billing?billing=return` | `safeReturnUrl` allow-list | **MATCH** | — |

### 4.2 Confirmation event / `change_payment`

| # | Field / rule | BlissWork required (before) | AEIV emits (archive) | Result | Action (status) |
|---|---|---|---|---|---|
| 13 | Envelope, signature headers, id shape | `evt_`, `t=,v1=` ±300 s | same | **MATCH** | — |
| 14 | Event type | `subscription.updated` only | same | **MATCH** | — |
| 15 | `data.payment` | must be absent | absent (enforced) | **MATCH** | — |
| 16 | `data.quantity` | = `new_quantity` | = `new_quantity` | **MATCH** | — |
| 17 | `data.amount_minor` | not used for seat evidence | recurring amount | **MATCH** | optional: store |
| 18 | `reference` | `^pay_[A-Za-z0-9]{1,60}$` | `^pay_[A-Za-z0-9]+$` | **MATCH** (BW's 60 is stricter) | — |
| 19 | `status` | `"captured"` | `"captured"` constant | **MATCH** | — |
| 20 | `amount_minor` | int > 0 | int ≥ 1 | **MATCH** | — |
| 21 | `currency` | 3 letters, = snapshot, = ledger | = snapshot | **MATCH** | — |
| 22 | `previous_quantity` | optional; equals stored limit when present | always present | **MATCH** (AEIV stricter) | BW make required: **done** |
| 23 | `new_quantity` | int ≥ 2, = snapshot quantity | int ≥ 1, > previous, = snapshot | **MATCH** | — |
| 24 | seats-added field | **`seats_added`** required | **absent** | **MISMATCH** (blocking) | AEIV add `additional_qty` (**open**); BW rename (**done**) |
| 25 | Correlation | **`checkout_request_id`** (32 hex = jti) required | **absent**; has `operation_id`, `checkout_reference` | **MISMATCH** (blocking) | AEIV add (**open**); BW store `operation_id`/`checkout_reference`/`paid_at` (**done**) |
| 26 | `invoice_number` | optional string | string \| null | **MATCH** | — |
| 27 | `paid_at`, `operation_id`, `checkout_reference` | ignored | emitted | **AEIV-ONLY** | BW store for audit: **done** |
| 28 | Reference uniqueness | rejected if in `subscription_payments` (any subscription) or `last_payment_reference` | one Razorpay payment ↔ one order ↔ one seat change | **MATCH (compatible)** | — |
| 29 | Plan / `sku` | unchanged | unchanged | **MATCH** | — |
| 30 | `period_start` | must equal stored | `currentStart` never touched | **MATCH** | — |
| 31 | `period_end` | derived expiry kept | `currentEnd` never touched; apply blocks if it moved | **MATCH** | — |
| 32 | `next_billing_date` | must equal stored (when non-null) | `nextChargeAt` untouched | **MATCH** | — |
| 33 | `version` ordering | `version <= last_event_version` ⇒ `stale` | per-subscription `eventSeq`, strictly increasing | **MATCH** | — |
| 34 | Event idempotency | event id PK; duplicate = no-op | one event row per applied change, same id on retry | **MATCH** | — |
| 35 | Business idempotency | reference + request closed once | `operation_id`, `seat_changes_order_id_unique`, `emittedState.seatChanges` | **MATCH (compatible)** | — |
| 36 | Failure replies | `200` for conflict/stale/orphan; `401` bad signature | `2xx` delivered; `400/401/410/413/422` dead; others retried | **MATCH** at HTTP level; **GAP** in meaning: AEIV ignores the status header (handoff B) | AEIV (**open**) |
| 37 | Invariant `new = previous + additional_qty` | enforced | checks only `new > previous` and `new == snapshot qty` | **GAP** (AEIV) | AEIV (**open**) |
| 38 | Periods | on the snapshot; later added to `change_payment` | built from the live row at emission, so a deferred emission after a renewal can carry the next period | BW refuses that as a conflict | AEIV A4 (**open**) |

### 4.3 Subscription states

| # | State | BlissWork | AEIV | Result |
|---|---|---|---|---|
| 39 | Complimentary | no handover (`409 COMPLIMENTARY_ACTIVE`); any AEIV event over a live grant ⇒ `conflict` | `409 complimentary_plan_active`; events carry `source:"complimentary"`, no `change_payment` | **MATCH**; no conversion, no fabricated payment on either side |
| 40 | Trial (no AEIV subscription) | not offered (`e.paid` false); a stray event ⇒ `change_payment on a subscription that has no verified payment` conflict | `404 subscription_not_found` | **MATCH** |
| 41 | Lapsed / `past_due` / `halted` | not offered (status must be ACTIVE/RENEWAL_DUE); a confirmation for a payment already taken still applies capacity (no access restored) | `409 subscription_not_active` | **MATCH**. BlissWork `RENEWAL_DUE` is offered but AEIV refuses inside 24 h of renewal with `renewal_imminent`: UX gap, not a safety gap (**still open**, B10; verified in `_can_add_seats` 2026-12-30) |
| 42 | Cancelling (`cancel_at_period_end`) | not offered; a confirmation with the flag set is now refused (B6) | `409 cancellation_pending`; apply blocks if flag appears after payment | **MATCH** |
| 43 | Ordinary `subscription.updated` | unchanged (cancel toggle, decreases, renewal with `payment`) | no `change_payment` on them | **MATCH** |
| 44 | Evidence-free quantity **increase** | legacy path **removed** (section 8) | still emitted by `plan()` (`qtyChanged && freshSeats.length===0`) | AEIV's emission is harmless (BlissWork refuses an increase with no evidence); AEIV A5 (**open**) |

## 5. Corrections to AEIV's own report

See section 0 (inspected table): A2, A3, A5, A6 confirmed; its BlissWork column describes the wrong (Rust) implementation and must not be reused; BlissWork's `requested_seats` is the browser body field, not the token claim.

## 6. Recovery behaviour

**Does AEIV preserve `change_payment` evidence?**

| Channel | Preserves it? | Evidence (archive) |
|---|---|---|
| Webhook | **Yes**, stored payload sent verbatim | `dispatch.ts:51` (`JSON.stringify(row.payload)`) |
| Event feed | **Yes**, verbatim, original `evt_` id, commit-ordered, filterable by organisation | `routes.ts:50-67` |
| Pull snapshot | **No, by construction**; `payment` is omitted whenever the latest billing-cycle charge no longer equals the recurring amount (always right after a seat purchase); `version` equals the seat event's version | `events.ts:181-207,286-294`, `entitlement.ts:107-108` |
| Retention of old feed events | **UNVERIFIED**: no pruning job in the archive, but the archive is not the whole repository | — |

**Can BlissWork recover a missed webhook without losing evidence or applying an unverified increase?** (source-verified; behaviour exercised only against BlissWork's simulator)

| Scenario | BlissWork result |
|---|---|
| Webhook missed; billing-sync runs | `pull_feed` stores and applies the seat event under its original id: capacity raised once, ledger row written, request closed, evidence retained. The feed pass runs before the per-org snapshot pass. |
| Webhook missed; admin presses refresh first (snapshot only) | snapshot shows more seats, no evidence, request pending ⇒ `processed`/"seat purchase pending", **nothing applied, `last_event_version` unchanged** (so the real event with the same version is not stale); `/refresh` returns `{applied:false, result:"seat_purchase_pending"}` |
| Snapshot shows more seats, no pending request | `conflict` ("seats raised … without new payment evidence"), nothing applied |
| Duplicate / replayed event, same payment in a new event id | duplicate id no-op; reused reference ⇒ `conflict` (an exact replay of an applied operation is `duplicate`, remediation section 5); closed request ⇒ `conflict` |
| Feed read before webhook and vice versa | deduplicated by event id |
| Real AEIV event of the archived shape | **`conflict`** (`checkout_request_id` / `additional_qty` / periods missing); recoverable since the final remediation |

**Residual recovery risks (source-reasoned, not exercised):**

1. *(resolved 2026-12-22)* A terminal conflict could not be repaired by redelivery. Now a refused seat purchase can be re-evaluated by operator `reprocess` or by AEIV re-delivering the same event id (`aeiv-seat-final-remediation.md` section 6). Limits remain.
2. **Renewal overtakes recovery.** If a renewal event (higher quantity + a new `payment`) is applied before the seat event, BlissWork raises seats through the renewal rule and the later seat event is `stale`/"does not raise capacity": seats are right, but the seat payment never reaches the ledger and the request stays `pending`. The feed-before-snapshot order in `billing_sync` makes this unlikely, not impossible. A stale event carrying a never-applied seat purchase is now reported `conflict` (alerted), not `duplicate`.
3. **Deferred emission uses the current row** (AEIV): if emission is held (`eventProblems` hold, `seatHeldBack`) across a renewal, the event carries the new period and BlissWork refuses it. Not a safety hole; a delivery hole. Mitigated on BlissWork's side by the required `period_*` fields.
4. **`/refresh` never reads the feed.** After a missed webhook the buyer sees "pending" until the next 15-minute `billing_sync`. The timer is **not installed** on this host (2026-12-30: only `blisswork-vm-memory.timer` among the `blisswork-*` units in `/etc/systemd/system`); without it nothing recovers (**open**, B8).

## 7. Required changes

### 7.1 AEIV (**Unverified**: AEIV is a separate repository; spec in `aeiv-seat-aeiv-handoff.md`)

| # | Change | Why |
|---|---|---|
| A1 | Emit `change_payment.additional_qty` (= `new − previous`), add validator and test. | Closes mismatch 24; lets BlissWork cross-check the quantity it asked for. |
| A2 | Emit `change_payment.checkout_request_id` = the `jti` of the token that **created** the seat change. Needs the jti stored on `seat_changes` (new column + migration `0014`) because `handover_token_uses` keeps only `(kid,jti)→seat_change.id` and several jtis can point at one purchase (a reload or a reused open checkout). Validator: 32-hex when BlissWork, absent otherwise. | Closes mismatch 25. Alternative if AEIV declines: BlissWork correlates by (subscription, `additional_qty`, newest `pending`): weaker, not recommended. |
| A3 | Keep `subscription_id` / `additional_qty` token names; no alias for `requested_*`. | Single parser. |
| A4 | Build the event snapshot and `change_payment.period_start/period_end` from the purchase's period/next-billing basis (store them on `seat_changes` at apply), not the live row. | Risk 3. |
| A5 | Restrict the evidence-free quantity announcement (`events.ts:507-510`) to **decreases**; update `seats.test.ts:800`. | Removes AEIV's legacy increase path (#44). |
| A6 | Document `paid_at` as AEIV's recording time; fix `ADD_SEATS.md` section 8 to describe the Python receiver, not the Rust one; list the BlissWork trial row and the complimentary exemption. | Doc accuracy. |
| A7 | Decide and document outbox/feed retention (must outlive BlissWork's replay window `AEIV_FEED_LOOKBACK_MINUTES`, default 120, and any outage). | Recovery depends on it. |
| A8 | Apply AEIV migrations `0013` + `0014` only after a Razorpay **test-mode** run (section 9). | Nothing applied anywhere. |
| A9 | Read `X-BlissWork-Event-Status` (a 2xx with `conflict`/`orphaned`/`failed`/`received` or a missing/unknown value is not "delivered"). | Handoff B. |

### 7.2 BlissWork

| # | Change | Status (2026-12-30, from `aeiv-seat-final-remediation.md` and tree) |
|---|---|---|
| B1 | Token: `aeiv_subscription_id` → `subscription_id`; `requested_quantity` → `additional_qty`; drop `current_quantity`/`target_quantity`. | **Implemented / verified** (golden vector; real AEIV verifier, 15 variants) |
| B2 | URL `<aeiv>/billing/blisswork/add-seats?session=` for `add_seats`. | **Implemented / verified** (`routes/billing.py`) |
| B3 | `change_payment`: `seats_added` → `additional_qty`; `previous_quantity` **required**; store `operation_id`, `checkout_reference`, `paid_at` (columns of `subscription_seat_requests`). | **Implemented / verified** |
| B4 | On applying a seat confirmation, resolve any **other** pending request for the same subscription (`superseded`). | **Implemented / verified** |
| B5 | Seat ceiling 1000 per plan: `AEIV_MAX_SEATS_MONTHLY/ANNUAL`, `maxAdditionalSeats`, request body cap 1000. | **Implemented / verified** |
| B6 | Reject a seat confirmation whose snapshot has `cancel_at_period_end:true`. | **Implemented / verified** |
| B7 | Remove the legacy payment-reference-only increase. | **Implemented / verified** (setting `AEIV_SEAT_INCREASE_REQUIRES_CHANGE_PAYMENT` no longer exists) |
| B8 | `/refresh` also runs one bounded `pull_feed` when a request is pending; install and monitor the `billing-sync` timer. | **Not implemented** (`/refresh` pulls the snapshot only; timer not installed here) |
| B9 | A stale seat event whose reference is not in the ledger: record the ledger row and close the request without changing capacity. | **Not implemented as specified**: remediation B-5 instead reports it `conflict` (alerted, recoverable by `reprocess`, except stale-version limits). **Unverified** whether the ledger row is ever written in the renewal-overtakes case. |
| B10 | Show `RENEWAL_DUE` buyers AEIV's `renewal_imminent` outcome, or hide the action within 24 h. | **Open** (UX gap) |

## 8. Backward compatibility and the removed legacy path

- **Ordinary events** carry no `change_payment` and are processed exactly as before on both sides; both regression suites pin this (BlissWork: renewal-with-more-seats and cancel toggles; AEIV: `seats.test.ts:790-807`).
- **BlissWork legacy path** (a quantity increase with a *new* `payment.reference` and no period extension) existed only because pre-existing tests and the older AEIV simulator relied on it. **Resolved 2026-12-22:** removed outright rather than flipped by flag; a quantity increase needs EITHER a correlated `change_payment` OR a renewal (paid period extended **and** a new `payment` for the new amount, which is how AEIV bills a scheduled quantity at its next renewal). The tests that pinned the old behaviour were `test_security_seats_rise_only_with_a_new_payment_never_from_a_plain_snapshot`, `test_aeiv_billing::test_missed_webhooks_are_recovered…`, `test_aeiv_feed_recovery`, `test_aeiv_interop` IOP-04c/IOP-10, `test_aeiv_deletion` and the simulator `tests/aeiv_sim.py` (whose active snapshots auto-attach a fresh `payment` to every version); whether each was individually updated is **Unverified** (the full suite passes, remediation section 10).
- **AEIV legacy path** = `events.ts:507-510` (A5).

## 9. Cross-system interoperability tests required

**Shared artefacts (both repos):** 1) golden `add_seats` token + signature; 2) golden `subscription.updated`+`change_payment` envelope + signature; 3) ≥ 15 negative variants (bad reference, status not captured, currency mismatch, quantity arithmetic wrong, `additional_qty` missing, `previous_quantity` ≠ stored, `checkout_request_id` unknown/other org/other subscription/already closed, `payment` present, wrong event type, period/plan/next-billing moved, reused reference). Each repo's validator must accept the valid vector and reject each negative one for the same reason.

| # | Test | Expected | Status 2026-12-22 |
|---|---|---|---|
| T1 | BlissWork's real minted token → AEIV's real verifier (`verifySessionToken` + `enforceStrictBlissworkAddSeatsSession`) | accepted; claims `subscription_id`, `additional_qty`, `org_id`, `jti` as sent | **Done** (archived verifier, 15 variants, remediation section 9) |
| T2 | Checkout / manage / donation token → add-seats route; `add_seats` token → checkout route and bare page | refused (AEIV); resolves the UNVERIFIED bare-page behaviour | Not run |
| T3 | AEIV's real emitted envelope (from `applySeatChange` against a test DB) → BlissWork `store_event`+`_apply` | capacity +`additional_qty` exactly once; ledger row; request closed | **Not possible** (implemented AEIV emitter not available) |
| T4 | Same event id twice; same payment in a new event id; same `checkout_request_id` twice; out-of-order version | no-op / `conflict` / `conflict` / `stale` | BlissWork side tested vs simulator |
| T5 | Webhook dropped → BlissWork `pull_feed` | applied once with evidence; `pull_snapshot` first → "pending", then feed applies | BlissWork side tested vs simulator |
| T6 | Snapshot with higher quantity, no pending request | `conflict`, nothing applied | BlissWork side tested |
| T7 | Payment captured, Razorpay update fails (AEIV `paid` retry) | no event until applied; buyer not charged twice; BlissWork shows pending | Not run |
| T8 | Renewal after the purchase at the new quantity, with and without a recovered seat event | quantity correct either way; evidence recorded | Not run |
| T9 | Complimentary / trial / past_due / cancelling / `<24h` | both sides refuse; no payment fabricated; no grant converted | BlissWork side tested |
| T10 | BlissWork 503→200 and 401 (park dead → requeue) | one apply; dead event recoverable | BlissWork receiver side only (bad signature stores nothing; refused events recoverable); AEIV retry/park not run |
| T11 | Clock skew ±300 s on signature; token at `exp` boundary; 600 s TTL vs slow checkout | per contract | Not run (request validity is **not time-bounded** on BlissWork's side: a pending request of any age can be settled, verified in `_seat_purchase_problem` 2026-12-30; the UI shows "pending" for 24 h only) |
| T12 | Staging end-to-end: BlissWork build + AEIV build + Razorpay test mode: handover → pay → event → seats → renewal | seats immediate; renewal date unchanged; renewal charged at new quantity | **Not run** |
| T13 | Legacy removal: bare payment-reference seat increase; renewal with more seats | first refused; second applied | BlissWork side tested |
| T14 | Contract regression: a CI check in each repo that the golden vectors still validate | fails the build on drift | BlissWork only; AEIV has no copy of the file |

## 10. Outstanding Razorpay live-validation requirements

Every Razorpay interaction in AEIV's tests is mocked, and AEIV's own doc records that the live key returned 401 and no test key existed (`ADD_SEATS.md` section 9). BlissWork never talks to Razorpay. Required before enabling:

1. A **test-mode** key set for AEIV; then one live-mode purchase.
2. `PATCH /subscriptions/{id} {quantity, schedule_change_at:"cycle_end"}` accepted for a card subscription in `active` (response `has_scheduled_changes:true`).
3. Shape of the scheduled-change fetch; AEIV assumes a `400` from `retrieve_scheduled_changes` means "none": confirm.
4. The renewal **after** a scheduled change charges the new quantity at the stored per-seat amount on the original `charge_at`, with no extra charge or credit at scheduling time; and the mismatch alert when Razorpay renews at the old quantity.
5. A repeated scheduling call is idempotent and never stacks; behaviour when one is already scheduled (AEIV refuses in pre-flight).
6. UPI / eMandate / NACH and `authenticated` subscriptions are rejected as documented; `payment_method`/`method` present on subscription and payment entities (AEIV's pre-flight depends on it).
7. Minimum order amount per currency (`MIN_CHARGE_MINOR = 100` is an assumption); order currency echo; `payment.captured` / `order.paid` webhooks for seat orders; **authorised-only vs captured** (auto-capture setting, delayed capture, `payment.captured` before AEIV emits).
8. The `pay_` id in `change_payment.reference` is the **captured payment** id, not an order/invoice/subscription id (AEIV filters by pattern only).
9. `amount_minor` equals Razorpay's captured amount in the settlement currency (USD vs INR, GST/tax); `paid_at` (AEIV recording time) versus Razorpay `captured_at` is tolerated.
10. Refund / chargeback after seats were granted: AEIV emits `subscription.refunded` and removes nothing; BlissWork records only. An owner policy is needed (current owner policy: a refund of a seat payment removes no seats).
11. Duplicate Razorpay webhook delivery; a failed/abandoned/late-captured payment on a retired checkout (AEIV honours it; BlissWork's B4 supersession covers it); partial payment or payment-link retry producing a second `pay_` for one request (BlissWork would refuse the second as already-settled); `current_end` stability across the scheduling call; proration/period semantics on live subscriptions.
12. Key rotation (`AEIV_EVENT_SECRETS` multi-key) during a purchase; **BlissWork production prerequisites** (secrets, `billing-sync` timer, receiver deployed at the newer revision), see `aeiv-seat-purchase.md` "Production prerequisites".
13. Owner decisions recorded in AEIV's doc and still open: no volume re-tiering past 10 seats; time-proportional proration; the minimum charge; one scheduled change per period.

## 11. Source-verified facts vs assumptions vs recommendations

- **Source-verified (read in code on both sides):** everything in section 1, the MATCH/MISMATCH results in section 4, the recovery table in section 6 (as code behaviour), and the manifest-hash result.
- **Verified only against simulators/mocks (not real systems):** all runtime behaviour on both sides; BlissWork's recovery tests use `AeivSim` (`tests/aeiv_sim.py`), AEIV's use mocked Razorpay and a simulated receiver.
- **Assumptions:** the bare AEIV page rejects an `add_seats` token; AEIV's feed retains events long enough; the archive reflects the working tree AEIV intends to ship.
- **Recommendations:** the ★ items in section 3, section 7, the legacy-path removal in section 8, T1–T14.

## Former documents

Merged here (2026-12-30): `aeiv-seat-contract-reconciliation.md` (the earlier reconciliation, written before AEIV's source was available; superseded by this document; unique content kept: the naming-table, the open Razorpay items, the not-time-bounded request note). Recover from git: `git show 275ae9a5:Bliss-Work/docs/aeiv-seat-contract-reconciliation.md` (path relative to the outer repository root; tracked file). Also see `aeiv-seat-final-remediation.md` (former `aeiv-seat-final-verification.md`).

**Last verified:** 2026-12-30 against the working tree: `routes/billing.py`, `config.py`, `events.py` (`_seat_purchase_problem`, `ack_status`), migration `0046`, the fixture SHA-256, `.env.prod.example`, absence of `change_payment` in `rust-services/`. AEIV-side statements are from the 2026-12-22 pre-implementation archive and were not re-verified.
