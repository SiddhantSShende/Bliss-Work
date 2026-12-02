# BlissWork donations: deployment and staging plan

Status 2026-11-28: **implemented, tested on a scratch stack, NOT deployed, live checkout DISABLED.**
Nothing in this plan has been executed against production, AEIV or Razorpay. Rules that still hold: no live checkout
until the owner explicitly authorises it, no real payments in any test, no secrets in git.

## 1. What goes live, and in what order

| Step | Change | Reversible by |
|---|---|---|
| 1 | billing-svc image with migration **0012** (additive) | previous image keeps working: it ignores the new columns/tables and never writes the new statuses |
| 2 | auth-svc image: signed receiver forwards donation events; AEIV-hosted handover returns 410 | previous image |
| 3 | web/desktop client with the new Donate modal | previous client; it talks to retired endpoints and shows "unavailable" |
| 4 | Caddy: Razorpay CSP origins, 1 MB cap on the AEIV webhook, `/webhooks/razorpay` 404, `no-store` on `/api/billing/*` | config revert |
| 5 | Staging verification (section 4) | n/a |
| 6 | **Owner decision:** set production Razorpay credentials (section 3) | unset `RAZORPAY_ENABLED` |

Until step 6 `GET /api/v1/billing/donations/config` returns `enabled:false, reason:"not_configured"` and the button is off.
Steps 1-4 can ship without enabling anything.

## 2. Database

* `services/billing-svc/migrations/0012_donations_blisswork_razorpay.sql`: additive. New provider value `razorpay_usd`, full status
  vocabulary, provider-fact columns, `support_donation_refunds`, `support_donation_disputes`,
  `support_donation_provider_events` (event id is the primary key), audit columns on `support_donation_transitions`.
  Nothing is dropped or rewritten; legacy rows keep provider/status/history. The two legacy pending rows ($1 from 2026-11-03, $5
  from 2026-11-20) have no Razorpay order, so reconciliation never selects them and they stay `pending` without provider evidence.
* Rollback: `services/billing-svc/rollback/0012_donations_blisswork_razorpay_down.sql`, run by hand, **refuses** while any
  `razorpay_usd` donation exists (it would destroy the only record of what Razorpay reported); then
  `DELETE FROM schema_migrations WHERE filename='0012_donations_blisswork_razorpay.sql'`. After real donations exist, fix forward.
* Verified (scratch Postgres 17): upgrade over seeded legacy rows, constraints (min $1, USD only, unique Razorpay ids, unique
  refund keys, unique event ids, FKs), rollback refusal, rollback + re-apply (`test_donation_migration_0012.py`).
* Migration checksums are enforced at startup: **never edit 0012 after it has been applied anywhere.**
* Rust checksum list (`rust-services/crates/bliss-db/tests/data/py_migration_checksums.json`) now includes 0012.
* Take the usual DB backup before step 1.

## 3. Credentials and configuration (billing-svc env, via the existing `.env.prod` / secret store)

| Variable | Value | Notes |
|---|---|---|
| `RAZORPAY_ENABLED` | `false` until step 6 | master switch for API calls |
| `RAZORPAY_KEY_ID` / `RAZORPAY_KEY_SECRET` | from the owner | **the only Razorpay secrets BlissWork holds**; never auto-copied from AEIV |
| `RAZORPAY_WEBHOOK_SECRET` | **leave unset** | belongs exclusively to AEIV; setting it is only for the optional direct receiver |
| `DONATIONS_ENABLED` | `true` | creation/checkout kill switch (history, receipts, events, reconciliation stay on) |
| `DONATIONS_ALLOW_LIVE` | `false` | a `rzp_live_` key is **refused** while false (`reason: live_not_authorised`) |
| `DONATIONS_PAYPAL_ENABLED` | `false` | never advertise PayPal until Razorpay confirms it is enabled on the merchant account |
| `RAZORPAY_DIRECT_WEBHOOK_ENABLED` | `false` | billing-svc's own `/webhooks/razorpay` answers 404 (the edge also 404s it) |
| `DONATIONS_AEIV_HOSTED_SYNC_ENABLED` | `false` | retired hosted-checkout ingestion answers 410 |
| `DONATION_MAX_USD` / `DONATION_MAX_PER_HOUR` / `DONATION_OPEN_MINUTES` | 5000 / 10 / 30 | abuse guards |
| `DONATION_RECONCILE_*`, `DONATION_ABANDON_HOURS` | defaults (batch 50, pause 150 ms, min age 5 min) | bounded, paced |
| auth-svc: `AEIV_EVENT_SECRETS` | `kid:secret` agreed with AEIV (>= 32 chars) | verifies the signed events; subscription integration already uses it |
| auth-svc: `BILLING_INTERNAL_BASE` + billing `BILLING_INTERNAL_TOKEN` | already set | auth-svc to billing-svc forwarding |

Readiness: billing-svc is ready with API credentials alone (no webhook secret needed). Credit purchases (INR) still require the
webhook secret exactly as before, so enabling donations does not switch them on.

## 4. Staging verification (Razorpay TEST mode only)

Prerequisites: AEIV staging with its Razorpay **test** webhook pointing at AEIV; BlissWork staging
(`docker-compose.billing-staging.yml`, test keys `rzp_test_...`); shared `AEIV_EVENT_SECRETS` kid:secret on both sides; AEIV
`BLISSWORK_WEBHOOK_URL=https://<staging host>/api/v1/integrations/aeiv/billing/webhook`; migration 0012 applied; Caddy routing as in
`infra/caddy/Caddyfile.internal`. Use Razorpay's published test card numbers only.

| # | Check | Expected | Evidence to keep |
|---|---|---|---|
| 1 | Create donation $5 | 201, `pending`, `amountMinor 500` | response |
| 2 | Checkout | Razorpay **USD** order, notes `source=blisswork`, status `processing` | order id; Razorpay dashboard |
| 3 | Checkout opens in the app | modal loads without CSP errors | browser console |
| 4 | Pay with a test card | Razorpay `captured` | payment id |
| 5 | AEIV receives the event | AEIV log/DB | AEIV side |
| 6 | AEIV recognises it as BlissWork's | routed, not dropped | AEIV side |
| 7 | AEIV persists an outbox row | present | AEIV side |
| 8 | AEIV delivers the signed event | HTTP 200 from BlissWork | AEIV delivery log |
| 9 | BlissWork verifies it | `support_donation_provider_events.status = processed` | row |
| 10 | Independent verification | billing-svc log shows a Razorpay fetch; transition trigger `event` or `verify` | `support_donation_transitions` |
| 11 | Donation `completed` | `transactionReference = pay_...` | history |
| 12 | History updates | row shows Successful | UI |
| 13 | Receipt | downloads; number `BW-YYYYMM-XXXXXXXX` | file |
| 14 | Refund (operator API) then Razorpay marks it processed | `partially_refunded` / `refunded` only after `processed`; refund event handled | refund row |
| 15 | Missed event | stop AEIV delivery, pay, run `scripts/run-donation-reconciliation.sh`; donation completes, a second run changes nothing | job log |
| 16 | Negative: tampered callback, replayed AEIV delivery, old timestamp, bad signature | 400 / duplicate / 401 / 401, no state change | logs |

**Any mismatch against AEIV's real event shape is the thing staging exists to find** (section 5).

## 5. AEIV vectors (contract verification still outstanding)

AEIV's source and `razorpay-routing-vectors.json` were **not available on this host**. BlissWork therefore treats an AEIV event as
a hint (name-agnostic: it harvests Razorpay ids by shape and then asks Razorpay) and does not interpret event names. Before enabling:

1. Obtain AEIV's `razorpay-routing-vectors.json` and its event builder/signer, drop the vectors in
   `services/billing-svc/tests/fixtures/aeiv/` (and `services/auth-svc/tests/fixtures/aeiv/`). The data-driven tests then run
   automatically (they currently skip loudly). Format: a list of objects `{name, envelope, expect:{orders,payments,refunds,disputes,donations}}`.
2. Confirm AEIV recognises BlissWork orders by the notes written in `services/billing-svc/app/donation_contract.py`
   (`source=blisswork`, `purpose=donation`, `donation_id`, `organization_ref`). If AEIV looks for other keys it will not forward the
   event; donations then settle by the donor-side verify call or by reconciliation, never lost and never falsely paid.
   `organization_ref` may collide with AEIV's subscription events: confirm.
3. Confirm AEIV's signature headers match `services/auth-svc/app/billing/signing.py` (`X-AEIV-Key-Id`, `X-AEIV-Signature` over `t.` + raw body, +-300 s).

## 6. Scheduling reconciliation

`python -m app.jobs.run_donation_reconciliation [--dry-run] [--limit N]` (wrapper `scripts/run-donation-reconciliation.sh`; staging
units `infra/systemd/blisswork-donation-reconciliation-staging.{service,timer}`, every 10 minutes). It also re-applies stored AEIV
events that never finished. Exit 1 only if the job failed or Razorpay was unreachable for the whole run. Install units on staging
first; for production copy them only after step 6 is authorised.

## 7. Production go/no-go checklist (all must be true)

- [ ] Staging steps 1-16 passed with AEIV's real events (not only BlissWork's synthetic ones)
- [ ] AEIV vectors dropped in and both data-driven tests green
- [ ] Real-browser Razorpay Checkout verified on staging (CSP, iframe, desktop `connect-src`)
- [ ] Razorpay confirms **USD** is enabled on the merchant account that issues the production key; PayPal stays off unless confirmed
- [ ] Alertmanager is the production config, not the dev one; the donation alert rules are loaded
- [ ] Owner explicitly authorises live credentials, then `DONATIONS_ALLOW_LIVE=true` + key set in the secret store
- [ ] Recreate billing-svc and auth-svc only (mind IMAGE_TAG / DOMAIN / Caddy probe pitfalls); never start Kafka against an empty volume
- [ ] First real $1 donation is watched end to end; refund it from the operator endpoint

**Rollback:** `RAZORPAY_ENABLED=false` (or `DONATIONS_ENABLED=false`) and recreate billing-svc. Existing donations, history, receipts,
events and reconciliation keep working. Do not roll the database back once any `razorpay_usd` donation exists.

## 8. Not covered here

Rust billing-svc/auth-svc do **not** implement this design and are pinned to Python for production (see
`BLISSWORK_RUST_DONATION_PARITY_REPORT.md`). Anonymous donations are not supported (the product ties every donation to a user and
organisation); this was not changed.
