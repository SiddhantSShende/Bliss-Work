# BlissWork technical audit — executive summary

## Scope and confidence

Investigation date: 2026-12-01. This is a read-only static audit of the current checkout. Existing changes and prior audit documents were preserved and were not used as evidence. Local execution was attempted, but `tsc`, `vitest`, `jest`, and `cargo` are unavailable; no dependencies, services, databases, or production endpoints were changed.

Evidence labels: **CONFIRMED** = directly visible in source or command output; **LIKELY** = strong static evidence requiring runtime confirmation; **NOT VERIFIED** = unavailable without a runnable environment or deployment access.

## Overall assessment

BlissWork is a substantial multi-client collaboration platform with a mature operational direction: React/Vite web, shared React domain application, Electron, Expo mobile, Python/Go legacy services, Rust replacements, PostgreSQL, Redis, Kafka, WebSockets, GraphQL read composition, Caddy, Prometheus/Grafana/Loki/Tempo, and Jenkins deployment automation. The repository contains extensive migration and compatibility code, but also a large amount of generated output and parallel legacy/Rust implementations that materially increase release and parity risk.

**Production readiness: conditional / not established.** Static controls for authentication, rate limiting, signed webhooks, internal-route blocking, health checks, immutable deployment tags, and rollback are present. Production readiness cannot be accepted from source inspection because the required typecheck/test/build toolchain is unavailable and live, database, migration, load, backup-restore, and browser checks were not run.

**SEO readiness: not ready for a meaningful public-content SEO program.** The web entry document is a client-rendered application shell with only a generic title; no repository `robots.txt`, sitemap, SSR/SSG/prerender pipeline, route metadata system, or structured-data implementation was found. The public route surface appears to be login/onboarding/invite/private application routes rather than an implemented crawlable marketing/content site.

## Critical blockers before SEO

1. Establish and validate a separate public route architecture and indexability policy; do not expose authenticated application routes to crawlers.
2. Add a verified rendering/metadata/sitemap/robots foundation only after the public route inventory is explicit.
3. Make CI reproducibly provision or validate the JavaScript and Rust toolchains; current local validation cannot run.
4. Complete parity and rollout validation for the Python/Go/Rust service families before increasing public traffic.
5. Validate billing provider boundaries, webhook routing, idempotency, and concurrent transaction behavior against a disposable integration environment.

## Top 20 verified or strongly evidenced issues

| ID | Severity | Status | Issue |
|---|---|---|---|
| SEO-01 | High | CONFIRMED | Web initial HTML has only a generic title and no description, canonical, OG/Twitter, robots, or structured data (`apps/web/index.html:1`). |
| SEO-02 | High | CONFIRMED | No `robots.txt` or sitemap file/generation path was found in the repository. |
| SEO-03 | High | CONFIRMED | Web uses `createRoot` plus browser routing; public content is JavaScript-dependent and no SSR/SSG/prerender path was found (`apps/web/src/main.tsx:85`, `packages/app/src/App.tsx:138`). |
| SEO-04 | High | LIKELY | The shared route table is dominated by authenticated app/admin routes; there is no explicit public marketing/content route boundary (`packages/app/src/App.tsx:173`). |
| REL-01 | High | CONFIRMED | Typecheck cannot execute because `tsc` is missing from the current environment. |
| REL-02 | High | CONFIRMED | Test command cannot execute because `vitest` and `jest` are missing. |
| REL-03 | High | CONFIRMED | Rust validation cannot execute because `cargo` is missing. |
| ARCH-01 | High | CONFIRMED | Python/Go and Rust implementations coexist for core services, creating deployment, parity, and rollback complexity (`services/`, `rust-services/`, `docs/migration/rust/`). |
| ARCH-02 | Medium | CONFIRMED | The repository includes committed/generated build outputs (`apps/desktop/out`, many Rust `target` artifacts), increasing audit noise and artifact drift risk. |
| SEC-01 | High | CONFIRMED | Browser WebSocket authentication uses a query token, requiring edge log redaction; the Caddy config documents this sensitive-token path (`infra/caddy/Caddyfile:18`). Runtime log redaction was not verified. |
| SEC-02 | Medium | LIKELY | CSP allows `style-src 'unsafe-inline'` and broad `connect-src https: wss:` in the HTML meta policy (`apps/web/index.html:33`); effective header policy and nonce strategy were not runtime-verified. |
| SEC-03 | High | NOT VERIFIED | Private/internal route isolation depends on Caddy path matchers and deployment topology; static rules exist, but live edge probing was unavailable (`infra/caddy/Caddyfile:129`). |
| BILL-01 | High | LIKELY | Billing has both legacy Python/Razorpay routes and Rust/AEIV paths; provider ownership and deployment selection require runtime contract verification (`services/billing-svc/app/routes/`, `rust-services/auth-svc/src/routes/billing.rs:279`). |
| BILL-02 | High | LIKELY | Billing relies on multiple asynchronous event/reconciliation paths; duplicate, ordering, and failure behavior needs database-backed concurrency tests, not just static review (`services/auth-svc/app/billing/events.py:291`). |
| DB-01 | High | NOT VERIFIED | Migration/query/index compatibility across Python and Rust implementations could not be executed or checked against PostgreSQL. |
| PERF-01 | Medium | CONFIRMED | The web app is a large shared application with many lazy route modules and heavy dependencies including `exceljs`, `framer-motion`, LiveKit, and QR code support; no current web bundle report was available. |
| PERF-02 | Medium | NOT VERIFIED | LCP, INP, CLS, network waterfalls, memory, and long tasks have not been measured; source inspection cannot supply field/lab metrics. |
| INFRA-01 | Medium | CONFIRMED | Caddy dynamic upstream discovery explicitly does not provide active health probes; it depends on passive failures plus compose healthchecks (`infra/caddy/Caddyfile:52`). |
| INFRA-02 | Medium | NOT VERIFIED | Backup restoration and rollback were not executed; scripts and deployment controls exist but operational evidence is absent. |
| TEST-01 | High | NOT VERIFIED | Critical journeys across auth, organization isolation, billing, WebSockets, attachments, desktop, and mobile lack a completed runnable test result in this environment. |

## Recommended order

P0 security/data/payment/tenant validation → P1 reproducible CI, service parity, deployment and runtime validation → P2 database/query/performance/test debt → P3 cleanup → P4 public SEO architecture and metadata/rendering/sitemap implementation.

## Coverage

The companion coverage matrix defines a weighted method: 30 major subsystem units, 23 inspected directly, 5 partially inspected, and 2 not inspected, yielding **85% static coverage** when partial units count at 0.5; **77% strict coverage** when partial units do not count. Runtime/live coverage is **0% for unavailable live deployment checks** and local execution coverage is limited to command-start failures. This is not a claim that every line was reviewed.
