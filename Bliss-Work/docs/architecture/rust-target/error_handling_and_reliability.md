# Error Handling and Service Reliability

Section 13 of the design brief.

## 1. Unified error model (`bliss-error` crate)

One closed `enum AppError` per the categories below, each mapping to a fixed, machine-readable `code` string and HTTP status — never raw internal exception/library text in a client-visible response (this directly closes BW2-04, AUDIT-VERIFIED: Go's existing `jwtauth.go` builds error JSON by raw string concatenation and inlines `err.Error()` on the authz-reject path, a real, standalone bug where a `"` or `\` in the error text produces invalid JSON).

| Category | Example | HTTP status | Retryable? |
|---|---|---|---|
| Domain error | "org already has an active owner transfer in progress" | 409/422 (per-route, preserved from existing behavior) | No |
| Validation error | Malformed request body | 400 | No |
| Authentication error | Missing/invalid/expired JWT | 401 | No (client must re-authenticate) |
| Authorization error | Valid JWT, insufficient role/stale authz-version | 403 | No |
| Database error | Constraint violation, connection failure | 500 (constraint violations may map to 409/422 per-route) | Connection failures: yes, with backoff; constraint violations: no |
| External provider error | Razorpay/OAuth provider timeout or rejection | 502/504 | Timeouts: yes, bounded; rejections: no |
| Timeout error | Request exceeded its budget | 504 | Depends on idempotency of the underlying operation |
| Retryable error | Transient Redis/Kafka unavailability | 503 | Yes |
| Non-retryable error | Malformed ciphertext, crypto-shredded key | 500 (fails closed, never returns partial data) | No |
| Rate-limit error | Over the configured limit | 429 | Yes, after `Retry-After` |
| Internal error | Unclassified | 500 | No — logged with full internal detail server-side, never exposed to the client |

**Preserve existing public API error responses**: for every route brought to contract depth, the Rust port's error response body must match the existing shape exactly (or the difference is deliberate and documented in that route's migration-gate record) — this is `api_compatibility_architecture.md` §4's error-format row, restated here as the implementation-level contract `bliss-error` exists to enforce uniformly.

## 2. Request cancellation, timeout budgets, retry policy

- Every outbound call (database, Redis, Kafka, internal HTTP, external provider) carries an explicit timeout, matching the existing deliberate-bulkhead pattern already found in the Go crypto client (`KMSKEKProvider`'s 5-second HTTP client timeout, AUDIT-VERIFIED) — ported as the house default for `bliss-crypto`'s Vault client, and as an explicit, per-call-site decision elsewhere (not a single global timeout that fails to account for different operations' different legitimate durations).
- Retry policy: **no retries on non-idempotent financial or database operations** (explicit brief instruction, directly relevant to billing-svc's purchase/webhook/reconciliation paths — AUDIT-VERIFIED, Phase 1 §17 flags this exact risk: "a subtle Rust-port bug causes financial harm, not a crash"). Retries are permitted only for operations proven idempotent (by an idempotency key, a `consumed_events` check, or a naturally-idempotent operation like doc-converter's file conversion).
- Circuit breaking: not introduced as a new system-wide mechanism — the existing bulkhead pattern (small bounded connection pools against slow/unreliable external dependencies, e.g. Vault Transit) already achieves the practical goal (an unreliable dependency cannot cascade into a full outage) without the added complexity of a general circuit-breaker library. Justified only per-dependency if a specific failure mode is found during implementation that the bulkhead pattern alone doesn't address.

## 3. Graceful shutdown and connection draining

Every Rust service implements an explicit shutdown sequence: stop accepting new connections/requests, drain in-flight work up to a bounded timeout, then exit. For ws-gateway specifically, this means `hub.CloseAll()`'s equivalent — close every live WebSocket connection cleanly so clients reconnect elsewhere rather than being dropped abruptly (AUDIT-VERIFIED existing behavior, Phase 1 §14) — ported exactly, not redesigned.

## 4. Background-job cancellation, worker recovery, idempotent processing

- Every `bliss-outbox` poller and Kafka consumer task responds to the shared shutdown signal, finishing its current message/batch before exiting rather than being killed mid-write (preventing a half-written outbox row or a partially-processed Kafka message).
- Worker recovery: a crashed/restarted worker resumes from the `consumed_events`/idempotency-key table state exactly as today — no new recovery mechanism is introduced; the existing one is ported.
- Idempotent processing: every Kafka consumer's handler must be safe to re-run for the same message (covering at-least-once delivery, which Kafka itself provides) — enforced by the `consumed_events` check inside the same transaction as the business effect, per `outbox_and_background_jobs.md` §3.

## 5. What this document deliberately does not do

It does not add retries, circuit breakers, or new resilience mechanisms to paths that don't need them today — matching the brief's explicit caution against indiscriminate resilience engineering. Every mechanism above either ports an existing, working pattern or is justified by a specific, named risk (billing-svc's financial-correctness sensitivity; the Vault Transit bulkhead's already-proven rationale).
