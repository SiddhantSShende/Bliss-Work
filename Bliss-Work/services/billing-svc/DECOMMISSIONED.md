# billing-svc is DECOMMISSIONED

This service (legacy prepaid-credit ledger, INR credit purchases, per-membership credit renewals) is **no longer built,
deployed, scanned or released**. It is not in `docker-compose.prod.yml`, the Makefile deploy lists, the Jenkinsfile image map,
Caddy or Prometheus. AEIV subscriptions are owned by `auth-svc` (`services/auth-svc/app/billing/*`), not by this service.

The source is **retained, undeployed** on purpose, until the production decommission sequence in
`BILLING_SVC_DECOMMISSIONING_REPORT.md` is complete and the historical donation rows are archived
(`tools/donation-archive`). Do not delete it, and do not add it back to a deploy list, without reading that report.

`billingdb` is kept: it holds 2 historical `support_donations` rows, and `migrations-deferred/0014` (the destructive donation
schema drop) must stay deferred. Nothing here runs at boot any more.


---

## Update 2026-12-07 (isolation review)

* billing-svc is **not deployed in production's compose any more**, but it still runs in two other places: the two production containers (still up, deliberately left running until an approved retirement) and, on a developer or staging host only, the isolated Razorpay test-mode stack that another session moved into the `billing-staging` profile of `docker-compose.yml` (own Postgres, no Kafka, no production data). The source, Dockerfile and migrations therefore **must stay**.
* `services/billing-svc/.env.staging.example` is not retained by design: the other session is removing it (only four env files are permitted) and folded its variables into `.env.example` as placeholders. It still existed when this note was written.
* Deployment isolation analysis: `docs/billing/BILLING_SVC_DECOMMISSIONING_REPORT.md` (the former `BILLING_SVC_DEPLOYMENT_ISOLATION_PLAN.md` was merged into it on 2026-12-30).
