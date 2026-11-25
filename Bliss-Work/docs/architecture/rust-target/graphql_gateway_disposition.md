# GraphQL Gateway Disposition

Section 12.3 of the design brief, and ADR-16's subject in `architecture_decision_records.md`.

## 1. Evaluation (not "remain Node/TS" by default assumption — evaluated against actual requirements)

| Factor | Finding | Source |
|---|---|---|
| Persistent state | None — `graph-gw` owns no database; it is a read-only composition layer | AUDIT-VERIFIED, Phase 1 §4 |
| Write path | Absent — described as read-composition; no mutation-shaped resolvers found in a quick scan (not exhaustively confirmed against `schema.ts`) | AUDIT-VERIFIED (qualified), Phase 1 §10 |
| Replica count | 2 in production (OBSERVED) | AUDIT-VERIFIED, Phase 1 §4 |
| DoS/abuse guards already present | `depthLimit.ts` (query-depth guard) and `persisted.ts` (persisted-query support, closing off arbitrary-query abuse) — both good practice, both VERIFIED present in source | AUDIT-VERIFIED, Phase 1 §4 |
| Ecosystem maturity (Rust vs. Node for this specific role) | `async-graphql` exists for Rust, but per the original audit's own assessment, "the ecosystem is less mature than `graphql-yoga`'s" for this specific read-composition/BFF role | AUDIT-VERIFIED, Phase 1 §17 |
| Test coverage | ~4 Vitest files (`loaders.test.ts`, `resolvers.test.ts`, `metrics.test.ts`, `upstream.resourceLimits.test.ts`) | AUDIT-VERIFIED, Phase 1 §15 |
| Operation enumeration | **Never done in any of 5 phases** — `schema.ts`/`resolvers.ts` never opened for a query/mutation/subscription-by-name count | OPEN, `docs/audits/phase5/graphql_contracts.csv` |

## 2. Decision: retain as Node/TS by default, not migrate in this wave

A GraphQL BFF with no persistent state and no write path gains little from Rust specifically — the brief's own instruction is explicit that the default assumption must not be "every backend-adjacent component must be rewritten in Rust," and this component is the clearest case in the whole catalog where that default would be wrong. The actual, measurable benefits Rust provides elsewhere in this migration (RLS/transaction-scoping fidelity, WebSocket concurrency invariant porting, cryptographic byte-compatibility, financial-correctness in billing-svc) have **no analog** for a stateless, read-only composition layer whose current implementation already has DoS guards, test coverage, and 2-replica production deployment working correctly.

This is **not** a permanent exclusion — if a future, specific requirement emerges (e.g. graph-gw needs to compose over a Rust service's internal gRPC surface in a way `graphql-yoga` handles poorly, or the team standardizes on one language for operational reasons), a Rust port remains available as `async-graphql` matures. The decision here is "not justified now," not "never."

## 3. What should happen regardless of the language decision

The GraphQL operation-enumeration gap (brief's recommended closure item #1, `api_compatibility_architecture.md` §3) is independent of this disposition decision and should happen regardless — opening `schema.ts`/`resolvers.ts` closes `graphql_contracts.csv` entirely and is a bounded, single-file-pair effort (AUDIT-VERIFIED recommendation, Phase 5). This architecture recommends it be done as part of whichever Rust service's migration gate first depends on graph-gw composing over it (most likely auth-svc or task-svc, given their route counts), rather than deferred indefinitely because graph-gw itself isn't migrating.

## 4. Compatibility requirement if graph-gw stays Node/TS while its upstream services migrate to Rust

graph-gw's resolvers call upstream REST services by HTTP — identical to how `apps/web`/`apps/desktop`/`apps/mobile` call them directly. As each upstream service ports to Rust, graph-gw requires **zero code change** as long as that service's HTTP contract is preserved exactly (`api_compatibility_architecture.md`). This is already covered by the compatibility-first mandate elsewhere in this directory; no additional graph-gw-specific contract work is needed beyond that.
