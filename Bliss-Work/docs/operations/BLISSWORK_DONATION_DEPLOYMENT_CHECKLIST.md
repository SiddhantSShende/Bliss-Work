# BlissWork donations: deployment checklist (status 2026-11-27: NOT restored)

Status: **Disabled, blocked on an external dependency.** Do not report donations as restored.

## Blockers (external)
1. AEIV deploys its donation page, order route and pull API and sets `BLISSWORK_INTEGRATION_ENABLED=true`,
   `PAYMENTS_ENABLED=true`. Verify with an unsigned GET: `/billing/blisswork/donate` must stop returning 404.
2. AEIV and BlissWork agree two shared secrets (`kid:secret`, >= 32 chars): BlissWork->AEIV and AEIV->BlissWork.
3. AEIV sets `BLISSWORK_WEBHOOK_URL=https://<BlissWork host>/api/v1/integrations/aeiv/billing/webhook`.

## BlissWork steps (in order, after the blockers)
1. Staging first: AEIV in Razorpay **test** mode; no real money; complete amount -> checkout -> signed webhook -> "paid" in history.
2. Set in `.env.prod` (values via the secret store, never in git/logs): `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS`, `BLISSWORK_APP_URL`.
3. Replace the dev Alertmanager config; run `billing_sync` once and confirm `--check` shows a latest run status.
4. Recreate auth-svc only (mind the recreate pitfalls: IMAGE_TAG, DOMAIN, Caddy probe).
5. Verify `GET /auth/billing/donations/availability` -> `{"available": true}` and the button enables.
6. Confirm subscriptions/credits unaffected (separate code paths; billing status endpoint unchanged).

## Rollback
Remove the three variables or set `DONATIONS_ENABLED=false` and recreate auth-svc; the webhook and reconciliation stay configured.

## Pending rows
The two legacy pending rows ($1, $5) stay as is; never mark paid.
