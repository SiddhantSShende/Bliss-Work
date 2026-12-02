# BlissWork donations: implementation report (2026-11-28)

Supersedes the 2026-11-27 read-only diagnosis. **Implemented and tested on a scratch stack; not deployed; live checkout disabled.**
Not complete in two respects that cannot be closed from this host: AEIV's real event contract is unverified, and no real
Razorpay Checkout has been run (see "Open items"). Do not report this as production-ready.

## Architecture as built
BlissWork (billing-svc, Python) creates the donation record, creates its own Razorpay **USD** order, and settles. AEIV keeps the single
registered Razorpay webhook; it forwards signed events to auth-svc, which verifies the signature and forwards donation events to
billing-svc. **An event is only a hint**: billing-svc resolves the Razorpay ids it names to one of its own donations and re-reads Razorpay
(`sync_donation`). Browser callback, AEIV event and reconciliation job all end in that one function, so the rules cannot drift between
paths and a forged, stale or lying trigger settles nothing.

## What changed, by area
**billing-svc** (`services/billing-svc`)
* `app/donation_service.py`: checkout (one order per donation: serialised row lock, receipt derived from the donation id, ambiguous
  creation recovered by receipt), verify (HMAC with the *server's* order id, then Razorpay is asked), refresh, cancel, operator refund,
  receipts, bounded reconciliation, ambiguous-refund resolution.
* `app/donation_state.py`: pure state machine + derivation from provider data. Money in integer cents throughout; amount and currency
  must equal ours or the capture is recorded as an anomaly and never settles.
* `app/donation_events.py`: AEIV event application: store first, dedupe on event id, resolve hints (<= 6 Razorpay lookups per event),
  Razorpay down => event kept as `retry` and 503 to the caller; a sweep re-applies stored events; never discards.
* Routes: `GET /donations/config`, create (reuse/supersede/409 guard), `checkout`, `verify`, `refresh`, `cancel`, `receipt`, operator
  `POST /admin/donations/{id}/refund`, internal `POST /internal/v1/billing/donations/events`.
* `app/razorpay.py`: USD orders and refund/dispute/fetch calls; `api_only` mode needs only key id/secret (webhook secret is AEIV's).
  INR credit purchases are unchanged (default currency INR; still require the webhook secret).
* Config: `DONATIONS_ALLOW_LIVE` (live key refused unless true), `DONATIONS_PAYPAL_ENABLED` (false), `RAZORPAY_DIRECT_WEBHOOK_ENABLED`
  (false: the unused direct `/webhooks/razorpay` receiver answers 404 so it cannot become a second registered receiver),
  `DONATIONS_AEIV_HOSTED_SYNC_ENABLED` (false: retired hosted endpoints answer 410), reconciliation tuning.
* Readiness: API credentials alone make billing-svc ready; the webhook secret is required only if the direct receiver is turned on.
* Migration **0012** + rollback: additive; refunds, disputes, provider events (event id PK), audit columns, constraints, indexes.
* Job `python -m app.jobs.run_donation_reconciliation`, wrapper script and staging systemd units.

**auth-svc**: see `BLISSWORK_DONATION_AUTHSVC_NOTES.md`. Same signed receiver route; non-subscription events carrying Razorpay hints are
stored then forwarded; hosted handover returns 410; billing-sync no longer pulls/reconciles donations; subscription path untouched.

**Frontend**: see `BLISSWORK_DONATION_FRONTEND_NOTES.md`. Presets $1/$5/$10/$25 + custom (integer-cent parsing), button enabled only when
the server config says so, double-submit lock, Razorpay Checkout opened with server-supplied options only, success only when the server
reports a paid status, pending + bounded polling, dismissal calls `cancel` (server verdict wins), failure/retry, all 8 statuses,
receipt download, no PayPal unless config says so, all AEIV hosted-checkout code removed from the web client. A distinct
"donation already in progress" message was added for `DONATION_IN_PROGRESS` in all nine locales.

**Edge / security / ops**: Caddy CSP gains exactly `script-src https://checkout.razorpay.com` and `frame-src https://api.razorpay.com
https://checkout.razorpay.com` (the HTML meta CSP and the header must match); AEIV webhook gets a 1 MB cap; `/webhooks/razorpay` is 404
at the edge; `/api/billing/*` is `no-store`; env templates and staging compose updated with placeholders only. New alert rules
`donations_razorpay.yml` (+ promtool unit test). The Makefile no longer lets `make prod-deploy` default auth-svc/billing-svc to Rust.

## Defects found and fixed during this work (in code written earlier today)
1. Readiness would have taken both billing replicas out of rotation whenever donations were enabled without a webhook secret.
2. A slow reconciliation could move a `disputed` donation back to `completed` (disputes were read before the Razorpay calls and not
   re-read under the lock). Fixed and covered by a deterministic race test (mutation-verified).
3. `cancel` could be looped to burn the Razorpay API quota shared with AEIV; now throttled like `refresh`.
4. A create hitting the new 409 guard would have shown "can no longer be paid"; now a distinct message.
Known and left (low): `list_order_payments` sends no `count` (confirm Razorpay's paging on an order with many attempts in staging).

## Open items (honest list)
1. **AEIV contract unverified.** No AEIV source or `razorpay-routing-vectors.json` on this host. Receiver is name-agnostic by design; the real-vector tests skip loudly. The order-notes keys AEIV must recognise are unverified. Staging steps 5-8 in the deployment plan are where this gets proven.
2. **No real Razorpay or browser run.** Billing tests use a stateful stand-in for Razorpay's HTTP API; Checkout was exercised only with a fake `window.Razorpay`. CSP origins come from third-party integration reports because Razorpay's docs do not publish a list: confirm in a staging browser (desktop `connect-src` may also need `api.razorpay.com`, `lumberjack.razorpay.com`).
3. **Lost dispute = `refunded`** with the full amount in `amount_refunded_minor`; a finance decision (tracker, blocker 4).
4. **Rust is not at parity and was not compiled**; pinned out of the production path. Rust auth-svc/billing-svc still implement the old hosted flow.
5. `test_authz_guard.py` (needs Redis) was not run for billing-svc; unrelated to donations.
6. Peer sessions were active on this machine during the work; no conflicting edits were observed, but review `git diff` before committing.
7. Old alerts in `donations.yml` that reference `blisswork_billing_sync_donations_*` can no longer fire (series removed); left in place, replace when convenient.
8. Anonymous donations are not supported (every donation is tied to a user and organisation); not changed.
9. Non-English translations of the new UI strings are machine-quality and need a native review.
10. The two legacy pending rows ($1, $5) are untouched and cannot be selected by reconciliation; they remain pending absent provider evidence.
