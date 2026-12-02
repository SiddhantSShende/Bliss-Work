# Billing and business logic audit

## Observed design

The code contains Python billing services and auth billing modules, Razorpay donation routes, Rust auth billing routes, AEIV signed subscription events, handover tokens, subscription state machines, reconciliation, scheduled lifecycle jobs, notification deduplication, and billing migrations.

## Findings

| ID | Severity | Status | Evidence / verification |
|---|---|---|---|
| BILL-01 | High | LIKELY | Two provider families and implementations coexist: Python Razorpay routes and Rust/AEIV billing (`services/billing-svc/app/routes/`, `rust-services/auth-svc/src/routes/billing.rs:279`). Confirm exactly one production webhook owner and edge exposure. |
| BILL-02 | High | CONFIRMED | AEIV webhook path verifies signature over raw body, stores events, commits receipt, and defers processing on failure (`rust-services/auth-svc/src/routes/billing.rs:279-370`). Execute replay/order/concurrency tests. |
| BILL-03 | High | LIKELY | Subscription state, reconciliation, scheduled lifecycle, and notification deduplication span multiple modules and transactions (`services/auth-svc/app/billing/events.py`, `lifecycle.py`, `scheduler.py`, `notify.py`). Verify no double entitlement, missed revocation, or duplicate charge under retries. |
| BILL-04 | Medium | CONFIRMED | Donation handover checks live membership and pending state before issuing a token (`rust-services/auth-svc/src/routes/billing.rs:443-538`). Verify token expiry, reuse, organization changes, and refund transitions. |
| BILL-05 | Medium | NOT VERIFIED | Wallet/credit deductions, invoices, GST, refunds, and concurrent balance updates require database-backed tests; source inventory alone is insufficient. |

No payment provider was contacted and no financial state was changed.
