# AEIV additional-seat purchase

Status: BlissWork's half of the **canonical contract** in `docs/aeiv-seat-contract-reconciliation-final.md` (section 3) is
implemented and tested against the in-repo simulator and AEIV's archived source. **Not run against a real AEIV or Razorpay.**
AEIV's own half (the added `change_payment` fields, the stored `checkout_request_id`, the purchase-basis snapshot, its
acknowledgement handling) lives in the AEIV repository and is **not** implemented here (the full remediation record, the
acknowledgement contract, recovery and the feature flag are in `docs/aeiv-seat-final-remediation.md`); until it ships, a real AEIV
confirmation is refused by BlissWork as a `conflict` (fail closed). A mismatch never grants seats.

## Ownership (unchanged)

| AEIV | BlissWork |
|---|---|
| hosted checkout, price, incremental payment, Razorpay verification, subscription quantity update, signed confirmation | subscription record, `member_limit`, invitations, entitlement, expiry/renewal |

BlissWork never sends or computes a price. It never handles a card.

## End-to-end flow

1. Admin presses **Add seats** (visible only when `GET /auth/billing/status` says `canAddSeats`), enters how many seats
   to **add**, and confirms.
2. `POST /auth/billing/handover` `{purpose:"add_seats", requested_seats:N}`. The server (admin re-verified in the DB;
   complimentary / trial / lapsed / cancelling subscriptions refused) records a **seat request** whose id is the token's
   `jti`, bound to the organisation and to its current `aeiv_subscription_id`, and returns AEIV's URL.
3. Browser goes to AEIV's hosted checkout. AEIV prices and collects the incremental payment on Razorpay.
4. AEIV sends a signed `subscription.updated` webhook carrying `change_payment` (below).
5. BlissWork verifies signature + event identity, validates everything in the table below, and **only then** raises
   `member_limit`, in one transaction with the ledger row and the closing of the seat request.
6. Admin returns (`?billing=return`). The return changes nothing: the page polls status, and after ~30 s asks the server to
   pull AEIV's snapshot. A pulled snapshot showing the new quantity without evidence is recorded as **pending**
   (`result: "seat_purchase_pending"`), not applied. The UI shows "Seat purchase pending" until step 5 happens.
7. A delayed or failed webhook is recovered by the existing paths: AEIV retries; the worker retries `failed` events with
   back-off; billing-sync reads the event feed (forward walk + replay window). All go through the same idempotent apply.

## Hand-over token (BlissWork → AEIV), `purpose: "add_seats"`

URL: `<AEIV_BILLING_PAGE_URL>/add-seats?session=<token>` (i.e. `https://aeivinternational.com/billing/blisswork/add-seats`).
Same HMAC token as `checkout`/`manage` (`v1.<payload>.<sig>`, 600 s, first API key signs). Claims:

| claim | meaning |
|---|---|
| `purpose` | `"add_seats"` |
| `subscription_id` | the organisation's running subscription (`sub_<ULID>`, BlissWork's stored `aeiv_subscription_id`) the seats are added to |
| `additional_qty` | integer 1..1000: seats to **add**, never the new total |
| `jti` | **the checkout request id** (32 hex): AEIV echoes it as `change_payment.checkout_request_id` |
| `org_id`, `org_name`, `admin_user_id`, `admin_email`, `iat`, `exp`, `return_url`, `kid`, `v` | as every token |

No price, no total, no other quantity claims. The previous draft's `aeiv_subscription_id`, `current_quantity`,
`requested_quantity`, `target_quantity` are gone (AEIV's verifier refuses a token without `subscription_id`/`additional_qty`).
BlissWork's own browser API still calls the number `requested_seats` (`POST /auth/billing/handover {purpose:"add_seats",
requested_seats:N}`); that name never leaves BlissWork.

**Seat ceilings** (AEIV's catalogue `maxQuantity`): 1000 total on a monthly and on an annual subscription
(`AEIV_MAX_SEATS_MONTHLY`, `AEIV_MAX_SEATS_ANNUAL`, default 1000 each). `canAddSeats` / `maxAdditionalSeats` /
`SEAT_LIMIT_EXCEEDED` use the subscription's own plan; a confirmation that would take it past the ceiling is refused.
`AEIV_MAX_SEATS` (10000) remains only the sanity bound for a quantity inside any snapshot.

## Confirmation event (AEIV → BlissWork)

`subscription.updated`, whole snapshot as today, same `aeiv_subscription_id`, higher `version`, `status: active`,
`grants_access: true`, **same `period_start`/`period_end`/`next_billing_date`/`plan_type`**, `cancel_at_period_end: false`,
`quantity` = new total, **no `payment` object**, plus (every field required except `invoice_number`):

```json
"change_payment": {
  "reference": "pay_Abc123",                          // NEW Razorpay payment id, matches AEIV_PAYMENT_REFERENCE_PATTERN
  "status": "captured",                               // only value accepted
  "amount_minor": 708,                                // > 0: what was charged NOW for the extra seats (not the recurring amount)
  "currency": "USD",                                  // = snapshot currency = currency already billed on this subscription
  "checkout_request_id": "<jti>",                     // 32 hex: the jti of the request that created the purchase
  "operation_id": "chg_<ULID>",                       // AEIV's seat purchase; applied at most once
  "checkout_reference": "ord_<ULID>",                 // AEIV's order for the payment (invoice / refunds refer to it)
  "paid_at": "2026-12-10T09:15:00.000Z",              // when AEIV recorded the capture (audit only)
  "invoice_number": "AEIV/2026-27/00042",             // optional, string or null
  "previous_quantity": 10,                            // must equal BlissWork's stored seat count
  "additional_qty": 3,                                // seats bought
  "new_quantity": 13,                                 // = snapshot.quantity = previous_quantity + additional_qty
  "period_start": "2026-12-01T09:00:00.000Z",         // the period the purchase was made in: = snapshot period_start = the stored period
  "period_end": "2026-12-31T09:00:00.000Z"            // (a later period is refused: a deferred emission cannot attach the next period)
}
```

The shared golden vectors are `services/auth-svc/tests/fixtures/aeiv_seat_contract_vectors.json`. No alias is accepted for
another spelling (`seats_added`, `requested_quantity`...): a missing canonical field makes the event invalid.

## What BlissWork checks (any failure → event stored as `conflict`, HTTP 200 to AEIV, nothing applied, platform alert)

| rule | where |
|---|---|
| signature, key id, ±300 s, event id uniqueness (duplicate = no-op) | webhook receiver (unchanged) |
| `change_payment` only on `subscription.updated`; never together with `payment`; subscription not set to end | `snapshot_rules.check` |
| reference is a Razorpay id; `status == captured`; amount > 0; currency = snapshot currency | `snapshot_rules` |
| `operation_id`, `checkout_reference` well-formed AEIV ids; `paid_at` ISO UTC | `snapshot_rules` |
| `previous_quantity + additional_qty == new_quantity == snapshot.quantity` (all three required) | `snapshot_rules` |
| subscription already payment-verified, same id, status active & access-granting | `snapshot_rules` |
| paid period, plan and renewal date **unchanged** | `snapshot_rules` |
| organisation resolves; no live complimentary grant (never converted) | `events._apply` (unchanged) |
| stored seats == `previous_quantity`; stored + `additional_qty` == `new_quantity`; capacity rises; total within the plan ceiling | `events._seat_purchase_problem` |
| payment reference never seen before (any subscription; ledger or `last_payment_reference`); `operation_id` never applied before | same |
| `checkout_request_id` names a request BlissWork issued, for this organisation and this subscription, still pending, for exactly `additional_qty` (row locked `FOR UPDATE`) | same |
| currency equals the currency already billed on this subscription | same |
| version ordering / stale / other-organisation / deleted-subscription guards | `events._apply` (unchanged) |

Atomicity: the `member_limit` update, the `subscription_payments` row (unique per subscription+reference), the seat
request's `pending → applied` (storing AEIV's `operation_id`, `checkout_reference`, `paid_at`) and the supersession of any
other still-pending request for the subscription happen in one transaction under the organisation's subscription row lock.
Unique indexes on `subscription_seat_requests.payment_reference` and `.operation_id` are a second barrier. Failure rolls
everything back; the event is `failed` and retried.

## Behaviour changes to existing rules

* **The payment-reference-only seat increase is removed.** A quantity increase now needs EITHER a correlated
  `change_payment` OR a renewal (paid period extended **and** a new `payment` for the new amount, the way AEIV bills a
  scheduled quantity at its next renewal). A higher quantity with only a new `payment.reference`, no period extension and
  no `change_payment` is a `conflict` on a webhook and on a pulled snapshot alike, whether or not a seat request exists. The
  setting `AEIV_SEAT_INCREASE_REQUIRES_CHANGE_PAYMENT` no longer exists.
* A pulled snapshot (refresh / billing-sync) **never grants seats on its own**: AEIV's snapshot does not carry
  `change_payment`. With a seat request pending it is recorded `processed` ("seat purchase pending", the event version is
  not consumed); the confirming event, read from AEIV's **event feed**, supplies the evidence under its original id.
* The webhook reply is still `200 {"received": true}` (a 4xx would park the event dead) but carries `X-BlissWork-Event-Status`, always
  one of `applied` | `duplicate` | `received` | `conflict` | `orphaned` | `failed`, plus `X-BlissWork-Event-Outcome` (a reason code). For
  an event with `change_payment`, `applied` means the seats were granted by that very delivery. AEIV must read it and must never
  treat a missing, empty or unknown value as delivered (AEIV-side change; vocabulary and sender behaviour: final remediation doc, section 5).
* A refused (`conflict` / `orphaned` / `failed`) event is **not** final: it can be re-evaluated against its original stored payload,
  by an operator (`python -m app.jobs.billing_event_recovery`) or by AEIV re-delivering the same event id (section 6 of that doc).
* New seat purchases are behind the server-side flag `AEIV_ADD_SEATS_ENABLED` (default **false**); already-paid purchases are still reconciled.
* Quantity decreases, cancel toggles, renewals and other non-financial updates are unchanged; complimentary grants are never
  changed or converted.

## Data

Migration `0047_billing_event_attempts.sql` (additive; rollback in `rollback/`; not applied to production): the audit history of
re-processing attempts. Migration `0046_subscription_seat_requests.sql` (rollback in `rollback/`; **not applied to production**; it was amended in
place because it had never been applied outside disposable test databases): `billing_handover_tokens.purpose` also allows
`add_seats`; new org-isolated table `subscription_seat_requests` (status `pending|applied|superseded`, AEIV's `operation_id`,
`checkout_reference`, `paid_at`). Retained when an organisation is purged, like the other billing tables.

## Not covered / owner decisions

* **AEIV's half** (see `docs/aeiv-seat-contract-reconciliation-final.md` section 7.1): emit `additional_qty` and
  `checkout_request_id`, persist the jti on the seat change, build the event from the purchase's period, restrict bare quantity
  announcements to decreases, add `period_start`/`period_end` to `change_payment`, and act on `X-BlissWork-Event-Status`. Until then a
  real AEIV event is a BlissWork `conflict`.
* A request is correlated by the jti of the request that **created** the AEIV purchase. If the admin presses Add seats twice
  AEIV reuses the open checkout, so only one jti comes back; the other request is marked `superseded` when it settles.
* No notification (email / in-app) is sent when seats are added; the page shows the new count and clears "pending".
* Seat **decreases**, plan changes and proration are out of scope. A refund of a seat payment removes no seats (owner policy).
* The Rust auth-svc is not active and was not changed; it would need the same rules before it could be switched on.
* `docs/aeiv-seat-upgrade-audit.md` (an earlier read-only audit) predates this design; its §6 sketch is superseded.
