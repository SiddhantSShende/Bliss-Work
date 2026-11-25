# BlissWork donations (AEIV side): the contract

BlissWork never touches Razorpay or money for donations either. BlissWork creates a donation record and **signs its amount into a hand-over
token**; AEIV hosts the checkout, takes the payment and tells BlissWork what happened with **signed events**. This is "Design 1".

This document describes the code as it is ([`lib/integrations/blisswork/donations/`](../../lib/integrations/blisswork/donations/)). Every
example value is pinned by a test: [`test-vectors.json`](test-vectors.json) (`donation_session_token`, `donation_event_delivery`,
`api_request_get_donation`), checked by `lib/integrations/vectors.test.ts`. Subscriptions are a separate contract: [`README.md`](README.md).
Signing, keys, key rotation, event delivery and the pull-API signature are **the same as for subscriptions**; only what differs is below.

Everything is switched on by `BLISSWORK_INTEGRATION_ENABLED=true`. While it is not `true`, the donation page, the order route and the pull
API all answer `404` and nothing is written. No new environment variable is needed.

## How a donation flows

```
BlissWork (server)                      Browser                          AEIV
 user chooses an amount
 create donation row (id = UUID)
 mint donation token (10 min) ─────────► redirect ───────────────►  /billing/blisswork/donate?session=…
                                                                       verify token; show "$25.00 USD, given for Acme"
                                                         POST /billing/api/payments/razorpay/donation {session}
                                                                       verify token again; one order for the signed amount
                                                         ◄── Razorpay window (card / PayPal) ──►  Razorpay
                                                                       Razorpay confirms the charge (webhook / verify / reconcile)
                                                                       order paid → donation.paid written in the same transaction
 ◄──────────── signed POST  donation.paid  (retried until a 2xx) ────────────────────────────────────────────────
 verify signature, store, apply the snapshot
                                          ◄── "Return to BlissWork" link (informational: it settles nothing)
```

The browser redirect and the browser's "payment succeeded" callback **never** make a donation paid. Only Razorpay's own confirmation does
(AEIV fetches the payment and checks amount, currency and order), and BlissWork acts only on signed events or the signed pull API.

## 1. The donation token (BlissWork → browser → AEIV)

Same format, key set and signing as every hand-over token: `v1.<base64url(JSON claims)>.<base64url(HMAC-SHA256(secret, "aeiv-session-v1." + <payload part exactly as sent>))>`,
signed with a key in `BLISSWORK_TO_AEIV_SECRETS`. Open `https://aeivinternational.com/billing/blisswork/donate?session=<token>`.

| Claim | Rule |
| --- | --- |
| `v` | `1` |
| `kid` | id of the signing key |
| `purpose` | exactly `"donation"` |
| `org_id` | BlissWork's organisation id, `[A-Za-z0-9_.:-]{1,64}`. Becomes `organization_ref` |
| `org_name` | shown on the page and used as the donor name (1 to 200 characters) |
| `admin_user_id` | the BlissWork user who is giving, 1 to 64 characters. Becomes `user_ref` |
| `admin_email` | shown on the page and used for the Razorpay prefill |
| `jti` | unique token id, 8 to 64 characters. **One `jti` belongs to one `donation_id`** (see Replay) |
| `iat`, `exp` | Unix seconds. `exp - iat` at most 900; use 600. One minute of clock skew is tolerated |
| `donation_id` | the donation's UUID (any version, hyphenated) |
| `amount_minor` | **integer** USD cents, `100 <= amount_minor <= 100000000` ($1.00 to $1,000,000.00). A fraction, a string, or a value outside the range makes the token invalid |
| `currency` | exactly `"USD"` |
| `return_url` | optional; used only if it is https on the `BLISSWORK_APP_URL` origin or a `BLISSWORK_RETURN_ORIGINS` origin, otherwise ignored |

**Purposes never cross.** A `donation` token opens the donation page and the donation order route and **nothing else**: not checkout, not
manage, not the pull API. A `checkout` or `manage` token never opens a donation, and a checkout or manage token that carries any of
`donation_id`, `amount_minor` or `currency` is rejected as malformed. AEIV checks the token on the page (for display) and again on the
server when the order is created; **the amount always comes from the signed token, and nothing in the browser's request can replace it.**

**Replay.** A token id is spent on a donation the first time it is used: presenting the same `jti` for a *different* `donation_id`
answers `409 token_replayed`. Presenting it again for the *same* donation is fine (a page reload, a retry). BlissWork may mint a fresh
token (new `jti`) for the same donation at any time. Records are kept for a day (a token lives 15 minutes at most).

## 2. Creating the order (the page does this; BlissWork does not call it)

`POST /billing/api/payments/razorpay/donation`, `Content-Type: application/json`, body `{"session":"<token>"}`. Anything else in the body is ignored.

`200` → `{ orderId, razorpayOrderId, amount, currency, keyId, name, image, description, prefill }` (`amount` is the signed amount in cents,
`currency` is `USD`). The page opens Razorpay Checkout with it.

**Idempotency.** The donation id is the key.

| Request | Answer |
| --- | --- |
| First request for a `donation_id` | creates the donation row and one order, asks Razorpay for one order for exactly the signed amount, returns it |
| Same `donation_id`, same terms (`amount_minor`, `currency`, `org_id`, `admin_user_id`), any number of times, with any fresh token | returns the **same** `orderId` and `razorpayOrderId`; Razorpay is not asked again |
| Same `donation_id`, **different** terms | `409 donation_terms_changed`; nothing is created or changed |
| Many requests for one donation at the same moment | exactly one order and one Razorpay order; the rest wait for it and get the same answer (one lock per donation id, and the database allows one order per donation) |
| The donation is already paid (or refunded, or disputed) | `409 donation_already_paid` |
| Razorpay is unreachable or refuses | `502 payment_provider_unavailable` (or `500 internal_error`); the order row is kept as `failed` with no Razorpay order, and the next request retries **on the same row** |

AEIV also refuses a Razorpay order whose echoed amount or currency differs from the donation's, and a captured payment whose amount, currency or
order differs from the order (it is marked failed, an `[ALERT]` is logged, nothing is announced).

| Status | `error` | Meaning |
| --- | --- | --- |
| 400 | `validation_failed` | no `session` in the body |
| 401 | `session_invalid` | missing, forged, expired, over-long or wrong-purpose token (all the same answer) |
| 404 | `not_found` | the integration is off |
| 409 | `donation_terms_changed`, `donation_already_paid`, `token_replayed`, `organization_deleted` | see above; `organization_deleted` when BlissWork reported the organisation deleted |
| 413, 415, 400 | (plain `{"error": "<message>"}`) | body too large, not JSON content type, not valid JSON |
| 429 | `rate_limited` | more than 10 requests a minute for one donation. Counted only for requests whose token checked out, so unauthenticated traffic can't use up a donor's allowance |
| 502 / 500 | `payment_provider_unavailable` / `internal_error` | Razorpay problem / our problem |
| 503 | `payments_disabled` | `PAYMENTS_ENABLED` is not true |

## 3. Accounting treatment (owner decision: no GST, no sales invoice)

The owner decision for this release is no GST and no sales invoice for donations. The AEIV implementation reference currently labels
`DONATION_ACCOUNTING` as `proposed_pending_accountant_review`, which is stale against that decision; the AEIV owner must align and verify
its implementation before staging. BlissWork must not add donation GST or sales-invoice behavior or change subscription invoicing.
The settlement and download behavior described below is AEIV-side, not implemented in this repository.

| | Donation | Purchase (unchanged) |
| --- | --- | --- |
| GST | **none**: the amount charged is the signed amount | 18% on every payment |
| Tax invoice | **none**; no number is taken from the invoice sequence, so that sequence has no donations in it | one numbered invoice per paid order |
| `order.paid` outbox row | **none** | one per paid order |
| Seats, credits, passes | **none** | what was bought |
| Currency | USD only, no conversion | buyer's currency |

A donation is told apart by `orders.donation_id`, and the database refuses an order that is both a donation and a subscription charge, or a donation order with tax, a currency other than USD, or a platform other than BlissWork. The
order's `sku` is `BLISS_DONATION`, which is not in the catalogue, so no purchase request can name it (`unknown_plan`). The invoice code
refuses to number a donation even if called directly, and the weekly "missing invoices" sweep skips donation orders.
**Changing the decision** (an invoice or a receipt for donations) is an edit to `DONATION_ACCOUNTING` and its tests; adding GST needs
pricing code as well.

## 4. Events (AEIV → BlissWork)

Delivered exactly like subscription events: `POST <BLISSWORK_WEBHOOK_URL>`, headers `X-AEIV-Event-Id`, `X-AEIV-Event-Type`, `X-AEIV-Key-Id`,
`X-AEIV-Signature: t=<unix>,v1=<hmac of "<t>." + raw body>`, `X-AEIV-Delivery-Attempt`; the receiver must verify the signature over the raw body, reject
a timestamp more than 5 minutes off, deduplicate on the envelope `id` (and still answer 2xx to a duplicate), store before processing, answer 2xx quickly.
Retry and dead-letter behaviour is the subscription behaviour: back-off 1 min, 5 min, 15 min, 1 h, 3 h, 6 h, 12 h, then daily, 11 attempts in
all; `400/410/413/422` park the event as dead and raise an alert. Events are sent in order **per organisation and per kind**: an organisation's donation events queue behind each other, and its subscription events behind each other, but a donation event BlissWork can't take yet never holds back a renewal, and the other way round (every donation event is a whole snapshot with its own `version`, so it needs no order against subscription events).

```json
{
  "id": "evt_01J8Z3TESTVEC7R0000000000D",
  "type": "donation.paid",
  "api_version": "1",
  "created_at": "2027-01-15T08:00:05.000Z",
  "data": {
    "donation_id": "0b9c1c1e-6a53-4d6a-9a4e-0d6f5f0a1111",
    "aeiv_order_id": "ord_01J8Z3TESTVEC7R0000000000Q",
    "status": "paid",
    "amount_minor": 2500,
    "currency": "USD",
    "amount_refunded_minor": 0,
    "payment_reference": "pay_TESTVECTOR0002",
    "paid_at": "2027-01-15T08:00:05.000Z",
    "organization_ref": "org_123",
    "user_ref": "user_9",
    "version": 1
  }
}
```

`data` is always the **whole current state** of the donation, never a delta.

| Field | Meaning |
| --- | --- |
| `donation_id`, `organization_ref`, `user_ref` | exactly what BlissWork signed into the token |
| `aeiv_order_id` | AEIV's order id (`ord_<ULID>`) |
| `status` | `paid`, `partially_refunded`, `refunded`, `disputed` (events); the pull API also returns `pending` |
| `amount_minor`, `currency` | the signed amount, `USD` |
| `amount_refunded_minor` | the cumulative amount returned to the donor; the whole amount once `refunded`, including after a lost dispute. **It never decreases**: AEIV applies a refund total only if it is higher than the one it holds, so a late or repeated Razorpay notification can't lower it |
| `payment_reference` | Razorpay's payment id |
| `paid_at` | when AEIV confirmed the capture (ISO-8601 UTC), `null` while `pending` |
| `version` | **1, 2, 3 … per donation: one more for each event written about it. Ignore any event whose `version` is not higher than the last you applied** |

| Event | Sent when | Typical `status` |
| --- | --- | --- |
| `donation.paid` | the payment is confirmed; **also** after a dispute is won (the money stays, so the state is `paid` again, or `partially_refunded` if part was refunded earlier) | `paid` |
| `donation.partially_refunded` | a partial refund was recorded, and again each time the total grows | `partially_refunded` |
| `donation.refunded` | the whole amount was returned (a refund, or a dispute lost) | `refunded` |
| `donation.disputed` | a dispute opened; also when a refund is recorded while it is open (the status stays `disputed`, `amount_refunded_minor` goes up, `version` goes up) | `disputed` |

There is **no `donation.failed`**: a failed payment attempt is not final (the donor can pay the same order again, and a late capture still settles
it), so AEIV has no permanent failed state to announce. A donation that was started and never paid simply has no events (`pending` in the pull API).

**Version semantics.** Events are written from AEIV's own order row (never from Razorpay's payload order), one transaction at a time under the donation's lock,
so versions have no gaps and no repeats however the webhook, the donor's browser and reconciliation interleave. A donation's first event is version 1.
The receiver should keep the highest version applied per `donation_id`.

**Safe to redeliver.** The same event id may arrive many times (retries); a state that was already announced is never announced again; applying a
snapshot twice changes nothing.

## 5. The pull API (BlissWork → AEIV)

`GET https://aeivinternational.com/billing/api/integrations/blisswork/donations/{donation_id}` with the same signed-request headers as the other
pull routes (`X-BlissWork-Key-Id`, `X-BlissWork-Signature: t=<unix>,v1=<hmac of "<t>." + "GET\n<path and query as sent>\n" + sha256_hex("")>`,
tolerance 5 minutes).

`200 {"object":"donation","as_of":"<ISO>","donation":{…the same shape as an event's data…}}`. The rate limit (1200 a minute) is counted per key id and only after the signature checked out.

* Before it answers, AEIV writes any event it has not written yet for that donation, so the `version` returned is always the version of the newest
  event about that state (never a state newer than the events you have been or will be sent).
* `status` is `pending` (version 0, `paid_at` and `payment_reference` null) while the money is not in.
* `401 {"error":"unauthorized"}`: missing, wrong, stale or unknown-key signature, all the same bare answer. `400 invalid_donation_id`: not a UUID.
  `404 not_found`: AEIV has never seen the donation, **and** every request (signed or not) while the integration is off. `503 payments_disabled`.
* The events feed (`GET …/events?after=<event_id>&organization_ref=<ref>`) includes donation events, oldest first, so a receiver that missed events can replay them.

## 6. Reconciliation

The 15-minute reconcile job: (1) settles a donation order whose webhook never arrived (asks Razorpay), (2) writes any event that was never written for
a settled donation, and (3) for donations paid in the last 30 days, asks Razorpay how much of the payment was refunded (each donation at most every 6
hours) and records a refund whose webhook was missed. A refund total only ever grows; Razorpay reporting less than AEIV recorded changes nothing.
Disputes are webhook-driven only (Razorpay has no per-payment dispute fetch we use): a missed dispute webhook is not caught by reconciliation.

## 7. What BlissWork should do

1. Create the donation row (UUID, `pending`), mint the token, redirect. Never accept an amount from AEIV's browser callbacks.
2. Apply `donation.*` events by `version`; mark a donation paid only from a verified event or the pull API.
3. After a timeout or an outage, call the pull API for every donation still `pending` older than a few minutes, and replay the events feed.
4. Treat `donation.refunded` / `donation.partially_refunded` / `donation.disputed` as the authoritative current state, not a delta.

## Known limits and owner decisions

* **Accounting**: the owner has decided no GST and no sales invoice for this release. The AEIV implementation reference still carries its old proposed status and must be aligned before staging.
* **Currency**: donations are USD only, paid by card (or PayPal if it is active in the Razorpay account). Razorpay does not offer UPI or net banking for USD orders, and AEIV does not convert a donation to INR.
* **Razorpay per-transaction limit**: the token allows up to $1,000,000.00, but Razorpay's account limit (INR 5 lakh at last check, not yet raised) is lower. A larger donation fails at Razorpay and the donor sees "payment provider isn't responding". Raise the Razorpay limit or lower BlissWork's cap.
* The donor's name is the organisation name; AEIV has no person's name or address for a donation (the order stores country `ZZ`).
* A missed dispute webhook is not recovered by reconciliation (above).
* The donor's e-mail and the organisation name are stored with the donation and are not pruned.
* The donation page is covered by the production build and the API tests behind it, not by a browser test, and nothing here has been run against live or test-mode Razorpay.
