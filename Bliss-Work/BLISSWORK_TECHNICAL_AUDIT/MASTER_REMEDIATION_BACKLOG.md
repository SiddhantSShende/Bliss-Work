# Master remediation backlog

This backlog is planning guidance from the audit; no remediation was applied.

| Phase | Priority | Work item | Dependencies | Complexity |
|---|---|---|---|---|
| P0 | Critical | Validate tenant isolation/IDOR across every API and service family with disposable PostgreSQL and negative cross-org tests. | Seeded test orgs, auth fixtures | Large |
| P0 | Critical | Prove billing webhook ownership, signature, replay, ordering, idempotency and concurrent entitlement behavior for AEIV/Razorpay. | Provider fakes, DB integration | Large |
| P0 | Critical | Validate WebSocket token redaction in every edge/error/APM log and authorization at gateway/subscription level. | Staging edge and log sink | Medium |
| P1 | High | Make toolchains reproducible and run typecheck, lint, unit, integration, Rust, Go, Python, mobile, desktop and E2E gates. | Pinned Node/Python/Go/Rust/Android/iOS images | Large |
| P1 | High | Complete Python/Go/Rust parity and rollout matrix with migration compatibility and rollback per service. | Runtime environments and representative DB | Large |
| P1 | High | Validate Caddy configuration selection, direct/private route blocking, deep-link fallback, status codes, timeouts and replica failure. | Staging deployment | Medium |
| P1 | High | Execute backup/restore and media recovery drills; document measured RPO/RTO. | Isolated restore host | Medium |
| P2 | Medium | Run query plans/lock tests and tune only evidence-backed indexes/pools. | Representative dataset and telemetry | Medium |
| P2 | Medium | Produce production web bundle budgets and browser profiles for LCP/INP/CLS. | Reproducible build and representative pages | Medium |
| P2 | Medium | Consolidate contracts/error envelopes/pagination and remove duplicate code only after usage analysis. | API inventory and call graph | Large |
| P3 | Low | Artifact hygiene, naming cleanup, TODO triage and dependency pruning. | Passing build/lint and release policy | Medium |
| P4 | SEO | Define public route inventory and private exclusion policy. | Product/content ownership | Small |
| P4 | SEO | Build SSR/SSG/prerender or equivalent public rendering, metadata, canonical, robots, sitemap and structured-data infrastructure. | Public route inventory; P0/P1 stability | Large |
| P4 | SEO | Validate crawlability, redirects, status codes, internal linking and rendered HTML on staging and production. | Running deployment and crawler test matrix | Medium |

Recommended execution order is P0 → P1 → P2 → P3 → P4. SEO work should not outrank security, data integrity, payments, tenant isolation, or production validation.
