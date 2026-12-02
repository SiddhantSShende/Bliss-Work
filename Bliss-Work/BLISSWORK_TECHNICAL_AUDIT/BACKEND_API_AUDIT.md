# Backend and API audit

## Architecture

The edge exposes service prefixes for auth, tasks, notifications, messaging, integrations, telemetry, sticky, billing, GraphQL, WebSocket, LiveKit, downloads, and release identity. Python and Rust auth/billing code coexist; Go and Rust messaging/WebSocket code coexist. Shared contracts and migration/parity tests exist, but could not run.

## Findings

| ID | Severity | Status | Evidence / consequence / verification |
|---|---|---|---|
| API-01 | High | CONFIRMED | Multiple service implementations and public route rewrites require version/parity discipline. Verify each deployed service image and contract test against the same database migration level. |
| API-02 | High | CONFIRMED | Caddy explicitly blocks `/internal/`, introspection and direct Razorpay webhook paths (`infra/caddy/Caddyfile:121-150`). This is a strong control, but live bypass probes were not run. |
| API-03 | High | CONFIRMED | Auth Rust middleware includes CORS, body limits, security headers, sensitive/default rate limiting and request IDs (`rust-services/auth-svc/src/middleware.rs:53-69`). Effective behavior across non-Rust services was not proven. |
| API-04 | High | LIKELY | WebSocket bearer tokens are placed in the query string because browser WebSocket APIs cannot set Authorization (`infra/caddy/Caddyfile:18-23`). Redaction, proxy access logs, tracing, and intermediary behavior must be verified end-to-end. |
| API-05 | Medium | CONFIRMED | Billing routes include bounded raw-body webhook handling, signature verification, deferred processing and reconciliation. Failure/retry ordering needs integration execution. |
| API-06 | Medium | NOT VERIFIED | API pagination, timeout/retry, idempotency, transaction boundaries, N+1 behavior, and response contract compatibility were not runtime-tested. |

## Security boundary

Auth code contains explicit origin/CORS and rate-limit controls; Caddy blocks private paths before public proxies. These should be treated as defense-in-depth, not proof of tenant isolation until authenticated cross-organization tests run against a disposable database.
