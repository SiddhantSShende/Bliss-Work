# graph-gw: retained Node/TypeScript (inventory entry 5)

**Disposition: RETAINED_NON_RUST_APPROVED**, with the approval evidence stated honestly: the retention is recorded as the
programme's owner posture in `BLISSWORK_RUST_MIGRATION_MASTER_TRACKER.md` ("retained by current owner posture unless a later decision
changes it") and evaluated in `docs/architecture/rust-target/graphql_gateway_disposition.md` (ADR-16: retain by default, not migrated in
this wave). **No separately signed owner record exists in the repository**; if one is required, the owner should countersign this file.
Nothing in this phase changed `services/graph-gw`.

## Why retained (from the evaluation, not an assumption)
No persistent state, no write path found, a read-composition layer over REST, two production replicas, query-depth and persisted-query guards already
present, and a less mature Rust GraphQL ecosystem for this role. A Rust port remains available if a specific requirement appears.

## Interfaces and dependencies that must stay accounted for
graph-gw calls the upstream REST services over HTTP exactly as the web/desktop/mobile apps do, so each upstream that moves to Rust must keep its
HTTP contract byte-compatible:

| Upstream | Route(s) graph-gw calls (from `src/loaders.ts`, `src/resolvers.ts`) | Config | Rust owner entry |
|---|---|---|---|
| auth-svc | `GET /auth/users` (batched user lookup; forwarded bearer token) | `AUTH_BASE` (required in production, dev default `http://localhost:8001`) | 1 auth-svc |
| messaging-svc | `GET /api/v1/inbox/peers?...` | `MESSAGING_BASE` | 7 messaging-svc |

Also relied on: forwarded `Authorization` bearer semantics (the upstream does the authentication), `X-Request-Id`/`traceparent` propagation
(OpenTelemetry SDK in `src/tracing.ts`), per-upstream resource limits (`upstream.ts`, `upstream.resourceLimits.test.ts`), and Prometheus metrics in
`src/metrics.ts`. Open item independent of the language decision: the GraphQL operations were never enumerated by name
(`docs/audits/phase5/graphql_contracts.csv`); doing so is a bounded read of `schema.ts`/`resolvers.ts`.

## Consequence for the Rust services
auth-svc's `GET /auth/users` and messaging-svc's `GET /api/v1/inbox/peers` response shapes, status codes and error bodies are part of graph-gw's
contract. They are listed in `CROSS_SERVICE_CONTRACT_AUDIT.md` and must be covered by the differential tests of those two services.
