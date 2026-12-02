# BlissWork donations: root cause analysis (verified 2026-11-27)

## Symptom
Settings -> Donate to BlissWork shows "Online donations are temporarily unavailable." and the Donate button is disabled.

## Exact condition
`GET /auth/billing/donations/availability` -> `donations_available()` in
`services/auth-svc/app/routes/billing_donation.py:52`. It is true only when
`DONATIONS_ENABLED` is not false AND `AEIV_API_SECRETS` parses to at least one `kid:secret` key AND
`BILLING_INTERNAL_BASE`/token are configured. The UI disables the button when `available` is false.

## Actual root cause (two layers)
1. **BlissWork side (the switch that is off):** in prod `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS` and `BLISSWORK_APP_URL`
   are unset (length 0) in `.env.prod` and inside both `auth-svc` containers. `BILLING_INTERNAL_BASE` is set, so the
   billing-svc half is fine. Result: `available = false`.
2. **AEIV side (why it must stay off):** donations are paid on AEIV's hosted checkout, not by BlissWork. On 2026-11-27 unsigned
   probes of `aeivinternational.com` returned **404** for `/billing/blisswork/donate`,
   `/billing/api/integrations/blisswork/events` and `/billing/api/integrations/blisswork/donations/{id}`. Per the AEIV
   contract these answer 404 while `BLISSWORK_INTEGRATION_ENABLED` is not true. So AEIV has not deployed or enabled its half.

## What is NOT the cause
- Not Razorpay: BlissWork holds no Razorpay key for donations and never creates a Razorpay order (design in
  `DONATIONS_AEIV_DEPLOYMENT.md`). Razorpay's INR setup is irrelevant to donations.
- Not the frontend, routing, CORS/CSP or the database: migrations (billing 0011, auth 0036-0038) are applied and
  the code path is deployed.

## Existing pending donations
`billingdb.support_donations` holds exactly two rows, re-read 2026-11-27: $1.00 (2026-11-03) and $5.00 (2026-11-20), both
`status=pending`, `payment_provider=razorpay`. They are legacy rows from before the AEIV redesign; they never reached
any provider, so there is no provider evidence to reconcile. The AEIV reconciler ignores non-AEIV rows by design.
They stay pending: not marked paid, not deleted, history intact.

## Why enabling it now would be wrong
Setting the secrets today would turn the button on and hand users to an AEIV URL that returns 404. Shared secrets must also
match values configured on AEIV, which only AEIV's operator can set. Inventing them here would not make payments work.
