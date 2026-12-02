# BlissWork donation implementation tracker

Resume here after any interruption. Last updated 2026-11-28. Rules: no commits/pushes, no production deploys/restarts, no real
payments, no hardcoded credentials, **live checkout stays disabled until the owner explicitly authorises it**.

## Architecture (approved)
BlissWork owns the donation lifecycle and creates its own Razorpay **USD** orders (billing-svc). AEIV owns the single Razorpay webhook
and forwards signed, sanitised events to auth-svc (`POST /api/v1/integrations/aeiv/billing/webhook`), which forwards donation events to
billing-svc (`POST /internal/v1/billing/donations/events`, internal token). **An event is a hint**: billing-svc resolves the Razorpay ids it
names to one of its own donations and re-reads Razorpay; the event's own claim never settles anything.

## Open blockers (cannot be closed from this host)
1. **AEIV contract unverified.** AEIV's source, `razorpay-routing-vectors.json`, event builder/signer/outbox are not on this machine.
   What is checked in: the earlier envelope `{id,type,api_version,created_at,data}` and `X-AEIV-Key-Id`/`X-AEIV-Signature` (HMAC over
   `"<t>." + raw body`, +-300 s) in `services/auth-svc/app/billing/signing.py`. The receiver is name-agnostic by design. The two
   data-driven compat tests skip loudly until the vectors are dropped in (see DEPLOYMENT_PLAN section 5). The order-`notes` keys
   AEIV must key on (`source=blisswork`...) live in `services/billing-svc/app/donation_contract.py` and are UNVERIFIED against AEIV.
2. **No Razorpay credentials, by design.** `RAZORPAY_ENABLED` unset. Checkout stays disabled (`config.reason = not_configured`).
3. **No browser/real-Razorpay run** of the Checkout modal; the iframe/CSP behaviour is unverified outside unit tests.
4. **Finance decision:** a *lost dispute* is recorded as `refunded` with the full amount in `amount_refunded_minor` (funds returned to
   the cardholder). Say if you want a distinct state instead.

## Phase status
| # | Phase | Status |
|---|---|---|
| 1 | Audit | DONE |
| 2 | Remove AEIV-hosted checkout dependency | DONE in code + tests (billing: retired endpoints 410 behind flag; auth-svc: handover 410, hosted events/pull retired; web client: no handover). Historical rows/migrations kept |
| 3 | Donation backend (create/get/history/pay/verify/events/status/refund/reconcile/receipt) | DONE, tested |
| 4 | Razorpay USD checkout | DONE, tested against a stateful Razorpay stand-in only (never real Razorpay) |
| 5 | Credential architecture | DONE: `RAZORPAY_ENABLED/KEY_ID/KEY_SECRET`; webhook secret stays in AEIV; live key refused unless `DONATIONS_ALLOW_LIVE` |
| 6/7 | AEIV signed receiver + contract | receiver DONE and tested; **real-contract compatibility UNVERIFIED (blocker 1)** |
| 8 | State machine | DONE (`donation_state.py`, unit + mutation checked) |
| 9 | Refunds/disputes | DONE: refund counts only when Razorpay says `processed`; disputes open/won/lost/closed |
| 10 | Reconciliation | DONE: bounded/paced job; legacy pending rows and credit purchases never selected |
| 11 | Migration 0012 | DONE: upgrade/rollback/re-apply verified on Postgres 17 |
| 12 | Frontend | DONE in code + 77 component tests; real-browser Checkout NOT run |
| 13 | Caddy / CSP / security | DONE and `caddy validate`d; WAF behaviour checked with synthetic payloads only |
| 14 | Python/Go vs Rust parity | Python is production; Rust does NOT implement this design and is pinned out of the production path (no compile, no parity claim) |
| 15 | Tests | see BLISSWORK_DONATION_TEST_REPORT.md |
| 16 | Staging plan | written (DEPLOYMENT_PLAN); not executed |

## HTTP contract (billing-svc, public prefix `/api/v1/billing`, JWT principal; everything scoped to caller org+user)
| Method/path | Purpose |
|---|---|
| `GET /donations/config` | `{enabled, reason, currency:"USD", minUsd, maxUsd, presetsUsd:[1,5,10,25], razorpayKeyId, mode, paypalEnabled:false}`; `reason` in null, `not_configured`, `disabled`, `live_not_authorised` |
| `POST /donations` | `{amountUsd}` + `Idempotency-Key`; 201. Same-amount open unpaid donation is returned; different amount supersedes it; one with an order is 409 `DONATION_IN_PROGRESS` |
| `POST /donations/{id}/checkout` | create/reuse the Razorpay USD order; returns only `{donationId, orderId, keyId, amountMinor, currency, name, description, prefill, status}`; 503 `DONATIONS_NOT_CONFIGURED`/`DONATION_PROVIDER_UNAVAILABLE`; 409 `DONATION_NOT_PAYABLE` |
| `POST /donations/{id}/verify` | `{razorpayOrderId, razorpayPaymentId, razorpaySignature}`; 400 `INVALID_PAYMENT_SIGNATURE`; settles only if Razorpay confirms a captured payment of exactly our amount |
| `POST /donations/{id}/refresh`, `/cancel` | re-read Razorpay (2 s throttle each); cancel never hides a real payment |
| `GET /donations`, `GET /donations/{id}`, `GET /donations/{id}/receipt` | history / one / receipt (409 `RECEIPT_NOT_AVAILABLE` until confirmed) |
| `POST /admin/donations/{id}/refund` | platform operator only: `{amountMinor?, reason, idempotencyKey}` |
| `POST /internal/v1/billing/donations/events` | auth-svc only (internal token): `{eventId, eventType, data}` -> 200 `{outcome: processed|ignored|duplicate|failed}`; 503 = keep queued |

Statuses: `pending, processing, completed (Successful), failed, cancelled, partially_refunded, refunded, disputed`.

## Where things are
billing-svc: `app/donation_service.py` (orders, verify, sync, refunds, receipts, reconciliation), `donation_state.py` (state machine),
`donation_events.py` (AEIV events), `donation_contract.py` (contract assumptions), `routes/donations.py`, `routes/donation_payments.py`,
`routes/internal_donations.py`, `jobs/run_donation_reconciliation.py`, `migrations/0012_*`, `rollback/0012_*`.
Tests: `tests/test_donation_state.py`, `tests/test_donation_contract_vectors.py`, `tests/test_razorpay_client.py`,
`tests/integration/test_donation_{payments,provider_events,reconciliation,migration_0012}.py`, `rzp_fake.py`.
Reports: IMPLEMENTATION_REPORT, SECURITY_AUDIT, TEST_REPORT, DEPLOYMENT_PLAN, this tracker, `BLISSWORK_RUST_DONATION_PARITY_REPORT.md`,
plus `BLISSWORK_DONATION_FRONTEND_NOTES.md` and `BLISSWORK_DONATION_AUTHSVC_NOTES.md`.

## Test harness (scratch, host-safe)
Scratch Docker only: image `bw-billing-test:scratch`, Postgres container `bw-donation-test-pg` on network `bw-donation-test-net`
(tmpfs, 768 MB cap). Remove when finished: `docker rm -f bw-donation-test-pg; docker network rm bw-donation-test-net; docker rmi bw-billing-test:scratch`.
