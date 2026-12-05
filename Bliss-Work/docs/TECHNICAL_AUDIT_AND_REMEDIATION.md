# Technical audit and remediation programme

## Purpose

One reference for (a) the 2026-12-01 static technical audit of BlissWork and its findings by domain, (b) the remediation programme that started from it on 2026-12-04 (Phase 0: baseline, source-only CSP and Electron IPC changes, WebSocket-ticket design), (c) the security-control references operators still use (CSP, Electron IPC sender inventory, production-edge read-only checklist), (d) the SEO position of the web app, (e) the recorded search decision, and (f) the activity-tracking remediation.

## Scope

Read-only static audit of the repository checkout plus the Phase 0 remediation notes. Blockers, verification debt and the cross-cutting engineering backlog live in [ENGINEERING_STATUS.md](ENGINEERING_STATUS.md); this document links rather than repeats them. Auth/authz remediation: [AUTH_AUTHZ_REMEDIATION_PLAN.md](AUTH_AUTHZ_REMEDIATION_PLAN.md). Performance: [PERFORMANCE_REMEDIATION_STATUS.md](PERFORMANCE_REMEDIATION_STATUS.md). Threats and controls: [SECURITY.md](SECURITY.md).

## Status vocabulary used here

Document statuses follow `README.md#documentation-standards` (Implemented / verified · Implemented / unverified · Deployed · Proposed · Rejected · Deferred) plus **Blocked**, **Not implemented**, **Unknown**. Findings add:

| Finding state | Meaning |
|---|---|
| **Open** | seen in source (or declared by the audit), no fix |
| **Mitigated in source** | a control exists in the tree = *Implemented / unverified*; no test or live probe was run |
| **Source change complete / partial — runtime validation Blocked** | Phase 0 edits exist in the working tree, uncommitted, uncompiled, untested, **not deployed** |
| **Blocked** | needs a non-production host, credentials or an authorised operator |
| **Historical** | the audit claim did not reproduce on 2026-12-04 (evidence given) |
| **Deferred** | gated by the programme (e.g. SEO) |

The audit's own evidence labels are kept in a separate column: **CONFIRMED** (visible in source or command output), **LIKELY** (strong static evidence, needs runtime), **POTENTIAL**, **NOT VERIFIED** (needs a runnable environment or deployment access). **No finding is "resolved with test evidence" as of 2026-12-04**; a source-only edit is never "resolved".

---

## 1. Audit method and coverage

- **Date / revision:** 2026-12-01, branch `Prod-Sid`, HEAD `59570c3c` (HEAD is `736ed31b` at consolidation). Read-only, static. Prior audit documents were preserved and deliberately **not used as evidence**.
- **Local execution attempted:** `npm run typecheck` (`tsc: not found`), `npm test` (`vitest`/`jest: not found`), `cargo check --workspace` (`cargo: command not found`). Those three claims were **not reproduced** on 2026-12-04 (see §3.1 and §4.4). No dependency, service, database, or production endpoint was touched; no exploit or destructive test; no secrets reproduced.
- **Overall assessment (audit):** a substantial multi-client platform (React/Vite web, shared React domain app, Electron, Expo mobile; Python/Go legacy services plus Rust replacements; PostgreSQL, Redis, Kafka, WebSocket, GraphQL read gateway, Caddy, Prometheus/Grafana/Loki/Tempo, Jenkins). **Production readiness: conditional / not established** — static controls exist (auth, rate limiting, signed webhooks, internal-route blocking, health checks, immutable tags, rollback) but nothing was run.
- **Recommended order:** P0 security/data/payment/tenant validation → P1 reproducible CI, service parity, deploy/runtime validation → P2 database/query/performance/test debt → P3 cleanup → P4 public SEO architecture.

### 1.1 Coverage matrix (30 units)

Weighted static coverage `(23 + 5×0.5) / 30 = 85 %`; strict `23 / 30 = 77 %`. Runtime / live-deployment coverage **0 %** (only command-start attempts). Not a claim that every line was reviewed; generated binaries and dependency internals were not audited.

| Unit | Static coverage | Validation gap |
|---|---|---|
| Web app; Shared frontend (`packages/app`, `shared`, `ui`) | Complete | browser/build run; runtime profile |
| Electron; Mobile; GraphQL gateway | Partial | IPC/package execution; native builds/devices; gateway runtime/contracts |
| Auth Python; Billing Python | Partial / Complete | integration+DB execution; provider/DB concurrency |
| Auth Rust; WebSocket (Go/Rust gateway) | Complete | cargo/Postgres; live auth/fan-out |
| Billing Rust; Messaging Go/Rust; Task; Notification/email; Integrations; Telemetry; Sticky/relay; Doc-converter/media | Partial | runtime parity, delivery/queue behaviour, third-party contracts, upload/security/load |
| PostgreSQL schema; Redis; Kafka/outbox | Partial | no DB/`EXPLAIN`; latency/failover; broker/replay |
| Caddy/WAF/nginx; Docker/Compose; CI/CD (Jenkins, scripts, Makefile); Tests; SEO/public site | Complete | live probes/config checksum; container execution; pipeline execution; toolchain; live crawl |
| Observability; Backup/restore; Security; Billing/business | Partial | alert delivery/cardinality; restore drill; dynamic testing/scanners; full financial journey |

### 1.2 Finding-ID namespaces collide

Four ID spaces exist; the **topical reports** (§3) are the canonical IDs in this document. The programme's traceability matrix preserved both sets.

| Space | Where | Collision examples |
|---|---|---|
| Topical (SEC-, API-, BILL-, DB-, DESK-, FE-, INFRA-, PERF-, TEST-, CQ-, ARCH-, SEO-) | the per-domain audit reports | canonical here |
| Executive summary (ES) | the audit's top-20 list | ES `SEC-02` = CSP (topical `SEC-04`); ES `SEC-03` = private-route isolation (topical `SEC-02`); ES `ARCH-02` = generated outputs committed (topical `ARCH-04`/`CQ-02`); ES `INFRA-02` = backup/restore (topical `INFRA-03`); ES `BILL-02` = async/reconciliation paths (topical `BILL-03`); ES `TEST-01` = critical journeys not run (topical `TEST-02`); ES `REL-01/02/03` = toolchain missing |
| Product-docs security audit (2026-12-01) | a separate `SEC-01…12` list | `SEC-02` = tenant isolation, `SEC-03` = legacy/Rust parity, `SEC-04` = billing provider behaviour, `SEC-05` = DB migration/restore, `SEC-06` = CSP, `SEC-07` = internal/public route separation, `SEC-08` = Electron IPC, `SEC-09` = upload controls, `SEC-10` = backup/key-rotation evidence, `SEC-11` = public HTML is app-focused (informational); all NOT VERIFIED or CONFIRMED-static, same conclusions as the topical set |
| SEO baseline (2026-12-04) | §8 | `SEO-01…06`, `SEC-01/02`, `OPS-01`, `PERF-01/02`, `BLD-01` have **different meanings** from the audit's `SEO-01…06`/`PERF-01/02` |

### 1.3 Architecture as the audit saw it

Browser/Electron/Expo → Caddy (TLS/WAF/compression) → nginx static shell, `/api/<service>` REST prefixes (auth, tasks, notifications, messaging, integrations, telemetry, sticky, billing), `/ws` → ws-gateway, `/graphql` → graph-gw, `/livekit` → host-networked SFU; services → PostgreSQL (several schemas/DBs), Redis, Kafka, object storage, email providers, Razorpay/AEIV, Microsoft integrations; Jenkins → immutable images → compose. Clients share `@taskboard/app`, `@taskboard/shared`, `@taskboard/ui`. Service families: Python (auth, billing, integrations, notification, task, telemetry, sticky, doc-converter, email-worker), Go (messaging, notification, region-bridge, sticky-relay, sticky, ws-gateway), Rust replacements for most of them, `graph-gw` (GraphQL Yoga + DataLoader). Electron 42 (protocol `taskboard`, ASAR, electron-builder), Expo 57 / RN 0.86. Structure and flows: [architecture/SERVICE_ARCHITECTURE.md](architecture/SERVICE_ARCHITECTURE.md).

---

## 2. Re-check against the tree (2026-12-04)

Cheap checks made while consolidating (no builds/tests/network):

| Claim | Result |
|---|---|
| Generated outputs committed (`apps/desktop/out`, Rust `target`, `apps/web/dist`) | `git ls-files` = **0** for each (gitignored, present on disk only) → Historical |
| `WsClient.ts:350` still sends `?token=` | still true; Go gateway has an `internal/wsticket` package, Rust gateway has no ticket code; edge redaction block present in `Caddyfile.internal` (`replace token REDACTED`) |
| CSP `localhost` in mounted Caddy header | removed from `Caddyfile.internal` line ~297 (`connect-src 'self' https: wss:`); `apps/web/index.html` source meta still lists `http://localhost:* ws://localhost:*` (dev; stripped by the `productionCsp` Vite plugin at build) |
| `/api/system/version` handler absent from `Caddyfile.internal` | still absent (present in `Caddyfile` and `Caddyfile.waf`) → OPS-01 still open |
| `MemberAnalyticsCharts.tsx:9` `i // 2` syntax error (SEO report BLD-01) | **no longer present**: the file now uses `Math.floor(i / 2)`; `tsc`/build not re-run |
| File-sink / attachment-open IPC channels | still use the local main-window identity check (the 7 documented exceptions) |
| No `GIN`/`pg_trgm`/`to_tsvector` in any migration | confirmed (`grep` over `*.sql` = 0) |
| SEO artefacts (`robots.txt`, `routeTitles.ts`, `RouteTitle.tsx`, nginx exact locations, `X-Robots-Tag`, meta robots) | present in the working tree, **uncommitted / untracked**; wired in `App.tsx`; not deployed |

---

## 3. Findings by domain

Columns: audit label as reported 2026-12-01 → **state on 2026-12-04**. "Static" = control seen in source, not exercised. Line numbers are as cited by the audit and may have drifted.

### 3.1 Release / toolchain (ES `REL-*`)

| ID | Sev | Audit | Finding | State 2026-12-04 |
|---|---|---|---|---|
| REL-01 | High | CONFIRMED | `tsc` missing | **Historical — not reproduced.** `tsc` 5.9.3, `vitest`, `jest`, `eslint`, `vite` exist in `node_modules/.bin` (Phase 0 baseline) |
| REL-02 | High | CONFIRMED | `vitest`/`jest` missing | **Historical — not reproduced** (same) |
| REL-03 | High | CONFIRMED | `cargo` missing | **Partially reproduced**: `~/.cargo/bin/cargo` 1.100.0 exists, **not on PATH**; `rust-toolchain.toml` pins 1.100.0. Fix = document PATH (`OPERATIONS.md`); CI image pins 1.100.0 |

### 3.2 Architecture

| ID | Sev | Audit | Finding / consequence | State |
|---|---|---|---|---|
| ARCH-01 | High | CONFIRMED | Python/Go and Rust implementations coexist for core services → deployment, parity, rollback complexity (`services/`, `rust-services/`, `docs/migration/rust/`). Same item as `API-01`, `CQ-01` | **Open.** Fleet carried from earlier reports: 6 services Rust-default on the host-build path, 6 "legacy exception"; the registry path forces legacy images. Running digests not read. **No retirement proposed.** See [migration/rust/MIGRATION_STATUS.md](migration/rust/MIGRATION_STATUS.md) |
| ARCH-02 | High | CONFIRMED | Three edge configs (`Caddyfile`, `.internal`, `.waf`); `.internal` documents a shared-proxy topology; selection is deployment-sensitive | **Mitigated in source**: `docker-compose.prod.yml:313` mounts only `Caddyfile.internal`; `.waf` is the rollback artefact; `Caddyfile.internal.proposed` and `*.bak.*` are inert. Live checksum **Unknown** (E1) |
| ARCH-03 | Med | CONFIRMED | Many prefixes + GraphQL + WebSocket + LiveKit → path/auth/CORS/timeout/observability consistency risk | Open (accepted design) |
| ARCH-04 | Med | CONFIRMED | `apps/desktop/out` and other generated artefacts in the checkout | **Historical — not reproduced** (not tracked; see §2) |
| ARCH-05 | Med | CONFIRMED | GraphQL, sticky, integrations, billing optional at build time (`apps/web/src/main.tsx:63-80`); bundle can build while surfaces are unavailable | = FE-05 |

### 3.3 Backend and API

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| API-01 | High | CONFIRMED | Multiple implementations + public route rewrites need version/parity discipline; verify each deployed image + contract test at the same migration level | = ARCH-01; Open/Blocked |
| API-02 | High | CONFIRMED | Caddy blocks `/internal/`, introspection and direct Razorpay webhook paths (`Caddyfile:121-150`) | **Mitigated in source** (`@introspection`, `@internal`, `@rzdirect` matchers in both site blocks of `Caddyfile.internal`); live probes Blocked (E4) |
| API-03 | High | CONFIRMED | Auth Rust middleware: CORS, body limits, security headers, sensitive/default rate limits, request IDs (`rust-services/auth-svc/src/middleware.rs:53-69`) | Mitigated for Rust auth; other services **Unknown** — needs a contract test per service |
| API-04 | High | LIKELY | WebSocket bearer token in query string (browser WS cannot set `Authorization`) | = SEC-01 |
| API-05 | Med | CONFIRMED | Billing webhooks: bounded raw-body handling, signature verification, deferred processing, reconciliation; failure/retry ordering needs integration execution | Mitigated in source; tests not run |
| API-06 | Med | NOT VERIFIED | Pagination, timeout/retry, idempotency, transaction boundaries, N+1, contract compatibility | Blocked |

Security boundary: Caddy private-path blocking and auth origin/CORS/rate limits are defence in depth, **not** proof of tenant isolation until authenticated cross-organisation tests run against a disposable database.

### 3.4 Billing and business logic

Design observed: Python billing services and auth-billing modules, Rust auth billing routes, AEIV signed subscription events, handover tokens, subscription state machines, reconciliation, scheduled lifecycle jobs, notification de-duplication, billing migrations. No provider was contacted and no financial state changed.

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| BILL-01 | High | LIKELY | Two provider families coexist (Python Razorpay routes; Rust/AEIV, `rust-services/auth-svc/src/routes/billing.rs:279`); confirm one production webhook owner | **Mitigated in source.** Owner = **auth-svc**; Razorpay is owned by AEIV (AEIV relay retained per owner decision). Edge rewrites `/api/v1/integrations/aeiv/billing/webhook` → auth-svc `/v1/integrations/aeiv/billing/webhook` (1 MB body cap, `Caddyfile.internal:182-193`); `/webhooks/razorpay` 404 at edge; billing-svc's direct Razorpay receiver is OFF by default (`services/billing-svc/app/config.py:131`). Python and Rust auth-svc both implement the AEIV route; **which image prod runs is Unknown** |
| BILL-02 | High | CONFIRMED | AEIV webhook verifies signature over the raw body, stores events, commits the receipt, defers processing on failure (`billing.rs:279-370`) | **Mitigated in source; tests exist, not run.** Python: `routes/aeiv_webhook.py` — raw body first; key by `X-AEIV-Key-Id`; HMAC over `t.` + body, ±300 s; 401 stores nothing; `store_event` = `INSERT … ON CONFLICT (event_id) DO NOTHING` (PK `billing_events.event_id`, migration 0033); `_apply` takes `SELECT … FOR UPDATE`; 6 s processing budget; worker retries via `next_retry_at`; statuses include `stale`/`conflict`/`orphaned` |
| BILL-03 | High | LIKELY | Subscription state, reconciliation, lifecycle, notification de-dup span modules/transactions (`events.py`, `lifecycle.py`, `scheduler.py`, `notify.py`) | Blocked (PG). Notification ledger PK `(org_id, kind, dedup_key)` (0033); `uq_org_deletion_live` partial unique index. Verify no double entitlement, missed revocation, duplicate charge under retries |
| BILL-04 | Med | CONFIRMED | Donation handover checked live membership and pending state before issuing a token (`billing.rs:443-538`; Python `billing/donation.py`) | **Closed by removal (2026-12-05).** The donation hand-over route, its tokens' donation purpose and the whole donation feature were removed; the subscription hand-over is unaffected. See [billing/DONATIONS.md](billing/DONATIONS.md) |
| BILL-05 | Med | NOT VERIFIED | Wallet/credit deductions, invoices, GST, refunds, concurrent balances | Blocked (`test_purchases.py` exists, not run; `test_donations.py` was removed with the donation feature) |

Billing ownership: [billing/AEIV_SUBSCRIPTION_INTEGRATION.md](billing/AEIV_SUBSCRIPTION_INTEGRATION.md). Donations are not supported: [billing/DONATIONS.md](billing/DONATIONS.md).

### 3.5 Code quality

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| CQ-01 | High | CONFIRMED | Duplicate service families + parity tooling = large maintenance surface; verify ownership before any cleanup | = ARCH-01; Open |
| CQ-02 | Med | CONFIRMED | Generated outputs/build trees in the checkout | **Historical — not reproduced** |
| CQ-03 | Med | POTENTIAL | Many `TODO`/`FIXME`/migration-status notes; text matches are not proof of dead code | Open; needs call-graph/build verification |
| CQ-04 | Med | NOT VERIFIED | Circular/unused deps, type gaps, unreachable code | Blocked (needs typecheck/lint/build on a host) |
| CQ-05 | Low | CONFIRMED | `task-board` / `@taskboard` naming retained while branding is BlissWork | Accepted; onboarding/traceability cost |

No cleanup was performed.

### 3.6 Database

SQL contains PKs, uniques, FKs, partial indexes and RLS commentary; auth migrations cover sessions, organisations, billing, ownership, audit, outbox. No destructive SQL was run.

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| DB-01 | High | NOT VERIFIED | Python/Rust migration and parity compatibility cannot run (no PG, cargo) — run on empty and representative upgraded DBs | Blocked (T4). Scripts: `scripts/check-migrations*.mjs`, `check-migration-backcompat.mjs` |
| DB-02 | High | LIKELY | Tenant isolation is distributed across org-scoped queries, authz middleware, migrations, services; RLS (`apply_org_isolation`) and negative tests exist but must run for every service | Blocked (T3) |
| DB-03 | Med | POTENTIAL | Event, refresh-token, billing, outbox, timeline queries are concurrency-sensitive; use `EXPLAIN (ANALYZE, BUFFERS)` and lock/deadlock tests; **do not infer missing indexes without plans** | Blocked |
| DB-04 | Med | CONFIRMED | Soft delete, org purge/deletion jobs, event retention, backup scripts; deletion ordering and restore completeness need a disposable restore test | Blocked (`test_org_lifecycle_purge_race.py`, `test_purge_orgs_batch_isolation.py` exist) |
| DB-05 | Med | NOT VERIFIED | Pool limits, isolation level, lock waits, autovacuum, replication, failover | Blocked |

### 3.7 Desktop and cross-platform

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| DESK-01 | Med | CONFIRMED | Electron 42 packaging: separate main/preload/renderer, ASAR, protocol `taskboard`, Windows/macOS/Linux targets, updater (`apps/desktop/package.json`). Test packaged artefacts, not only dev | Blocked |
| DESK-02 | Med | NOT VERIFIED | Preload exposure, navigation, context isolation, window-open policy, IPC sender checks | **Source change partial (54/61 channels) — runtime validation Blocked**; windows themselves: `contextIsolation:true`, `nodeIntegration:false`, `sandbox:true` in all five factories (source-read). See §6 |
| DESK-03 | Med | CONFIRMED | Desktop and web share `@taskboard/app`; `PlatformConfig` selects behaviour; exercise deep links, protocol activation, offline start, WS reconnect | Open (test) |
| DESK-04 | Low | CONFIRMED | Mobile (Expo): keychain, notifications, location, camera/media, LiveKit; builds and permission flows not run | Blocked |
| DESK-05 | Med | NOT VERIFIED | Auto-update signatures, release channels, signing/notarisation, rollback | Blocked regardless of host (needs artefacts + credentials). See [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md) |

### 3.8 Frontend

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| FE-01 | High | CONFIRMED | `apps/web/src/main.tsx:85` mounts one client root; all content needs JavaScript (discoverability/first-render risk for *public* pages) | Accepted for this origin — no public pages (§8); Deferred |
| FE-02 | High | CONFIRMED | `App.tsx:138-172` BrowserRouter + Suspense; deep links need edge fallback and lazy chunks; verify hard refresh and stale-chunk recovery | **Mitigated in source** (stale-chunk recovery present); browser test Blocked |
| FE-03 | Med | CONFIRMED | Explicit error boundaries and lazy loading (positive); chunk sizes/failure not measured | Mitigated; unmeasured |
| FE-04 | Med | CONFIRMED | Heavy dependencies (LiveKit, ExcelJS, Framer Motion, QR, i18n) → bundle/main-thread budgets matter | Blocked (needs build + analyzer). See PERF-01 |
| FE-05 | Med | LIKELY | Optional service bases fall back to `http://localhost:80xx` (`main.tsx:58-80`); production fail-fast covers only `REQUIRED_ENV` | **Source partially confirmed, low.** `apps/web/Dockerfile:101-126` defaults integrations/billing to `/api/...`, so the supported image path is safe; a hand-built bundle with unset vars would target localhost. Option: fail prod builds on any unset base — needs owner OK because sticky/graph are intentionally optional |
| FE-06 | Med | CONFIRMED | No public content route module; routes are auth/admin/onboarding/invite/meeting/mail/settings/private workspace | Confirmed; see §8.3 (0 public routes) |
| FE-07 | Low | CONFIRMED | Accessibility implemented across shared components; no axe/browser matrix result | Open (axe run needed) |
| FE-08 | Med | NOT VERIFIED | Request duplication, re-renders, leaks, layout shift, compatibility | Blocked |

Positive controls: React StrictMode, route-level lazy loading, route/error boundaries, shared zod contracts, React Query, stale-chunk recovery, CSP intent, platform-specific shared code.

### 3.9 Infrastructure and observability

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| INFRA-01 | Med | CONFIRMED | Caddy dynamic upstreams = passive failures + compose healthchecks, no active edge probes (`Caddyfile:52-71`); a wedged replica may take a few requests (= PERF-03) | Open (accepted trade-off); drill on staging only |
| INFRA-02 | Med | CONFIRMED | Observability stack and alert rules exist (security, gateway, billing, event pipeline); delivery/cardinality not exercised | Blocked. See [OBSERVABILITY-ALERTS.md](OBSERVABILITY-ALERTS.md) |
| INFRA-03 | High | NOT VERIFIED | Backup restore, media backup, offsite copy, RPO/RTO, DR | **Blocked — RPO/RTO unverified.** Scripts: `backup-db.sh`, `backup-offsite.sh`, `restore-db.sh`, `restore-test.sh`; see [BACKUPS.md](BACKUPS.md). Never test on prod volumes |
| INFRA-04 | Med | CONFIRMED | Jenkins gates scanning, registry verification, health/smoke, rollback (`Jenkinsfile:250-280`, `:988-1050`); no successful pipeline run | Blocked (never run in a real Jenkins) |
| INFRA-05 | Med | LIKELY | Caddy variants describe different topologies; mount selection is release-critical | = ARCH-02 |
| INFRA-06 | Low | NOT VERIFIED | Container resource limits, startup/shutdown, log retention, trace sampling, metric cardinality | Unknown |

### 3.10 Performance

No field or lab values are claimed; none were measured. Source risk is highest around CSR first render, rich shared bundle dependencies, media/call surfaces, chunk loading. Measure public pages and authenticated journeys separately.

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| PERF-01 | Med | CONFIRMED | Large shared web app (ExcelJS, LiveKit, Framer Motion, i18n, QR, rich media); analyse production chunks/waterfalls | Blocked. 2026-11-25 `dist` facts in §8.2 |
| PERF-02 | Med | CONFIRMED | Caddy `encode zstd gzip` (`Caddyfile:118-120`); deployed compression/cache behaviour not measured | Blocked (staging header check) |
| PERF-03 | Med | LIKELY | Passive upstream failure handling (= INFRA-01) | Open |
| PERF-04 | Med | NOT VERIFIED | LCP/INP/CLS, long tasks, memory, waterfalls, backend p95/p99, DB/Redis latency, Kafka lag | Blocked |
| PERF-05 | Med | POTENTIAL | Org-scoped, event-ordered, paginated, locking query patterns need `EXPLAIN` on representative data | Blocked (no index change without plans) |
| PERF-06 | Low | NOT VERIFIED | Docker CPU/memory limits, startup, pool saturation, media throughput | Unknown |

### 3.11 Security

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| SEC-01 | High | CONFIRMED | WebSocket access tokens as `?token=`; Caddy has explicit query redaction (`Caddyfile:18-31`) | **Open (P0).** Source confirmed: client `WsClient.ts:350`; gateways accept header **or** query (Go `presence_http.go:17`, Rust `ws-gateway.rs:1213-1219`). Redaction block in the mounted `Caddyfile.internal:67-77`: **live state Unknown**; shared nginx 192.168.30.2: **Unknown**. Ticket: **design done; Go gateway implementation source-only/partial; Rust gateway, shared client, edge config, observability rules not started; every shipped client still sends the JWT in the URL; legacy `?token=` still accepted.** Design: [../BLISSWORK_REMEDIATION/WS_TICKET_FINAL_DESIGN.md](../BLISSWORK_REMEDIATION/WS_TICKET_FINAL_DESIGN.md) |
| SEC-02 | High | LIKELY | Public introspection/internal paths blocked at Caddy (`:121-150`); host/path normalisation and alternate encodings not tested | Mitigated in source; live Blocked (E4) |
| SEC-03 | High | NOT VERIFIED | Tenant isolation/IDOR: authz code/tests exist in parts; complete cross-tenant execution unavailable | Blocked (T3) |
| SEC-04 | Med | CONFIRMED | CSP `style-src 'unsafe-inline'` + broad `https:`/`wss:` connect (`index.html:33-35`), **plus** `http://localhost:* ws://localhost:*` found in the production meta CSP and Caddy header | **Localhost removal: source change complete — runtime validation Blocked** (§5). `https: wss:` and `'unsafe-inline'` remain **Open** (need origin/style inventory — owner) |
| SEC-05 | Med | CONFIRMED | Auth: HttpOnly/Secure/SameSite refresh-cookie intent, origin checks, JWT/JWKS verification, rate limiting | Mitigated in source (`test_refresh_cookie*.py`); live header check Blocked |
| SEC-06 | Med | NOT VERIFIED | Dependency vulnerability status (needs the scanners: `scripts/audit-gate*.mjs`; network + approval) | Blocked |
| SEC-07 | Med | CONFIRMED | File/media/document conversion with ClamAV references; size, content-type, decompression-bomb, path, storage isolation need runtime tests | Blocked (ClamAV container healthy in prod, per baseline; upload negative tests on staging) |
| SEC-08 | Med | CONFIRMED | Billing webhooks verify raw-body signatures, idempotent event storage; replay/order/timestamp tolerance/provider mismatch need disposable tests | Mitigated in source (±300 s in `signing.verify_event_signature`); see BILL-02 |

### 3.12 Testing and reliability

Inventory: frontend Vitest, mobile Jest, Python, Go, Rust unit/PostgreSQL tests, k6 loadtests, migration/parity scripts, smoke checks, CI definitions, backup restore scripts.

| ID | Sev | Audit | Finding | State |
|---|---|---|---|---|
| TEST-01 | High | CONFIRMED | Declared validation commands cannot run in the audit environment | **Tool-missing claim Historical (not reproduced).** Real state: the suites were last known **not green** (carried, pre-dating 168+ uncommitted changes — a hint, not a baseline; see §4.4); execution Blocked (no approved host) |
| TEST-02 | High | NOT VERIFIED | Critical journeys (signup/login/refresh/MFA, org isolation/RBAC, invite, billing/webhooks/refunds, task/message/media, WS reconnect, desktop deep links, mobile permissions) lack a passing integration/E2E matrix | Blocked |
| TEST-03 | Med | CONFIRMED | PG-specific, differential, load, smoke scripts exist, no results; distinguish mocked tests from production-like contract tests | Blocked |
| TEST-04 | Med | NOT VERIFIED | Flakiness, duration, coverage, mutation effectiveness | Blocked |
| TEST-05 | Med | CONFIRMED | Jenkins has per-language test stages and smoke/rollback (`Jenkinsfile:450-535`, `:980-1060`); CI never executed | Blocked |

### 3.13 SEO readiness (audit view, 2026-12-01)

Audit status: **blocked for public-content SEO** — one generic title, no description/canonical/robots/OG/Twitter/hreflang/JSON-LD; `createRoot` with no SSR/SSG/prerender/head manager; no `robots.txt`/sitemap; Caddy SPA catch-all with no SEO endpoints. Findings: SEO-01 no metadata infrastructure (High, CONFIRMED), SEO-02 no robots/sitemap (High, CONFIRMED), SEO-03 CSR shell (High, CONFIRMED), SEO-04 no public/private boundary (High, LIKELY), SEO-05 canonicals/redirects/soft-404s (Med, NOT VERIFIED), SEO-06 structured data (Med, NOT VERIFIED). The audit's route policy treats login, MFA, onboarding, invite, reset/verify, admin, workspace, mail, meeting, member, task, analytics and settings as private/transactional.

**Resolution:** the 2026-12-04 baseline (§8) found **zero** public indexable routes, so SSR/SSG/prerender/sitemap/canonical/structured data are **not justified** (backlog item P4 applies only if a public page is ever added). Audit SEO-01/02/04 are *source change complete — not deployed*; SEO-03/05/06 *closed as not applicable to this origin*.

---

## 4. Remediation programme

Companion deliverables not written because they would contain no executed evidence: security, billing, parity, DB, infra, performance, client, test-execution and final reports.

### 4.1 The gating constraint

Almost every acceptance gate (tenant-isolation tests, webhook replay/concurrency tests, migrations, parity, bundle/perf, restore drill) needs PostgreSQL, Kafka, Redis, a build toolchain and CPU/RAM headroom. The agent host `Blisswork-prod` is the **live production VM** (QEMU, ballooned RAM, no swap; MemTotal ≈ 22 GiB); the owner's standing rule (recorded 2026-11-20/28) forbids builds/heavy tests there, and the hypervisor powered it off twice (2026-11-27, 2026-11-28) minutes after parallel build/test load. Phase 1+ therefore needs **(a)** a non-prod dev/CI host or **(b)** an explicit owner waiver for a single, memory-guarded, serial run. Until then the only safe work is reviewed-but-unexecuted source edits (labelled as such). Serial on this host (one agent at a time); parallel only on a separate host with disjoint files. See also [operations/INCIDENTS_AND_HARDENING.md](operations/INCIDENTS_AND_HARDENING.md).

### 4.2 Workstreams and dependencies

Dependency order: **B-1 build host** → C toolchain/CI baseline → everything else; B-1 also unblocks A (tenant isolation, Py + Rust), B (billing webhook tests, Py + Rust) and A2 (WS ticket design), which together with D (owner-run edge probes: SEC-01 redaction, SEC-02 routes) form the P0 gate. E (DB migrations/query plans) and F (frontend/desktop/mobile: IPC sender check, CSP transform) follow C; G (performance) follows C and F; SEO only after P0/P1 gates and an approved route inventory.

| Stream | Owns | Must not be edited concurrently with |
|---|---|---|
| A security | `ws-gateway` (Go+Rust), `WsClient.ts`, auth middleware | other sessions' ws-gateway/auth-svc edits (uncommitted captcha work is in auth-svc) |
| B billing | `auth-svc` billing modules (Py+Rust), `billing-svc` | same auth-svc working-tree changes |
| C CI | `.github/workflows/*`, `Jenkinsfile`, `Makefile`, `package.json` | lockfiles (leave `package-lock.json` alone) |
| D infra | `infra/caddy/*`, `docker-compose.prod.yml` | production recreate = owner action |
| E DB | `*/migrations`, `scripts/check-migration*` | all services' schema owners |
| F clients | `apps/*`, `packages/*` | the 20+ modified files under `packages/app`, `packages/shared`, `apps/desktop` |

### 4.3 Planned first code changes and their status

| # | Change | Status 2026-12-04 |
|---|---|---|
| 1 | **CSP localhost removal (SEC-04)** — Vite `transformIndexHtml` strips loopback sources from the prod meta CSP; same edit in the Caddy files | Source change complete — runtime validation Blocked (§5) |
| 2 | **Desktop IPC sender validation (DESK-02)** — shared trusted-sender policy applied per handler with unit tests; prerequisite: fix the existing desktop test type error | Source change partial 54/61 — runtime validation Blocked (§6) |
| 3 | **Prod-bundle fail-safe (FE-05)** — fail production build on any unset `*_BASE`, except optional sticky/graph | **Proposed**; needs owner decision (Dockerfile defaults protect the supported path) |
| 4 | **WS ticket auth (SEC-01)** — design first; gateway mints/consumes tickets; client falls back to `?token=` during rollout; ship gateway first | Design done; Go gateway source-only (see SEC-01); owner approval of open design items pending |
| 5 | **Toolchain docs/CI (REL-03)** — document `~/.cargo/bin` on PATH; pin npm in CI (Node 22.13 → npm 10); no lockfile change | Not done (docs); CI image already pins Rust 1.100.0 |

Billing/tenant work (streams A/B) is **test-first**: run existing suites, then add only the cases the matrix shows missing. **No billing-rule changes.**

### 4.4 Baseline validation (Phase 0, 2026-12-04, read-only)

Labels: **OBSERVED** (seen this session), **CARRIED** (from an earlier report, not re-run), **UNVERIFIED**.

| Item | Value | Label |
|---|---|---|
| Repo / branch / HEAD | nested checkout inner dir; `Prod-Sid` @ `736ed31b` | OBSERVED |
| Working tree | 168 entries at start (80 modified, 88 untracked incl. ~70 earlier `BLISSWORK_*.md` reports); later 197, now ~340 status lines — others' work, not touched | OBSERVED |
| Concurrent activity | throwaway containers from other sessions (`ws-load-test-*`, `test-pg`, `bliss-itest-*`) | OBSERVED |
| Prod stack | ~35 `task-board-prod-*` containers healthy (2 replicas of auth/billing/task/messaging/notification/telemetry/integrations/sticky/graph-gw) | OBSERVED (`docker ps` only) |

**Toolchain (two audit claims stale):** Node v22.22.1 / npm 9.2.0 (`.nvmrc` 22.13.0; `engines.node >=22.13.0`; no `packageManager`); `tsc` 5.9.3, `vitest`, `jest`, `eslint`, `vite` present; cargo 1.100.0 not on PATH; Python 3.14.4 system with **no pytest**; **no Go**; `caddy`, `k6`, `psql` not installed (Makefile validates Caddy in a container); Docker 29.1.3; Android/Gradle/Xcode not checked. npm 9.2.0 rejects the root `overrides` alias `npm:@stackline/deepmerge@^1.1.0` (**CARRIED**), so `npm ci` is not reproducible on this npm.

**Why no suites ran:** (1) standing owner rule against builds/heavy tests on this host; (2) the task's "local/test-environment validation" authorisation does not override it; (3) an attempt to read the production Caddy container's mounted config/logs (`docker exec`/`docker logs`) was **denied by the sandbox** and not worked around. Every suite is **BLOCKED (not run)** — not "passed", not "skipped".

**Last known suite state (CARRIED, 2026-12-02/03 — pre-dates the uncommitted changes):** frontend app: one test type mismatch + one theme-order test failing; desktop typecheck fails (`BrowserWindow.handlers` in `main-window-lifecycle.test.ts`), production build succeeded; root ESLint fails on the mobile React-Native rule; Python auth refresh-rejection `reason` mismatch; Python task 2 edge-contract tests fail (`VITE_TASK_BASE` prefix); Rust pre-existing fmt differences + 3 strict all-target Clippy lints, auth-svc PG tests 139/141 (2 outbox test-logic failures), Kafka broker tests 11/11 on 3 runs; Redis integration harness broken (cap-drop vs Redis 7.4 wrapper); full Kafka language matrix not run.

**Selected edge configuration (OBSERVED, static):** `docker-compose.prod.yml:313` mounts `infra/caddy/Caddyfile.internal` → `/etc/caddy/Caddyfile`; no other compose file or script mounts a Caddyfile. `Makefile:858-880` `deploy_caddy_validate` validates the mounted file in a container (falls back to `.waf` if the mount can't be parsed). Live checksum **UNVERIFIED**; single-file bind mount + editor write ⇒ container may hold a stale inode until recreated.

**Audit-claim verification:** CONFIRMED in code — SEC-01/API-04, SEC-04 (+ new localhost observation), FE-05 (partial), API-02/SEC-02 (static), BILL-02 (static), ARCH-01/CQ-01, ARCH-02, INFRA-01 (per audit, not re-read). NOT REPRODUCED — REL-01/02, TEST-01 tool-missing; "generated outputs committed". NEW observations — (a) localhost in prod `connect-src`; (b) IPC sender validation not uniform across the (then "~55", actually 61) registrations; (c) ID collisions (§1.2); (d) ~70 earlier `BLISSWORK_*.md` reports overlap this scope and were reused as CARRIED evidence only. UNVERIFIABLE here: everything needing PG/Kafka/Redis, live edge probes, log sinks, backup/restore, browser metrics, devices/native builds, signing.

**Blockers recorded**

| ID | Blocker | Needed |
|---|---|---|
| B-1 | No approved non-prod build/test host | dedicated dev/CI host, or owner waiver with memory/disk guard |
| B-2 | Live edge/log inspection denied | owner-run read-only check of Caddy mount inode and `token=ey` counts (§7) |
| B-3 | Shared `nginx-proxy` 192.168.30.2 not inspectable | owner confirms it does not log query strings for `/ws` |
| B-4 | Python venv / Go / Caddy / k6 / psql absent | CI image or dev host |
| B-5 | npm 9.2.0 vs lockfile alias | pin npm (Node 22.13 ships npm 10) in CI; do not touch the lockfile here |
| B-6 | OAuth/provider test credentials absent | owner (carried BLK-007) |

### 4.5 Reconciliation notes (operator report vs source vs worktree)

- Operator observations reconfirmed against source: toolchain existence (not executed); `out`/`target`/`dist` untracked; compose `:313` Caddy mount; AEIV webhook owner = auth-svc (±300 s, store-first, duplicate ids ignored, row lock on apply); `WsClient.ts:350` `?token=`; prod CSP localhost (then at `index.html:35` and `Caddyfile.internal:274`); web localhost fallbacks mitigated by Dockerfile `/api/...` defaults; five Electron windows hardened, sender checks in some handlers only.
- **Corrections to earlier reports:** the pre-change sender-check split is **23 / 5 / 33** (not 22 / 6 / 33), 61 channels (the matrix once said "dozens"); the WS-ticket change does **not** touch Python/Rust auth-svc (gateways mint/consume tickets).
- **Worktree:** snapshot `.worktree-snapshot-2026-12-04.txt` (169 lines). Phase 0 edited only files that were clean in Git (file list in §5.3 and §6.5). Pre-existing uncommitted changes preserved, not edited: `ipc-auth.ts` (4-line activity-tracker ordering, §10), `main-window-lifecycle.test.ts`, desktop/root `package.json`, `package-lock.json`, many `packages/app` and `packages/shared` files. **Active-session exclusion list (re-reconcile before any later phase):** `rust-services/crates/bliss-outbox*`, `bliss-worker-metrics`, `services/shared/*`, messaging/notification/task/billing/integrations/sticky outbox files, ws-load tooling (`docker-compose.ws-load.yml`, `.env.ws-load`, `rust-services/tools/ws-load*`), `rust-services/Cargo.{toml,lock}`. No commits, stashes, resets or deletions were made.

### 4.6 Phase 0 source-remediation outcome

Environment: live production VM, source edits and documentation only. **Builds/tests run: none. Docker: none successfully run (one attempt, denied by the sandbox before executing, not retried). Production accessed: none. Deployed: no. Committed/pushed: no. Readiness: NOT READY FOR STAGING.** Outcomes: CSP localhost removal — source change complete (§5); IPC sender validation — source change partial 54/61, 7 exceptions (§6); WebSocket ticket — design only at that point (state now: §3.11). Review done: Caddy diffs are one `-`/`+` pair per file; 0 `localhost` left on any Caddy CSP line; the IPC policy table was cross-checked against the registrations by `diff` (61/61); every edited hunk reviewed by reading.

**WS-ticket decisions:** opaque 256-bit single-use ticket, 30 s, minted by the **gateway** (`POST /ws-ticket`, Bearer header, Origin-checked, rate-limited), stored as `wsticket:{sha256}` → `{jwt, …}` in the gateways' existing Redis, consumed with atomic `GETDEL`, stored JWT re-verified at consume (Redis write access cannot forge identity); legacy `?token=` kept behind a flag with a usage metric, then disabled; auth-svc (Python and Rust) **not** changed; JWT-as-ticket and first-message auth rejected. 10 open items (Redis version/ACL, optional value encryption, rate numbers, mobile/Electron header support, Redis-down policy, minimum client versions, `/presence*`/`/turn-credentials` callers, other log-recording intermediaries, IP binding, contract-test ownership) are in the final design document linked from §3.11.

**Tests written, NOT run** (non-prod host required): `apps/web/src/prodCsp.test.ts`, `scripts/ci/check-prod-csp.test.mjs`, `apps/desktop/src/main/ipc-sender-core.test.ts` — never executed, typechecked or linted; treat as possibly failing on first run.

**Residual risks:** (1) all unexecuted source — notably the packaged `senderFrame.url` form and role allow-lists derived from the preload mapping rather than call tracing could make **desktop IPC reject legitimate calls in a packaged build** (largest regression risk; run V9 first on all three OSes; rollback = `git checkout` of the listed files **[WRITE]**, nothing is committed); (2) Caddy files changed on disk, the running edge is unchanged until recreate — an unplanned Caddy restart would load the new file without staging validation (it only removes loopback sources); (3) SEC-01 unresolved; (4) 7 high-privilege IPC channels lack frame/origin validation; (5) P0 isolation/billing/migration claims are static only; (6) the active session keeps modifying outbox/worker/ws-load files.

**Deployment / rollback (not authorised, not performed):** after V1–V10 on a non-prod host: web image build → staging CSP sweep → operator recreates Caddy (**not** reload) **[WRITE]** → verify hash (§7 A) → desktop release via the normal updater channel with the IPC build verified on packaged artefacts. Rollback: revert the commit; recreate Caddy with the previous file **[WRITE]**; previous desktop build via the updater channel. **Next actions:** 1 owner approves a non-prod host or waives the no-build rule with a stop condition; 2 operator runs E1–E3 (§7); 3 on that host V1–V9, then convert the 7 IPC exceptions (V10); 4 owner decides the open WS-ticket items; 5 then T1–T3 serially.

### 4.7 Acceptance gates (current state)

| # | Gate | State |
|---|---|---|
| 1 | No unresolved P0 without approved blocker + compensating control | **Not met.** SEC-01: compensating control (log redaction) exists in source, live state unverified; tenant isolation + billing blocked on B-1 |
| 2 | Cross-tenant negative tests per surface | Not met (tests exist; not run; matrix gaps unwritten) |
| 3 | Webhook signature/replay/order/idempotency/concurrency/recovery | Partly: design verified statically; tests exist; none executed |
| 4 | WS credential exposure eliminated or redacted | Not met (redaction unverified live; nginx unknown) |
| 5 | CI/toolchain reproducible, blockers explicit | Partly: blockers listed (§4.4) |
| 6 | Service ownership/rollback documented, no unproven removal | Partly: matrix carried; digests unread; no removals proposed |
| 7 | Migrations forward-tested | Not met (blocked) |
| 8 | Proxy routing validated against selected config | Partly: selection proven; live probes blocked |
| 9 | Restore tested or marked unverified | Marked **unverified** |
| 10 | Performance claims measured | None made |
| 11 | Web/desktop/mobile regression-tested | Not met (blocked) |
| 12 | SEO not mixed in | Met |

### 4.8 Rollout / rollback principles (every change)

- Edge/compose changes: edit the file, `make deploy_caddy_validate`, owner recreates Caddy **[WRITE]**; rollback = restore the previous file from git + recreate (a single-file bind mount needs recreate, not reload).
- Service changes: image-digest based; keep the previous tag; never change Python/Rust selection as part of a security fix.
- Migrations: expand/contract only; document old/new app compatibility before writing any.
- No deploy, container exec or log read on prod without explicit owner approval.

### 4.9 Finding traceability (condensed)

The programme's matrix mapped every audit ID to evidence, status and next step; the per-ID state is in §3 (the later vocabulary supersedes the matrix's OPEN-CONFIRMED / MITIGATED / NOT REPRODUCED / BLOCKED / DEFERRED / NEEDS-DESIGN). Next steps not already stated in §3:

- **SEC-01:** owner recreates Caddy so the mounted inode is current and confirms redaction (B-2); confirm nginx does not log the query (B-3); replace the query token with a single-use short-TTL ticket while keeping the `Authorization`-header path for Electron/mobile; tests: gateway rejects expired/reused tickets and cross-tenant subscribe (extend `authz_e2e_test.go`).
- **SEC-03 / DB-02 / TEST-02:** run existing suites first (auth `tests/integration/test_rls_isolation.py`, org-scoping tests in task/sticky/billing/integrations, Rust pg tests in auth-svc), then write a **per-endpoint cross-org matrix** (guessed IDs, bulk, search, export, WS topic) for each of the 9 services; Python **and** Rust must both pass since both are selectable.
- **BILL-01…05:** record which auth-svc image (Python/Rust) prod runs and its digest; verify cross-replica concurrent delivery of one `event_id`, crash between store and process, out-of-order versions, Python↔Rust vector parity; add only cases existing tests lack; no billing-rule changes. Test files: see T1/T6 below.
- **ARCH-01 / API-01 / CQ-01:** produce a service parity/rollout matrix after reading `.deploy/rust-active` and running digests (read-only `docker ps`/`inspect`, owner approval); **no retirement**.
- **ARCH-02 / INFRA-05:** owner-run checksum compare + route probe matrix (`/internal/x`, `/metrics`, `/openapi.json`, `/docs`, `%2e`/`//` variants, `/webhooks/razorpay`).
- **TEST-01 carried failures:** fix the 6 red items (§4.4) on a dev host; **no threshold lowering**.
- **REL-03:** document `~/.cargo/bin` on PATH in `OPERATIONS.md`.
- **P2/P3 (DB-01/03/04/05, PERF-*, FE-04/08, SEC-06/07, DESK-*, CQ-*):** all need a dev host or staging: migration scripts on empty + upgraded PG; `EXPLAIN (ANALYZE, BUFFERS)` on representative data (no index changes without plans); `vite build` + analyzer; staging header/alert/upload checks; the audit gate (`scripts/audit-gate*.mjs`, needs network + approval); packaged desktop builds (**no signing claims**); cleanup last, in separate commits.

### 4.10 Blocked-validation register

Every item is **NOT RUN — NON-PRODUCTION HOST REQUIRED** (or needs an authorised operator). Existing tests that "match" a finding are **not evidence of a pass**.

**Global prerequisites — required in writing before §T/V items run** (technical reachability is not authorisation); run P0 suites **serially**.

| # | Prerequisite | Status |
|---|---|---|
| P1 | Host identity + written confirmation it is **not production** and holds **no customer data** | MISSING |
| P2 | CPU/RAM/disk/swap figures, enforced resource limits, stop condition (e.g. abort when MemAvailable < X) | MISSING |
| P3 | Isolated Docker daemon/context (not the prod daemon) | MISSING |
| P4 | Disposable Postgres + Kafka (+ Redis) with a documented reset procedure | MISSING |
| P5 | Pinned toolchains: Node 22.13 + npm 10, Python (venv + pytest), Go, Rust 1.100.0, Android/Gradle, Xcode | MISSING (Go, pytest, caddy, k6, psql absent; cargo not on PATH) |
| P6 | Test-only payment secrets and sandbox endpoints (AEIV test mode, Razorpay test keys); OAuth test credentials (BLK-007) | MISSING |
| P7 | Permitted network access (package/image registries) | UNKNOWN |
| P8 | Backup/reset procedure for the environment itself | MISSING |
| P9 | Named environment owner | MISSING |

**Authorised-operator items (production edge, read-only):** E1 running Caddy mount + content hash vs `Caddyfile.internal`; E2 count of unredacted `token=ey` in Caddy log sinks; E3 nginx 192.168.30.2 logging of `/ws` query strings; E4 live probes of blocked paths (`/internal`, `/metrics`, `/docs`, `/webhooks/razorpay`). Procedure: §7.

**P0 validation (non-prod host)**

| ID | Validation | Existing tests (not run) | Unblock |
|---|---|---|---|
| T1 | **AEIV webhook (auth-svc):** invalid signature; timestamp at −301/−300/+300/+301 s; unknown key id; duplicate event id; out-of-order versions (stale/conflict); concurrent delivery on two replicas; crash after store/before process then retry; worker reprocess; idempotent entitlement; refund/revocation consistency | `tests/test_aeiv_signing.py`, `tests/integration/test_aeiv_billing.py`, `test_aeiv_feed_replay.py`, `test_aeiv_feed_recovery.py`, `test_aeiv_vector_compat.py`, `test_billing_lifecycle.py`, `test_billing_seats.py`, `tests/test_billing_state_machine.py`; Rust mirror `rust-services/auth-svc/tests/postgres/billing.rs`; simulator `tests/aeiv_sim.py` | P1–P6; run Python **and** Rust; add only gaps (cross-replica concurrency, crash/restart) |
| T2 | Python↔Rust webhook parity (same vectors, same outcomes) | `test_aeiv_vector_compat.py` | as T1 |
| T3 | **Tenant isolation / IDOR** per service (auth, billing, task, messaging, notification, integrations, sticky, telemetry, graph-gw): guessed ids, nested resources, bulk/search/export, async jobs, GraphQL, object/media, **WebSocket topic/subscription**; RLS and pooled-connection context leakage; background workers' explicit tenant context | `tests/integration/test_rls_isolation.py`, org-scoping tests, `ws-gateway authz_e2e_test.go`, Rust pg tests | P1–P5; seeded disposable orgs; run existing first, then write missing per-endpoint cases (Py and Rust) |
| T4 | Migration forward-test (empty and upgraded DB; Python vs Rust schema assumptions; lock duration); rollback notes | `scripts/check-migrations*.mjs`, `check-migration-backcompat.mjs`, `test_migration_lock.py` | disposable PG |
| T5 | WebSocket ticket integration — only after the design is approved and implemented | none yet | implementation + Go/Rust gateways + Redis |
| T6 | Wallet/GST/refund concurrency | `billing-svc/tests/integration/test_purchases.py` | disposable PG; AEIV test mode |
| T7 | Kafka/outbox delivery, retries, poison messages, DLQ | outbox suites (active session's domain) | coordinate with the active outbox work |

**Validation owed for the Phase 0 source changes (run on the approved host)**

| ID | Validation | Command | Covers |
|---|---|---|---|
| V1 | Web typecheck (includes `vite.config.ts`, `prodCsp.ts`) | `npm run typecheck -w @taskboard/web` | CSP |
| V2 | Web unit tests | `vitest run apps/web/src/prodCsp.test.ts` | CSP |
| V3 | CI script tests + real-repo check | `node --test scripts/ci/check-prod-csp.test.mjs` ; `node scripts/ci/check-prod-csp.mjs` | CSP |
| V4 | Production build + built-HTML check | `npm run build -w @taskboard/web` with prod env, then `node scripts/ci/check-prod-csp.mjs --dist` | CSP |
| V5 | Caddy syntax | `make deploy_caddy_validate` | CSP |
| V6 | Browser CSP-violation sweep on staging (login, API, WS, call, Razorpay, attachments) | manual/Playwright | CSP |
| V7 | Desktop typecheck (carried failure: `BrowserWindow.handlers` in `main-window-lifecycle.test.ts`) | `npm run typecheck -w @taskboard/desktop` | IPC |
| V8 | Desktop unit tests incl. `ipc-sender-core.test.ts`, `harden.window-open.test.ts`, `file-sink.test.ts`, `attachment-open.test.ts`, `quit-flow.test.ts` | `vitest run` in `apps/desktop` | IPC |
| V9 | **Packaged-build smoke on Windows, macOS, Linux:** every window opens; main renderer works (login, refresh token, prefs, attachments, calls); sticky note + sticky chat actions; meeting window join/leave; quit flow; **no `[security] ipc … rejected` lines in normal use**; `senderFrame.url` form accepted on each OS | manual | IPC |
| V10 | Convert the 7 exception channels (`file-sink.ts`, `attachment-open.ts`) after giving their tests a trusted-event fixture | code + V8 | IPC |

**Blocked regardless of host:** signing/notarisation/updater integrity; live payment provider behaviour; mobile native builds/devices; backup restore drill (RPO/RTO stay **unverified** until done on an isolated restore host); Core Web Vitals/load; SEO live verification.

**Unblock procedure:** 1 receive P1–P9 in writing; 2 record host facts and the stop condition; 3 provision pinned toolchains and record exact versions; 4 reset disposable data stores; 5 run T1/T2 then T3 serially, capturing command, exit code, versions, summary; 6 then V1–V10; 7 only then mark a finding **resolved with test evidence**, attaching the run record.

---

## 5. CSP remediation — production localhost origins

**Status: Source change complete — runtime validation Blocked. Not deployed, not tested, not resolved.** The live edge header does not change until an authorised operator recreates the Caddy container.

### 5.1 Where CSP is declared

| # | Declaration | File | Enforced where | Localhost before → after |
|---|---|---|---|---|
| 1 | `<meta http-equiv>` CSP of the SPA shell | `apps/web/index.html` (~line 39) | browser, every page load | yes → **kept in source** (dev server needs it), **stripped from the production build output** by the `productionCsp` plugin |
| 2 | `header Content-Security-Policy` on the SPA catch-all (`:8088`, i.e. app.blissworknetwork.com) | `infra/caddy/Caddyfile.internal` (~297) — **the mounted file** | edge response header | yes → no |
| 3 | Same header, rollback/alt configs | `infra/caddy/Caddyfile`, `Caddyfile.waf` | only if mounted (rollback) | yes → no (identical to #2 so a rollback does not reintroduce it) |
| 4 | Marketing-site CSP (`blissworknetwork.com`) | `Caddyfile.internal` (~479) | edge header | no (`connect-src 'self'`) — unchanged |
| 5 | Dev-only call UI preview shell | `apps/web/call-preview.html` | dev server only; not a Vite build input | yes → unchanged (legitimately dev-only) |
| 6 | Inert proposal | `infra/caddy/Caddyfile.internal.proposed` | not mounted | unchanged (deliberately not edited) |
| 7 | API-service response CSPs | `services/*/middleware`, `attachments_media.go` | API responses (`default-src 'none'`…) | no — unchanged |
| 8 | Desktop renderer pages | `apps/desktop/src/renderer/*.html` | — | no `connect-src … localhost` found; separate policy |

**Both #1 and #2 apply at once**: browsers enforce every delivered policy and a request must satisfy all, so effective `connect-src` is the intersection; removing localhost from only one would not close the hole.

### 5.2 Required production origins (from source)

| Need | Evidence | Covered by |
|---|---|---|
| Same-origin REST/WS/GraphQL/presence/TURN/LiveKit | every production base is origin-relative: `.env.prod.example:350-356` (`/api/auth`, `/api/tasks`, …, `VITE_WS_URL=/ws`), `apps/web/Dockerfile:101-109`; resolved by `apps/web/src/resolveBase.ts` | `'self'` and `wss:` |
| Split-host deployments with absolute URLs | `Dockerfile:92-96` (`--build-arg VITE_AUTH_BASE=https://…`) | `https:`/`wss:` — **left as-is** |
| Razorpay Standard Checkout | `script-src https://checkout.razorpay.com`; `frame-src https://api.razorpay.com https://checkout.razorpay.com` | unchanged |
| Third-party `https:` fetches by the client | grep of `packages/*/src`, `apps/web/src` found only `checkout.razorpay.com`, `wa.me` (link), `www.google.com` (not traced; covered by `https:` either way) and test fixtures | `https:` (not narrowed) |

**Retained and NOT narrowed:** `https:` and `wss:` (dependency: complete runtime-origin inventory — presigned attachment URLs from object storage, any split-host API host, LiveKit if ever off-origin — **owner**); `style-src 'unsafe-inline'` (framer-motion/sonner inline styles; needs a style audit).

### 5.3 What changed

| File | Change |
|---|---|
| `infra/caddy/Caddyfile.internal` (mounted), `Caddyfile`, `Caddyfile.waf` | one line each: `connect-src 'self' https: wss: http://localhost:* ws://localhost:*;` → `connect-src 'self' https: wss:;` (verified by diff: one `-`, one `+` per file) |
| `apps/web/src/prodCsp.ts` (new) | pure functions: remove loopback sources (`localhost`, `127.0.0.1`, `[::1]`, `0.0.0.0`, any `http(s)/ws(s)` scheme, optional port) from CSP `<meta>` tags; detect a loopback-baked build; never adds or widens a source |
| `apps/web/vite.config.ts` | `productionCsp(mode)` plugin: `apply: "build"`, `mode === "production"` only (same gating as `requireServiceUrls`); strips in `transformIndexHtml` (`order: "post"`); **throws** if any survive. **Exception:** if any `VITE_*_BASE`/`VITE_*_URL` is an absolute loopback URL (local docker-compose bundle) it leaves the policy untouched and warns. Dev server untouched |
| `apps/web/index.html` | comment only (policy string unchanged in source) |
| `apps/web/src/prodCsp.test.ts` (new) | Vitest: loopback detection, never-widens property, idempotence, attribute orders, multiple metas, env detection — **NOT RUN** |
| `scripts/ci/check-prod-csp.mjs` (new) | static regression check: (1) mounted Caddyfile + `Caddyfile` + `Caddyfile.waf` have no loopback source in any CSP header; (2) `vite.config.ts` still wires `productionCsp(mode)`; (3) with `--dist`, built `apps/web/dist/index.html` meta CSP is clean. No network, no Docker |
| `scripts/ci/check-prod-csp.test.mjs` (new) | `node:test` incl. a run against the real repo; picked up by Jenkins' existing `node --test scripts/ci/*.test.mjs` (`Jenkinsfile:516`) — **NOT RUN** |

Not edited on purpose: `call-preview.html`, `Caddyfile.internal.proposed`/`*.bak.*`, `package.json` (other sessions' uncommitted changes — the checker is run as `node scripts/ci/check-prod-csp.mjs`), `Jenkinsfile`, Dockerfile. Review: regex covers lookalike hosts correctly (`https://localhost.evil.example` is not treated as loopback and is not removed); idempotent; the stripped policy is re-joined with `"; "`. Vite 6.4.5 supports the object-form `transformIndexHtml` hook (≥ 4.4).

### 5.4 Validation outstanding

V1–V6 in §4.10. For V6 also check both domains (`app.blissworknetwork.com`, `communication.rnrtechs.com`): in `Caddyfile.internal` only two `Content-Security-Policy` header lines exist (SPA on `:8088`, marketing), so by `grep` the `communication.rnrtechs.com` block sets no SPA CSP header and the meta tag is its only policy there (not verified against the live edge).

### 5.5 Deployment note (not authorised)

`docker-compose.prod.yml:313` bind-mounts the single file; an editor write replaces the inode, so a running Caddy keeps the old content until the container is **recreated** (not reloaded). A restart for another reason would pick up the new file without staging validation (safe — it only removes loopback sources). Rollback: `git checkout -- infra/caddy/Caddyfile.internal` **[WRITE]** + recreate **[WRITE]**. The web bundle change takes effect only on the next web image build.

### 5.6 Residual risk

Runtime effect in real browsers unverified; any undocumented feature talking to a loopback service from the production web app would now be blocked (none found in `packages/app`, `packages/shared`, `apps/web/src` — only dev-time fallbacks in `main.tsx`, overridden by the Dockerfile with `/api/...`); `https: wss:` and `'unsafe-inline'` remain → SEC-04 stays **source partially confirmed / open**.

---

## 6. Electron IPC sender inventory and validation (DESK-02)

**Status: Source change partial (54 of 61 channels) — runtime validation Blocked.** Nothing compiled or run. Seven channels remain documented exceptions. Scope: every `ipcMain` registration in `apps/desktop/src/main`, every `contextBridge` surface in `apps/desktop/src/preload`, the five `BrowserWindow` factories.

### 6.1 Counts

| Item | Count |
|---|---|
| `ipcMain.on/handle/once` registrations in `src/main` (non-test) | **61** (all unique; policy table lists the same 61 — compared by `diff`) |
| Registration wrappers | `register*Ipc(deps)` in 8 files; `fromMainWindow` (3 definitions: `index.ts`, `file-sink.ts`, `attachment-open.ts`) |
| `BrowserWindow` creations | **5**, each followed by `hardenWindow(win, label)` (main, meeting, meeting-invite, sticky, sticky-chat) |
| `contextBridge.exposeInMainWorld` surfaces | **5**: `taskboard` + `chatSticky` (main preload, loaded by the **main AND meeting** windows), `sticky`, `stickyChat`, `meetingInvite` |
| Other renderer→main paths | none found (no `ipc-message`, `MessageChannelMain`, `sendSync`); `ws-process.ts` is a `utilityProcess` driven by main-side code |
| Sender check **before** | **23** main-window identity only · **5** own-window identity only · **33** none · **0** frame/origin/destroyed validation |
| After (by source) | **40** `trustedOn`/`trustedHandle`, **12** via the strengthened shared `fromMainWindow` (`ipc-auth.ts` ×5, `ipc-prefs.ts` ×5, `ipc-incoming-call.ts` ×2), **2** direct `isTrustedSender` in removable one-shot listeners, **7 exceptions** |

### 6.2 Window → preload → reach

| Window (role) | Loads | Preload | Bridge | Notes |
|---|---|---|---|---|
| `main` | `file://…/renderer/index.html` (dev: `ELECTRON_RENDERER_URL`) | `preload/index.js` | `taskboard`, `chatSticky` | holds the session |
| `meeting` | the **same** `index.html` with a query (`meeting-window-manager.ts:216`) | same as main | `taskboard`, `chatSticky` | runs the full app; must NOT reach secrets |
| `meeting-invite` | `meeting-invite.html` | `meeting-invite.js` | `meetingInvite` | |
| `sticky` | `sticky.html` | `sticky.js` | `sticky` | |
| `sticky-chat` | `sticky-chat.html` | `sticky-chat.js` | `stickyChat` | |

All five: `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true` (source lines per the Phase 0 baseline). `harden.ts` already blocks `window.open`, off-origin `will-navigate`, `<webview>`.

### 6.3 Trust policy (`ipc-sender-core.ts`)

A message is accepted only if **all** hold; any failure → denied (fail closed), logged as channel + reason code + window role (throttled 1/s per channel+reason; **never** payload, URL or token):

1. `event` and `event.sender` are well-formed; `sender.isDestroyed()` is false (a throwing `isDestroyed` counts as destroyed).
2. The sender webContents has a **registered role** (registered in `hardenWebContents()` from the window label); unknown → rejected.
3. The role is in the channel's allow-list in `IPC_CHANNEL_ROLES` (central table); a channel absent from the table is rejected for everyone (the typed wrapper makes that a compile error).
4. `event.senderFrame` exists (null once destroyed/navigated; the code **never** falls back to the webContents' current URL).
5. The frame is top-level (`senderFrame.parent` null/undefined) — **subframes rejected**.
6. The frame URL is trusted: `file:` whose decoded path is inside the renderer directory (path-boundary compare, `%2e%2e` safe), or the exact `ELECTRON_RENDERER_URL` origin **only when `!app.isPackaged`**. Untrusted: `taskboard://`, `http(s):` in a packaged build (**localhost not trusted in production**), `data:`, `blob:`, `about:`, other `file:` paths, malformed URLs.

Allow-lists follow the preload exposure and keep every previously main-only channel main-only. Main-preload channels with no prior restriction are `main`+`meeting` (meeting windows load the same preload and run the app; narrowing to `main` would be an untestable behaviour change). Denial: `trustedOn` drops the message; `trustedHandle` resolves to the channel's neutral value where the old handler had one (`task:pin` → `{ok:false,reason:"invalid",pinned:[]}`, `task:list-pinned` → `[]`, `sticky:list-pinned-chats` → `[]`), otherwise rejects with the generic `IPC sender not permitted` (no payload). Existing neutral-return denials in `fromMainWindow`-guarded handlers are unchanged.

### 6.4 Inventory

**Priv:** C critical (secret) · H high (acts as the user / reaches OS or disk) · M medium · L low. **Before:** `main-id` = main webContents identity only; `own-id` = owning window identity; `none`. **After:** `W` = `trustedOn`/`trustedHandle` (role + frame + origin); `FM` = shared `fromMainWindow()` delegating to full validation; `D` = direct `isTrustedSender()` in a removable one-shot listener; `X` = **exception** (§6.6). Payload validation is what the handler already did (unchanged).

| # | Channel | Registered in | Allowed window(s) | Priv | Payload validation (existing) | Before | After |
|---|---|---|---|---|---|---|---|
| 1 | auth:token | ipc-auth.ts | main | H | string\|null, `userIdFromToken` | main-id | FM |
| 2 | auth:refresh-token | ipc-auth.ts | main | **C** | none (returns the refresh token) | main-id | FM |
| 3 | auth:set-refresh-token | ipc-auth.ts | main | H | non-empty string or null | main-id | FM |
| 4 | activity:drain | ipc-auth.ts | main | M | none | main-id | FM |
| 5 | activity:os-input | ipc-auth.ts | main | M | none | main-id | FM |
| 6 | notifications:get-desktop-enabled | ipc-prefs.ts | main | L | none | main-id | FM |
| 7 | notifications:set-desktop-enabled | ipc-prefs.ts | main | L | `=== true` | main-id | FM |
| 8 | screenshot-protection:get-enabled | ipc-prefs.ts | main | M | none | main-id | FM |
| 9 | screenshot-protection:set-enabled | ipc-prefs.ts | main | M | `=== true` | main-id | FM |
| 10 | locale:set | ipc-prefs.ts | main | L | string accepted by `setMainLocale` | main-id | FM |
| 11 | incoming-call:show | ipc-incoming-call.ts | main | M | caller string, media enum | main-id | FM |
| 12 | incoming-call:close | ipc-incoming-call.ts | main | L | none | main-id | FM |
| 13 | meeting-invite:show | ipc-meeting.ts | main | M | callId/title strings | main-id | W + FM |
| 14 | meeting-invite:dismiss | ipc-meeting.ts | main | L | callId string | main-id | W + FM |
| 15 | meeting-invite:act | ipc-meeting.ts | meeting-invite | M | callId, action enum; `currentWindow().webContents === sender` | own-id | W (+ own-id kept) |
| 16 | meeting-invite:ready | ipc-meeting.ts | meeting-invite | L | callId; own-id kept | own-id | W |
| 17 | meeting-window:open | ipc-meeting.ts | main, meeting | M | callId, media enum | none | W |
| 18 | meeting-window:hangup | ipc-meeting.ts | main, meeting | M | callId string | none | W |
| 19 | meeting-window:status | ipc-meeting.ts | meeting | L | object with string callId; sender ∈ meeting windows (kept) | own-id | W |
| 20 | meeting-window:close-ready | meeting-window-manager.ts | meeting | L | none; `sender === win.webContents` (kept) | own-id | D |
| 21 | app:quit-ready | index.ts | main, meeting | L | none; `targets.includes(sender)` (kept) | own-id | D |
| 22 | rtc:send | index.ts | main, meeting | M | object with string `type` | none | W |
| 23 | window:title-bar-theme | ipc-window-theme.ts | main | L | two strings ≤64; sender window === main (kept) | main-id | W |
| 24 | window:title-bar-zoom | ipc-window-theme.ts | main | L | none; main-window compare (kept) | main-id | W |
| 25 | shell:open-external | ipc-system.ts | main, meeting | **H** | `safeExternalUrl` allow-list | none | W |
| 26 | billing:open-handover | ipc-system.ts | main, meeting | **H** | `billingHandoverUrl` origin allow-list | none | W |
| 27 | app:version | ipc-system.ts | main, meeting | L | none | none | W |
| 28 | app:check-updates | ipc-system.ts | main, meeting | M | none | none | W |
| 29 | geo:precise | ipc-system.ts | main, meeting | L | none | none | W |
| 30 | geo:open-settings | ipc-system.ts | main, meeting | M | none (fixed OS URL) | none | W |
| 31 | media:open-camera-settings | ipc-system.ts | main, meeting | M | none (fixed OS URL) | none | W |
| 32 | media:open-microphone-settings | ipc-system.ts | main, meeting | M | none (fixed OS URL) | none | W |
| 33 | task:pin | ipc-sticky-tasks.ts | main, meeting | M | non-empty string | none | W (neutral deny) |
| 34 | task:list-pinned | ipc-sticky-tasks.ts | main, meeting | L | none | none | W (neutral deny) |
| 35 | sticky:pin-chat | ipc-sticky-chat.ts | main, meeting | M | `isChatStickyBootstrap` | none | W |
| 36 | sticky:unpin-chat | ipc-sticky-chat.ts | main, meeting | M | non-empty string | none | W |
| 37 | sticky:list-pinned-chats | ipc-sticky-chat.ts | main, meeting | L | none | none | W (neutral deny) |
| 38 | task:intent | ipc-sticky-tasks.ts | sticky | **H** (acts as user) | `isTaskIntent` | none | W |
| 39 | sticky:unpin | ipc-sticky-tasks.ts | sticky | M | non-empty string | none | W |
| 40 | sticky:open-chat | ipc-sticky-tasks.ts | sticky | M | non-empty string | none | W |
| 41 | sticky:ready | ipc-sticky-tasks.ts | sticky | L | none | none | W |
| 42 | sticky:next | ipc-sticky-tasks.ts | sticky | L | none | none | W |
| 43 | sticky:prev | ipc-sticky-tasks.ts | sticky | L | none | none | W |
| 44 | sticky:collapse | ipc-sticky-tasks.ts | sticky | L | boolean | none | W |
| 45 | sticky:drag-start | ipc-sticky-tasks.ts | sticky | L | `isNoteDrag` | none | W |
| 46 | sticky:drag-end | ipc-sticky-tasks.ts | sticky | L | none | none | W |
| 47 | sticky:bg | ipc-sticky-tasks.ts | sticky | L | non-empty string | none | W |
| 48 | sticky:comments-list | ipc-sticky-tasks.ts | sticky | M | `requireTaskId`, cursor, limit | none | W |
| 49 | sticky:comments-post | ipc-sticky-tasks.ts | sticky | **H** (posts as user) | taskId, body string | none | W |
| 50 | sticky:comments-replies | ipc-sticky-tasks.ts | sticky | M | taskId, commentId | none | W |
| 51 | sticky:comments-reply-post | ipc-sticky-tasks.ts | sticky | **H** | taskId, commentId, body | none | W |
| 52 | sticky-chat:ready | ipc-sticky-chat.ts | sticky-chat | L | non-empty string | none | W |
| 53 | sticky-chat:send | ipc-sticky-chat.ts | sticky-chat | **H** (sends DM as user) | `isChatStickySend` | none | W |
| 54 | sticky-chat:unpin | ipc-sticky-chat.ts | sticky-chat | M | non-empty string | none | W |
| 55 | attachment:open | attachment-open.ts | main | **H** (download + open) | `safeExternalUrl`, `sanitize`, exec-extension reveal-only | main-id | **X** |
| 56 | filesink:open | file-sink.ts | main | **H** (writes to Downloads) | size bounds, `sanitize` | main-id | **X** |
| 57 | filesink:write | file-sink.ts | main | H | id lookup, size cap | main-id | **X** |
| 58 | filesink:finish | file-sink.ts | main | H | id, sha256 | main-id | **X** |
| 59 | filesink:abort | file-sink.ts | main | M | id | main-id | **X** |
| 60 | hash:update | file-sink.ts | main | L | id | main-id | **X** |
| 61 | hash:digest | file-sink.ts | main | L | id | main-id | **X** |

Tally of **After**: W = 40 (rows 13–19, 22–54 incl. two with FM) · FM only = 12 (rows 1–12) · D = 2 (rows 20–21) · **X = 7** (rows 55–61); 40 + 12 + 2 + 7 = 61. **54 of 61** get role + frame + origin validation by source reading; **7 do not**.

### 6.5 Files changed

New: `src/main/ipc-sender-core.ts` (pure policy + `evaluateSender` + `isTrustedFrameUrl`), `ipc-sender.ts` (Electron binding: `trustedOn`, `trustedHandle`, `isTrustedSender`, `isMainSender`), `ipc-sender-core.test.ts` (**NOT RUN**). Edited: `harden.ts` (role registration), `index.ts` (`fromMainWindow` delegates; `rtc:send` guarded; `app:quit-ready` one-shot checks), `ipc-sticky-tasks.ts`, `ipc-sticky-chat.ts`, `ipc-system.ts`, `ipc-meeting.ts`, `ipc-window-theme.ts`, `meeting-window-manager.ts`. **Not edited:** `ipc-auth.ts` (carries another change's uncommitted 4-line edit; covered via shared `fromMainWindow`), `ipc-prefs.ts`, `ipc-incoming-call.ts` (same), `file-sink.ts`, `attachment-open.ts` (§6.6), `main-window-lifecycle.test.ts`, `package.json`. Channel names and payload contracts unchanged; no preload changes.

### 6.6 Exceptions, gaps, unknowns

**Exceptions (rows 55–61):** `file-sink.ts` and `attachment-open.ts` keep their local `e.sender === getMainWindow()?.webContents` check (re-confirmed in the tree 2026-12-04) and gain no frame/origin validation, because `file-sink.test.ts` / `attachment-open.test.ts` call the handlers with fake events that have no `senderFrame`; adding validation would break them and tests could not be run to repair them. These are the highest-privilege channels after the token ones. **Follow-up (V10, non-prod host):** give both tests a trusted-event fixture, then switch their local `fromMainWindow` to `isMainSender`. Until then DESK-02 is not resolved.

**Gaps / unknowns**
- Role allow-lists come from the preload mapping, **not** runtime call tracing. If a meeting window legitimately calls a channel set to `main` only, or a sticky window calls an unexpected channel, that call is now denied. The meeting-window assumption matters for rows 33–37, 17–18, 22, 25–32 (allowed for `meeting`); rows 1–12, 23–24, 55–61 were already main-only (no regression).
- `senderFrame.url` shape on packaged Windows/macOS/Linux (asar path, drive letters, symlinks) is unverified; `isTrustedFrameUrl` mirrors `harden.isOwnContent` (same assumption: `rendererDir` relative to the bundled main file). A mismatch would make **every** guarded channel reject in a packaged build — **test this first**.
- `isMainSender` is used by `fromMainWindow`, which has no channel name, so those 12 denials log as `main-window-only`.
- A denied `trustedHandle` without a neutral value rejects the renderer's promise; untraced callers could surface an unhandled rejection.
- `window:title-bar-theme/zoom` keep their in-handler main-window compare in addition.
- **Not covered:** renderer-side `ipcRenderer.on` listeners (main→renderer), `utilityProcess` message handling in `ws-process.ts`, `taskboard://` protocol-handler argument validation, `webRequest`/permission handlers.

**Tests written (NOT RUN)** in `ipc-sender-core.test.ts`: accepted/denied sender cases (wrong window kind, unregistered webContents, untrusted origin, subframe, destroyed or throwing sender, null `senderFrame`, malformed event/sender/frame, unlisted channel, no URL/token leak), URL-trust cases (packaged vs dev, `taskboard://`, lookalike dev origin, `%2e%2e`, sibling-prefix dir) and a source-scanning **inventory test** (every registered channel has a policy entry and vice versa; raw `ipcMain.on/handle` only in the listed files; `hardenWebContents` registers roles; the five window labels equal the role set).

Also see the Electron checklist in the product security audit: contextIsolation, nodeIntegration off, sandbox, preload allow-list, IPC sender/origin validation, navigation/window-open restrictions, external URL policy, CSP/effective headers, ASAR/fuses/signing/notarisation — all **NOT VERIFIED at runtime**.

---

## 7. Production edge — read-only checklist (for an authorised infrastructure operator)

**Do not run this from Blisswork-prod's agent session.** Everything here is read-only: no recreate, restart, reload, config edit or deploy. **Never** copy, print, export, paste or store token values, session identifiers, cookies or personal data — in evidence, tickets, chat, or this repository. Report **counts and sanitised configuration only**. Until each check is completed and evidenced, the corresponding state is **live state unverified**.

**Operator record (fill once per check; no secrets):** authorised operator (role/name per change record) · authorisation reference (ticket/approval id) · timestamp UTC start/end · host · proxy/container identity (name, short container id, image tag/digest) · read-only method used (exact command or console path) · scope/time window · result (counts / yes-no / sanitised excerpt) · evidence reference (location of sanitised artefact) · anything unexpected/escalated.

### A. Caddy: what is actually mounted and running

Goal: confirm the running edge uses the repository's `infra/caddy/Caddyfile.internal` and whether it already contains the log redaction and (after an approved deployment) the CSP change.

1. Identify the Caddy container: name (expected `task-board-prod-caddy-1`), id, image tag/digest, start time.
2. Read the container's **mount list** (read-only inspect). Expected: `<repo>/infra/caddy/Caddyfile.internal` → `/etc/caddy/Caddyfile`, read-only. Record the **source inode / mtime** and the container start time.
3. Compare content **inside the container** with the repo file by checksum only (`sha256sum` of `/etc/caddy/Caddyfile` in the container vs the repo file at the commit being deployed). Report match/mismatch and both short hashes; **do not paste file contents.** Known risk: a single-file bind mount keeps the old inode after an editor rewrites the host file, so mismatch is plausible — exactly what this check is for.
4. If hashes differ, report which expected features are **absent** by presence tests printing only yes/no: contains `replace token REDACTED`? contains `connect-src 'self' https: wss:;` without `localhost`?
5. Confirm no other Caddyfile variant is mounted (`Caddyfile`, `Caddyfile.waf` = rollback artefacts only).
6. **Do not** run `caddy reload`, `docker restart`, `docker compose up`, or recreate; that decision belongs to the change owner after staging validation (§5.5).

Pass criteria for later phases (after an approved deployment): hash equals the intended commit's file; redaction present; CSP header has no loopback source.

### B. Caddy logs: unredacted WebSocket tokens (counts only)

Goal: establish whether access JWTs have been written to Caddy logs and whether that is still happening. Agree the window first (e.g. last 24 h and since last Caddy container start) and record it.

1. Identify where Caddy writes logs (container stdout/stderr, file sink, log shipper → Loki); the check must cover **every** sink including the central log store.
2. For each sink **count** lines matching a token-shaped query in a WebSocket request URI without displaying them (`grep -c` / `wc -l` / the log store's count aggregation). JWTs begin `ey`; match `token=ey` in a `/ws` or `/presence` URI. Matched text must **never** be printed or stored (no `-o`, no context lines, no saving matches).
3. Also count lines containing `token=REDACTED` (proves redaction is active) and total `/ws` request lines in the window.
4. Report per sink: window, total `/ws` lines, unredacted count, redacted count. A non-zero unredacted count means exposure live or historical in that sink; state which window.
5. **Stop and escalate** if the only way to count would display, copy or export token values; use an aggregation that returns a number only.
6. If any unredacted token was found, the finding owner decides remediation (shorten that sink's retention, purge per policy, session revocation). Access tokens live 300 s, so older tokens are expired, but refresh/session impact is for the owner to assess — **not** by reading tokens.

Historic note (earlier session, not re-verified): 77 error-log lines / 23 tokens / 5 users / all expired, Caddy error log only. Unverified until re-counted by the operator.

### C. nginx at 192.168.30.2 (shared proxy)

Goal: establish whether `/ws?token=…` query strings are recorded by the shared TLS terminator. Only an operator with authority over that host may do this; **the repository's agent has no access and must not attempt it.**

1. Identify host/service (nginx version, config path, include tree).
2. Read the **effective** configuration (`nginx -T` or rendered config) and extract, sanitised, only: every `access_log`/`error_log` directive and the `log_format` definitions used by the server blocks serving `app.blissworknetwork.com`, `blissworknetwork.com`, `www.blissworknetwork.com`. For each format state whether it contains `$request`, `$request_uri`, `$uri`, or `$args`/`$query_string` (any of which record the query string) or only `$uri`.
3. Confirm log destinations, retention, rotation, who can read them, and whether they are shipped elsewhere (central store, SIEM).
4. If query strings **are** recorded: report retention window and readers; the operator may then change the log format to exclude `$args` for the WebSocket location or map the query to a redacted variable — a change to a host outside this repository, **not authorised here**; escalate to the host owner.
5. Count (count only, §B rules) unredacted `token=ey` occurrences in those logs for the agreed window.
6. Strip all credentials, token values and session identifiers from evidence; paste only sanitised directives and numbers.

### D. Optional follow-ups (only if already authorised)

- Non-destructive **anonymous `GET`** probes of public hostnames to confirm blocked paths return 404: `/internal/…`, `/metrics`, `/openapi.json`, `/docs`, `/redoc`, `/webhooks/razorpay`, plus encoded/duplicated-slash variants. No payloads; record status codes only.
- Confirm the shared nginx forwards `/ws` upgrades (HTTP/1.1, `Upgrade`/`Connection` headers) and has no body/timeouts that would interfere with a future `POST /ws-ticket`.

### E. Closing the loop

After each check, update the blocked-validation register rows E1–E3 (§4.10) with the operator-record fields and change the finding state from "live state unverified" to the observed result **only** with the evidence reference attached.

---

## 8. SEO — web app and edge

Scope: `apps/web` + `packages/app` and the edge serving **app.blissworknetwork.com**. Out of scope (untouched): the marketing site `blissworknetwork.com`, desktop, mobile, other AEIV products. The older `~/GLOBAL_WCAG_SEO_AUDIT` reports (separate project) were used only as pointers.

**Verdict (do not upgrade): SEO audit complete for the web app and edge; remediation partially complete — all justified changes are in the working tree, uncommitted, and NOT deployed; verification incomplete; NOT ready for deployment.** Production on 2026-12-04 (live read-only requests, then): every URL including `/robots.txt` and `/sitemap.xml` returned the same 2,455-byte HTML shell with 200 and no `X-Robots-Tag`. Not covered: the shared nginx-proxy outside this repo, `communication.rnrtechs.com` (IPv6-only VPS, unreachable from the agent host), Google's actual index state. Re-checked in the tree on 2026-12-04: the artefacts below exist as untracked/modified working-tree files; the live state was **not** re-probed.

### 8.1 Architecture (verified 2026-12-04)

| Item | Finding |
|---|---|
| Web app | React SPA (the SEO baseline said React 18; `apps/web/package.json` declares `^19.0.0`, which wins), Vite 6, `@vitejs/plugin-react-swc`; BrowserRouter on web (HashRouter on desktop) |
| Rendering | 100 % client-side; no SSR/SSG/prerender; served HTML = one static shell (`<div id="root">`) |
| Hosting | Browser → shared nginx-proxy (192.168.30.2, outside this repo) → Caddy `http://:8088` → `nginx:80` (static `web_dist`) (`Caddyfile.internal:121`, `docker-compose.prod.yml:232-236`) |
| SPA fallback | `try_files $uri $uri/ /index.html` — **every** unknown path returns 200 + the shell (`infra/nginx/default.conf`) |
| Auth boundary | `RequireAuth` wraps `/app/*` and `/call/:id`; `/join` and `/admin/dashboard` gate inside their components; content is fetched by authenticated API calls after login, never embedded in HTML |
| Head management | none (no react-helmet); one static `<title>BlissWork</title>`; only `document.title` writes: CallWindow (meeting tab) and desktop-only renderers |
| i18n | 9 locales; `<html lang>` follows the language (`applyDocumentLanguage`, `i18n/core.ts:59`); parity enforced by `scripts/check-locales.mjs` |
| Existing SEO files before the change | none: no robots.txt, sitemap, noindex, canonical, OG/Twitter, JSON-LD |
| Performance mechanisms | route-level lazy chunks behind login, vendor `manualChunks`, hashed assets cached 1 y immutable, Caddy `encode zstd gzip`, `index.html` no-cache |

Live behaviour (read-only, 2026-12-04): `/`, `/login`, `/app/analytics`, `/nonexistent-xyz` all 200 text/html 2,455 B identical; `/robots.txt`, `/sitemap.xml`, `/.well-known/security.txt` → 200 text/html (shell); `X-Robots-Tag` absent on all 25 probed URLs; body sha256 identical for browser/Googlebot/Bingbot UAs → no cloaking; `GET /api/auth/health` → 404 JSON. The live shell equalled `apps/web/dist/index.html` built 2026-11-25, so **the deployed bundle is older than the working tree**.

### 8.2 Findings (SEO baseline namespace)

| ID | Sev | Finding | State |
|---|---|---|---|
| SEO-01 | High | No `noindex` anywhere; every one of the 58 route patterns (incl. `/app/*`, `/call/*`, `/join`, `/invite`) crawlable/indexable-in-principle with a single generic title | Source change complete — **not deployed** |
| SEO-02 | High | `/robots.txt` and `/sitemap.xml` return the HTML shell with 200 (crawlers treat unparseable robots as "allow all", HTML sitemap as invalid) | Source change complete — not deployed |
| SEO-03 | Med | `X-Robots-Tag` absent on API/machine responses (`/api/*`, `/graphql`, `/ext/*`, downloads, JWKS) | Source change complete — not deployed |
| SEO-04 | Med (a11y/UX, WCAG 2.4.2) | Single static title for all tabs/history/route changes | Source change complete (web only) — not deployed |
| SEO-05 | Low | No description/OG: unfurlers (no JS) preview `/join` or `/invite` links as "BlissWork"; no `<noscript>` message | Source change complete — not deployed |
| SEO-06 | Info | **No Category A (public indexable) route exists**; public site is separate, so no sitemap, canonical, structured data, SSR/prerender is justified | Documented, no change |
| SEC-01 (SEO ns) | Info | Shell contains no tenant/user data and is byte-identical for all callers | Verified (live, 2026-12-04) |
| SEC-02 (SEO ns) | Low, pre-existing | `CallWindow` writes the meeting title into the tab title (`CallWindow.tsx:131`); persists in browser history/session restore | **Open** — product decision needed |
| OPS-01 | Med (non-SEO) | `GET /api/system/version` returns the SPA shell (200 HTML) on prod: handler exists in `Caddyfile` and `Caddyfile.waf` but **not** in `Caddyfile.internal` (the mounted file) | **Open** — re-confirmed in the tree 2026-12-04; not an SEO change; needs owner |
| PERF-01 (SEO ns) | Info | Eager login-screen payload (2026-11-25 `dist`): `index` 809 KB raw / 228 KB gzip, `react` 265/84, `query` 46/14, `charts` 114/38, CSS 131/21 → ≈ 383 KB gzip. `charts` (framer-motion) is `modulepreload`ed on login although `vite.config.ts` says only analytics needs it; `index` is far above the ~239 KB the config comment records. **No CWV measured.** | Open — measure on a non-prod host first |
| PERF-02 (SEO ns) | Low | Hashed assets send **two** `Cache-Control` headers (`expires` + `add_header … immutable`) at `location ^~ /assets/` in `default.conf`; harmless, untidy | Open |
| BLD-01 | Blocker for any rebuild (at the time) | `MemberAnalyticsCharts.tsx:9` (another session's edit) used `i // 2` (syntax error, TS1005 at line 12) | **Not present in the tree on 2026-12-04** (file now uses `Math.floor(i / 2)`); `tsc`/build **not re-run** |

### 8.3 Route-indexability matrix

Derived from `packages/app/src/App.tsx` (58 `<Route>` elements), `RequireAuth.tsx`, Caddy site blocks and `infra/nginx/default.conf`; "Authentication" is what the code enforces. Policy for every row: `X-Robots-Tag: noindex, nofollow` on every Caddy response **and** `<meta name="robots" content="noindex, nofollow">` in the shell; no sitemap; no canonical. Sitemap eligibility = **No** for every row.

| Category | Count | Meaning |
|---|---|---|
| **A** public & indexable | **0** | none (public site is blissworknetwork.com) |
| **B** public, non-indexable | **9** | reachable signed-out |
| **C** authenticated | **41** | `/app` layout + 38 inside it, `/call/:callId`, `/admin/dashboard/*` |
| Redirect-only | 8 | no content of their own |
| **Total SPA routes** | **58** | |
| **D** machine endpoints | **22** edge path groups | table "D" below |

**B (all noindex, header + meta):** `/login`; `/onboarding` (org creation/sign-up); `/invite` (invite token in query); `/forgot-password`; `/reset-password` (token in query); `/verify-email` (token in query); `/mfa-challenge` (pending-MFA router state, not URL); `/admin/login` (operator credential); `/join` (hybrid: signed-out sees the desktop-handoff page, redeeming needs login via `RequireAuth` inside `JoinCallView`).

**C (all `RequireAuth`, noindex):** `/app` layout; analytics (3 routes); mail (10: `/mail`, `/all`, `/thread/:threadId`, `/message/:mailId`, `/ext/:extId`, `/ext-compose`, `/accounts`, `/compose`, `/compose/:draftId`, `/task/:taskId`); meetings (3); chats (`/app/chats`, `/app/chats/:conversationId` — opens the chat then replaces the URL); channels (2); members (3; admin-only inside); tasks (`/app/tasks/projects/:projectId`, `/app/tasks/:view`); `/app/search`; `/app/invite`, `/app/profile`, `/app/org`; settings (5: root, `/activity`, `/security`, `/sessions`, `/billing`); `/app/operator/pricing` (operator check server-side; the former `/app/operator/donations` route was removed 2026-12-05); `/call/:callId`; `/admin/dashboard/*` (self-gated: `AdminDashboard` re-checks the operator token on mount).

**Redirect-only (8):** `/admin`, `/super-admin`, `/super-admin/login`, `/super-admin/dashboard/*`, `/app` (index → analytics), `/app/inbox/*`, `/app/tasks`, `*` (→ `/app`). Client-side redirects; the HTTP response is the 200 shell with the noindex header.

**D — machine endpoints (edge path groups)**

| Route | Authentication | Robots policy | Notes |
|---|---|---|---|
| `/ws`, `/ws/*` | access token in query | header; not in robots | WebSocket |
| `/livekit/*` | LiveKit token | header | media signalling |
| `/downloads/*`, `/downloads/latest{,-mac,-linux}.yml` | public by design | header; `Disallow` | installers; electron-updater feeds |
| `/api/{auth,tasks,notifications,messaging,integrations,telemetry,sticky,billing}/*` (8) | per-service JWT | header; `Disallow: /api/` | REST |
| `/api/messaging/{api/v1/attachments,media/*,recordings/*}` | HMAC token / JWT | header; `Disallow: /api/` | attachments, recordings |
| `/graphql` | JWT | header | read gateway |
| `/ext/*` | provider signatures / OAuth state | header | webhooks, OAuth callbacks |
| `/.well-known/jwks.json` | public by design | header | token verification keys |
| `/turn-credentials`, `/presence`, `/presence/query` | JWT (401 unauthenticated — verified) | header | TURN, presence |
| `/api/v1/integrations/aeiv/billing/webhook` | HMAC | header; `Disallow: /api/` prefix covers it | server-to-server |
| `/api/system/version` | public | header | in `Caddyfile`/`.waf` only; **prod (`.internal`) returns the shell** (OPS-01) |
| `/version.json`, `/healthz` | public | header | nginx endpoints |
| `*/metrics`, `*/docs`, `*/redoc`, `*/openapi.json`, `*/internal/*`, `*/webhooks/razorpay*` | blocked at edge (404) — verified for `/metrics`, `/api/auth/docs` | n/a | introspection / service-to-service |

Static asset paths (`/assets/*`, `/favicon.svg`, `/theme-init.js`, `/favicon.ico`) are not content routes. Why Category A is empty: the only unauthenticated routes are sign-in/recovery/invite flows; inventing a public landing/pricing/legal page inside a product that has none would add content nobody asked for. Legal text lives as `.txt` files in the repo root and is not routed by the SPA.

### 8.4 Decisions and rationale

| Question | Decision | Why |
|---|---|---|
| Index `/login`? | **No** (noindex) | auth pages are Category B; the public site owns brand discovery |
| `Disallow: /` in robots.txt? | **No** | a crawler blocked from a URL never sees its `noindex` and may still list the bare URL; crawl-allowed + noindex is the reliable removal path. Only `/api/` and `/downloads/` are disallowed (crawl budget/bandwidth, not secrecy) |
| Sitemap? | **None; real 404** | any sitemap would list private routes or be empty |
| Canonical / structured data? | **None** | canonical on a noindex page is contradictory; JSON-LD needs a public page to describe |
| SSR/SSG/prerender? | **No** | nothing public to render; would add server-side session-handling attack surface for no gain. Re-evaluate only if a public page is added to this origin |
| Where to enforce noindex | header **and** meta | header covers APIs and any copy of the bundle behind the edge; meta covers the shell if the header is stripped |
| Metadata system | one pure path→title table + one tiny component | section names only, reuses existing i18n keys (no 9-locale translation work), web only |

Plan items (all uncommitted): P0 SEO-01/03 `X-Robots-Tag` on app and legacy-API site blocks in all three Caddyfiles + meta robots (header also lands on `/.well-known/jwks.json` — harmless; must **not** be added to the marketing block — not done); P1 SEO-02 ship `robots.txt` + nginx exact locations (a wrong robots.txt could block crawling; shipped file is 3 directives and unit-tested); P1 SEO-04 `RouteTitle`; P2 SEO-05 description/OG/noscript; P2 PERF-01 measure first; P3 PERF-02 collapse duplicate `Cache-Control`; P3 OPS-01 add the version handler to `Caddyfile.internal` (needs owner); SEC-02 meeting-title decision (owner).

### 8.5 What was implemented (working tree, uncommitted, not built/deployed)

| File | Change |
|---|---|
| `infra/caddy/Caddyfile.internal` (prod-mounted) | `X-Robots-Tag "noindex, nofollow"` in the `http://:8088` app header block **and** the `communication.rnrtechs.com` header block (re-confirmed: lines ~312 and ~446) |
| `infra/caddy/Caddyfile`, `Caddyfile.waf` | same header in the `{$DOMAIN}, communication.rnrtechs.com` block (rollback artefacts stay in lock-step) |
| `infra/nginx/default.conf` | `location = /robots.txt` (file, `text/plain; charset=utf-8`, 1 h cache, `=404` if missing) and `location = /sitemap.xml` (`return 404`) |
| `apps/web/public/robots.txt` (new) | `User-agent: *`, `Disallow: /api/`, `Disallow: /downloads/`; no Sitemap line |
| `apps/web/index.html` | `<meta name="robots" content="noindex, nofollow">`, generic `description`, `og:type/site_name/title/description`, `twitter:card=summary`, `<noscript>` message; no canonical/`og:url`/`og:image`/JSON-LD |
| `packages/app/src/lib/routeTitles.ts` (new) | pure path → i18n-key table (`titleKeyForPath`, `composeTitle`) |
| `packages/app/src/lib/RouteTitle.tsx` (new) | renders nothing; sets `document.title` on route/language change; **web only** (`config.kind === "web"`) |
| `packages/app/src/App.tsx` | import + `<RouteTitle />` in `ThemedTree` (re-confirmed) |
| `packages/app/src/lib/routeTitles.test.ts`, `apps/web/src/seoStatic.test.ts` (new) | 50 + 9 tests |

Design notes: titles are section names only (`Settings · BlissWork`); id-bearing routes titled by section, id never read; only `location.pathname` is consulted so query tokens (`/join?…`, `/reset-password?…`) cannot reach a title; strings from existing i18n keys; `/call/*` skipped so `CallWindow` keeps its own title; `/admin/*` and `/app/operator/*` fall back to "BlissWork"; own-property lookup guards against `/app/constructor`-style prototype hits. robots.txt deliberately leaves app URLs crawlable so the directive can be read. Not touched: marketing block in the Caddyfiles, `birdsandprey.mayorbanx.com` block in `Caddyfile.waf`, desktop, mobile, locale files, backends. **Not implemented:** sitemap, canonical URLs, structured data, SSR/prerender (no public page); performance changes (no measurement capability); OPS-01 and PERF-02 fixes.

### 8.6 Verification (production VM; only small niced single-process jobs)

**Executed and passed:** `vitest` `routeTitles.test.ts` 50/50 (title keys resolve in the English catalog; id-bearing routes titled by section with the id absent; `/call/*`, `/admin/*`, unknown → null; prototype-name paths); `seoStatic.test.ts` + `prodCsp.test.ts` 36/36 (9 new + 27 existing CSP tests on the same `index.html`); throwaway-tsconfig type-check of the new files 0 errors; `nginx -t` in `nginx:1.27-alpine` (prod's pinned image) syntax ok; ephemeral nginx container on 127.0.0.1:18089 with the new `default.conf`: `/robots.txt` 200 `text/plain; charset=utf-8`, `/sitemap.xml` 404, `/login`, `/app/analytics`, `/nonexistent` 200 shell, container removed; `caddy validate` in the prod WAF image (`task-board/caddy-waf:3d28c0ce`, `--network none`) "Valid configuration" ×3; `caddy adapt` of `Caddyfile.internal`: header present on `communication.rnrtechs.com` and the `:8088` app server, **0** on `blissworknetwork.com`; live crawler parity before the change: identical sha256 for Chrome/Googlebot/Bingbot UAs (the server does not vary; not proof of crawler rendering); live shell is static with no tenant/user data, `/presence` and `/turn-credentials` → 401 unauthenticated, `/metrics` and `/api/auth/docs` → 404.

**Blocked / not run:** full `tsc --noEmit` for `packages/app` (was blocked by BLD-01; not re-run since); `vite build` (not appropriate on the prod VM); full vitest and ESLint; browser check of title changes incl. language switch and `/call/*` hand-off (only the pure functions are tested); live `X-Robots-Tag`/`robots.txt`/`sitemap.xml` after deploy (nothing deployed); whether the shared nginx-proxy forwards `/robots.txt` and passes `X-Robots-Tag`; behaviour on `communication.rnrtechs.com`; real Googlebot/Bingbot rendering, Search Console/`site:` state, rich results (N/A); CWV/Lighthouse/waterfall (**no performance claim made**); the `Caddyfile` header's runtime effect (the adapt check shows placement, not a response). Private-route checks: `RequireAuth`, `SessionBootstrap` and API authorisation were not edited; titles are unit-proven section-only; no sitemap exists, so no private URL can be in one; the `index.html` additions are static and identical for every caller.

### 8.7 Deployment blockers and hazards

1. **The web bundle is built from the live working tree** (`web-builder` bind-mounts the repo): a rebuild ships *every* uncommitted change from other sessions (analytics, shared packages) — build from a clean worktree on a non-prod host.
2. `Caddyfile.internal`, `Caddyfile`, `Caddyfile.waf` also carry another session's uncommitted CSP edit (loopback sources removed, §5); it deploys with this change — deploy deliberately.
3. Pushing to `Prod-Sid` can trigger auto-deploy — nothing was committed or pushed.
4. Full `tsc`, ESLint and vitest for `packages/app` and `apps/web` must pass on that host.
5. Needs owner authorisation to reload nginx and Caddy; follow the existing recreate runbook (IMAGE_TAG / DOMAIN / Caddy probe pitfalls); the Caddyfile is a single-file bind mount — confirm the container sees the new inode before `caddy reload` **[WRITE]**.

**Post-deploy verification (read-only, to do):**

```
curl -sI https://app.blissworknetwork.com/            # expect X-Robots-Tag: noindex, nofollow
curl -sI https://app.blissworknetwork.com/robots.txt   # expect 200 text/plain
curl -sI https://app.blissworknetwork.com/sitemap.xml  # expect 404
curl -sI https://app.blissworknetwork.com/api/auth/health   # header present on API too
curl -s  https://app.blissworknetwork.com/ | grep -c 'name="robots"'   # 1
```

Then in a browser: tab titles on `/login`, `/app/settings`, a language switch, and a `/call/:id` window (must keep its meeting title). If the shared nginx-proxy strips the header or serves its own `/robots.txt`, that is configured outside this repo. If the URL was ever indexed by Google, check Search Console after deploy (noindex takes effect on recrawl).

**Next steps (not started):** measure first-load cost on a non-prod host (Lighthouse, bundle analyzer), then consider dropping the eager `charts` preload and shrinking the 809 KB `index` chunk; decide meeting titles in tab history; fix OPS-01 and PERF-02; if a public page (pricing, legal, status) is ever added to this origin, revisit canonical, sitemap, structured data and prerendering — for that page only.

---

## 9. Search decision: per-org envelope encryption vs full-text search

**Status: no decision has been made to build search.** This records a structural constraint **before** product pressure arrives, so the trade-off is picked deliberately. Re-checked 2026-12-04: no `GIN`/`pg_trgm`/`to_tsvector` in any `*.sql` migration; `/app/search` (`packages/app/src/routes/Search.tsx`) is a **client-side substring/rank filter over already-fetched DTOs** (people directory, channels, conversations' last-message preview, assigned/sent tasks — title and description), grouped as People / Channels / Chats / Tasks. It is not a server-side full-text search over encrypted content and does not contradict this decision.

**The constraint.** Every sensitive field (task titles, message bodies, thread subjects, mail content, attachment filenames, OAuth tokens, …) is encrypted with per-org envelope encryption (`services/shared/crypto/crypto.py`, ported to Go at `services/messaging-svc/internal/crypto/crypto.go`): a 32-byte DEK per org, wrapped by a KEK (Argon2id passphrase in dev; Vault Transit when `DATA_KEK_PROVIDER=kms`), AES-256-GCM, AAD bound to `org_id`. Ciphertext is opaque to Postgres — nothing for `LIKE`, `ILIKE`, `to_tsvector` or `pg_trgm` to operate on.

**Blind index.** An exact-match primitive exists (`Cryptor.blind_index()` — `HMAC-SHA256(static_key, lower(strip(value)))`, stored beside the ciphertext, e.g. `identities.email_bidx` in auth-svc, matched with `WHERE email_bidx = :b`) and powers login-by-email and OAuth-identity lookups. **task-svc deliberately does not use it for titles** (`app/config.py`: "task-svc doesn't use the blind index today"). The only title-equality lookup is `DELETE /internal/tasks/by-title/{title}` (`app/routes/tasks_write.py`): internal-tooling-only, decrypts a candidate set capped at 100 rows in application code. A blind index only ever gives exact match — no substring, prefix, fuzzy or ranking.

**Options if/when needed**

| # | Option | Assessment |
|---|---|---|
| 1 | **Stay out of scope, permanently** — users search by filters, recency, assignee, channel; free-text search is explicitly not offered for encrypted content | zero new attack surface or infrastructure; honest rather than degraded |
| 2 | **Exact-match blind index extended to titles/subjects** | cheap (primitive proven in auth-svc/integrations-svc) but answers only "does a task titled exactly this exist" — close to useless for the product meaning of "search" |
| 3 | **Separate plaintext-holding search index** (dedicated Postgres `tsvector` outside the encrypted table, OpenSearch/Elasticsearch, …) fed by a pipeline that decrypts once at write time | the only option delivering real search, and a materially larger **security decision**: a second place plaintext lives, with its own access control, backup/retention posture (see [SECURITY.md](SECURITY.md); org data has no retention policy while active, and an index would inherit that unbounded growth unless designed against it) and blast radius. Needs the same sign-off as any decision to hold plaintext user content outside the primary encrypted store; must not be adopted implicitly by a feature team |

If a decision is made, replace this section with the chosen option, the reasoning and a link to the implementation.

---

## 10. Activity-tracking remediation (10-phase report)

Goal: desktop activity is captured, durably delivered, correctly classified, accurately aggregated and faithfully shown in Activity Trend and heatmap. **Production = Python telemetry service; non-production candidate = Rust desktop tracker.** Existing pipeline preserved; no parallel pipelines. **Status: Implemented / unverified** — the source report states tests were only "identified", pytest and vitest could not run, and Phase 9 was a structural read, not a build. Re-confirmed present in the tree 2026-12-04 (symbols only; not executed): `activityTracker?.stop()` in `ipc-auth.ts`, `MAX_BATCH_MS`/`splitPayloadIfNeeded` in `telemetryQueue.ts`, 20-slot `HEAT_HOURS`, `_parse_day`, `generate_series` in `rollup.py`. Uncommitted. Telemetry design: [TELEMETRY.md](TELEMETRY.md).

| Phase | File | Defect → fix |
|---|---|---|
| 1 Span shutdown | `apps/desktop/src/main/ipc-auth.ts` | sign-out drained telemetry before stopping the tracker, losing the final open span → `activity:drain` now calls `activityTracker?.stop()` before `activityOutbox.drain()` (stop is idempotent; the `osAccounting` gate in `drainSpans` prevents web-side execution when `osActivityTracking` is false) |
| 2 Queue permanent retry failure | `packages/app/src/lib/telemetryQueue.ts` | one counter > 24 h (86,400,000 ms server limit) blocked the queue forever → `MAX_BATCH_MS` + recursive `splitPayloadIfNeeded()` dividing `activeMs`/`idleMs` and events into valid batches (total duration and event order preserved); `flush()` splits before sending; `pendingRetry` semantics preserved (events removed from the queue only when the payload was built from the queue) |
| 3 Hourly aggregation | `services/telemetry-svc/app/jobs/rollup.py` | an event's whole duration was assigned to its start hour → `day_rows` CTE computes `occurred_local`, `ended_local`, `start_hour`, `start_minute` in the configured rollup timezone; `hours` CTE uses `generate_series` start→end hour with true overlap ms (first hour `60000 - minute*1000`, last hour `minute*1000`, middle hours `60000`, single-hour events full). Rollup changes affect only new rows; legacy data stays interpretable |
| 4 Today's live aggregation | `packages/app/src/features/member/MemberAnalyticsCharts.tsx` | heatmap showed 9–18 (10 slots) but the shift is 9:30–18:30 → 20 half-hour slots; backend 7×24 hour grid mapped into them (hours 9–18 → slots 0–19; others contribute 0); the "outside hours" caption captures the rest |
| 5 Trend/heatmap semantics | `MemberAnalyticsCharts.tsx`, `MemberAnalytics.tsx` | incompatible metrics → Activity Trend figcaption uses i18n hint `members.trend.hint` ("Average active vs idle time per weekday"); heatmap cell = average active ms per cell (7×24 grid ÷ `data.days.length`) |
| 6 Windows tracker | `foreground-win32.ts`, `activity-spans.ts` | audited, no change needed: foreground tracker already returns `null` (no window, elevated, exited) without throwing; `idleThresholdSeconds: 300` matches the web default; `DEFAULT_MAX_APP_SPAN_MS: 5 * 60_000` rollover bounds an unclean exit's loss, far under the 24 h limit |
| 7 Timezone consistency | `services/telemetry-svc/app/routes/analytics_dto.py` | viewer-local date ranges vs UTC service rollup → `_parse_day()` uses `datetime.fromisoformat()`; naive values interpreted in the service timezone (UTC); aware values converted via `astimezone(timezone.utc)` |
| 8 Tests | — | cases identified for ~24 scenarios across phases; execution blocked (no pytest, vitest config issues); the report gives no evidence they were written or pass |
| 9 Verification | — | structural only; **build/type-check still to run** |

Total 8 files modified (desktop TS, web TS, Python). Backward compatible: no destructive migrations, defaults unchanged. Overlaps with later work: `ipc-auth.ts` also carries the 4-line change that §6 preserved and does not edit.

---

## Known limitations

- Everything in §4–§8 is **source-only**: nothing compiled, run, deployed or committed by the programme; no finding is resolved with test evidence.
- The audit itself is static (85 % weighted / 77 % strict coverage, 0 % runtime); several audit claims did not reproduce (§2, §3.1) and finding-ID namespaces collide (§1.2).
- Live edge state (Caddy inode/hash, log redaction, shared nginx logging, blocked-path probes) is **Unknown** until an operator completes §7.
- Which auth-svc/billing image family (Python vs Rust) production runs is **Unknown** (digests never read).
- The CSP still allows `https:`, `wss:`, `'unsafe-inline'`; 7 IPC channels lack frame/origin validation; the WebSocket JWT is still sent in the URL by shipped clients.

## Related documentation

[ENGINEERING_STATUS.md](ENGINEERING_STATUS.md) (blockers, verification debt) · [SECURITY.md](SECURITY.md) · [AUTH_AUTHZ_REMEDIATION_PLAN.md](AUTH_AUTHZ_REMEDIATION_PLAN.md) · [PERFORMANCE_REMEDIATION_STATUS.md](PERFORMANCE_REMEDIATION_STATUS.md) · [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md) · [../BLISSWORK_REMEDIATION/WS_TICKET_FINAL_DESIGN.md](../BLISSWORK_REMEDIATION/WS_TICKET_FINAL_DESIGN.md) · [DEPLOY.md](DEPLOY.md) · [OPERATIONS.md](OPERATIONS.md) · [BACKUPS.md](BACKUPS.md) · [OBSERVABILITY-ALERTS.md](OBSERVABILITY-ALERTS.md) · [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md) · [TELEMETRY.md](TELEMETRY.md) · [migration/rust/MIGRATION_STATUS.md](migration/rust/MIGRATION_STATUS.md) · [FEATURE_INVENTORY.md](FEATURE_INVENTORY.md) (product overview, API inventory, FAQ, glossary).

Merged from: the 15 `BLISSWORK_TECHNICAL_AUDIT/*` reports, `REMediation_Report.md`, the Phase 0 remediation set (master plan, baseline validation, blocked-validation register, CSP remediation, Electron IPC sender inventory, finding traceability matrix, Phase 0 reconciliation, Phase 0 source remediation report, production-edge read-only checklist), `BLISSWORK_SEO/*` (6), `docs/SEARCH-DECISION.md`, and `docs/blisswork/audit/{CODEBASE-AUDIT,SECURITY-AUDIT,TRACEABILITY-MATRIX,DOCUMENTATION-GAPS}`. Dropped as noise: repeated executive summaries, per-session narrative, duplicate tables, superseded plans.

## Last verified

2026-12-04 — consolidated from 43 source documents. Re-checked against the working tree by file read / `grep` / `git ls-files` only (no build, test, network or production access): untracked/modified SEO, CSP and IPC artefacts present and wired; `WsClient.ts:350` still `?token=`; Go gateway has `wsticket`, Rust gateway none; `Caddyfile.internal` CSP has no localhost and still lacks `/api/system/version`; file-sink/attachment-open still local-check; generated outputs not tracked; `MemberAnalyticsCharts.tsx:9` syntax defect no longer present; no full-text-search SQL. **Not re-verified against any live system** (edge, logs, production images, Google index).
