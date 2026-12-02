# Audit coverage matrix

## Calculation

Thirty major subsystem units were defined from the requested scope. Twenty-three were directly inspected, five were partially inspected, and two were not inspected in sufficient depth. Weighted static coverage is `(23 + 5×0.5) / 30 = 85%`; strict complete-unit coverage is `23 / 30 = 77%`. Runtime/local execution coverage is limited to attempted command starts; live deployment coverage is 0% because no deployment was available.

## Matrix

| Unit | Representative inspected areas | Status | Validation gap |
|---|---|---|---|
| Web app | `apps/web/src`, `index.html`, Vite config, Dockerfile | Complete static | No browser/build run |
| Shared frontend | `packages/app`, `shared`, `ui`, route table | Complete static | No runtime profile |
| Electron | package/build/preload/main sources and outputs | Partial | IPC/package execution |
| Mobile | package and shared integration surface | Partial | Native builds/device tests |
| GraphQL gateway | package and source inventory | Partial | Gateway runtime/contracts |
| Auth Python | app, billing/security/test inventory | Partial | Integration/DB execution |
| Auth Rust | routes, middleware, config, tests | Complete static | Cargo/Postgres unavailable |
| Billing Python | routes, Razorpay, event/state/lifecycle | Complete static | Provider/DB concurrency |
| Billing Rust | auth billing routes and signatures | Partial | Runtime parity |
| Messaging Go | service/config/store inventory | Partial | Go test/load |
| Messaging Rust | service/source/test inventory | Partial | Cargo/runtime |
| Task service | Python/Rust manifests and tests | Partial | Runtime/query behavior |
| Notification/email | manifests/source/test inventory | Partial | Delivery/queue behavior |
| Integrations | manifests/source/edge routes | Partial | Third-party contracts |
| Telemetry | service, exporters, rules | Partial | Metric/tracing validation |
| Sticky/relay | services, Rust, edge routes | Partial | Cross-node/runtime |
| Doc converter/media | services, Rust, ClamAV references | Partial | Upload/security/load |
| WebSocket | Go/Rust gateway, edge, auth references | Complete static | Live auth/fanout |
| PostgreSQL schema | migrations, indexes/constraints/query markers | Partial | No DB/EXPLAIN |
| Redis | config and rate-limit/cache references | Partial | Latency/failover |
| Kafka/outbox | consumers, outbox, alert rules | Partial | Broker/replay |
| Caddy/WAF/nginx | edge configs and routing | Complete static | Live probes/config checksum |
| Docker/Compose | compose, Dockerfiles, health/dependency references | Complete static | Container execution |
| CI/CD | Jenkins, scripts, Makefile | Complete static | Pipeline execution |
| Observability | Prometheus/Grafana/Loki/Tempo/alerts | Partial | Alert delivery/cardinality |
| Backup/restore | backup/restore scripts and deployment refs | Partial | Restore drill |
| Security | auth, CSP, headers, file paths, edge blocks | Partial | Dynamic testing/scanners |
| Billing/business | subscriptions, donations, reconciliation | Partial | Full financial journey |
| Tests | test inventory and CI stages | Complete static | Toolchain unavailable |
| SEO/public site | HTML, routes, edge, robots/sitemap search | Complete static | Live crawl/render |

## Uninspected or excluded

Generated binaries and dependency internals were not line-audited. No production environment, authenticated data, external provider, database, broker, device, browser, or live URL was accessed. Existing prior audit reports were intentionally excluded as evidence. Exact runtime behavior, field performance, and vulnerability scanner output remain unverified.
