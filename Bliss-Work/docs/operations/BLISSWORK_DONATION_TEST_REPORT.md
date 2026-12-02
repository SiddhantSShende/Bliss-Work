# BlissWork donations: test report (2026-11-28)

Only what was actually executed is claimed. All runs were in **scratch Docker containers** (repo mounted read-only or copied; Postgres 17
and Redis 7 on private networks with memory caps); nothing touched production containers. **No real Razorpay or AEIV call, no real payment,
no real browser.** Razorpay is represented by a stateful stand-in (`services/billing-svc/tests/integration/rzp_fake.py`) that only reports
facts: the code under test must decide everything from them.

## Results
| Suite | Command (scratch) | Result |
|---|---|---|
| billing-svc, all (excluding `test_authz_guard.py`, needs Redis) | `pytest` on `services/billing-svc` | **324 passed, 1 skipped** |
| of which new donation tests | state machine (pure), payments lifecycle, provider events, reconciliation, migration 0012, USD/refund client, contract hints | all pass |
| billing-svc skipped test | `test_donation_contract_vectors.py::test_every_real_aeiv_vector_yields_the_ids_it_names` | **SKIPPED, loudly: AEIV vectors not available** |
| auth-svc unit tree | `pytest tests --ignore=tests/integration` (fork A) | 639 passed |
| auth-svc integration tree | `pytest tests/integration` (fork A) | 638 passed, 2 skipped, 5 errors |
| auth-svc skips | `test_aeiv_vector_compat.py` x2 | **SKIPPED: AEIV vectors not available** |
| auth-svc errors | `test_admin_success_paths.py` (starts its own testcontainers Postgres; no Docker socket in the scratch container) | environmental, unrelated; not rerun |
| auth-svc signing | `tests/test_aeiv_signing.py` incl. Appendix B vectors + 6 new malformed-header cases | pass; new cases fail when the fix is reverted |
| frontend | vitest `SettingsSupport.test.tsx` | 77 passed (fork B reported 91 across donation suites + 26 client-contract tests) |
| frontend | `check-locales.mjs` | 9 locales match English |
| frontend | `tsc` shared, eslint on donation files (fork B) | clean |
| frontend full `packages/app` (fork B, scratch copy) | | 2723 passed, 17 failed in 5 files, none donation related (4 files lack repo-wide inputs in the scratch copy; `Settings.theme.test.tsx` also fails at HEAD) |
| Caddy | `caddy validate` x4 files; WAF run with Coraza/CRS, no network (fork C) | valid; synthetic AEIV-style JSON passes WAF, 2 MB body blocked, `/webhooks/razorpay` 404 |
| CI policy | `scripts/ci/check-rust-first.test.sh` | 11/11 |
| Alerts | `promtool check rules` + unit test (`donations_razorpay_rules.test.yml`) | pass |

## What the billing tests prove (requirement map)
Predefined and custom amounts, integer cents (1, 5, 10, 25, 12.34, 1.01), USD only, min/max, invalid amounts (0, negative, 0.99, 1.001, strings): creation
tests. INR credit-purchase regression: the full existing purchases/reconciliation/readiness suites still pass; INR default and webhook-secret
requirement asserted. Order creation (exact cents, USD, notes `source=blisswork`, no secret in the payload, one order under 6 concurrent
checkouts, ambiguous creation recovered, tampered order refused). Payment verification (valid signature, wrong secret, other order's id,
authorised-only, wrong amount/currency, duplicate callback, Razorpay down). Invalid AEIV signature, expired timestamp, replay, duplicate
event (auth-svc suites + billing duplicate no-op that does not even call Razorpay). Event lies (claims success, Razorpay shows nothing) change nothing.
Foreign orders ignored but kept. Hostile payloads bounded (<= 6 Razorpay calls). Razorpay down => event kept `retry`, 503, later applied by sweep.
Refund (operator only, request is not a refund until Razorpay says `processed`, idempotent key, over-refund, dashboard refund recorded, ambiguous
refund matched by key, refunded never reverts). Dispute open / won / lost and the in-flight race. Reconciliation (missed event recovered once, second
run no-op, recent skipped, missed refund, abandoned cancelled, legacy pending rows and credit purchases never selected and Razorpay never asked,
bounded batch + outage stop + rotation, dry run). Cross-user/cross-org on every donor route. Migration upgrade, constraints, rollback refusal,
rollback + re-apply.

**Mutation checks** (break the code in a scratch copy, the suite must fail): ignoring amount, skipping signature check, event not verified, refund
counted on request, dedupe off, cross-user query, refunded revertible, legacy rows selected, dispute re-read removed, malformed-header fix removed:
all caught by the intended tests (an early "event trusted" mutation was a syntax error and was redone).

## Not run / not proven
* **AEIV real-contract compatibility** (vectors, event names, signing of Razorpay-routed events): not available here. Synthetic envelopes only.
* **Real Razorpay** (order creation response shapes, paging of order payments, refund/dispute payloads, USD enablement) and **real Checkout in a browser** (iframe, CSP, desktop `connect-src`).
* **End-to-end across auth-svc and billing-svc in one stack**: each side is tested against the other's documented contract (matching JSON shape), not run together.
* `test_authz_guard.py` (billing, needs Redis), auth-svc `test_admin_success_paths.py` (needs Docker socket).
* **Rust**: not compiled, not tested; no parity claim.
* Load/soak, and a restore-from-backup rehearsal of migration 0012.
