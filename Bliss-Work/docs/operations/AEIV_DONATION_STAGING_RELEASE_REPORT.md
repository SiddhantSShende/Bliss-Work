# AEIV donation staging release report

**Status: NOT READY for staging sign-off or production release.** The release contract, scope, switch behavior and staging procedure are
documented. Source review and focused unit checks are complete; database-backed integration, Prometheus rule validation and AEIV staging
verification remain outstanding.

## Owner-approved release contract

- BlissWork redirects donors to AEIV-hosted checkout. AEIV is the only payment authority.
- BlissWork owns donation records, history and donation status; donation status does not grant entitlements.
- Subscription checkout, subscription reconciliation and complimentary grants remain unchanged.
- Disputes remain webhook-only in this release. Do not add a dispute pull endpoint.
- Donations have no GST and no sales invoice. Do not change subscription tax or invoice behavior.
- Desktop, mobile, unrelated i18n, external-mail, messaging and other feature work is excluded.

## Worktree isolation

The initial worktree contained **177 changed entries**. It includes donation work alongside unrelated desktop, mobile, i18n, external-mail,
messaging, member-management and other changes. No original entry was discarded, stashed, staged, committed or reverted. No production
configuration was changed, and no production migration, deployment or push was run.

The current worktree is still shared and dirty; this report is a scope boundary, not a clean release branch or patch. Do not deploy from
it. A clean release tree still needs to be assembled from donation-only hunks, with mixed-purpose files reviewed rather than copied whole.
The final worktree contains 178 changed entries: the original 177 plus this report; none are staged.

Donation release candidates in the existing worktree:

| Area | Candidate surfaces |
|---|---|
| Auth/webhook/reconciliation | `services/auth-svc/app/billing/aeiv_client.py`, `events.py`, `reconcile.py`, `billing_svc_client.py`, `donation.py`; `app/jobs/billing_sync.py`; `app/routes/aeiv_webhook.py`, `billing_donation.py`; migrations and rollbacks 0036-0038 |
| Donation records/snapshots | `services/billing-svc/app/donation_queries.py`, `donation_sync.py`, `donation_metrics.py`; donation, confirmation and internal donation routes; migration 0011 and its guarded rollback |
| Web flow/contracts | `packages/app/src/features/SettingsSupport.tsx`, `SettingsDonationParts.tsx`, `settingsSupportValidation.ts`, `packages/app/src/lib/billingHandover.ts`; shared billing API and donation types |
| Operations/tests | `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`; donation and billing-sync Prometheus rules/tests; auth-svc and billing-svc donation/feed integration tests |

These are candidates, not an instruction to include every change in each file. In particular, do not include the unrelated changes under
`apps/desktop`, `apps/mobile`, external-mail, messaging, or unrelated locale strings. Donation-specific UI/localization must be separated
from other changes before any release packaging. Mixed changes in shared auth, billing, settings and observability files also require
hunk-level review.

## Verification results

| Requirement | Result | Evidence / remaining check |
|---|---|---|
| Checkout authority and ownership | Source review supports the approved flow: the browser receives a signed donation hand-over; billing-svc creates and owns the pending record; only verified AEIV events or snapshots apply status. | See `services/auth-svc/app/routes/billing_donation.py` and `services/billing-svc/app/donation_sync.py`. Real AEIV checkout is not tested. |
| Migrations 0036, 0037, 0038 and startup | All three files are in the auth-svc `migrations/` scan. The runner sorts `*.sql`, uses a transaction advisory lock and ledger, and auth-svc calls it during service lifespan. 0036-0038 are additive/idempotent; rollback scripts are outside `migrations/`. | Verified by source inspection in `services/auth-svc/app/db.py` and `app/main.py`. Applying/restarting against scratch Postgres was not completed. |
| Billing migration 0011 and automatic startup | billing-svc startup calls its migration runner, which scans sorted `migrations/*.sql`; 0011 adds donation state/audit fields and preserves legacy Razorpay rows. | Source inspected. Scratch-database migration test remains blocked. |
| Feed checkpoint safety for AEIV 401/404/429/500/503 | `_walk` only enters the page-storage/checkpoint transaction after a successful feed response and usable page. These statuses propagate as `AeivError`; only cursor-specific 400s use the reset path. A recovery test now covers all five statuses and verifies the old cursor remains and the next successful run resumes. | Test added in `tests/integration/test_aeiv_feed_recovery.py`; database-backed run blocked. |
| Webhooks, reconciliation, refunds and disputes with new donations disabled | Added independent `DONATIONS_ENABLED` gates to auth-svc hand-over availability and billing-svc new-record creation. The webhook, event feed, donation snapshot reconciliation, existing-history and internal snapshot paths are not gated. The integration test exercises paid, partial-refund, dispute, pending-snapshot reconciliation and subscription hand-over with the switch off. | Implementation in auth-svc/billing-svc config and donation routes; integration test added but not run. Use this flag on both services to pause new donations. Do **not** disable AEIV's global integration flag or remove AEIV/internal credentials; those break pull reconciliation or event forwarding. |
| Subscription behavior and complimentary grants | No subscription or complimentary-grant schema/logic is changed by the donation gate. The billing-sync donation step remains separate from subscription reconciliation and the lifecycle tick. Existing regression tests cover subscription events and a complimentary grant surviving donation reconciliation. | Source inspected; real-Postgres regression tests remain unrun. |
| Old billing-svc rollback hazard | Operational instructions now say to keep the new billing-svc after any AEIV-owned donation exists and fix forward. Migration 0011's rollback explicitly refuses when AEIV rows exist; it must not be used to erase AEIV status/refund history. | See `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`, rollback section. |
| Prometheus rules/producers | Donation snapshot/rate metrics and billing-sync feed/reconciliation metrics have producers; the existing observability tests assert billing-sync series and webhook rejection counters. The rules and rule tests are present in the worktree. | Two focused metric-producer tests passed. `promtool` is unavailable here, so rule syntax/test files were not checked; staging rule loading/Alertmanager routing is unverified. |
| GST / sales invoice | Documentation now reflects the owner decision: no GST and no sales invoice for donations; subscription invoicing is untouched. No donation GST/invoice producer was found in the inspected service/app surfaces. | The AEIV-side reference `donations.md` still carries `proposed_pending_accountant_review`; the AEIV owner must align its external implementation/status before staging. |
| Staging configuration/instructions | Placeholder-only staging settings and test steps are in `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`. They require staging-only origins/secrets and AEIV Razorpay test credentials. | AEIV must provide the staging endpoints, test credentials and matching signing keys. No real values were written. |

## Checks run

- Focused donation-token contract tests: **23 passed**.
- Focused billing-sync metric producer tests: **2 passed**.
- Auth-svc availability-gate runtime check with its service interpreter: **passed**.
- Billing-svc flag type/runtime check: **passed**.
- Pylance syntax checks: **no syntax errors** in the changed Python sources and tests. Existing unused-`principal` diagnostics in the route files are unrelated to this change.
- VS Code test discovery found no matching test items.
- Database-backed integration suites did not complete: the billing-svc run reached test setup and the local Docker API returned permission denied for `/var/run/docker.sock`; no `TEST_DATABASE_URL` was configured. The first auth-svc invocation used the root venv and failed collection on missing service dependencies. Using the auth service venv allowed the focused unit tests above to run, but the full DB-backed suite was not rerun because Docker access is denied.
- Prometheus rule tests were not run because `promtool` is unavailable.
- No request was made to AEIV staging or production; no database was migrated.

## Staging procedure and remaining blockers

1. Assemble a clean, isolated release tree containing only reviewed donation hunks. Preserve the unrelated work in the existing worktree; do not deploy from the shared dirty tree.
2. Obtain AEIV staging base/page/origin URLs, staging-only matching signing keys, webhook configuration and Razorpay test credentials. Have the AEIV owner align the stale accounting status with the approved no-GST/no-sales-invoice decision. Confirm AEIV has deployed the donation page, order route, pull API and commit-ordered events feed before enabling BlissWork.
3. Use `DONATIONS_ENABLED=true` only in staging for the end-to-end test. Verify the fresh-database migration ledger and schema after service startup, then restart and verify migrations are skipped. Do not run these checks against production.
4. Run both focused integration suites from their service roots with a scratch Postgres (`TEST_DATABASE_URL` pointing only to that scratch database, or the test-container environment when available). Verify the five feed HTTP failures do not move checkpoints; then verify successful retry, webhook delivery, refund/dispute feed recovery and switch-off behavior.
5. Install/use `promtool` in the staging/CI validation environment. Check and test both donation and billing-sync rule files, confirm `/api/v1/rules` contains the expected groups, and verify Alertmanager uses the approved staging receiver.
6. Preserve the webhook-only dispute policy. Monitor AEIV's dispute/webhook delivery and reconcile missed recorded events only through the existing shared feed; BlissWork cannot recover a dispute AEIV never recorded.
7. Before a production release (not authorized by this task), perform read-only checks of current schema versions and legacy donations/grants. Do not roll back billing-svc after an AEIV-owned donation exists; keep the new service and fix forward.

Until blockers 1-5 are closed and the external staging flow is verified, this release is **not staging-sign-off ready**. Production remains explicitly out of scope.
