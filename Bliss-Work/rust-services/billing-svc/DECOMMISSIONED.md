# billing-svc (Rust port) is DECOMMISSIONED

The Python service this crate ports is decommissioned and was never deployed from this crate. It has no compose service and no
`docker-compose.rust.d/billing-svc.yml` overlay. The crate is retained, undeployed, until the production decommission sequence in
`BILLING_SVC_DECOMMISSIONING_REPORT.md` is complete. See `services/billing-svc/DECOMMISSIONED.md`.


---

## Update 2026-12-07 (isolation review)

* billing-svc is **not deployed in production's compose any more**, but it still runs in two other places: the two production containers (still up, deliberately left running until an approved retirement) and, on a developer or staging host only, the isolated Razorpay test-mode stack that another session moved into the `billing-staging` profile of `docker-compose.yml` (own Postgres, no Kafka, no production data). The source, Dockerfile and migrations therefore **must stay**.
* `services/billing-svc/.env.staging.example` is not retained by design: the other session is removing it (only four env files are permitted) and folded its variables into `.env.example` as placeholders. It still existed when this note was written.
* Deployment isolation analysis: `docs/billing/BILLING_SVC_DECOMMISSIONING_REPORT.md` (the former `BILLING_SVC_DEPLOYMENT_ISOLATION_PLAN.md` was merged into it on 2026-12-30).
