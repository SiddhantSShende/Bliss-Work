# 02 — Complete Findings Register

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** the full 196-finding register with evidence, state and remediation per finding; the evidence base for docs 01 and 03-09. **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

**196 findings** from 12 investigators (P0 0 · P1 14 · P2 68 · P3 100 · INFO 14). IDs are stable. Duplicates across investigators are cross-referenced in the *Consolidated issues* table, not deleted — each investigator's evidence is preserved.

Confidence key: **Confirmed** = code/config read and defect certain · **Probable** = strong static evidence, not observed live · **Potential** = depends on an unverified condition · **Not verified/Blocked** = see the Blocked table in 01.


## Consolidated issues (root-cause clusters)

| Cluster | Findings | Worst | Remediation state |
|---|---|---|---|
| C01 No backups / no PITR / no retention jobs installed on prod host | OPS-01, DB-01, SEC-B-01, ARCH-02, GO-01, DB-03, DB-04, DB-14, DB-16, OPS-14 | P1 | PREPARED: 6, RESOLVED-SRC: 2, PARTIAL: 2 |
| C02 Single shared .env.prod gives every container every secret | SEC-A-01, SEC-B-03, ARCH-01, SEC-B-14, SEC-B-07 | P1 | RESOLVED-SRC: 4, PARTIAL: 1 |
| C03 Kafka plaintext / no ACL; consumers act on unsigned events | SEC-A-02, SEC-B-05, ARCH-07 | P1 | PREPARED: 2, PARTIAL: 1 |
| C04 No alerting / observability running in prod | OPS-02, OPS-09 | P1 | PREPARED: 1, PARTIAL: 1 |
| C05 Auto-deploy builds on the prod host, deploys branch tip, no pre-migration backup | OPS-03, OPS-04, OPS-06, OPS-10, OPS-11, OPS-16, RS-03, RS-04, OPS-12, RS-05 | P1 | MITIGATED: 4, RESOLVED-SRC: 3, PREPARED: 2, NEEDS-DECISION: 1 |
| C06 Desktop auto-update publish unsigned/ungated | OPS-05, APP-01, APP-02, APP-03, APP-04, SEC-B-21, APP-14 | P1 | MITIGATED: 3, NEEDS-DECISION: 1, PARTIAL: 3 |
| C07 Pending donation-removal migrations can crash-loop boot | PY-01, DB-02 | P1 | MITIGATED: 1, NEEDS-DECISION: 1 |
| C08 Postgres published on 0.0.0.0:5432; secret-file permissions | SEC-B-02, DB-06, OPS-07, OPS-08, SEC-B-15, DB-17, DB-05 | P2 | RESOLVED-SRC: 2, PARTIAL: 4, PREPARED: 1 |
| C09 Client-IP trust chain collapses rate limits | SEC-A-03, SEC-B-04, SEC-A-07 | P2 | PREPARED: 2, RESOLVED-SRC: 1 |
| C10 CAPTCHA skippable by client-declared platform | SEC-A-04, FE-01 | P2 | RESOLVED-SRC: 2 |
| C11 WebSocket token in URL query / ticket flow not enabled | SEC-A-09, SEC-B-09, GO-04, FE-04 | P3 | MITIGATED: 3, PARTIAL: 1 |
| C12 ws-gateway presence not tenant-scoped; connection caps off | SEC-A-10, SEC-B-11, GO-06, GO-03, ARCH-13 | P2 | RESOLVED-SRC: 3, MITIGATED: 1, NEEDS-DECISION: 1 |
| C13 CI gates ineffective (tests skipped, wrong env, never-green job, Rust not gated) | TEST-01, TEST-02, TEST-03, TEST-04, TEST-05, TEST-06, TEST-07, TEST-08, TEST-09, TEST-11, TEST-13, TEST-14, TEST-15, TEST-16, TEST-20, RS-02, OPS-13, OPS-15, FE-08 | P1 | RESOLVED-SRC: 8, MITIGATED: 3, PARTIAL: 7, NEEDS-DECISION: 1 |
| C14 Auth-svc / Redis hidden single points of failure | ARCH-03, ARCH-04 | P2 | NEEDS-DECISION: 1, RESOLVED-SRC: 1 |
| C15 Event contract defects (missing topic, dropped call events, orphan events) | ARCH-05, ARCH-06, ARCH-10, ARCH-15 | P2 | RESOLVED-SRC: 2, NEEDS-DECISION: 2 |
| C16 Billing/entitlement subsystem not wired; settlement and reconciliation defects | PY-02, PY-03, PY-04, PY-05, PY-06, PY-10, PY-11, PY-14, PY-17, PY-18, PY-19, PY-20, PY-21, PY-25, ARCH-11, ARCH-17 | P2 | NEEDS-DECISION: 3, RESOLVED-SRC: 11, MITIGATED: 1, PARTIAL: 1 |
| C17 RLS gaps / DB-role design / audit archive | DB-11, DB-12, DB-13, DB-08, ARCH-08, ARCH-09, SEC-B-06 | P2 | NEEDS-DECISION: 3, RESOLVED-SRC: 1, PREPARED: 3 |
| C18 Migration runner and rollout safety | DB-09, DB-10, PY-22, DB-15, DB-07, TEST-21 | P2 | RESOLVED-SRC: 5, PARTIAL: 1 |
| C19 Org deletion / purge / retention logic | SEC-A-05, SEC-A-06 | P2 | NEEDS-DECISION: 1, RESOLVED-SRC: 1 |
| C20 Hard-coded personal support recipient | SEC-A-08, PY-15, RS-12 | P3 | RESOLVED-SRC: 2, PARTIAL: 1 |
| C21 CORS null origin; edge hardening; supply chain | SEC-B-10, RS-13, SEC-B-12, SEC-B-13, SEC-B-16, SEC-B-17, SEC-B-18, SEC-B-19, SEC-B-08, OPS-17 | P2 | NEEDS-DECISION: 2, PARTIAL: 5, MITIGATED: 2, PREPARED: 1 |
| C22 Task schedule / worker transaction scope | PY-07, PY-08, PY-09, PY-13, PY-12, PY-23 | P2 | PARTIAL: 1, RESOLVED-SRC: 5 |
| C23 Go service robustness | GO-02, GO-05, GO-07, GO-08, GO-09, DB-18 | P2 | RESOLVED-SRC: 6 |
| C24 Rust operational hardening and hygiene | RS-01, RS-06, RS-07, RS-08, RS-09, RS-10, RS-11, RS-14 | P2 | NO-ACTION: 1, RESOLVED-SRC: 4, MITIGATED: 1, PARTIAL: 2 |
| C25 Frontend correctness/perf/a11y | FE-02, FE-03, FE-05, FE-06, FE-09, FE-10, FE-11, FE-12, FE-13, FE-07 | P3 | RESOLVED-SRC: 7, NEEDS-DECISION: 1, PARTIAL: 2 |
| C26 Desktop/mobile hardening | APP-05, APP-06, APP-07, APP-08, APP-09, APP-10, APP-11, APP-12, APP-13 | P3 | RESOLVED-SRC: 5, NEEDS-DECISION: 1, PARTIAL: 3 |
| C27 Test content quality / test infra | TEST-10, TEST-12, TEST-17, TEST-18, TEST-19, TEST-22 | P2 | PREPARED: 3, PARTIAL: 1, NEEDS-DECISION: 2 |
| C29 Tenant isolation / intra-org authorization (handler level) | TEN-01, TEN-02, TEN-03, TEN-04, TEN-05, TEN-06, TEN-07 | P1 | RESOLVED-SRC: 4, NEEDS-DECISION: 3 |
| C30 Production checkout hard-reset mid-audit; deploy-state hygiene | OBS-01, OBS-02 | P2 | NO-ACTION: 2 |
| C28 Config/documentation drift and dead code | SEC-A-11, SEC-A-12, GO-10, PY-16, PY-24, PY-26, DB-19, SEC-B-20, ARCH-12, ARCH-14, ARCH-16, ARCH-18, ARCH-19 | P3 | PARTIAL: 6, RESOLVED-SRC: 3, NEEDS-DECISION: 2, NO-ACTION: 2 |

## Index

| ID | Sev | Status | State | Title |
|---|---|---|---|---|
| ARCH-01 | P1 | Confirmed | RESOLVED-SRC | Every container receives every secret (single shared env_file), including internet-facing graph-gw and ws-gate |
| ARCH-02 | P1 | Confirmed | PREPARED | None of the BlissWork maintenance / backup / data-lifecycle timers are installed on the production host |
| DB-01 | P1 | Confirmed | PREPARED | No scheduled backups exist on the production host and there is no PITR; RPO is "unbounded" |
| OPS-01 | P1 | Confirmed | PREPARED | Production has no database backups, no WAL archiving, and none of the retention/maintenance timers are install |
| OPS-02 | P1 | Confirmed | PREPARED | The observability/alerting stack is not running in production; no alert can reach anyone |
| OPS-03 | P1 | Probable | MITIGATED | Push-triggered auto-deploy compiles every image on the production VM with no resource guard |
| OPS-04 | P1 | Confirmed | MITIGATED | The next auto-deploy applies a flagged backward-incompatible migration; the backcompat gate is skipped on push |
| OPS-05 | P1 | Confirmed | MITIGATED | Signed desktop release is published to the live auto-update feed on every push, with no CI gate |
| PY-01 | P1 | Confirmed | MITIGATED | Deploying HEAD runs fail-closed donation-drop migrations in billing-svc and auth-svc; prod data state unverifi |
| SEC-A-01 | P1 | Confirmed | RESOLVED-SRC | One merged .env.prod hands every internal token, DB credential and KEK secret to every service container |
| SEC-A-02 | P1 | Confirmed | PREPARED | Kafka is PLAINTEXT with no auth/ACL and consumers act on unsigned events (forgeable `org.deleted`) |
| SEC-B-01 | P1 | Probable | PREPARED | Scheduled backup, retention, purge and secret-redaction timers are not installed on the production host |
| TEN-01 | P1 | Confirmed | RESOLVED-SRC | Any org member can add themselves (or anyone) to a locked/private project channel via POST /tasks |
| TEST-01 | P1 | Confirmed | RESOLVED-SRC | ~480 Go tests for prod services (messaging-svc, notification-svc) need a Postgres URL that no pipeline provide |
| APP-01 | P2 | Confirmed | NEEDS-DECISION | Desktop installers are unsigned; auto-update trust reduces to a sha512 served from the same host as the instal |
| APP-02 | P2 | Confirmed | PARTIAL | Second-source update-integrity check is not provisioned in the shipped build and fails open in every uncertain |
| APP-03 | P2 | Confirmed | MITIGATED | Every push to `Prod-Sid` auto-publishes desktop installers to the live auto-update feed; clients poll every 3  |
| APP-04 | P2 | Potential | MITIGATED | New IPC sender-validation layer is committed but declared "NEVER COMPILED, NEVER RUN"; a fail-closed mistake w |
| ARCH-03 | P2 | Confirmed | NEEDS-DECISION | Redis outage, or auth-svc's authz publisher stalling for >90 s, turns every mutating request platform-wide int |
| ARCH-04 | P2 | Confirmed | RESOLVED-SRC | JWKS caches have no stale-if-error: an auth-svc outage longer than the 300 s cache TTL makes every authenticat |
| ARCH-05 | P2 | Confirmed | RESOLVED-SRC | `billing.pricing_changed.v1` is produced but the topic is never created (auto-create disabled); Python outbox  |
| ARCH-06 | P2 | Confirmed | RESOLVED-SRC | `call.declined` / `call.no_answer` (and any unlisted type) are emitted by messaging-svc but silently dropped b |
| ARCH-07 | P2 | Probable | PREPARED | Kafka is PLAINTEXT with no authentication/ACLs while consumers perform destructive actions on `auth.events` (o |
| ARCH-08 | P2 | Confirmed | PREPARED | auth-svc admin panel reads billingdb and telemetrydb directly using the owning services' own (read-write) DB r |
| ARCH-09 | P2 | Confirmed | PREPARED | Audit-log archive (independent copy) is silently disabled in production: AUDIT_ARCHIVE_DATABASE_URL is not set |
| DB-02 | P2 | Confirmed | NEEDS-DECISION | Pending donation-removal migrations (auth 0043, billing 0014) will crash-loop on boot if any donation rows exi |
| DB-03 | P2 | Confirmed | PREPARED | All retention/pruning jobs are scheduled only by systemd timers that are not installed: refresh tokens, outbox |
| DB-04 | P2 | Confirmed | RESOLVED-SRC | Maintenance scripts call `python -m app.jobs.*` inside containers that are Rust images in prod (telemetry, int |
| DB-05 | P2 | Confirmed | RESOLVED-SRC | billing_user gets a known default password on a fresh-volume init (BILLING_DB_PASSWORD not passed to the postg |
| DB-06 | P2 | Potential | PARTIAL | Postgres is published on 0.0.0.0:5432; protection depends on an out-of-repo DOCKER-USER allowlist I could not  |
| DB-07 | P2 | Confirmed | RESOLVED-SRC | Key-rewrap tool omits telemetrydb by default; a KEK rotation would make telemetry ciphertext unreadable |
| DB-08 | P2 | Confirmed | PREPARED | External audit archive is not configured in prod and audit_log is still owned by the app role unless provision |
| DB-09 | P2 | Potential | RESOLVED-SRC | Migrations run in one boot-time transaction per replica under a 30 s statement_timeout with no lock_timeout; p |
| FE-01 | P2 | Confirmed | RESOLVED-SRC | Login CAPTCHA bypassed by self-declared `clientPlatform` |
| GO-01 | P2 | Confirmed | PREPARED | Event-table retention job is not installed on the prod host; outbox keeps plaintext message bodies indefinitel |
| GO-02 | P2 | Confirmed | RESOLVED-SRC | notification-svc outbox quarantines rows after 600 whole-batch broker failures, with no redrive tool |
| GO-03 | P2 | Confirmed | MITIGATED | ws-gateway connection caps disabled (=0) on a single, uncapped instance |
| OBS-01 | P2 | Confirmed | NO-ACTION | The production checkout was hard-reset and the whole stack recreated mid-audit by another session; the live tr |
| OPS-06 | P2 | Confirmed | RESOLVED-SRC | deploy-prod deploys the branch tip, not the CI-verified SHA; only the "CI" workflow gates it |
| OPS-07 | P2 | Confirmed | PARTIAL | Postgres is published on 0.0.0.0:5432 and the documented source-IP allowlist is not applied (DOCKER-USER empty |
| OPS-08 | P2 | Confirmed | PREPARED | `.env.prod` and `.env` (all production secrets) are world-readable (mode 0664) |
| OPS-09 | P2 | Confirmed | PARTIAL | Stateful containers have no log rotation; logs are never shipped; app logs rotate at 30 MB per container |
| OPS-10 | P2 | Confirmed | PREPARED | CI deploy credential is an unrestricted shell on a NOPASSWD-sudo account; host key is not actually pinned |
| OPS-11 | P2 | Probable | RESOLVED-SRC | The next deploy will recreate every stateful container (postgres, redis, kafka, livekit, coturn) in the same r |
| OPS-12 | P2 | Confirmed | NEEDS-DECISION | Memory/CPU/pids are unlimited for every service except doc-converter; no swap; test and load-test workloads sh |
| PY-02 | P2 | Confirmed | NEEDS-DECISION | Credit/renewal subsystem in billing-svc is wired to nothing in prod; compose comment claims enforcement that d |
| PY-03 | P2 | Confirmed | RESOLVED-SRC | Reconciliation scan starves: abandoned `pending` purchases never leave `pending`, scan is `ORDER BY created_at |
| PY-04 | P2 | Probable | NEEDS-DECISION | If purchases were enabled with default settings there is no automatic settlement path |
| PY-05 | P2 | Potential | RESOLVED-SRC | FX rate trusted unbounded from a free third-party endpoint; INR price derives directly from it |
| PY-06 | P2 | Probable | RESOLVED-SRC | Ledger debit calls auth-svc over HTTP (consuming an exemption) inside the open DB transaction |
| PY-07 | P2 | Probable | PARTIAL | Recurring-task schedule maths evaluated in UTC; client picks weekday/day-of-month in local time; DST not handl |
| PY-08 | P2 | Probable | RESOLVED-SRC | Schedule materialisation holds a `FOR UPDATE` row lock and a DB connection across HTTP calls to messaging-svc |
| PY-09 | P2 | Probable | RESOLVED-SRC | Email-worker (Python path, not live): transient SMTP outage is converted to a DLQ message and the offset commi |
| RS-01 | P2 | Confirmed | NO-ACTION | Running Rust images are built from a stale tree; HEAD source for the same services is materially different and |
| RS-02 | P2 | Confirmed | PARTIAL | No CI executes any Rust gate; ~278 DB/Kafka/Redis-backed tests are `#[ignore]`d by default |
| RS-03 | P2 | Confirmed | MITIGATED | `make prod-deploy` compiles Rust (librdkafka + vendored OpenSSL, 6 images) on the production host and drains r |
| RS-04 | P2 | Potential | MITIGATED | Registry/PRELOADED (Jenkins) release path excludes Rust services but the compose layering still names Rust ima |
| RS-05 | P2 | Confirmed | PREPARED | 66 GB Cargo debug build cache lives on the production disk |
| SEC-A-03 | P2 | Probable | PREPARED | Per-IP rate limits and lockout keys likely collapse to one bucket behind the shared nginx hop |
| SEC-A-04 | P2 | Confirmed | RESOLVED-SRC | CAPTCHA on /auth/login is skippable by self-declaring `clientPlatform` = macos/ios |
| SEC-A-05 | P2 | Confirmed | NEEDS-DECISION | Org deletion needs only the org slug from an owner session: no password/MFA step-up, and it immediately locks  |
| SEC-B-02 | P2 | Potential | RESOLVED-SRC | Production Postgres is published on every host interface; its only gate is an external, unverifiable host fire |
| SEC-B-03 | P2 | Confirmed | RESOLVED-SRC | Every application container receives every secret (shared env_file), including the Postgres superuser, all DB  |
| SEC-B-04 | P2 | Probable | PREPARED | Client IP behind the second (shared nginx) proxy resolves to the proxy's address: per-IP rate limits and audit |
| SEC-B-05 | P2 | Confirmed | PARTIAL | Kafka is PLAINTEXT with no authentication/ACLs, Redis has no TLS, and all datastores share one flat bridge wit |
| SEC-B-07 | P2 | Confirmed | RESOLVED-SRC | web-builder runs `npm ci/build` on the production host with the entire repository (incl. .env.prod, keys/, TLS |
| SEC-B-08 | P2 | Confirmed | MITIGATED | Five Go service images run on alpine:3.20, which reached end of life in April 2026 |
| TEN-02 | P2 | Confirmed | NEEDS-DECISION | Call recordings, chat, notes and call detail readable by any member of the hosting org (not just participants) |
| TEST-02 | P2 | Confirmed | RESOLVED-SRC | CI job "ws-gateway presence vs real Redis" runs zero tests and always passes |
| TEST-03 | P2 | Confirmed | RESOLVED-SRC | CI python unit leg for integrations-svc cannot run `--cov`: pytest-cov is not in its requirements |
| TEST-04 | P2 | Confirmed | MITIGATED | Deploy gate is only the "CI" workflow; Rust, security, infra-policy and CodeQL workflows do not gate deploy, a |
| TEST-05 | P2 | Confirmed | PARTIAL | Rust per-service DB/Redis/Kafka tests (~250 `#[ignore]`) and all 15 per-service `run-*.sh` runners are not in  |
| TEST-06 | P2 | Confirmed | RESOLVED-SRC | GitHub CI skips whole components that Jenkins runs (and vice versa); several suites run in no pipeline |
| TEST-07 | P2 | Confirmed | RESOLVED-SRC | Outbox lease/fencing "failure injection" tests against real Postgres never run in any pipeline |
| TEST-08 | P2 | Confirmed | NEEDS-DECISION | No coverage thresholds anywhere; coverage is reported for Python only |
| TEST-09 | P2 | Confirmed | RESOLVED-SRC | apps/web has 3 test files (31 tests) but no `test` script, so `npm test --workspaces` never runs them |
| TEST-11 | P2 | Confirmed | MITIGATED | Post-deploy "real browser boot" smoke is inert: playwright is not installed anywhere and the fallback is exit  |
| TEST-12 | P2 | Confirmed | PARTIAL | The only e2e/authz suite is thin and partly vacuous; no per-role matrix, no cross-org write tests |
| TEST-13 | P2 | Confirmed | PARTIAL | Performance gate (`loadtest/ci-gate.sh`) is wired to a workflow and a README that do not exist; no performance |
| TEST-14 | P2 | Confirmed | RESOLVED-SRC | `check-meeting-lifecycle-contract.py` (Go/Rust contract check) crashes and is not run by any pipeline |
| TEST-15 | P2 | Confirmed | RESOLVED-SRC | Desktop release workflow is not gated on tests and runs none |
| TEST-21 | P2 | Confirmed | PARTIAL | Migration testing is partial: up/apply-from-empty covered for Python, Go upgrade tests skipped, no rollback te |
| APP-05 | P3 | Confirmed | RESOLVED-SRC | File-transfer and attachment IPC handlers bypass the sender-validation table (weaker `sender === mainWindow.we |
| APP-06 | P3 | Confirmed | RESOLVED-SRC | `attachment:open` fetches any renderer-supplied https URL in the main process, no host allowlist or size cap;  |
| APP-07 | P3 | Confirmed | RESOLVED-SRC | DevTools reachable in production builds via the View menu / accelerator |
| APP-08 | P3 | Potential | RESOLVED-SRC | Plaintext fallback for the refresh-token mirror and task cache when safeStorage is unavailable; synchronous ma |
| APP-09 | P3 | Confirmed | NEEDS-DECISION | iOS push notifications are not functional; README documents a different mechanism than the code |
| APP-10 | P3 | Confirmed | PARTIAL | Mobile has no reproducible build/sign/distribution pipeline and release metadata is inconsistent |
| APP-11 | P3 | Confirmed | RESOLVED-SRC | Android release hardening: R8/shrinking off by default; unused dangerous permission `SYSTEM_ALERT_WINDOW` in t |
| APP-12 | P3 | Confirmed | PARTIAL | Documentation drift: desktop release docs and sources reference versions/paths that do not match the live feed |
| APP-13 | P3 | Confirmed | PARTIAL | macOS entitlements broader than necessary (relevant only when a signed mac build is shipped) |
| ARCH-10 | P3 | Confirmed | NEEDS-DECISION | `mail.owner_state_changed` events have a producer but no consumer (integrations-svc `mail_sync_worker` does no |
| ARCH-11 | P3 | Confirmed | PARTIAL | billing-svc internal API (/internal/v1/billing/*) has no callers; compose/config still wire auth-svc -> billin |
| ARCH-12 | P3 | Confirmed | PARTIAL | `.env.prod.example` omits variables production needs; many code-read variables are declared nowhere |
| ARCH-13 | P3 | Potential | NEEDS-DECISION | ws-gateway is a stateful singleton; scaling it by `--scale` silently splits Kafka partitions and loses events |
| ARCH-14 | P3 | Potential | NEEDS-DECISION | Redis has no maxmemory; docs/code comments still describe 2 GiB noeviction |
| ARCH-15 | P3 | Confirmed | NEEDS-DECISION | Event contract and routing logic are hand-duplicated across Go / Python / Rust / TypeScript with no generated  |
| ARCH-16 | P3 | Confirmed | NEEDS-DECISION | API versioning is inconsistent and there is no client-version negotiation while desktop/mobile clients auto-up |
| ARCH-17 | P3 | Potential | RESOLVED-SRC | billing purchase advisory lock: session lock on a pooled SQLAlchemy connection may leak if unlock fails |
| DB-10 | P3 | Confirmed | RESOLVED-SRC | Migration runners re-execute edited migrations (with RLS bypass) instead of refusing; check-migrations.mjs com |
| DB-11 | P3 | Confirmed | NEEDS-DECISION | billing-svc has no row-level security on any of its 9 org-scoped money tables |
| DB-12 | P3 | Confirmed | RESOLVED-SRC | messaging-svc `threads`, `thread_members`, `task_discussions` carry org_id but no RLS (documented as deliberat |
| DB-13 | P3 | Confirmed | NEEDS-DECISION | RLS is not a barrier to SQL injection or a compromised service: bypass GUC is session-settable and the runtime |
| DB-14 | P3 | Confirmed | PARTIAL | Retention gaps: billing-svc outbox is never pruned; integrations send-attempt tables and provider_activity hav |
| DB-15 | P3 | Confirmed | RESOLVED-SRC | Go services have no statement/idle-in-transaction timeouts; Postgres runs near-stock tuning |
| DB-16 | P3 | Confirmed | PARTIAL | Backup design weaknesses (when it is installed): unauthenticated AES-CBC, per-DB non-atomic dumps, local pruni |
| DB-17 | P3 | Confirmed | PARTIAL | Postgres CA private key is world-readable on the host and bind-mounted into the DB container |
| DB-18 | P3 | Confirmed | RESOLVED-SRC | Duplicate / redundant indexes (messaging-svc call tables) |
| FE-02 | P3 | Confirmed | RESOLVED-SRC | Web sign-out swallows a failed /auth/logout, so the refresh cookie stays valid |
| FE-03 | P3 | Confirmed | RESOLVED-SRC | Meeting chat and notes persist in localStorage across sign-out and user switch |
| FE-04 | P3 | Confirmed | PARTIAL | Access JWT still sent in the WebSocket URL query (`?token=`) |
| FE-05 | P3 | Confirmed | RESOLVED-SRC | ApiClient.req ignores caller AbortSignals: no cancellation on unmount or navigation |
| FE-06 | P3 | Confirmed | RESOLVED-SRC | Admin Panel (about 5.4K LOC) is statically imported into the public entry bundle; AdminApi signs out on any 40 |
| FE-07 | P3 | Confirmed | PARTIAL | Dead or misleading client surface and stale comments (documentation drift) |
| FE-08 | P3 | Confirmed | PARTIAL | Frontend quality gates not wired into the Jenkins Quality Gate |
| FE-09 | P3 | Potential | NEEDS-DECISION | Message lists are neither virtualized nor memoized |
| FE-10 | P3 | Confirmed | PARTIAL | ESLint ruleset is minimal |
| FE-11 | P3 | Confirmed | RESOLVED-SRC | Member-analytics UI strings are hard-coded English; locale checker cannot see them |
| FE-12 | P3 | Probable | RESOLVED-SRC | Unknown /app/tasks/:view values render a task list instead of a 404, and a few inputs have `outline-none` with |
| FE-13 | P3 | Confirmed | RESOLVED-SRC | Production bundle silently falls back to localhost for optional service bases |
| GO-04 | P3 | Confirmed | MITIGATED | WS tickets not enabled in prod; access JWT travels in the /ws query string (and /presence, /turn-credentials a |
| GO-05 | P3 | Confirmed | RESOLVED-SRC | notification-svc HTTP server has only ReadHeaderTimeout |
| GO-06 | P3 | Confirmed | RESOLVED-SRC | ws-gateway presence query is not tenant-scoped |
| GO-07 | P3 | Potential | RESOLVED-SRC | Background goroutines in messaging-svc without panic recovery |
| GO-08 | P3 | Potential | RESOLVED-SRC | Unbounded list queries on channel endpoints (ListChannels, ChannelMemberIDs) against a 10-connection pool |
| GO-09 | P3 | Confirmed | RESOLVED-SRC | notification-svc consumer shuts the whole service down on any non-poison batch error |
| OPS-13 | P3 | Confirmed | MITIGATED | Production runs the Rust migration partially: CI for those images is not executed on GitHub and is not a deplo |
| OPS-14 | P3 | Confirmed | RESOLVED-SRC | Systemd unit templates and docs describe a different host (documentation drift); a verbatim install would fail |
| OPS-15 | P3 | Confirmed | PARTIAL | CI coverage and supply-chain gaps (lower severity) |
| OPS-16 | P3 | Potential | RESOLVED-SRC | Hard 60-second health ceiling plus migrations at container boot can turn a slow migration into a failed deploy |
| OPS-17 | P3 | Confirmed | PARTIAL | Floating or tag-only third-party images; `:latest` defaults in compose |
| PY-10 | P3 | Potential | RESOLVED-SRC | Renewal run aborts on first unexpected exception; one poison membership blocks all later ones |
| PY-11 | P3 | Potential | RESOLVED-SRC | Lock-order inversion between renewal and membership-commitment updates |
| PY-12 | P3 | Probable | RESOLVED-SRC | Non-UUID path/query values reach uuid columns and surface as HTTP 500 |
| PY-13 | P3 | Probable | RESOLVED-SRC | Integrations OAuth callback keeps a DB transaction open across IdP token exchange and userinfo calls (Python p |
| PY-14 | P3 | Confirmed | RESOLVED-SRC | Webhook stores the full Razorpay payload (payer PII) in `credit_purchases.gateway_last_event`, overwritten on  |
| PY-15 | P3 | Confirmed | RESOLVED-SRC | Hard-coded individual's e-mail address as fallback support recipient |
| PY-16 | P3 | Confirmed | RESOLVED-SRC | Dead, duplicated `_drain_once_legacy` outbox code in three services (and copy-paste of outbox/migration runner |
| PY-17 | P3 | Confirmed | RESOLVED-SRC | paise->rupees conversion uses float division in three places before Decimal comparison |
| PY-18 | P3 | Confirmed | RESOLVED-SRC | Idempotency-Key replay does not verify the request matches the stored purchase |
| PY-19 | P3 | Confirmed | RESOLVED-SRC | Platform-operator pricing update accepts any JSON for any known key; keys the code reads cannot be changed via |
| PY-20 | P3 | Confirmed | MITIGATED | AEIV event retry back-off in `process_event` ignores `retry_count`; failed events retried forever |
| PY-21 | P3 | Potential | RESOLVED-SRC | Order-creation advisory-lock connection can leak, and a failed unlock returns a still-locked session to the po |
| PY-22 | P3 | Confirmed | RESOLVED-SRC | Migration runner re-executes any migration whose file content changed after apply |
| PY-23 | P3 | Potential | RESOLVED-SRC | telemetry rollup filters events with a non-sargable expression (Python path not live) |
| RS-06 | P3 | Confirmed | RESOLVED-SRC | `rust-services/tmp/` (17 tracked files) is test side-effect output committed by accident and not git-ignored |
| RS-07 | P3 | Confirmed | RESOLVED-SRC | Stale "STATUS: written without a compiler; never compiled or executed" headers in code that is compiled and se |
| RS-08 | P3 | Potential | RESOLVED-SRC | Background-worker liveness is not part of readiness; panics are unwind-and-die-silently |
| RS-09 | P3 | Confirmed | MITIGATED | 250 ms Redis budgets plus a single shared connection that is dropped on any timeout turn VM stalls into 503s / |
| RS-10 | P3 | Potential | PARTIAL | Graceful shutdown has no deadline; compose gives the Rust services the default 10 s stop window |
| RS-11 | P3 | Confirmed | PARTIAL | Rust auth-svc promotion guard exists only in the Makefile; not in the binary and not wired into Jenkins |
| RS-12 | P3 | Confirmed | PARTIAL | Support-request recipient is a hard-coded individual's mailbox (fallback in email-worker, fixed in auth-svc) |
| RS-13 | P3 | Confirmed | NEEDS-DECISION | CORS accepts `Origin: null` / `file://` / `app://` with `Allow-Credentials: true` in production (legacy parity |
| RS-14 | P3 | Potential | RESOLVED-SRC | Latent secret exposure via `#[derive(Debug)]` on credential-bearing config structs |
| SEC-A-06 | P3 | Confirmed | RESOLVED-SRC | Purge job does not delete `invite_batches` rows for a purged org (data retention gap) |
| SEC-A-07 | P3 | Confirmed | RESOLVED-SRC | Shared Redis password and non-atomic rate-limit INCR/EXPIRE (self-healing but racy) |
| SEC-A-08 | P3 | Confirmed | RESOLVED-SRC | Hardcoded personal support recipient address in source; `/auth/support` has no dedicated rate limit |
| SEC-A-09 | P3 | Confirmed | MITIGATED | ws-gateway still accepts the access JWT in the `?token=` query string; the ticket flow is uncompiled source |
| SEC-A-10 | P3 | Potential | RESOLVED-SRC | `/presence/query` is an org-membership/online oracle for any user id supplied |
| SEC-A-11 | P3 | Confirmed | PARTIAL | Super-admin helper scripts use default compose + `.env` and can touch prod credentials |
| SEC-B-06 | P3 | Confirmed | NEEDS-DECISION | Production at-rest encryption uses the "dev" KEK provider: master key derived from an env-var passphrase prese |
| SEC-B-09 | P3 | Confirmed | MITIGATED | WebSocket authenticates with the access JWT in the URL query by default; the ticket mechanism is disabled in p |
| SEC-B-10 | P3 | Confirmed | NEEDS-DECISION | Credentialed CORS is allowed for the opaque `null` origin and any `file://`/`app://` origin in production on e |
| SEC-B-11 | P3 | Confirmed | RESOLVED-SRC | ws-gateway `/presence/query` returns online status for arbitrary user IDs without org scoping |
| SEC-B-12 | P3 | Confirmed | PARTIAL | Infrastructure/edge containers run with default privileges: Caddy (internet edge) as root with all capabilitie |
| SEC-B-13 | P3 | Confirmed | MITIGATED | cAdvisor (declared in prod compose, not currently running) mounts `/var/run` including docker.sock, and `/` re |
| SEC-B-14 | P3 | Confirmed | PARTIAL | Secrets passed on container command lines; coturn peer-deny list incomplete |
| SEC-B-15 | P3 | Confirmed | PARTIAL | Secret files on the host are group/world-readable; the Postgres CA private key sits in the directory mounted i |
| SEC-B-16 | P3 | Confirmed | PARTIAL | No rate limiting at the edge, and several public routes bypass the WAF |
| SEC-B-17 | P3 | Confirmed | PREPARED | Supply-chain: `deepmerge` is aliased at the repo root to a third-party fork, with phantom root dependencies |
| SEC-B-18 | P3 | Confirmed | PARTIAL | Reproducibility gaps in dependency manifests (Python hashes, mobile native lockfiles, floating image tags) |
| SEC-B-19 | P3 | Confirmed | PARTIAL | Chat attachments are not malware-scanned and accept any file type (ClamAV is wired only to external-mail attac |
| TEN-03 | P3 | Confirmed | NEEDS-DECISION | billing-svc has no RLS on any table (confirms prior claim; no exploit found) |
| TEN-04 | P3 | Confirmed | RESOLVED-SRC | GET /api/v1/billing/ledger `before` cursor subquery is not org-scoped |
| TEN-05 | P3 | Confirmed | NEEDS-DECISION | RLS bypass is a plain custom GUC any statement on the app role can set; app roles own their tables |
| TEST-10 | P3 | Probable | PREPARED | New WS-ticket (SEC-01) tests and some desktop/web tests were written source-only and "NOT RUN" but are committ |
| TEST-16 | P3 | Confirmed | PARTIAL | Several test files/suites exist that no GitHub pipeline executes |
| TEST-17 | P3 | Confirmed | NEEDS-DECISION | Mock-only / fake-DB unit tests assert SQL strings and call wiring, not behaviour (samples) and ~120 tests have |
| TEST-18 | P3 | Probable | NEEDS-DECISION | Timing-based tests: 134 `time.Sleep` in Go tests, 57 sleeps in Python tests; `-race` used only in GitHub CI |
| TEST-19 | P3 | Confirmed | PREPARED | Leftover test infrastructure on the prod host (read-only observation) |
| TEST-20 | P3 | Confirmed | PARTIAL | Minor CI hygiene: non-blocking and filtered steps |
| TEST-22 | P3 | Confirmed | PREPARED | Developer hazard: testcontainers-backed integration tests spawn containers on whatever Docker daemon the runne |
| APP-14 | INFO | Confirmed | PARTIAL | Third-party signing action pinned to a mutable branch commit; macOS release leg fails hard without credentials |
| ARCH-18 | INFO | Confirmed | NO-ACTION | Kafka and Redis are single-node with RF=1 / no replica; Postgres is single instance (accepted single-VM topolo |
| ARCH-19 | INFO | Confirmed | NO-ACTION | Outbox claim transactions hold row locks across the Kafka produce (accepted trade-off, bounded) |
| DB-19 | INFO | Confirmed | PARTIAL | Documentation drift (INFO) |
| GO-10 | INFO | Confirmed | PARTIAL | Documentation/comment drift in Go source |
| OBS-02 | INFO | Confirmed | NO-ACTION | Audit and remediation were therefore performed on an isolated export of 56f4525a |
| PY-24 | INFO | Confirmed | RESOLVED-SRC | Request body cap is Content-Length-only in every Python service |
| PY-25 | INFO | Confirmed | NEEDS-DECISION | Purchase flow has no refund/dispute handling; `refunded` status unreachable; double-capture only logged |
| PY-26 | INFO | Confirmed | PARTIAL | Documentation/infra drift noticed while verifying |
| SEC-A-12 | INFO | Confirmed | RESOLVED-SRC | Documentation drift: docs/comments state per-service secret isolation and WS ticket as shipped |
| SEC-B-20 | INFO | Confirmed | PARTIAL | Hygiene and documentation drift items |
| SEC-B-21 | INFO | Confirmed | PARTIAL | Desktop installers served from /downloads include unsigned test builds |
| TEN-06 | INFO | Confirmed | RESOLVED-SRC | Documentation drift: migration 0035 claims threads/thread_members have no RLS (they do); prior claim (b) partl |
| TEN-07 | INFO | Confirmed | RESOLVED-SRC | billing-svc /webhooks/razorpay reachable through the public edge; stale docstring |

## Findings (full evidence)


### ═══ P0 (0) ═══


### ═══ P1 (14) ═══

#### ARCH-01 — Every container receives every secret (single shared env_file), including internet-facing graph-gw and ws-gateway
- Severity: P1 | Status: Confirmed | Platform: infra | Component: docker-compose.prod.yml `x-svc-defaults`
- Location: `docker-compose.prod.yml:108-117` (comment), `:152-158` (env_file anchor); inherited by auth-svc, task-svc, notification-svc, messaging-svc, integrations-svc, billing-svc, telemetry-svc, sticky-svc, sticky-relay, ws-gateway, graph-gw, email-worker; rust.d overrides do not re-declare env_file.
- Explanation: The compose header documents that per-service secret isolation was deliberately traded for one merged `.env.prod` ("every *_INTERNAL_TOKEN ... single merged file"). Result: each of the 20+ app containers holds the Postgres superuser password, all nine per-service DB role passwords/URLs, every X-Internal-Token (AUTH/TASK/MESSAGING/INTEGRATIONS/BILLING/STICKY/WS_GATEWAY), DATA_MASTER_PASSPHRASE (KEK), REDIS_PASSWORD, SMTP_PASSWORD, LIVEKIT_API_SECRET and JWT_PRIVATE_KEY_PATH. Verified on the running containers by listing variable NAMES only (docker inspect | cut -d= -f1): graph-gw-1, sticky-relay-1 and ws-gateway-1 all carry POSTGRES_PASSWORD, DATA_MASTER_PASSPHRASE, *_DB_PASSWORD, *_DATABASE_URL, all *_INTERNAL_TOKEN, REDIS_PASSWORD, SMTP_PASSWORD, LIVEKIT_API_SECRET, JWT_PRIVATE_KEY_PATH.
- Root cause: x-svc-defaults env_file anchor pulled the whole .env.prod into every service.
- Impact: One RCE/SSRF/env-leak in the weakest, most exposed container (graph-gw parses untrusted GraphQL; ws-gateway terminates public websockets) yields superuser access to all nine databases (cross-tenant data, bypass of per-service DB roles and RLS), every service-to-service token (forge internal calls), the column-encryption KEK passphrase and the SMTP credential. The per-service DB-role design (infra/postgres/init/02-create-roles.sh) provides no isolation in practice.
- Verification: `docker inspect task-board-prod-graph-gw-1 --format '{{range .Config.Env}}{{println .}}{{end}}' | cut -d= -f1 | grep -E 'POSTGRES_PASSWORD|DATA_MASTER_PASSPHRASE|INTERNAL_TOKEN'` (names only). Compose lines above.
- Remediation: Split into per-service env files (or docker/compose `secrets:` + per-service `environment:`) so each container gets only its own DB URL, its own inbound token and the outbound tokens for callees it actually calls; remove POSTGRES_PASSWORD, DATA_MASTER_PASSPHRASE and JWT_PRIVATE_KEY_PATH from every service except the ones that use them (KEK only where Cryptor is built; private key only auth-svc).
- Prerequisites: matrix of which service reads which var (see "Inventory facts" -> env/dependency tables). Rotation of all secrets afterwards is advisable.
- Complexity: M
- Evidence: ```x-svc-defaults: &svc-defaults ... env_file: - path: .env.prod required: false``` and header "see the dated addendum ... for why that per-service isolation was traded for a single merged file."
- **Remediation status:** RESOLVED-SRC — See SEC-A-01: internet-facing graph-gw and ws-gateway no longer get every secret (graph-gw none; ws-gateway only own tokens/Redis). Rust overlays inherit the same lists; each Rust service's own env names were checked against them.

#### ARCH-02 — None of the BlissWork maintenance / backup / data-lifecycle timers are installed on the production host
- Severity: P1 | Status: Confirmed (host state); effect on data = Probable | Platform: infra | Component: infra/systemd, scripts/*
- Location: `infra/systemd/*.timer` (templates); host: `systemctl list-unit-files | grep -i bliss` shows only `blisswork-vm-memory.{service,timer}`; no user timers; `/etc/cron.d` has only e2scrub_all; no crontab.
- Explanation: The repo defines 12 timers: backup 02:30, restore-test 03:30, gc-attachments 04:00, org-purge 05:00, prune-event-tables 02:05, redact-expired-secrets */15, refresh-token-prune hourly :17, telemetry-prune 04:30, telemetry-rollup 01:30, billing-sync */15, billing-reconciliation-staging, media-disk hourly. Only vm-memory is installed. Additionally the unit templates hard-code `/home/ubuntu/BlissWork/Bliss-Work/...` (snap docker) whereas this host is user `blisswork`, repo at /home/blisswork/projects/Bliss-Work/Bliss-Work (the README itself says to use `install-backup-timers.sh`, which renders paths). `/home/ubuntu/BlissWork` contains only Bliss-Website/downloads. No Makefile/Jenkinsfile target installs timers (grep for install-backup-timers/OnCalendar in Makefile, Jenkinsfile, scripts/ci: no hits). Nothing runs these jobs in-process either (auth-svc lifespan starts only poller, routing consumer, capacity reporter, authz publisher, audit archive; the telemetry rollup IS in-process).
- Root cause: timers were never installed/rendered for this host after the VM move.
- Impact (if no external scheduler exists, which I could not see): (a) no automated DB backups or restore tests (data-loss exposure); (b) `outbox`, `consumed_events`, `idempotency_keys` tables never pruned (scripts/prune-event-tables.sh header: nothing else ever deletes them) -> unbounded growth on a disk that already filled once; (c) raw single-use password-reset/verify/invite URLs stay readable in `authdb.outbox.payload` indefinitely (redact_expired_secrets docstring); (d) expired refresh tokens accumulate; (e) scheduled org deletion (purge-orgs) never executes; (f) telemetry prune never runs; (g) orphaned attachment blobs never GC'd.
- Verification: `systemctl list-timers --all --no-pager`; `systemctl list-unit-files | grep -i bliss`; `crontab -l`; `ls /etc/cron.d`. Backups in /var/backups/blisswork could not be listed (permission denied) so a manual/other-scheduler backup is Not verified.
- Remediation: run `infra/systemd/install-backup-timers.sh` / install-reconcile-timers.sh for this host's paths; add an alert on timer last-success age; add an install step to the deploy runbook/Makefile; make the jobs idempotent under `compose exec` into a specific replica (they exec into whichever auth-svc replica `compose exec` picks).
- Prerequisites: confirm no external scheduler (Jenkins/host elsewhere) is doing these.
- Complexity: S
- Evidence: ```systemctl list-unit-files | grep -i bliss  ->  blisswork-vm-memory.service / blisswork-vm-memory.timer```
- **Remediation status:** PREPARED — All maintenance, backup, purge and lifecycle timers are covered by one installer with dry-run default, rendered host-agnostic units and a runbook of every human step. Nothing installed.

#### DB-01 — No scheduled backups exist on the production host and there is no PITR; RPO is "unbounded"
- Severity: P1 | Status: Confirmed | Platform: infra | Component: postgres / backup
- Location: `infra/systemd/*.timer` (not installed), `docker-compose.prod.yml:512-613` (stock image, no archive_mode), `infra/postgres/Dockerfile:1-28`, `infra/postgres/pgbackrest.conf:1-35`
- Explanation: The repo ships blisswork-backup/restore-test/prune/org-purge timers, but on this VM (which is the prod host) none is installed. `systemctl list-unit-files | grep blisswork` returns only `blisswork-vm-memory.{service,timer}`. `/var/backups/blisswork` (the unit's BACKUP_DIR) exists but its top-level mtime is 2026-10-27 06:17 (root, 0700), i.e. no backup set has been created/rotated in that directory for 5+ weeks. `/etc/blisswork-backup.env`, `/etc/blisswork/` (signing key dir) do not exist. The only DB dumps on the host are an ad-hoc, UNENCRYPTED set from the 2026-11-25 org-migration (`/home/blisswork/rnr-backups/dst-20261125T094737Z/*.dump`, mode 0600, small). WAL archiving/PITR is "prepared, not applied": `postgres` still runs the stock image with no `archive_mode`; `infra/postgres/Dockerfile` is "NOT YET REFERENCED BY docker-compose.prod.yml". The unit files also hardcode `/home/ubuntu/BlissWork/...` (12 files) which is not this host's checkout (`/home/ubuntu/BlissWork` holds only Bliss-Website/downloads), so copying them verbatim would install failing timers (install-backup-timers.sh exists to render host-correct copies but has not been run). docs/BACKUPS.md:66-80 itself admits "no scheduled backup" and ~24h RPO, but the actual state is worse: RPO is the time since the last manual dump.
- Root cause: backup automation was written for a different host and never installed on the host that serves production; WAL archive change deferred because `archive_mode` needs a restart.
- Impact: A single-disk host (/dev/sda1, 290G, 70% used) holds the only copy of 9 databases + chat media. Disk loss, operator error (`DROP`, bad migration — see DB-02), or the previously seen disk-full/VM power-off events (prod Kafka incident 2026-11-20, VM shutdowns 2026-11-28) can lose all customer data with no recovery path. It also blocks auth-svc's permanent-org-deletion safeguard, which requires a signed backup manifest + restore evidence (scripts/backup-db.sh:36-41) — those deletions can never become eligible.
- Verification: `systemctl list-unit-files | grep -i blisswork`; `systemctl list-timers --all`; `stat -c '%y %U' /var/backups/blisswork`; `ls /etc/blisswork-backup.env /etc/blisswork` (both ENOENT); `grep -n archive_mode docker-compose.prod.yml` (no match). Contents of /var/backups/blisswork not listable (root 0700) — inference from directory mtime, so "no new set since 2026-10-27" is Probable rather than certain; absence of timers is certain.
- Remediation: Run `infra/systemd/install-backup-timers.sh --offsite-remote ... --apply` (create /etc/blisswork/backup.key, store a copy off-host), take and verify one manual backup+restore-test now, then schedule the pgBackRest change (own maintenance window) with an off-host repo (repo1-path is local disk today, pgbackrest.conf:15-16).
- Prerequisites: root on the VM; off-host destination; key custody decision.
- Complexity: M
- Evidence: ```blisswork-vm-memory.timer enabled   (only blisswork unit file present)
drwx------ 3 root root ... Oct 27 06:17 /var/backups/blisswork
docker-compose.prod.yml:513  image: postgres:17-alpine@sha256:dc17...   (no archive_mode)```
- **Remediation status:** PREPARED — Backup + restore-test + freshness timers, off-host copy and signed manifests prepared via the installer; no PITR/WAL archiving (RPO = backup interval). Nothing installed or run.

#### OPS-01 — Production has no database backups, no WAL archiving, and none of the retention/maintenance timers are installed
- Severity: P1 | Status: Confirmed | Platform: infra | Component: backup / systemd / postgres
- Location: `infra/systemd/*.timer` (not installed); `docker-compose.prod.yml:512-560` (postgres command has no archive settings); host `/etc/systemd/system`
- Explanation: On this VM only `blisswork-vm-memory.timer` is installed. `systemctl list-timers --all` and `systemctl list-unit-files | grep -i bliss` show no `blisswork-backup`, `restore-test`, `refresh-token-prune`, `telemetry-prune/rollup`, `org-purge`, `gc-attachments`, `prune-event-tables`, `redact-expired-secrets`, `billing-sync`, `media-disk` units. There is no user/root crontab. `/var/backups/blisswork` (root-only) contains only `postgres/recovery-20261027T061725Z/` holding a 2147-byte `cluster.sql` from 2026-10-27; no `*.sql.enc` or `bk-*.manifest.json` exists anywhere on the filesystem (`find / -xdev`). Live Postgres reports `archive_mode=off`, `wal_level=replica`. The data lives only in the local Docker volume `task-board-prod_pgdata` on a single disk.
- Root cause: The VM was migrated from the original VPS; the units were never re-installed. The templates are host-specific (see OPS-14) so a plain copy would fail. The `*-prune`, `gc-attachments`, `org-purge`, `redact-expired-secrets` and `billing-sync` jobs are application-correctness/retention jobs that also do not run.
- Impact: Any disk/VM loss, operator error, or a bad migration (see OPS-04) on the production DB is unrecoverable (RPO = infinity). Token/telemetry/event tables grow unbounded; expired-secret redaction and org purge never run. If there is a hypervisor-level snapshot policy it is not visible from the guest (Not verified) — treat as P0 if none exists.
- Verification: `systemctl list-timers --all --no-pager | grep -i bliss` -> only vm-memory; `sudo find /var/backups/blisswork -maxdepth 3` -> one 2 KB file; `docker exec task-board-prod-postgres-1 psql ... -c "show archive_mode"` -> `off`.
- Remediation: Run `infra/systemd/install-backup-timers.sh --offsite-remote ... --apply` (renders host-correct units) plus `install-reconcile-timers.sh`; create the backup key and manifest-signing key and store a copy off-host; enable WAL archiving (pgBackRest per `infra/postgres/Dockerfile` notes) in a maintenance window; take and restore-test one backup BEFORE the next deploy; add a pre-migration dump to `prod-deploy` (OPS-04).
- Prerequisites: owner-provided off-host target and key custody
- Complexity: M
- Evidence: ```$ systemctl list-unit-files | grep -i bliss  ->  blisswork-vm-memory.service / blisswork-vm-memory.timer only
$ sudo ls -la /var/backups/blisswork/postgres/recovery-20261027T061725Z/cluster.sql -> 2147 bytes
show archive_mode -> off```
- **Remediation status:** PREPARED — Same as DB-01/SEC-B-01: timers, backup, restore-test, freshness and off-host copy prepared in one installer; a human must run it (runbook steps 1-3). Nothing installed.

#### OPS-02 — The observability/alerting stack is not running in production; no alert can reach anyone
- Severity: P1 | Status: Confirmed | Platform: infra | Component: prometheus / alertmanager / grafana / loki / exporters
- Location: `docker-compose.prod.yml:1431-1640` (stack defined, no `profiles:`, excluded from deploy by `Makefile:408-415` comment/`DEPLOY_CORE_SERVICES`); `infra/observability/prometheus/rules/*.yml` (about 130 alerts, defined only in git)
- Explanation: `docker ps -a` lists no prometheus, alertmanager, grafana, loki, tempo, otel-collector, pushgateway, postgres/redis/kafka-exporter or cadvisor container. `make prod-deploy` deliberately never starts them (`DEPLOY_CORE_SERVICES` excludes them), so they only exist if an operator started them by hand. Therefore none of the alerts for Kafka lag (`KafkaConsumerLagHigh`), disk (`HostDiskFillingUp`), DB connections, 5xx (`ServiceHigh5xxErrorRate`), `CoreServiceDown`, `BackupFailed/BackupStale`, Redis, outbox, or VM memory can fire. The one running monitor, `blisswork-vm-memory.timer`, writes to syslog (`logger`) and to `/var/lib/blisswork-alerts/vm_memory.prom`; there is no node_exporter/textfile consumer and no `ALERT_COMMAND` configured, so nobody is notified. Docs (`docs/OBSERVABILITY-ALERTS.md`, DEPLOYMENT_AND_INFRASTRUCTURE.md §5) describe a Prometheus that ran on the old VPS; they say alert delivery was also a dev sink with a non-URL webhook secret there.
- Root cause: The stack was left out of the deploy path and never started on the migrated VM.
- Impact: Silent outages: DB down, Kafka stuck, disk full (the 2026-11-20 incident class), cert/edge failure, 5xx storms and failed/absent backups are all unobserved. Only the 60 s deploy-time health gate and Docker HEALTHCHECK restart/mark exist.
- Verification: `docker ps -a --format '{{.Names}}'` (no observability names); `grep -n 'DEPLOY_CORE_SERVICES' Makefile` shows the exclusion; `ls /etc/default/blisswork-vm-memory` shows thresholds only.
- Remediation: Start the stack (with ALERTMANAGER_WEBHOOK_URL_FILE pointing at a real https receiver; run `scripts/preflight-alertmanager-webhook.mjs`), add a node_exporter with the textfile directory, add an external uptime probe (HTTPS + cert expiry; there is no blackbox/cert-expiry rule at all), and an alert route for backup/disk that does not depend on the host being healthy.
- Prerequisites: owner decision on receiver; OPS-01 for backup alerts to have a source
- Complexity: M
- Evidence: ```# Makefile: "Deliberately EXCLUDES the observability stack (otel-collector, prometheus, ... grafana)"
docker ps -a | grep -Ei 'prometheus|alertmanager|grafana|loki' -> (no match)```
- **Remediation status:** PREPARED — Observability services behind profile 'observability' (--profile observability); node-exporter added; HostDiskFillingUp uses real node_filesystem_* metrics with a promtool test. Needs alert receiver (owner), Grafana password, disk headroom; nothing started.

#### OPS-03 — Push-triggered auto-deploy compiles every image on the production VM with no resource guard
- Severity: P1 | Status: Probable | Platform: ci/infra | Component: deploy-prod.yml / Makefile prod-deploy
- Location: `GH:deploy-prod.yml:97-104` (ssh `make prod-deploy`); `Makefile:919-966` (`deploy_build_or_pull_images`: `compose build` of Go/Python/Rust images on this host); `Makefile:1061-1068` (`npm ci` + vite build in `web-builder`); `docker-compose.prod.yml:171-172` ("No per-service PID/CPU/memory limits (the VM is the boundary)")
- Explanation: Each push to Prod-Sid that passes CI makes GitHub SSH into this production VM and run `make prod-deploy`, which builds every changed image locally (13 service images, Rust `cargo build --release` with `CARGO_BUILD_JOBS=3`, `npm ci` + Vite). Container caps were removed 2026-11-26, the VM has 29 GiB RAM, no swap, and the memory monitor only logs. The deploy has no `MemAvailable`/PSI guard (grep for MemAvailable/memguard in `Makefile` finds nothing; guards exist only in `scripts/go-pg-tests.sh`), and its lock is a `/tmp` flock that does not serialize against other builds on the same Docker daemon (ad-hoc sessions, `bliss-itest-*`, `ws-load-test-*` containers coexist on it). Repo docs record the hypervisor powering the prod VM off twice after parallel Rust work (docs/operations/INCIDENTS_AND_HARDENING.md, memory-reservations.md).
- Root cause: Build and run share one host; "pull mode" (`REGISTRY`/`PRELOADED`, Jenkins) exists but is not what the workflow uses.
- Impact: A routine push can saturate RAM/IO and take the whole production stack (postgres, kafka, ws-gateway) down mid-rollout; the ERR-trap rollback itself needs memory and may not finish. Static risk; prior incident evidence is documentary.
- Verification: read the cited lines; `docker system df` shows 23 GB build cache and 66 images on the prod daemon.
- Remediation: Build elsewhere (Jenkinsfile/registry path is already implemented: `RELEASE_MANIFEST` digest deploys) and make the workflow call the pull-mode deploy; or add an abort-if `MemAvailable < N GiB` check and `nice/ionice`/BuildKit parallelism limits to `deploy_build_or_pull_images`; disable the auto-trigger until then.
- Prerequisites: build host (memory notes say none exists)
- Complexity: M
- Evidence: ```ssh -T -i ~/.ssh/id_deploy -o StrictHostKeyChecking=yes "$VPS_USER@$VPS_HOST" "$REMOTE_CMD"   # REMOTE_CMD = make -C ... prod-deploy
log "Building service images"; compose build "${legacy[@]}"```
- **Remediation status:** MITIGATED — Resource guard before any build on the production host (RAM/PSI/load/disk), wired into prod-deploy; static-tested only (DEPLOY_LIB bash -n). Compiling on prod is still possible by override.

#### OPS-04 — The next auto-deploy applies a flagged backward-incompatible migration; the backcompat gate is skipped on push, there is no pre-migration backup, and rollback does not revert schema
- Severity: P1 | Status: Confirmed (the rollback left authdb on migrations 0040-0043 while old images ran) | Platform: ci/backend | Component: ci.yml migration-backcompat, Makefile deploy_core/deploy_rollback
- Location: `GH:ci.yml:178-181` (`if: github.event_name == 'pull_request'`); `Makefile:1021-1022` ("each service runs its migrations at boot"), `Makefile:1319-1450` (`deploy_rollback` restores images only); `services/auth-svc/migrations/0043_remove_donation_schema.sql`, `services/billing-svc/migrations/0014_remove_donation_schema.sql`
- Explanation: The backcompat lint only runs for pull requests, but this repo deploys by direct push to Prod-Sid, so on the path that actually ships it never runs. Running it by hand against the deployed baseline (`BASE_REF=3d28c0ce node scripts/check-migration-backcompat.mjs`, read-only) reports `BLOCKING services/auth-svc/migrations/0043_remove_donation_schema.sql line 45: DROP COLUMN`, no `ACKNOWLEDGE-BREAKING` marker present. `0014` drops six `support_donation*` tables (guarded: it raises if any row exists). The pending range 3d28c0ce..HEAD is 5 commits / 876 files / 19 migration files. During the rollout old and new replicas coexist (2 replicas per service); after a post-migration failure `deploy_rollback` recreates the OLD images against the already-migrated DB. `prod-deploy` contains no pg_dump/backup step (grep for `pg_dump|backup-db` in Makefile: none), and OPS-01 shows no backup exists.
- Root cause: Gate scoped to `pull_request`; migrations run as a side effect of container boot rather than as a gated step; rollback is image-only.
- Impact: A failed or partially failed deploy leaves production on old code with a schema it cannot use (dropped `billing_handover_tokens.donation_id`, dropped donation tables) and with no backup to restore from.
- Verification: command above; `grep -n "pull_request" .github/workflows/ci.yml` line 181.
- Remediation: Run the backcompat lint on push too (diff against `github.event.before`) and make it a deploy precondition; either add `ACKNOWLEDGE-BREAKING` with justification or split the drop into a later release; add a mandatory verified pre-deploy dump to `prod-deploy` and refuse to deploy with new migrations if the last good backup is older than N hours; document that rollback past a migration needs a restore.
- Prerequisites: OPS-01
- Complexity: M
- Evidence: ```ci.yml:181:    if: github.event_name == 'pull_request'
BLOCKING  services/auth-svc/migrations/0043_remove_donation_schema.sql  line 45: DROP COLUMN```
- **Remediation status:** MITIGATED — Backcompat gate now runs in the deploy path against the DEPLOYED commit (last-deployed-sha), also on push in CI; verified pre-migration backup is mandatory; rollback prints that schema was NOT reverted. Cannot undo schema.

#### OPS-05 — Signed desktop release is published to the live auto-update feed on every push, with no CI gate
- Severity: P1 | Status: Confirmed | Platform: ci/desktop | Component: release.yml
- Location: `GH:release.yml:81-90` (triggers: `push: branches: [Prod-Sid]`), header comment lines 45-54; publish steps `release.yml:575-715`
- Explanation: `release.yml` runs on every push to Prod-Sid (and v* tags), builds installers (Windows on a self-hosted runner, mac/Linux hosted), signs (SSL.com eSigner, Apple Developer ID notarization when secrets exist) and rsyncs them plus the `latest*.yml` manifests to the downloads directory the desktop updater polls. The comment states the `workflow_run: CI` gate was deliberately removed. The workflow's own jobs include some artifact checks, but unit tests, lint, Trivy, gitleaks and the e2e suite are not prerequisites.
- Root cause: Release decoupled from CI because of version-numbering concerns.
- Impact: A commit that fails CI (or a malicious/bad commit by anyone with push rights) is signed with the company certificate and pushed to every installed desktop client by auto-update; rollback of an update feed does not downgrade installed clients.
- Verification: read lines 81-90 and the `needs:` graph (no dependency on CI).
- Remediation: Trigger on `workflow_run` for CI (using `head_sha` for checkout, which the version job already supports via `needs.version.outputs.sha`) or require a protected `v*` tag created after green CI; add an `environment:` with required reviewers for the signing/publish job.
- Prerequisites: none
- Complexity: S
- Evidence: ```on:
  push:
    branches: [Prod-Sid]
    tags: ["v*"]```
- **Remediation status:** MITIGATED — Desktop publish requires CI success for the commit (gate job) and the desktop-release environment; approval needs reviewers configured by a human. Auto-publish on push still exists behind that approval.

#### PY-01 — Deploying HEAD runs fail-closed donation-drop migrations in billing-svc and auth-svc; prod data state unverified
- Severity: P1 | Status: Confirmed (occurred in production 2026-12-05: deploy health-gate failed and auto-rolled back) | Platform: backend/infra | Component: billing-svc migration 0014, auth-svc migration 0043
- Location: `services/billing-svc/migrations/0014_remove_donation_schema.sql:23-40`; `services/auth-svc/migrations/0043_remove_donation_schema.sql:21-35`; runner `services/billing-svc/app/db.py:run_migrations` (called from `app/main.py` lifespan before the app serves)
- Explanation: Both migrations `RAISE EXCEPTION` (and the service aborts startup) if any historical donation row still exists. They are designed to be preceded by a manual archive step (`tools/donation-archive/donation_archive.py export -> verify -> remove`). Migrations run on every replica boot inside the lifespan, so an un-archived row makes the container crash-loop. For auth-svc this is an authentication outage, not just a billing one. The running prod images (3d28c0ce) predate these files, so the first deploy of HEAD is the first time they execute.
- Root cause: schema removal coupled to service boot with a manual precondition that nothing in the deploy path (compose/Makefile) enforces.
- Impact: If prod holds any `support_donations*` row or any `billing_handover_tokens` donation row, billing-svc (2 replicas) and auth-svc (2 replicas) fail to start on deploy. Whether prod holds such rows was NOT verified (no DB access). Prior-session notes (not evidence) say an archive had not been made and legacy pending rows existed.
- Verification: read both SQL files; `docker ps` shows prod on 3d28c0ce; `grep -n RAISE` in both files.
- Remediation: before any deploy of this tree, run the count queries read-only against prod and either archive or confirm zero; add a pre-deploy gate (`make prod-deploy`) that runs the same counts and aborts before rolling auth-svc; consider making 0043 non-fatal (log + skip DROP) for auth-svc so a data-hygiene issue cannot cause a login outage.
- Prerequisites: prod DB read access (owner decision).
- Complexity: S
- Evidence: ```IF n > 0 THEN RAISE EXCEPTION 'refusing to drop %: % historical donation row(s) are still present; archive them first ...'```
- **Remediation status:** MITIGATED — Migrations stay fail-closed. New read-only preflight (scripts/ops/preflight-donation-rows.sh) blocks prod-deploy when donation rows exist or the count cannot be determined, pointing to tools/donation-archive. Not run.

#### SEC-A-01 — One merged .env.prod hands every internal token, DB credential and KEK secret to every service container
- Severity: P1 | Status: Confirmed (config read) / blast radius Potential | Platform: infra | Component: docker-compose.prod.yml `x-svc-defaults`
- Location: `docker-compose.prod.yml:108-122` (symbol: `x-svc-defaults` env_file comment/anchor)
- Explanation: Every application service inherits the single `.env.prod` via `<<: *svc-defaults`. The file defines BILLING/AUTH/TASK/MESSAGING/WS_GATEWAY/INTEGRATIONS/STICKY `*_INTERNAL_TOKEN` values (names confirmed with `grep -o`), DB and Redis credentials, and encryption secrets. Any one service (for example a Rust `doc-converter`-adjacent or file-handling service, or a graph-gw RCE) therefore holds every other service's caller credential. The per-callee token model in `internal_auth.py` / `internalauth.go` is defeated: the token proves "some container in the stack", not "service X".
- Root cause: Deliberate trade-off recorded in the compose comment (per-service env_file isolation was removed).
- Impact: Compromise of any single container (the lowest-assurance ones parse untrusted input: clamav-adjacent upload paths, graph-gw, email-worker, integrations-svc OAuth) gives forged internal calls to auth-svc (`/internal/*`), billing (`/internal/*`), messaging, ws-gateway fan-out, and sticky. This is lateral movement across tenant boundaries (internal endpoints take org_id/user_id from the body).
- Verification: `sed -n 108,122p docker-compose.prod.yml`; `grep -o '^[A-Z0-9_]*INTERNAL[A-Z0-9_]*=' .env.prod` lists 8 internal-secret names in one file; no `env_file:` override per service.
- Remediation: Restore per-service env files (only the callee tokens a service actually calls plus its own DB role), or use Docker secrets / files mounted per service. At minimum split DB role passwords and KEK material out of the shared file.
- Prerequisites: Compose change plus a coordinated secret re-issue; owner decision (it was traded away deliberately).
- Complexity: M
- Evidence: ```# config plus every secret — including the per-callee X-Internal-Token
# values — from this single .env.prod. Every application service below just
# inherits this env_file entry via `<<: *svc-defaults`; none re-lists its own.```
- **Remediation status:** RESOLVED-SRC — env_file removed everywhere; each service lists its own vars (x-env-* groups). graph-gw gets no secrets, ws-gateway only its tokens, *_DB_PASSWORD only postgres. Config renders; never run. Recreates all services at next deploy; a new var must be added to the service list.

#### SEC-A-02 — Kafka is PLAINTEXT with no auth/ACL and consumers act on unsigned events (forgeable `org.deleted`)
- Severity: P1 | Status: Confirmed (config + consumer) | Platform: backend/infra | Component: kafka, task-svc consumer, other consumers
- Location: `docker-compose.prod.yml:752-775` (symbol: kafka env), `services/task-svc/app/consumer.py:359-366` (symbol: `_dispatch` org.deleted branch)
- Explanation: The broker listens PLAINTEXT with no SASL/ACL. Event envelopes carry no signature. task-svc handles `org.deleted` by running `purge_org` (row deletion of the org's task data) based solely on `event["orgId"]`; `user.created`/`user.removed` similarly mutate membership state. `grep -n "verify\|signature\|hmac" services/task-svc/app/consumer.py` finds nothing.
- Root cause: Network-segment trust only; combined with SEC-A-01 any container can reach `kafka:9092`.
- Impact: A compromised container (or any process on the compose network) can publish `org.deleted` for any org id and irreversibly delete that tenant's task data in task-svc, or forge `user.created`/membership events to plant users in another org. No auth-svc compromise required.
- Verification: Read `consumer.py:352-366`; `grep -n PLAINTEXT docker-compose.prod.yml`. Exploit path is static-traced, not executed.
- Remediation: Enable SASL/SCRAM + per-service ACLs (write to own topics only; only auth-svc may produce `org.deleted`), and/or HMAC-sign events and verify in consumers; for destructive events re-check state with auth-svc over an authenticated call before purge.
- Prerequisites: Broker restart and client config on all producers/consumers (the compose comment says this is planned; `services/shared/kafka_security` exists).
- Complexity: L
- Evidence: ```KAFKA_LISTENERS: PLAINTEXT://:9092,CONTROLLER://:9093
...
elif event_type == "org.deleted":
    # The whole workspace is gone. ...```
- **Remediation status:** PREPARED — Opt-in docker-compose.kafka-sasl.yml (SASL/SCRAM, per-service principals, deny-by-default authorizer) + sasl-bootstrap.sh (users, ACLs; only auth-svc writes auth.events) + runbook. Default PLAINTEXT unchanged. Never run against a broker; stage first.

#### SEC-B-01 — Scheduled backup, retention, purge and secret-redaction timers are not installed on the production host
- Severity: P1 | Status: Probable | Platform: infra | Component: infra/systemd, scripts/backup-db.sh, host scheduling
- Location: `infra/systemd/blisswork-backup.timer`, `infra/systemd/install-backup-timers.sh`, `infra/systemd/blisswork-redact-expired-secrets.timer`, `blisswork-refresh-token-prune.timer`, `blisswork-gc-attachments.timer`, `blisswork-prune-event-tables.timer`, `blisswork-org-purge.timer`, `blisswork-telemetry-rollup.timer`
- Explanation: The repo ships 11 systemd timer/service pairs for DB backup, restore-test, token pruning, expired-secret redaction, attachment GC, event-table pruning, org purge, telemetry rollup and billing sync. On the host that is serving production, only `blisswork-vm-memory.timer` is installed. No cron entries exist for these jobs either (`/etc/cron.d` holds only e2scrub; user crontab empty). The backup directory `/var/backups/blisswork` (root:root 0700, unreadable by this user) has a directory mtime of 2026-10-27, i.e. nothing has been added to it since that date (mtime inference only; contents not readable). The backup unit files also hard-code `/home/ubuntu/BlissWork/Bliss-Work/scripts/...` and `/home/ubuntu/bliss-backup-key.txt`, paths that do not exist on this host (`/home/ubuntu/BlissWork` contains only Bliss-Website, downloads, downloads-backup), so installing them as-is would fail. `/etc/blisswork/` (manifest signing key dir created by `scripts/backup-keygen.sh`) also does not exist.
- Root cause: Timers were authored for a different host layout (user `ubuntu`) and never installed or adapted for this VM.
- Impact: No automated, verifiable backup of Postgres or chat media on the production VM (pgbackrest conf is local-disk only and still carries a placeholder cipher passphrase). Disk loss or operator error means unrecoverable data loss. Retention/redaction jobs (expired secrets, refresh tokens, event tables, org purge for deletion requests) are not running, which is also a privacy/GDPR erasure risk and an unbounded-growth risk.
- Verification: `systemctl list-unit-files | grep -i bliss` -> only `blisswork-vm-memory.*`; `systemctl list-timers --all` -> no backup timer; `ls /etc/cron.d /etc/cron.daily` -> no blisswork entries; `stat -c '%y' /var/backups/blisswork` -> 2026-10-27; `ls /etc/blisswork*` -> No such file. Caveat: root's crontab and /var/backups/blisswork contents were unreadable, so a root-level scheduler outside systemd/cron.d cannot be fully excluded.
- Remediation: Run a backup now by hand to a verified location, then install the timers with paths rewritten for `/home/blisswork/projects/Bliss-Work/Bliss-Work`, generate the manifest signing key (`scripts/backup-keygen.sh`), run `restore-test` once, and ship encrypted copies off-host. Alert on `time() - last_backup_success`.
- Prerequisites: root on the host (owner decision).
- Complexity: M
- Evidence: ```ExecStart=/usr/bin/env bash -c 'BACKUP_ENCRYPTION_KEY="$(cat /home/ubuntu/bliss-backup-key.txt)" exec /home/ubuntu/BlissWork/Bliss-Work/scripts/backup-db.sh'  (infra/systemd/blisswork-backup.service)```
- **Remediation status:** PREPARED — One idempotent installer (dry-run default) renders host-agnostic backup/retention/purge/redaction/freshness units and enables them; nothing installed. Host steps listed in the runbook.

#### TEN-01 — Any org member can add themselves (or anyone) to a locked/private project channel via POST /tasks
- Severity: P1 | Status: Confirmed (code trace; not exercised) | Platform: backend | Component: task-svc (projects/tasks_write) + messaging-svc internal channel API
- Location: `services/task-svc/app/projects.py:101-170` (symbol: `resolve_or_create_project`), `services/task-svc/app/projects.py:223-262` (`sync_assignees_to_project_channel`), `services/task-svc/app/routes/tasks_write.py:340-362` (existing project looked up by id with no authorization), `:444` (legacy-mode resolve by name), `:637-640` (sync call); `services/messaging-svc/internal/store/channels.go:259-266,285-300` (`AddChannelMembersInternal`, `requireManager=false`)
- Explanation: Project channels are created with `isLocked: true` and the creator as sole member (projects.py:44). Visibility of a project to members is otherwise enforced by `_AUTHORIZED_PROJECT` (creator, or sender/assignee of one of its tasks; projects_read.py), and analytics comments state "Members never see another member's projects". But `POST /api/v1/tasks` resolves an EXISTING project by exact normalized name (`title` with `taskTitle`, or `newProjectName`) or by `projectId` without checking that the caller is authorized for that project. With `allocation=NOW` it then calls `sync_assignees_to_project_channel(org, project.channel_id, sender_id, assignee_ids)`, which POSTs to messaging-svc `/internal/channels/{id}/members`. That handler calls `AddChannelMembersInternal`, which deliberately skips `requireChannelManager`/membership ("trusted internal caller that has already made the authorization decision") and only checks the channel is in the org and the members are in the org. task-svc made no such decision. Self-assignment is explicitly allowed (tasks_write.py:424-429), so the caller can name themselves as assignee.
- Root cause: authorization delegated to a "trusted internal caller" that performs no authorization; project resolve-by-name/id is existence-only.
- Impact: Within one org, a regular member who knows (or guesses) the exact name or UUID of a project they are not part of becomes a member of its locked channel and can read the full history (`ChannelMessages` has no join-time cutoff: `WHERE m.channel_id=$1 AND m.seq<$2`, channels_read.go ~line 280) and post to it; by also being the sender of a task in the project they become authorized for `GET /projects/{id}` and `GET /tasks/projects/{id}/analytics` (task titles, senders, assignees). They can also force-add any other org member to that channel (and assign them a task). Not cross-tenant: org_id is always from the verified JWT and both services re-check org.
- Verification: Trace. Request: `POST /api/v1/tasks` (via /api/tasks/) body `{"taskTitle":"x","title":"<existing project name>","assigneeIds":["<own user id>"],"allocation":"NOW"}` -> tasks_write.py:444 `resolve_or_create_project` -> projects.py:123-130 returns the existing row (no auth) -> tasks_write.py:637-640 `sync_assignees_to_project_channel(org, project.channel_id, me, [me])` -> messaging `POST /internal/channels/{channel}/members` -> `AddChannelMembersInternal` (requireManager=false). Derived mode with `"projectId":"<uuid>"` hits the same sync via `_resolve_derived_title_and_project` (tasks_write.py:351-361). A wrong name guess creates a new project+channel for the guesser (noisy but harmless). Not run (analysis-only).
- Remediation: In `create_task` (both modes) and the schedule worker, before using an existing project require the caller to be authorized for it (creator, org_admin, or already a party via `_AUTHORIZED_PROJECT`), else 404/403; or make messaging `AddChannelMembersInternal` require the actor to be a member/manager of the target channel (pass actor claim roles). Add an integration test: member B posts a task naming A's project -> must not become a channel member.
- Prerequisites: authenticated org member; knows exact project name (normalized) or project UUID.
- Complexity: S
- Evidence:
```
# tasks_write.py:351-361
existing_project_row = ( ... "SELECT id, name_enc, channel_id FROM projects WHERE id = :id AND org_id = :org AND channel_id IS NOT NULL" ...
# channels.go:259-263
// AddChannelMembersInternal adds members on behalf of a trusted internal
// caller that has already made the authorization decision.
```
- **Remediation status:** RESOLVED-SRC — task-svc requires project-channel membership (org_admin only for immediate tasks) before using an EXISTING project (legacy+derived+by-name); messaging internal add-members gains requireActorAuthorized/actorRoles (member or org_admin); schedule worker/participants/reassign sync sends it. Tests added,

#### TEST-01 — ~480 Go tests for prod services (messaging-svc, notification-svc) need a Postgres URL that no pipeline provides; they silently t.Skip
- Severity: P1 | Status: Confirmed | Platform: backend/ci | Component: services/messaging-svc, services/notification-svc
- Location: `services/messaging-svc/internal/store/*_db_test.go` (85 files reference `MESSAGING_*TEST_DATABASE_URL`), `services/notification-svc/internal/**` (15 files reference `NOTIFICATION_TEST_DATABASE_URL`); runner only in `scripts/go-pg-tests.sh`; CI at `../.github/workflows/ci.yml:364-382` (`go test -race -count=1 ./...`), `Jenkinsfile:492-501` (`go vet ./... && go test ./...`)
- Explanation: Those tests call `os.Getenv("MESSAGING_TEST_DATABASE_URL")` and `t.Skip("... not set")` when empty. Neither ci.yml nor the Jenkinsfile sets any of these variables or calls `scripts/go-pg-tests.sh` (grep of ../.github, Jenkinsfile, Makefile, Makefile.release, scripts/ci for `go-pg-tests` = no hits). Counted `func Test*` in those files: 428 of 1139 messaging-svc test functions (38%) and 51 of 97 notification-svc (53%). They include cross-org (`chat_cross_org_db_test.go`, `calls_cross_org_end_db_test.go`, `calls_rls_test.go`), migration-upgrade (`migrate_upgrade_db_test.go`, `migrate_0049_snapshot_db_test.go`), outbox poller/lease (`outbox_poller_db_test.go`, `outbox_oskill_db_test.go`), concurrency (`rotate_dek_concurrency_db_test.go`, `call_recordings_concurrent_start_db_test.go`), idempotency and crypto/DEK tests.
- Root cause: DB-backed Go tests were given an out-of-band runner (docker-based script) and never wired into a pipeline; skip-on-missing-env makes the omission invisible (job is green).
- Impact: Tenant-isolation, migration-upgrade and outbox-concurrency behaviour of two production Go services is verified only if a human runs the script manually. A regression passes CI and Jenkins and can auto-deploy (deploy-prod.yml gates on CI green).
- Verification: `grep -rl "TEST_DATABASE_URL" --include=*_test.go services/messaging-svc | wc -l` (85); `grep -rn "go-pg-tests" ../.github Jenkinsfile Makefile* scripts/ci` (no output); `grep -rn 't.Skip("MESSAGING_TEST_DATABASE_URL' services/messaging-svc`.
- Remediation: Add a CI job that starts postgres:17 (service container) with a NOSUPERUSER NOBYPASSRLS role, exports `MESSAGING_TEST_DATABASE_URL` / `NOTIFICATION_TEST_DATABASE_URL` (see go-pg-tests.sh for the per-package fresh-DB loop) and fails if the skip count is non-zero (`go test -v ... | grep -c SKIP`).
- Prerequisites: none
- Complexity: M
- Evidence: ```t.Skip("MESSAGING_TEST_DATABASE_URL not set; see the header of this file")```
- **Remediation status:** RESOLVED-SRC — New test-go-pg job runs messaging-svc and notification-svc against real Postgres 17 (NOSUPERUSER NOBYPASSRLS role, fresh DB per package) and fails on any missing-DB skip. Never run; may need tuning.


### ═══ P2 (68) ═══

#### APP-01 — Desktop installers are unsigned; auto-update trust reduces to a sha512 served from the same host as the installer
- Severity: P2 | Status: Confirmed | Platform: desktop | Component: release / electron-updater
- Location: `apps/desktop/package.json:build.win` (no `publisherName`/`sign`), `apps/desktop/package.json:build.mac.notarize=false`, `GIT/.github/workflows/release.yml:473-486` (signing step gated `if: env.ES_USERNAME != ''`), `apps/desktop/src/main/updater.ts:60-62` (symbol: `initAutoUpdate`)
- Explanation: The live Windows installer carries no Authenticode signature (PE certificate table size 0). electron-updater's `generic` provider therefore verifies only the sha512 in `latest.yml`, which is served by the same nginx/directory as the installer (`infra/nginx/default.conf` `/downloads/` alias `/srv/downloads`). Anyone who can write to that directory (or the CI deploy key that rsyncs to it) can push a malicious installer plus matching `latest.yml` and every client installs it (`autoInstallOnAppQuit = true`). Windows publisher-signature checking by electron-updater is also inactive because no `publisherName` is configured.
- Root cause: Code-signing credentials never provisioned (docs: "Credentials Blocked"); signing is optional in the workflow and the preflight only warns.
- Impact: Single-host / single-key compromise = code execution on all desktop clients. Also SmartScreen warnings for every user.
- Verification: PE header read of `/home/ubuntu/BlissWork/downloads/BlissWork-windows-x64.exe` gave `cert table offset 0 size 0`; `grep -n "publisherName" apps/desktop/package.json` returns nothing; `grep -n "ES_USERNAME" GIT/.github/workflows/release.yml`.
- Remediation: Obtain a Windows code-signing identity (the eSigner step already exists) and make signing mandatory for non-`build_only` releases; set `win.signtoolOptions.publisherName`/equivalent so electron-updater enforces the publisher; pin the third-party signing action to a reviewed SHA (already a TODO in the workflow).
- Prerequisites: Business decision + certificate purchase.
- Complexity: M
- Evidence: ```cert table offset 0 size 0``` / ```if: env.ES_USERNAME != ''```
- **Remediation status:** NEEDS-DECISION — No certificate obtainable here. Prepared: build/verify-win-signed.cjs (fails publish on unsigned PE, override ALLOW_UNSIGNED_WINDOWS_RELEASE=1), sign-win.cjs TB_REQUIRE_WIN_SIGNING. Owner must buy/provision a cert, then CI wiring + publisherName (handoff W2).

#### APP-02 — Second-source update-integrity check is not provisioned in the shipped build and fails open in every uncertain case
- Severity: P2 | Status: Confirmed | Platform: desktop | Component: `update-integrity.ts`, `updater.ts`, `electron.vite.config.ts`
- Location: `apps/desktop/src/main/update-integrity.ts:100-170` (symbol: `checkSecondSource`), `apps/desktop/src/main/updater.ts:21-24`, `apps/desktop/electron.vite.config.ts` (`define: __TB_UPDATE_MANIFEST_MIRROR_URL__`), built `apps/desktop/out/main/index.js:5108`
- Explanation: The mirror URL is baked from `process.env.TB_UPDATE_MANIFEST_MIRROR_URL` at build time; no such variable exists in `.env.prod` (names grep) or infra, and the compiled bundle contains `process.env.TB_UPDATE_MANIFEST_MIRROR_URL?.trim() || "".trim() || void 0`, i.e. the check is disabled and returns `blocking:false` ("no second-source manifest configured"). Even when provisioned, it blocks ONLY when version and filename match and the hash differs: a manifest with a different version, a missing entry, an unreachable mirror or malformed JSON are all `blocking:false` and the download proceeds. An attacker who publishes a higher version number with their own hash is therefore never blocked.
- Root cause: Defensive-in-depth designed as advisory ("never brick updates"); never provisioned; no signature on the manifest.
- Impact: The advertised "second source" gives no protection today (and weak protection if enabled).
- Verification: `grep -n "SECOND_SOURCE_MANIFEST_URL" apps/desktop/out/main/index.js`; read `update-integrity.ts:117-170` (every non-match branch returns `blocking:false`).
- Remediation: Replace with signed update artifacts (APP-01). If keeping the mirror: treat "configured but unreachable/version mismatch/missing" as blocking, sign `manifest.json`, and fail the release build when `TB_UPDATE_MANIFEST_MIRROR_URL` is empty for a real release.
- Prerequisites: APP-01 or a hosted independent origin.
- Complexity: M
- Evidence: ```const SECOND_SOURCE_MANIFEST_URL = process.env.TB_UPDATE_MANIFEST_MIRROR_URL?.trim() || "".trim() || void 0;```
- **Remediation status:** PARTIAL — Client check now fails CLOSED when mirror configured (incl. non-https/unreachable/other version); build guard fails release build with empty mirror (TB_RELEASE_BUILD=1). CI env + provisioning mirror + publish-before-feed order handed to W2/owner.

#### APP-03 — Every push to `Prod-Sid` auto-publishes desktop installers to the live auto-update feed; clients poll every 3 minutes and install on quit
- Severity: P2 | Status: Confirmed | Platform: ci / desktop | Component: `release.yml`, `updater.ts`
- Location: `GIT/.github/workflows/release.yml:81-86` (triggers), `apps/desktop/src/main/updater.ts:51-52,126` (`autoInstallOnAppQuit = true`, `UPDATE_CHECK_INTERVAL_MS = 3*60*1000`)
- Explanation: The release workflow runs on every push to the production branch with no CI gate (the header explains `workflow_run` gating was deliberately dropped), publishes to the VPS feed, and installed clients re-check every 3 minutes and install on quit. A bad commit (see APP-04) or a compromised GitHub push credential reaches all users within minutes. There is no rollback target (docs: "no Makefile target for rollback"; `publish-desktop.sh` refuses downgrades), and installed clients never downgrade.
- Root cause: Release-by-push design without a gate, staged rollout or kill-switch.
- Impact: Blast radius of any bad desktop commit is the whole install base; recovery is manual.
- Verification: read `release.yml:81-86`; `grep -n UPDATE_CHECK_INTERVAL_MS apps/desktop/src/main/updater.ts`.
- Remediation: Trigger releases only on `v*` tags (or manual dispatch) behind a protected environment with required reviewers; require CI success; add `stagingPercentage` / rollout channel in the feed.
- Prerequisites: none
- Complexity: S
- Evidence: ```on:\n  push:\n    branches: [Prod-Sid]``` / ```const UPDATE_CHECK_INTERVAL_MS = 3 * 60 * 1000;```
- **Remediation status:** MITIGATED — release.yml waits for CI success on the exact commit and publishes from the desktop-release environment (add required reviewers = human step). Tags-only / staged rollout is an owner decision (default: keep push trigger behind approval).

#### APP-04 — New IPC sender-validation layer is committed but declared "NEVER COMPILED, NEVER RUN"; a fail-closed mistake would ship via APP-03 and break the app for all users
- Severity: P2 | Status: Potential | Platform: desktop | Component: `ipc-sender.ts`, `ipc-sender-core.ts`, `harden.ts`
- Location: `apps/desktop/src/main/ipc-sender-core.ts:3-5`, `apps/desktop/src/main/ipc-sender.ts:3-4`, `apps/desktop/src/main/harden.ts:96-100`
- Explanation: Both files state "written source-only on the production VM. NEVER COMPILED, NEVER RUN", yet they are in HEAD (commit dd0a302e) and gate 42 `trustedOn/trustedHandle` channels. The locally built `apps/desktop/out/main/index.js` (built 2026-12-02) contains zero occurrences of `evaluateSender`/`IPC_CHANNEL_ROLES`, so this code has never been exercised in a packaged build here. The policy is fail-closed (unknown role, null `senderFrame`, URL not under `rendererDir`, unlisted channel -> denied; ipc-sender-core.ts:196-215). A wrong `rendererDir`/`senderFrame.url` assumption (e.g. packaged `file://` path vs `app.asar` path, Windows drive-letter casing) would silently deny shell:open-external, rtc:send, meeting windows, pinning, etc. Prior history in the same repo (0.3.26 black-screen) shows packaged-runtime-only regressions have shipped before. The release gate checks fuses/renderer files, not a launched-app smoke test.
- Root cause: No packaged-app smoke test in the release gate; unverifiable-here code merged to the auto-release branch.
- Impact: Potential loss of calls/meetings/pinning/updates-check on all clients after the next auto-published release; the update-check channel itself (`app:check-updates`) is among those gated, but background auto-update is not.
- Verification: `grep -c "evaluateSender" apps/desktop/out/main/index.js` -> 0; read header comments; `grep -rn "trustedOn(\|trustedHandle(" apps/desktop/src/main | grep -v test | wc -l` -> 42.
- Remediation: Run `npm test -w @taskboard/desktop` and a Playwright/Electron smoke (launch packaged `win-unpacked`/`linux-unpacked`, assert one IPC round-trip per role) as a release gate before enabling; keep behind the tag-only trigger (APP-03).
- Prerequisites: Non-production build host.
- Complexity: M
- Evidence: ```STATUS: written source-only on the production VM. NEVER COMPILED, NEVER RUN.```
- **Remediation status:** MITIGATED — Layer re-read line by line vs all ipcMain registrations, preloads, 5 window factories: no logic defect; added win/mac case-insensitive path option; inventory tests now cover preload<->table<->registrations. Still never compiled/run; header status kept.

#### ARCH-03 — Redis outage, or auth-svc's authz publisher stalling for >90 s, turns every mutating request platform-wide into 503
- Severity: P2 | Status: Confirmed (code) | Platform: backend | Component: services/shared/authz_version, services/shared/authzver, auth-svc authz_publish
- Location: `services/shared/authz_version/authz_version.py:176,231-234` (guard.check/_degraded); `services/auth-svc/app/authz_publish.py:47-48,175` (SENTINEL_TTL_SECONDS=90, reconcile every 20 s); Go twin `services/shared/authzver/authzver.go`; Rust `rust-services/crates/bliss-authz`.
- Explanation: Every service verifies a per-user `authz_version` from Redis on each request. When Redis is unreachable OR the sentinel key `authz:ready` is missing, requests that are non-GET/HEAD/OPTIONS or carry the org_admin role raise AuthzUnavailable (503, "fail closed"). The sentinel is written only by auth-svc's background publisher with a 90 s TTL. So task-svc, notification-svc, messaging-svc, integrations, sticky, billing, telemetry all lose their entire write path whenever (a) Redis is down/flushed/restarted without the AOF key, or (b) both auth-svc replicas are down/wedged (deploy gap, crash loop, DB outage affecting the publisher) for >90 s. Reads by plain members continue (`degraded_allow`).
- Root cause: a security control implemented as a shared synchronous dependency on one Redis key owned by one service.
- Impact: Distributed-monolith coupling: auth-svc/Redis availability gates writes in all other services even though their own DBs are healthy. A rolling auth-svc deploy that exceeds 90 s of no running publisher, or any Redis restart, blocks task creation, messaging sends, etc.
- Verification: read the decision table in the module docstring and the `strict = ...` line; sentinel TTL constant in authz_publish.py.
- Remediation: fail closed is a deliberate security choice; mitigate availability instead: run the publisher as its own tiny HA worker (or from both replicas with SET NX keepalive), raise sentinel TTL to several minutes (token TTL is 300 s so 5 min bounds exposure the same), add alert on `authz_check_total{result=~"fail_closed.*"}`, and run Redis with persistence verified/replica.
- Prerequisites: security sign-off on TTL.
- Complexity: M
- Evidence: ```strict = any(r in PRIVILEGED_ROLES for r in roles) or (method or "POST").upper() not in SAFE_METHODS``` / ```SENTINEL_TTL_SECONDS = 90```
- **Remediation status:** NEEDS-DECISION — Publisher sentinel TTL now env-configurable AUTHZ_SENTINEL_TTL_SECONDS (Python+Rust auth-svc), default 90 = current behaviour, clamp [60,900]. Raising it (recommend 300) widens revocation-propagation window during a publisher stall: security sign-off. Consumers unchanged (fail closed). Alert handoff

#### ARCH-04 — JWKS caches have no stale-if-error: an auth-svc outage longer than the 300 s cache TTL makes every authenticated request in Python/Rust services 503
- Severity: P2 | Status: Confirmed | Platform: backend | Component: services/shared/jwks_auth (task-svc, billing-svc, auth-svc; legacy telemetry/sticky/integrations) and rust-services/crates/bliss-auth
- Location: `services/shared/jwks_auth/jwks_auth.py:102-109` (`_refresh_if_stale`), `services/task-svc/app/auth.py:66-85` (503 "auth keys unavailable"); `rust-services/crates/bliss-auth/src/jwks.rs:212-225` (`get_key` refresh `?`, mutex held across the network refresh).
- Explanation: After `cache_ttl` (300 s) the cache is considered stale and `_refresh()` is attempted; on failure the exception propagates, the old good key set is not served. Python wraps it as 503; the shared CircuitBreaker (fail_max/reset 30 s) then fast-fails. Rust holds `state.lock()` across `refresh(...).await` so concurrent requests serialize behind the fetch timeout (3 s x attempts) during an outage. The signing keys change rarely (rotation is an operator event), so serving last-good keys for e.g. 1 h on error costs nothing in security but removes the SPOF.
- Root cause: TTL cache implemented as hard expiry.
- Impact: auth-svc down (deploy, OOM, DB issue) for >5 min => all other services reject all logged-in traffic although their own data plane is healthy; the Go side uses jwx's cache (not examined for stale policy).
- Verification: code trace above.
- Remediation: keep `last_good` and serve it on refresh failure up to a max-stale bound; do the network fetch outside the state mutex in Rust.
- Prerequisites: none.
- Complexity: S
- Evidence: ```if self._keys and (now - self._fetched_at) <= self._cache_ttl: return\n await self._refresh()```
- **Remediation status:** RESOLVED-SRC — Python JwksCache and Rust bliss-auth JwksCache serve last good keys up to JWKS_STALE_IF_ERROR_SECONDS (default 24h) after failed refresh, rate-limited retry, loud log; unknown kid still refreshes/fails. Go: jwx already keeps last good set; added ErrSink logging + test. Rust mutex-held-across-fetch N

#### ARCH-05 — `billing.pricing_changed.v1` is produced but the topic is never created (auto-create disabled); Python outbox then head-of-line-blocks all billing events for hours
- Severity: P2 | Status: Confirmed in repo; live broker topic list Not verified | Platform: backend/infra | Component: billing-svc outbox, infra/kafka/create-topics.sh
- Location: producer `services/billing-svc/app/routes/pricing.py:75-86` (enqueue_outbox topic="billing.pricing_changed.v1"), Rust `rust-services/billing-svc/src/store/outbox.rs:17`; topic list `infra/kafka/create-topics.sh` (no such topic); broker `docker-compose.prod.yml:797` (`KAFKA_AUTO_CREATE_TOPICS_ENABLE: "false"`); poller `services/billing-svc/app/outbox_poller.py:155-171` (break on first failure) + `services/shared/outbox_dlq/outbox_dlq.py:74` (MAX_PUBLISH_ATTEMPTS = 600).
- Explanation: A super-admin pricing change writes an outbox row for a topic the broker does not have. The Python poller sends rows `ORDER BY created_at LIMIT 100`, stops at the first failure and backs off 0.5->30 s; the failing row stays at the head until 600 attempts (~5 h at the 30 s cap) dead-letter it. Everything behind it in `billing.events.v1` (membership.low_balance / grace_started / suspended consumed by notification-svc) is not published for that period; the pricing audit event itself is then quarantined (lost). The Go messaging outbox avoids this with per-topic retry and `next_attempt_at` deferral; the Python pollers do not.
- Root cause: topic created list drifted from producers; no startup check that outbox topics exist.
- Impact: billing notices delayed up to ~5 h after any pricing change; audit trail event lost. (The comment at create-topics.sh:51-57 records the identical class of incident for billing.events.v1 in 2026-10/11.)
- Verification: `grep -n pricing_changed infra/kafka/create-topics.sh` -> none; routes/pricing.py:77.
- Remediation: add `create "billing.pricing_changed.v1"` to create-topics.sh; add a CI check that every topic string used by any producer appears in create-topics.sh; give Python pollers per-row deferral like the Go one.
- Prerequisites: none.
- Complexity: S
- Evidence: ```topic="billing.pricing_changed.v1"``` vs create list: messaging, task, notification, auth, integration, billing.events.v1, routing, *.dlq, ws.fanout.parked.v1, region-bridge-dlq.
- **Remediation status:** RESOLVED-SRC — create-topics.sh creates billing.pricing_changed.v1 (and supports KAFKA_COMMAND_CONFIG for the SASL overlay). test_topics_created.py fails if a billing producer topic is missing (unrun). Existing broker needs a kafka-init re-run.

#### ARCH-06 — `call.declined` / `call.no_answer` (and any unlisted type) are emitted by messaging-svc but silently dropped by ws-gateway routing (Go and Rust); client expects them
- Severity: P2 | Status: Confirmed | Platform: backend/web | Component: ws-gateway contract, messaging-svc calls
- Location: `services/ws-gateway/internal/contract/contract.go:195-198` (`default: return nil`), no case for the two types; `rust-services/ws-gateway/src/contract.rs` (same, grep finds no match); producer `services/messaging-svc/internal/store/calls.go:2213` + `internal/api/calls_actions.go:234`, `calls_sweepers.go:246` (ringUsers -> EmitCallLifecycle -> insertOutbox with Members=recipients); events defined `services/messaging-svc/internal/events/events.go:96-104`; client consumer `packages/app/src/lib/queryBridge.callResolution.test.tsx:5`, `CallRoom.tsx:515`, `MeetingSession.tsx:164-174` ("call.declined/call.no_answer ... realtime-only, addressed ONLY to the inviter").
- Explanation: RecipientsOf is an explicit allow-list; a type not in it returns nil and the event reaches neither live clients nor the replay outbox. messaging-svc writes both events with the inviter in `members`, the web client has handlers for them, but no routing case exists. (The comment in contract.go for message.forwarded records the same bug class having happened before.)
- Root cause: event contract maintained by hand in four places (TS zod `packages/shared/src/types/events.ts`, Go events.go, Go contract.go, Rust contract.rs); the TS routing spec the Go file says to keep in lockstep, `packages/shared/src/types/event-routing-spec.ts`, does not exist in the tree.
- Impact: inviter never learns that an invitee declined or did not answer a ring (ring UI stays "calling"); events still consume outbox/Kafka bandwidth.
- Verification: `grep -n "call.declined\|call.no_answer" services/ws-gateway/internal/contract/contract.go rust-services/ws-gateway/src/contract.rs` -> no hits; `ls packages/shared/src/types | grep -i rout` -> none.
- Remediation: add cases returning `dedupe(e.Members)`; add a test that iterates every `events.Type*` constant of messaging-svc (and TS EventType) and asserts it is either routed or in an explicit internal-only list; generate the routing table from one source.
- Prerequisites: none.
- Complexity: S
- Evidence: ```default:\n\t\t// user.created / invite.created and anything unknown are internal-only.\n\t\treturn nil```
- **Remediation status:** RESOLVED-SRC — call.declined and call.no_answer routed to Members (inviter) in Go and Rust ws-gateway; tests incl. a drift guard reading messaging events.go. call.missed intentionally unrouted (bell notification path).

#### ARCH-07 — Kafka is PLAINTEXT with no authentication/ACLs while consumers perform destructive actions on `auth.events` (org.deleted purge)
- Severity: P2 | Status: Probable (config confirmed; exploit needs a foothold on the docker network) | Platform: infra/backend | Component: kafka, messaging/task/notification consumers
- Location: `docker-compose.prod.yml:772-775` (PLAINTEXT listeners and map), SASL_SSL variant only commented at :781; `services/messaging-svc/internal/kafka/consumer.go:217-218` (`org.deleted` -> `purgeOrg`); same type handled by task-svc, notification-svc, sticky-svc, integrations, telemetry (org purge consumers).
- Explanation: Any container on the `taskboard` network (all services incl. graph-gw/ws-gateway, which also hold the DB superuser per ARCH-01) can produce to `auth.events`. Consumers trust the payload: a forged `{"type":"org.deleted","orgId":<victim>}` causes each service to purge that tenant's rows; `session.revoked`/`user.*` events can alter access projections. The code has a kafka_security/kafkaauth layer (SASL/TLS) that prod does not enable (no KAFKA_SECURITY_PROTOCOL in the container env).
- Impact: destructive cross-tenant action reachable from any compromised internal container.
- Verification: compose lines; container env names for kafka-using services contain no KAFKA_SECURITY_*; consumer.go:217.
- Remediation: enable SASL/SCRAM (or mTLS) with per-service principals and topic ACLs (only auth-svc may write auth.events); at minimum add an HMAC/signature field on destructive events or require org.deleted to be confirmed against auth DB via internal API before purge.
- Prerequisites: secret provisioning per service (ties to ARCH-01).
- Complexity: L
- Evidence: ```KAFKA_LISTENER_SECURITY_PROTOCOL_MAP: CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT```
- **Remediation status:** PREPARED — As SEC-A-02: under the opt-in ACLs only auth-svc may WRITE auth.events, so forging org.deleted needs its credential. Consumer-side signature verification is a code change, not infra. Not applied.

#### ARCH-08 — auth-svc admin panel reads billingdb and telemetrydb directly using the owning services' own (read-write) DB roles
- Severity: P2 | Status: Confirmed | Platform: backend | Component: auth-svc admin (services/auth-svc/app/admin)
- Location: `services/auth-svc/app/config.py:69-74` (validation_alias TELEMETRY_DATABASE_URL / BILLING_DATABASE_URL), `:379-413`; `services/auth-svc/app/admin/db.py:57-62` (two engines); `services/auth-svc/app/admin/routes.py:106-118` (`SET TRANSACTION READ ONLY`); Rust twin `rust-services/auth-svc/src/config.rs` (BILLING_DATABASE_URL, TELEMETRY_DATABASE_URL).
- Explanation: The comment says production "should set the explicit variables to read-only roles scoped to each database", but the variables it reads are literally the same names the owning services use. In `.env.prod` BILLING_DATABASE_URL authenticates as role `billing_user` and TELEMETRY_DATABASE_URL as `telemetry_user` (role names read, not secrets), i.e. the owner/DDL roles. Read-only is enforced only by a per-transaction `SET TRANSACTION READ ONLY` in application code (can be bypassed by any SQL injection or code path that omits it). It also makes auth-svc a co-owner of two other services' schemas (shared-table / cross-service coupling).
- Impact: a bug in auth admin routes (super_admin gated) can read/write billing ledger and telemetry; schema changes in billing/telemetry can break auth admin pages; violates database-per-service ownership.
- Verification: `grep "^BILLING_DATABASE_URL=" .env.prod | sed role-only`; db.py/routes.py lines above.
- Remediation: use distinct env names (AUTH_ADMIN_BILLING_RO_URL) with `GRANT SELECT` only roles (scripts/provision-audit-roles.sql is a pattern); better, expose read models via billing/telemetry internal APIs or Kafka projections.
- Prerequisites: DB role creation.
- Complexity: M
- Evidence: ```admin_billing_database_url: str = Field(default="", validation_alias="BILLING_DATABASE_URL")```
- **Remediation status:** PREPARED — auth-svc reads AUTH_ADMIN_BILLING_RO_URL / AUTH_ADMIN_TELEMETRY_RO_URL first, falling back to the old env names (no behaviour change until set). SELECT-only role script added at auth-svc/ops/provision-admin-readonly-roles.sql; operator must run it and set the URLs.

#### ARCH-09 — Audit-log archive (independent copy) is silently disabled in production: AUDIT_ARCHIVE_DATABASE_URL is not set anywhere
- Severity: P2 | Status: Confirmed | Platform: backend/infra | Component: auth-svc audit_archive
- Location: `services/auth-svc/app/audit_archive.py:74-75,147-153` (returns immediately with a warning when unset); absent from `.env.prod`, `.env.prod.example`, `docker-compose.prod.yml` (grep); running container env names for auth-svc-1 contain no AUDIT_ARCHIVE*.
- Explanation: The hash-chained audit_log has a designed independent archive (docs claim tamper-evidence) but the loop is a no-op without the DB URL; only a log warning marks it. There is no compose service or database for the archive (infra/postgres/audit/archive-init.sql exists but nothing in prod mounts it).
- Impact: audit entries have no independent copy; a DB-level attacker (see ARCH-01) can rewrite the chain without detection.
- Verification: `docker inspect task-board-prod-auth-svc-1 ... | cut -d= -f1 | grep AUDIT_ARCHIVE` -> empty; `grep -rn AUDIT_ARCHIVE docker-compose.prod.yml .env.prod.example` -> empty.
- Remediation: provision the archive DB (separate instance/credentials), set the var, alert on `audit_archive_enabled==0`.
- Prerequisites: decision on archive location.
- Complexity: M
- Evidence: ```log.warning("audit_archive_not_configured", detail="AUDIT_ARCHIVE_DATABASE_URL is unset: audit entries have no independent copy")```
- **Remediation status:** PREPARED — See DB-08: forwarded and documented; stays off until an operator provisions the independent archive database and sets AUDIT_ARCHIVE_DATABASE_URL.

#### DB-02 — Pending donation-removal migrations (auth 0043, billing 0014) will crash-loop on boot if any donation rows exist, and fail the repo's own back-compat gate
- Severity: P2 | Status: Confirmed (occurred in production 2026-12-05: billing 0014 refused with 2 donation rows) | Platform: backend | Component: auth-svc, billing-svc migrations
- Location: `services/billing-svc/migrations/0014_remove_donation_schema.sql:1-51`, `services/auth-svc/migrations/0043_remove_donation_schema.sql:1-45`, `scripts/check-migration-backcompat.mjs`
- Explanation: Both migrations first `RAISE EXCEPTION` if any historical donation row exists ("archive them first") and then `DROP TABLE support_donations…` / `DROP COLUMN donation_id`. Migrations run at boot, in ONE transaction per service, on every replica (Python `run_migrations`, services/auth-svc/app/db.py:105-177; Rust runner shares the ledger). If the guard trips, the whole run (including unrelated pending migrations such as auth 0039-0042 and billing 0013) rolls back and the service never becomes healthy. If it passes, the DROPs execute while the other replica still runs image `3d28c0ce`, which contains the donation code paths and migrations 0010/0011 (confirmed: `git ls-tree 3d28c0ce` lists billing 0010/0011). Neither file carries `-- ACKNOWLEDGE-BREAKING`, so the repo's own CI gate blocks them (I ran it: `✗ BLOCKING … line 46: DROP TABLE … line 45: DROP COLUMN`).
- Root cause: destructive schema removal shipped in the same release as the code removal, with the archive step (tools/donation-archive) a manual precondition that is not enforced anywhere in the deploy path; per project memory the prod archive was never made (prod DB read denied).
- Impact: (a) deploy-time outage of billing-svc/auth-svc if rows exist (memory notes 2 legacy pending donation rows in the old design — unverified for billingdb/authdb); (b) during rollout the old replica errors on donation endpoints; (c) rollback requires the manual `services/*/rollback/*_down.sql`, which are never run by tooling.
- Verification: `node scripts/check-migration-backcompat.mjs --files services/billing-svc/migrations/0014_remove_donation_schema.sql services/auth-svc/migrations/0043_remove_donation_schema.sql` → BLOCKING. Row counts in prod: Not verified.
- Remediation: Before deploy run `SELECT count(*)` on the six donation tables / `billing_handover_tokens WHERE purpose='donation'`, archive or explicitly decide; split into expand (code removal) then contract (drop) releases and add the ACKNOWLEDGE-BREAKING rationale; make deploy preflight run the same counts.
- Prerequisites: prod DB read access (owner decision).
- Complexity: S
- Evidence: ```IF n > 0 THEN RAISE EXCEPTION 'refusing to drop %: % historical donation row(s) are still present; archive them first …'
DROP TABLE IF EXISTS support_donations;```
- **Remediation status:** NEEDS-DECISION — Pre-flight now blocks the deploy before billing 0014/auth 0043 can crash-loop. Owner must decide archive vs retention of donation data (tools/donation-archive tested only on a disposable DB). Default: keep fail-closed, archive first.

#### DB-03 — All retention/pruning jobs are scheduled only by systemd timers that are not installed: refresh tokens, outbox, consumed_events, telemetry raw events grow unbounded on prod
- Severity: P2 | Status: Confirmed | Platform: infra | Component: auth-svc, task-svc, sticky-svc, integrations-svc, telemetry-svc, messaging-svc, notification-svc
- Location: `infra/systemd/blisswork-{prune-event-tables,refresh-token-prune,telemetry-prune,org-purge,redact-expired-secrets,gc-attachments}.timer`; `scripts/prune-event-tables.sh:1-100`; `services/auth-svc/app/jobs/prune_refresh_tokens.py`; `services/telemetry-svc/app/jobs/prune.py`
- Explanation: Nothing in-process deletes from `refresh_tokens`, `outbox`, `consumed_events`, `idempotency_keys`, `email_consumed` (email-worker does prune inline: services/email-worker/app/relay_consumer.py:1086), or drops `activity_events_YYYYMMDD` partitions; those are only done by the jobs above, run by timers that this host lacks (see DB-01). Telemetry rollup is the exception (Rust `spawn_roller`, rust-services/telemetry-svc/src/workers.rs:258). `scripts/prune-event-tables.sh:2-26` itself documents the consequence (outbox keeps full plaintext JSON payloads forever, indexes outgrow memory, backups/restores stretch). Also unscheduled: `purge_orgs` (so org deletion never completes), `redact_expired_secrets`, `gc-attachments`.
- Root cause: same as DB-01 — jobs designed for systemd on a different host; no in-service scheduler fallback.
- Impact: Unbounded table/index growth, vacuum debt, a confidentiality window (plaintext outbox payloads, per prune-event-tables.sh:22-26), expired-secret redaction and org purge/crypto-shred not happening. Growth rate/size is Not measured (no DB access).
- Verification: `systemctl list-timers --all | grep -i blisswork` → only vm-memory; `grep -rn "DELETE FROM outbox" services rust-services` shows only the job files and `purge`-paths.
- Remediation: Install timers (DB-01) and fix DB-04 first; alert on `blisswork_*_last_run` metrics.
- Prerequisites: DB-04 fix.
- Complexity: S
- Evidence: ```$ systemctl list-unit-files | grep -i blisswork
blisswork-vm-memory.service / blisswork-vm-memory.timer```
- **Remediation status:** PREPARED — refresh-token, outbox/consumed_events, telemetry and org-purge jobs all have templated units installed by the single installer; scripts pick the Python or Rust implementation. Not installed.

#### DB-04 — Maintenance scripts call `python -m app.jobs.*` inside containers that are Rust images in prod (telemetry, integrations, sticky)
- Severity: P2 | Status: Confirmed | Platform: infra | Component: scripts/prune-event-tables.sh, telemetry-prune.sh, telemetry-rollup.sh
- Location: `scripts/prune-event-tables.sh:68-69`, `scripts/telemetry-prune.sh:44`, `scripts/telemetry-rollup.sh:54`
- Explanation: Prod runs `integrations-svc-rust`, `sticky-svc-rust`, `telemetry-svc-rust` (docker ps). The Rust runtime images have no python. The scripts hardcode `python -m app.jobs.prune_event_tables` (integrations, sticky — sticky only if `PRUNE_STICKY_SVC_COMMAND` is set, nowhere set) and `python -m app.jobs.prune|rollup` (telemetry). The Rust binaries already expose the replacements (`integrations-svc prune-event-tables`, rust-services/integrations-svc/src/main.rs:254; `sticky-svc prune-event-tables`, sticky-svc/src/main.rs:219; `telemetry-svc prune`, telemetry-svc/src/main.rs:301). prune-event-tables.sh continues past a failing service and exits 1, telemetry-prune.sh exits non-zero — so once timers are installed, three services' retention fails every night. Telemetry's raw-partition DROP (90-day retention) in particular would never happen.
- Root cause: Rust-first deploy overlay (docker-compose.rust.d/) was not mirrored into the job scripts.
- Impact: Retention silently ineffective for the Rust-served services even after DB-01/03 are fixed.
- Verification: `docker ps --format '{{.Image}}'` (rust images); read the three script lines; `grep -rn PRUNE_STICKY_SVC_COMMAND .` finds only the script and a doc.
- Remediation: Select the command per running image (e.g. probe `command -v python` or read the deploy manifest), or point to the Rust subcommands.
- Prerequisites: none
- Complexity: S
- Evidence: ```"integrations-svc:python -m app.jobs.prune_event_tables"
"sticky-svc:${PRUNE_STICKY_SVC_COMMAND:-python -m app.jobs.prune_event_tables}"
compose exec -T telemetry-svc python -m app.jobs.prune```
- **Remediation status:** RESOLVED-SRC — Maintenance scripts use svc_job_exec: python -m app.jobs.* in Python images, /app/<svc> <subcommand> in Rust images (probe, not assumed). Untested here; no container exec was allowed.

#### DB-05 — billing_user gets a known default password on a fresh-volume init (BILLING_DB_PASSWORD not passed to the postgres container)
- Severity: P2 | Status: Confirmed | Platform: infra | Component: postgres init
- Location: `docker-compose.prod.yml:575-588` (env list), `infra/postgres/init/02-create-roles.sh:27`
- Explanation: The postgres service forwards AUTH/TASK/MESSAGING/NOTIFICATION/EMAIL/TELEMETRY/INTEGRATIONS/STICKY_DB_PASSWORD but not `BILLING_DB_PASSWORD` (.env.prod does define the variable name). The init script falls back to `billing_dev_pw` when it is unset. Init runs on any empty data volume (disaster recovery, new host, wiped volume), so the recreated `billing_user` would have a publicly-known password, while billing-svc's `BILLING_DATABASE_URL` carries the real one (service would also fail to log in until reset). On the live DB the role was created by scripts/create-billing-db.sh, so this is latent; but combined with the port exposure (DB-06) it is a credential-default hazard on rebuild.
- Root cause: variable added to .env.prod and init script but omitted from the compose `environment:` block.
- Impact: Weak-credential DB role after DR/rebuild; ledger/purchase data (billingdb) reachable with a default password from any host that passes the allowlist.
- Verification: `sed -n 575,588p docker-compose.prod.yml` (no BILLING_*); `grep -n billing_dev_pw infra/postgres/init/02-create-roles.sh`.
- Remediation: Add `BILLING_DB_PASSWORD: ${BILLING_DB_PASSWORD:?}` (and make the init script fail instead of defaulting when POSTGRES_PASSWORD is non-dev).
- Prerequisites: none
- Complexity: S
- Evidence: ```STICKY_DB_PASSWORD: ${STICKY_DB_PASSWORD}      # last entry; no BILLING_DB_PASSWORD
BILLING_PW="${BILLING_DB_PASSWORD:-billing_dev_pw}"```
- **Remediation status:** RESOLVED-SRC — BILLING_DB_PASSWORD and all nine role passwords passed to postgres with ${X:?}; 02-create-roles.sh aborts on unset/CHANGE_ME/dev-default values unless ALLOW_DEV_DB_PASSWORDS=1 (dev compose only). Fresh volume only. Test added (unrun).

#### DB-06 — Postgres is published on 0.0.0.0:5432; protection depends on an out-of-repo DOCKER-USER allowlist I could not verify; TLS is not enforced by pg_hba
- Severity: P2 | Status: Potential | Platform: infra | Component: postgres
- Location: `docker-compose.prod.yml:611` (`ports: "0.0.0.0:5432:5432"`), `infra/host/db-allowlist.sh`, `docker-compose.prod.yml:523-534`
- Explanation: `ss -ltn` shows `0.0.0.0:5432` listening on the host (LAN IP 192.168.30.200, probably NATed). The compose file's own comment says the only gate is the iptables DOCKER-USER chain installed by db-allowlist.sh. I cannot read `iptables`/`/etc/ufw/after.rules` (permission denied) so the allowlist is Not verified. No custom pg_hba is mounted, so the stock image rule `host all all all scram-sha-256` applies: `ssl=on` is offered but non-TLS connections are accepted (ssl_min_protocol_version only applies when TLS is used). Credentials are scram, per-service roles, so exposure is brute-force/DoS and a non-TLS downgrade, not anonymous access.
- Root cause: convenience port publication for admin tooling.
- Impact: If the allowlist is absent or stale, the DB is internet-reachable (password auth only, max_connections=1000).
- Verification: `ss -ltn | grep 5432`; `iptables -S DOCKER-USER` (needs root — not done).
- Remediation: Bind to 127.0.0.1 (use SSH tunnel) or mount a pg_hba.conf with `hostssl` only and `host … reject`; verify the DOCKER-USER rule with root.
- Prerequisites: root to verify
- Complexity: S
- Evidence: ```ports:
  - "0.0.0.0:5432:5432"```
- **Remediation status:** PARTIAL — Loopback publication by default (SEC-B-02). Not changed: TLS enforcement for host-originated connections and the unverifiable host allowlist (W2). Needs postgres recreate.

#### DB-07 — Key-rewrap tool omits telemetrydb by default; a KEK rotation would make telemetry ciphertext unreadable
- Severity: P2 | Status: Confirmed | Platform: backend | Component: scripts/rewrap-crypto-keys.py, telemetry-svc
- Location: `scripts/rewrap-crypto-keys.py:64-65`, header `:15`
- Explanation: telemetrydb has `org_keys` (services/telemetry-svc/migrations/0001_init.sql, plus encrypted `activity_events.detail_enc` and activity-session titles, 0008) and uses the same DATA_MASTER_* KEK (services/telemetry-svc/app/config.py:207-209). The script header claims "org_keys.wrapped_dek (all service DBs)" but `DBS` defaults to `authdb,taskdb,messagingdb,integrationsdb`. Running `--apply` per the documented procedure and then switching DATA_* to the new values leaves telemetry's DEKs wrapped under the old KEK → every telemetry decrypt fails. Additionally each DB is rewrapped in its own transaction (`migrate_db`), so a failure on DB n leaves DBs 1..n-1 on the new KEK and the rest on the old (non-atomic across DBs).
- Root cause: list not updated when telemetry-svc added column encryption (comment on line 64 says "Extend if a new service adds column encryption").
- Impact: Latent (only on rotation): permanent loss of readability of telemetry detail/titles unless REWRAP_DBS is set manually; rotation is also the documented remedy for the dev-default passphrase issue.
- Verification: `grep -n "^DBS" scripts/rewrap-crypto-keys.py`; `grep -n "CREATE TABLE.*org_keys" services/*/migrations/*.sql` shows auth/task/messaging/telemetry/integrations.
- Remediation: Default to all five DBs, discover DBs with an `org_keys` table, take a pre-rotation backup (DB-01), and make the multi-DB switch resumable/idempotent (detect already-rewrapped rows).
- Prerequisites: none
- Complexity: S
- Evidence: ```DBS = os.environ.get("REWRAP_DBS", "authdb,taskdb,messagingdb,integrationsdb").split(",")```
- **Remediation status:** RESOLVED-SRC — rewrap-crypto-keys.py defaults to include telemetrydb, refuses --apply if another DB has org_keys but is unlisted, and skips databases already on the new KEK (resumable). Not run; needs asyncpg/argon2.

#### DB-08 — External audit archive is not configured in prod and audit_log is still owned by the app role unless provisioning was run (unverified)
- Severity: P2 | Status: Confirmed (config absent) / Not verified (role provisioning) | Platform: backend/infra | Component: auth-svc audit chain
- Location: `services/auth-svc/app/audit_archive.py:75` (reads `AUDIT_ARCHIVE_DATABASE_URL`), `scripts/provision-audit-roles.sql:1-30`, `services/auth-svc/migrations/0027_owner_invariants.sql:157-173`, `services/auth-svc/migrations/0031_audit_integrity.sql:1-90`, `infra/postgres/audit/archive-init.sql`
- Explanation: The tamper-evidence design (hash chain + gapless `seq` + chain-guard trigger, 0004/0018/0031) is sound for non-owner writers, but it relies on two operator steps: `provision-audit-roles.sql` (moves audit_log/triggers to a NOLOGIN `audit_owner`, strips auth_user to SELECT + EXECUTE audit_append) and an external `audit_archive` database. `.env.prod` has no `*ARCHIVE*` variable and neither compose nor .env.prod.example reference `AUDIT_ARCHIVE_DATABASE_URL`, so the archive exporter is disabled (gauge `audit_archive_enabled` = 0). Until provisioning is run, `auth_user` owns audit_log and can `ALTER TABLE … DISABLE TRIGGER`, delete or rewrite rows and recompute the chain (the script's own header, lines 10-13, says so). I could not query prod to see whether provisioning happened; DB-02/DB-01 constraints apply.
- Root cause: security hardening is manual, post-migration, and not enforced/preflighted by deploy.
- Impact: Audit-log integrity claims in docs are not independently enforceable on prod; a compromised auth-svc credential or SQL-injection with DDL can alter history undetected (no external copy).
- Verification: `grep -c ARCHIVE .env.prod` → 0; `grep -rn AUDIT_ARCHIVE docker-compose.prod.yml .env.prod.example` → none.
- Remediation: Run archive-init.sql + provision-audit-roles.sql, set AUDIT_ARCHIVE_DATABASE_URL, add a deploy preflight asserting `pg_class.relowner` of audit_log ≠ app role; ship daily anchor digest off-host.
- Prerequisites: superuser DB access; owner decision on archive host
- Complexity: M
- Evidence: ```-- BEFORE: `auth_user` owns audit_log, so it can UPDATE/DELETE rows, DISABLE the append-only and chain triggers, or DROP them.```
- **Remediation status:** PREPARED — AUDIT_ARCHIVE_DATABASE_URL now forwarded to auth-svc and documented; archive-init.sql and scripts/provision-audit-roles.sql steps in runbook. An operator must provision the archive DB/roles and set the URL; location/retention is an owner choice.

#### DB-09 — Migrations run in one boot-time transaction per replica under a 30 s statement_timeout with no lock_timeout; plain CREATE INDEX / ALTER TABLE on live tables
- Severity: P2 | Status: Potential | Platform: backend | Component: all Python/Rust/Go migration runners
- Location: `services/auth-svc/app/db.py:105-177`; `rust-services/crates/bliss-db/src/migrate.rs:97-140`; `services/auth-svc/app/config.py:349` (statement_timeout=30000); `services/messaging-svc/internal/store/store.go` (Migrate)
- Explanation: Every pending file is executed in a single transaction while holding a transaction-scoped advisory lock; there are 275 non-CONCURRENTLY `CREATE [UNIQUE] INDEX` statements (CONCURRENTLY is impossible inside the transaction) and many `ALTER TABLE` statements (each takes ACCESS EXCLUSIVE). The runner pool sets `statement_timeout=30s` (Python and Rust `bliss-db` config.rs:72) but no `lock_timeout`/`idle_in_transaction_session_timeout`. Consequences: (1) an `ALTER TABLE outbox …` / `CREATE INDEX … ON outbox` (e.g. auth 0040, task 021, sticky 006, integrations 0023, billing 0013, messaging 0050 — all pending) queues behind any in-flight query on the table and, once queued, blocks every later query on that table (lock queue) for the whole of the transaction; (2) any statement/backfill exceeding 30 s on a large table (e.g. a future index on `activity_events`, `messages`, `channel_messages`) rolls back the entire run and crash-loops all replicas, because every replica retries the same migration. Large-table risk is static only — current table sizes were not measured (the 2026-11-25 dumps suggest authdb is ~3 MB, so today's practical risk is low).
- Root cause: "migrate at boot" model with no expand/contract tooling or lock budget.
- Impact: Potential deploy-time stalls/outages as data grows; latent today.
- Verification: `grep -ci "concurrently" services/*/migrations/*.sql` (only comments); runner code above.
- Remediation: Set `SET LOCAL lock_timeout='5s'` in the runner, run heavy index builds as out-of-band CONCURRENTLY steps, and add a pre-deploy table-size check.
- Prerequisites: none
- Complexity: M
- Evidence: ```connect_args = {"server_settings": {"statement_timeout": "30000"}}   (no lock_timeout)```
- **Remediation status:** RESOLVED-SRC — All Python runners now take a pg advisory lock, set lock_timeout (MIGRATION_LOCK_TIMEOUT_MS, default 15 s) and run one transaction per migration file, so a failure rolls back only that file. RISK: DDL behind a long query can fail boot; tune the env. || W9: W9 added the Go messaging runner (per-file txn, advisory lock, lock_timeout).

#### FE-01 — Login CAPTCHA bypassed by self-declared `clientPlatform`
- Severity: P2 | Status: Confirmed | Platform: backend/web | Component: auth-svc /auth/login (contract with shared ApiClient.login)
- Location: `services/auth-svc/app/routes/captcha_service.py:230-240,262-263` (symbol: `is_exempt_platform`, `verify_and_consume`); `services/auth-svc/app/config.py:219` (`captcha_exempt_platforms`); `.env.prod.example:537`; client `packages/shared/src/policy/clientPlatform.ts:16-22`
- Explanation: `/auth/login` skips CAPTCHA verification entirely when the request body field `clientPlatform` equals `macos` or `ios`. The value is attacker-controlled JSON. The code comments say so explicitly ("any caller can claim it").
- Root cause: A product policy ("native macOS/iOS apps are not challenged") is implemented as a trust-the-client switch, not as an attestation or a per-platform credential.
- Impact: The CAPTCHA on login protects against credential stuffing and brute force. Any script can send `"clientPlatform":"macos"` and skip it, leaving only the per-IP rate limits, which I did not evaluate here. `/auth/orgs` is not affected.
- Verification: Read `captcha_service.py:262` (`if is_exempt_platform(client_platform): return`) and `auth.py:263-265`, where `body.clientPlatform` is passed straight through. `.env.prod.example:537` sets `CAPTCHA_EXEMPT_PLATFORMS=macos,ios`. The live `.env.prod` value was not read. Python auth-svc is the deployed runtime per the brief.
- Remediation: Set `CAPTCHA_EXEMPT_PLATFORMS=` (empty) in `.env.prod`, so every platform is challenged. If native apps must skip it, replace the declared-platform check with a verifiable signal (app attestation, a signed device token, or a separate native-only endpoint with a secret). Alternatively make the exempt path stricter on rate limits and lockouts.
- Prerequisites: none
- Complexity: S (config) / M (attestation)
- Evidence: ```if is_exempt_platform(client_platform):\n        return```  and  ```captcha_exempt_platforms: str = "macos,ios"```
- **Remediation status:** RESOLVED-SRC — Same server-side fix as SEC-A-04: self-declared clientPlatform no longer skips CAPTCHA by default. No frontend file changed (not owned).

#### GO-01 — Event-table retention job is not installed on the prod host; outbox keeps plaintext message bodies indefinitely
- Severity: P2 | Status: Confirmed (job absent on host) / Potential (resulting table size not measured, DB read not permitted) | Platform: infra/backend | Component: messaging-svc + notification-svc outbox / consumed_events / idempotency_keys
- Location: `infra/systemd/blisswork-prune-event-tables.{service,timer}`, `scripts/prune-event-tables.sh`, `services/messaging-svc/cmd/prune-event-tables/main.go:1-60`, `services/messaging-svc/internal/events/events.go:143,353` (`Body string json:"body"`), `services/messaging-svc/internal/store/outbox_write.go:19-30` (`insertOutbox`)
- Explanation: Nothing in the running system deletes published outbox rows, `consumed_events*` or `idempotency_keys`. The only deleter is a systemd timer whose unit files live in the repo and whose ExecStart points at `/home/ubuntu/BlissWork/Bliss-Work/scripts/prune-event-tables.sh`. On this host the units are not installed, and neither the Makefile nor docker-compose.prod.yml installs or runs the prune tool. The outbox payload is the full event JSON, including the message body in plaintext (`Body` in `MessageCreated` / `ChannelMessageCreated`), while `messages.body_enc` holds the encrypted copy. The retention window therefore also defeats the column encryption for the copy that outlives the original.
- Root cause: A scheduled retention job exists only as an uninstalled repo artifact; no deploy step installs it and the compose stack has no sidecar for it.
- Impact: Unbounded growth of `outbox` (with payloads), `consumed_events`, `consumed_events_inbox_tasks`, `idempotency_keys` on the single prod Postgres (disk-full already killed Kafka once). Slower backups/restores and autovacuum. A plaintext copy of every chat message persists in the DB beyond the encrypted columns' protection and beyond org deletion (PurgeOrg reach into outbox not verified).
- Verification: `systemctl list-unit-files | grep -i 'prune\|bliss'` returns only `blisswork-vm-memory.{service,timer}`; `crontab -l` empty; `/etc/cron.d` has only e2scrub_all; `grep -n 'prune-event\|systemd' Makefile` returns nothing; no container named prune/cron. Row counts were not measured.
- Remediation: Install and enable the timer on this host (adjust the ExecStart path from /home/ubuntu/... to the real repo path), or run the prune binary as a compose service with `restart: unless-stopped` and a loop. Dry-run first (`PRUNE_DRY_RUN=1`). Add a Prometheus alert on oldest published outbox row age or table size. Decide whether outbox payloads should carry the body at all.
- Prerequisites: prod access to install the unit.
- Complexity: S
- Evidence: ```systemctl list-unit-files → blisswork-vm-memory.service / blisswork-vm-memory.timer only
infra/systemd/blisswork-prune-event-tables.service:11: ExecStart=/home/ubuntu/BlissWork/Bliss-Work/scripts/prune-event-tables.sh```
- **Remediation status:** PREPARED — prune-event-tables job runs via the installer's timer and now probes Python vs Rust image (svc_job_exec); billing-svc added as optional job. Timer not installed here.

#### GO-02 — notification-svc outbox quarantines rows after 600 whole-batch broker failures, with no redrive tool
- Severity: P2 | Status: Confirmed (mechanism) / Potential (needs a multi-minute to multi-hour Kafka outage) | Platform: backend | Component: notification-svc outbox publisher
- Location: `services/notification-svc/internal/outbox/outbox.go:41-45` (`maxPublishAttempts = 600`), `:225-250` (`publishBatch` failure branch), `:341-377` (`recordPublishFailure`)
- Explanation: Every WriteMessages failure, including a plain broker outage that affects the whole batch, increments `publish_attempts` for all 100 claimed rows and sets `dead_lettered_at` once the counter reaches 600. The code comment equates 600 attempts to about five minutes (500 ms tick), but each attempt can take longer when kafka-go retries internally, so the real time is longer; either way it is a bounded outage window after which the head-of-queue rows are quarantined and the next 100 are claimed. messaging-svc's equivalent drain leaves `MaxAttempts` unset (retry forever, only oversize rows are quarantined). notification-svc has no redrive command (cmd/ has only `prune-event-tables` and `server`).
- Root cause: Attempt counter used for both "this row is unpublishable" and "the broker is down", with no distinction (messaging-svc added `row_rejections` for exactly this, notification-svc did not).
- Impact: After a sufficiently long Kafka outage (the 2026-11-20 disk-full incident was one) notification events (and the events carried to ws-gateway / projections) are permanently marked dead-lettered, "accepted but never published". Recovery requires hand-written SQL to clear `dead_lettered_at`.
- Verification: read `outbox.go`; `ls services/notification-svc/cmd` shows no redrive tool; `grep -rn MaxAttempts services/messaging-svc` shows `outbox.go` passes only `MaxPayloadBytes`.
- Remediation: Only count attempts on row-level rejections (as messaging-svc does with `row_rejections`), or make whole-batch failures not charge attempts. Add a redrive command and a `dead_lettered` gauge/alert.
- Prerequisites: none
- Complexity: M
- Evidence: ```const maxPublishAttempts = 600
... WHEN publish_attempts + 1 >= $3 THEN now()   // applied to every row in the failed batch```
- **Remediation status:** RESOLVED-SRC — Outbox classifies write failures per row: whole-batch/broker outage never charges a row; only allowlisted per-row rejections count (max 20). New redrive package + cmd/redrive-outbox (dry-run default). UNTESTED, uncompiled.

#### GO-03 — ws-gateway connection caps disabled (=0) on a single, uncapped instance
- Severity: P2 | Status: Confirmed (config) / Potential (exploitation) | Platform: backend/infra | Component: ws-gateway hub
- Location: `.env.prod:238-239` (names `WS_MAX_CONNECTIONS`, `WS_MAX_CONNS_PER_USER`, both value `0`), `services/ws-gateway/internal/hub/hub.go` (`Hub.Add`: `if maxTotal > 0 && ...`), `docker-compose.prod.yml:1310-1325`
- Explanation: Both node-wide and per-user caps are 0, which `Hub.Add` treats as unlimited. The container has no memory limit (only a 48 MB memory.low reservation) and is the only gateway. Any authenticated user (a free signup if registration is open) can open sockets in a loop. The code comments measure about 64 KiB per socket and 3 goroutines per connection. The comment block in the compose file still describes the cap as protecting against OOM and says the cap was removed on 2026-12-05. There is also no per-IP connect rate limit in the gateway itself (only `hello` budget per user once connected).
- Root cause: Capacity limits removed (owner decision per project notes) without a replacement guard.
- Impact: One user can exhaust VM RAM and the OOM killer picks a victim on the production host that also runs Postgres/Kafka; this VM has had hypervisor shutdowns under load. Static risk only; no load test run.
- Verification: `grep '^WS_MAX' .env.prod` shows both 0; `hub.go` Add; `docker inspect` env names for ws-gateway list `WS_MAX_CONNECTIONS` and `WS_MAX_CONNS_PER_USER`.
- Remediation: Restore a per-user cap (e.g. 10-20) at minimum, and a node cap derived from free RAM; or enforce a per-IP connect limit in Caddy. Keep the per-user cap even if the node cap stays unlimited.
- Prerequisites: none
- Complexity: S
- Evidence: ```WS_MAX_CONNECTIONS=0
WS_MAX_CONNS_PER_USER=0
if maxPerUser > 0 && len(conns) >= maxPerUser {```
- **Remediation status:** MITIGATED — Safe defaults in code (total 20000, per-user 20; 0 = unlimited only if explicitly set) with tests. Prod .env.prod sets explicit 0 so behaviour is unchanged until infra owner edits it (handoff).

#### OBS-01 — The production checkout was hard-reset and the whole stack recreated mid-audit by another session; the live tree no longer matches the audited commit
- Severity: P2 | Status: Confirmed | Platform: ci/infra | Component: production checkout / deploy process
- Location: `.git` reflog of the production checkout (`git reflog`: `HEAD@{2026-12-05 07:21:01}: reset: moving to 3d28c0ce…`); `docker ps` creation times 2026-12-05 07:21 UTC
- Explanation: At 07:21:01 UTC a session ran `git reset --hard 3d28c0ce` on branch `Prod-Sid`, discarding commits dd0a302e, e4eda653 and 56f4525a (donation removal, heatmap timezone fix, hardening, the "deployment error" fixes) from the checked-out tree, and every prod container was recreated at 07:21 from images tagged `3d28c0ce`. The cause (recorded by the session that performed the rollback, and consistent with finding PY-01/DB-02) was that billing-svc migration 0014 refused to run because production `support_donations` holds 2 un-archived pending rows: both billing replicas exited at boot and the deploy's health gate failed, triggering `deploy_rollback` (`git reset --hard 3d28c0ce` + restore of 3d28c0ce images). A follow-up commit `aa98ba6f` (local, not pushed) defers 0014 to `migrations-deferred/`. The commits remain reachable only via the reflog and the origin remote.
- Root cause: the production checkout is the working tree for both deploy builds and day-to-day development; there is no separation between "what is deployed", "what is being developed" and "what is under audit", and no record of the rollback decision in the repo.
- Impact: (1) Any audit or review of `HEAD` on this host can silently examine different code than a minute earlier. (2) A hard reset destroys uncommitted work by any concurrent session. (3) The next push to `Prod-Sid` will auto-deploy (OPS-03) 5 commits of unreviewed-in-production change on top of a rolled-back stack — the same change set that just failed to deploy. (4) `origin/Prod-Sid` is still at 56f4525a, so any push, CI-triggered deploy or `make prod-deploy` re-deploys the change set that just failed, until aa98ba6f (or equivalent) is pushed — the auto-deploy has no memory of a failed rollout. (5) authdb DID apply migrations 0040–0043 before the rollback, so the old auth image is running on a newer schema (it works, per the session that rolled back, but it validates OPS-04: rollback does not revert schema).
- Verification: `git reflog -12 --date=iso`; `docker ps --format '{{.Names}} {{.Image}} {{.CreatedAt}}'`; `git log --oneline 3d28c0ce..56f4525a`.
- Remediation: keep the production checkout detached at the deployed SHA and do development in separate working copies/worktrees; record each rollback as a commit/tag; require the deploy to refuse when the checkout HEAD differs from the CI-verified SHA (see OPS-06); investigate why 56f4525a failed to deploy before the next push.
- Prerequisites: owner decision on the deploy flow
- Complexity: M
- Evidence: ```HEAD@{2026-12-05 07:21:01 +0000}: reset: moving to 3d28c0ce4d265bbba970e45baa10920a8ce2ea82```
- **Remediation status:** NO-ACTION — Process event recorded in ENGINEERING_STATUS s11 + DEPLOY.md (do not reset prod checkout). Cause per aa98ba6f: billing 0014 vs 2 donation rows; 0014 now deferred, docs (DONATIONS/DEPLOY/runbook) updated.

#### OPS-06 — deploy-prod deploys the branch tip, not the CI-verified SHA; only the "CI" workflow gates it
- Severity: P2 | Status: Confirmed | Platform: ci | Component: deploy-prod.yml
- Location: `GH:deploy-prod.yml:40-44, 60-64, 73, 97-104`; `Makefile:905-917` (`deploy_fetch`: `git fetch` + `git merge --ff-only origin/<branch>`)
- Explanation: The workflow logs `workflow_run.head_sha` but never passes it to the host; the remote `prod-deploy` fast-forwards to whatever `origin/Prod-Sid` is at that moment. If push B lands while CI for A is finishing (ci.yml `cancel-in-progress` only cancels runs on the same ref still running), A's success triggers a deploy of B before B's CI finishes (and B's CI result can later be red). The trigger filters only `branches: [Prod-Sid]` and `conclusion == 'success'`; it does not check `workflow_run.event == 'push'` or `head_repository` (a fork PR whose head branch is literally named Prod-Sid would also trigger a deploy of origin's tip; low practicality on a private repo). Other gates (`Security`, `Rust services`, `Infra policy`, CodeQL) are separate workflows and do not gate the deploy, so the Rust images that make up 6 of the prod services are deployed without `rust-services.yml` having to pass (that workflow's own header says it has not yet run on GitHub).
- Root cause: deploy is "current HEAD" by design (see comment in release.yml 49-52).
- Impact: Deploys unverified commits; gitleaks/Rust failures do not block production.
- Verification: read the cited lines.
- Remediation: Pass `HEAD_SHA` to the host and have `deploy_fetch` check out exactly that SHA (fail if `origin/Prod-Sid` has moved or the SHA is not an ancestor); add `github.event.workflow_run.event == 'push'` and `head_repository.full_name == github.repository`; make the Security/Rust workflows required via a single aggregate CI job or `needs`.
- Prerequisites: none
- Complexity: S
- Evidence: ```echo "commit: ${{ github.event.workflow_run.head_sha || github.sha }}"   # logged only
REMOTE_CMD="make -C '$VPS_REPO_DIR' prod-deploy"```
- **Remediation status:** RESOLVED-SRC — deploy-prod.yml verifies CI (+Security, Infra policy when they ran) for the exact SHA and passes DEPLOY_SHA to make; host fast-forwards to that commit and refuses non-ancestors. Untested in Actions.

#### OPS-07 — Postgres is published on 0.0.0.0:5432 and the documented source-IP allowlist is not applied (DOCKER-USER empty, ufw inactive)
- Severity: P2 | Status: Confirmed (control absent); external reachability Not verified | Platform: infra | Component: postgres / host firewall
- Location: `docker-compose.prod.yml:610-611` (`ports: "0.0.0.0:5432:5432"`); `infra/host/db-allowlist.sh`; host
- Explanation: The compose comment says the port is only safe once `infra/host/db-allowlist.sh` has been run, and that it MUST run before the container is created. On this host `iptables -S DOCKER-USER` is just `-N DOCKER-USER` (no rules), `ufw status` is `inactive`, `ss -ltn` shows `0.0.0.0:5432`, `docker port` confirms the mapping. The host NIC is 192.168.30.200/24, so the real exposure depends on the upstream gateway/Proxmox firewall, which I cannot see.
- Root cause: Host hardening scripts were not run on the migrated VM.
- Impact: Every host on the LAN (and anything the gateway forwards) can attempt connections to the production database (scram + verify-full TLS still apply, but the port should not be reachable).
- Verification: `sudo iptables -S DOCKER-USER`, `sudo ufw status`, `ss -ltn | grep 5432`.
- Remediation: Run `infra/host/db-allowlist.sh` with the allowed admin IP(s), or bind to `127.0.0.1:5432` and use an SSH tunnel; run `infra/host/harden-host.sh` review; confirm the upstream firewall.
- Prerequisites: owner choice of allowed source IPs
- Complexity: S
- Evidence: ```-N DOCKER-USER                      (iptables -S DOCKER-USER)
LISTEN 0 4096  0.0.0.0:5432  0.0.0.0:*```
- **Remediation status:** PARTIAL — Host exposure removed in source (loopback default). The DOCKER-USER allowlist is a host step (W2; handoff written, incl. db-allowlist.sh header drift). Takes effect when postgres is recreated.

#### OPS-08 — `.env.prod` and `.env` (all production secrets) are world-readable (mode 0664)
- Severity: P2 | Status: Confirmed | Platform: infra | Component: secret files
- Location: `/home/blisswork/projects/Bliss-Work/Bliss-Work/.env.prod`, `.env`; `Makefile:~870-885` (`deploy_ensure_grafana_password` chmods 600 only when it generates a value)
- Explanation: `stat -c '%a'` reports 664 for both files; any local account on the VM can read DB, JWT-adjacent, Razorpay/AEIV and internal-token secrets. The directory is under a home directory with default perms, which mitigates only if the home is 0750 (it is `drwxr-x---` for `/home/blisswork`, so practical exposure is the group `blisswork` only). `keys/` is group `systemd-journal` with 0710, an odd group for key material.
- Root cause: No deploy preflight enforces secret-file mode (the preflight checks only the JWT private key and PG server key).
- Impact: Defence-in-depth gap; any process/user in the group can read all secrets, and backups/tarballs copy the loose mode.
- Verification: `stat -c '%a %U' .env.prod .env` -> `664 blisswork` twice.
- Remediation: `chmod 600`, add a mode/owner check to `deploy_preflight`, and change `keys/` group.
- Prerequisites: none
- Complexity: S
- Evidence: ```664 blisswork   .env.prod
664 blisswork   .env```
- **Remediation status:** PREPARED — Installer tightens world/group-readable .env, .env.prod and .env.ws-load to 0600 (dry-run default; owner unchanged). A human must run it with --apply.

#### OPS-09 — Stateful containers have no log rotation; logs are never shipped; app logs rotate at 30 MB per container
- Severity: P2 | Status: Confirmed | Platform: infra | Component: docker logging
- Location: `docker-compose.prod.yml:122-148` (comment explains postgres/redis/kafka/livekit/coturn are intentionally excluded), absent `/etc/docker/daemon.json`
- Explanation: Live `docker inspect` shows `LogConfig {json-file, {}}` (no max-size) for postgres, redis, kafka, livekit, coturn and clamav; app services/caddy have `max-size=10m, max-file=3`. There is no daemon-wide `log-opts`. Kafka's json log is already 14 MB after 3 days. The repo's own 2026-11-04 incident was 4.6 GB of logs on a 97 % disk. In the other direction, every app container keeps at most 30 MB, there is no Loki/promtail (nothing running, see OPS-02), so post-incident forensics lose most history within hours on busy services.
- Root cause: Avoided recreating the stateful tier for a log setting.
- Impact: Slow unbounded growth of postgres/kafka logs; no central retention/audit trail.
- Verification: `docker inspect -f '{{json .HostConfig.LogConfig}}' task-board-prod-kafka-1` -> `{"Type":"json-file","Config":{}}`; `cat /etc/docker/daemon.json` -> not found.
- Remediation: Set `log-driver/log-opts` in `/etc/docker/daemon.json` (applies on next recreate) and ship logs (journald or Loki) with a retention policy.
- Prerequisites: Docker daemon restart window (live-restore decision)
- Complexity: S
- Evidence: ```task-board-prod-kafka-1: json-file {} ... task-board-prod-auth-svc-1: json-file {"max-file":"3","max-size":"10m"}```
- **Remediation status:** PARTIAL — json-file rotation added to postgres/redis/coturn (recreated anyway). kafka/livekit/clamav untouched (recreate cost); daemon.json log-opts is a host step (snippet in runbook); log shipping only via the observability profile (loki).

#### OPS-10 — CI deploy credential is an unrestricted shell on a NOPASSWD-sudo account; host key is not actually pinned
- Severity: P2 | Status: Confirmed (facts); exploit Potential | Platform: ci/infra | Component: deploy-prod.yml, deploy-site.yml, release.yml, sshd
- Location: `GH:deploy-prod.yml:80-90`, `GH:deploy-site.yml:73-82`, `GH:release.yml:190-198, 585-590`; `~/.ssh/authorized_keys` on the host
- Explanation: The workflows ssh as the host's `blisswork` user. That user has `(ALL) NOPASSWD: ALL`. `authorized_keys` holds 10 keys, none with `command=`/`restrict`, so the GitHub secret `VPS_SSH_KEY` (if one of them) is a full root shell. Host key "pinning" is `ssh-keyscan -H "$VPS_HOST" >> known_hosts` at run time, i.e. trust-on-first-use every run, so `StrictHostKeyChecking=yes` provides no authentication of the server (comment claims it does).
- Impact: A leaked repository secret, a malicious workflow edit on Prod-Sid (no environment protection/required reviewers), or a MITM on the runner->host path gives root on production. The host is also the Docker host, so containers' secrets are exposed.
- Verification: `sudo -n -l` shows NOPASSWD ALL; `grep -c 'command=\|restrict' ~/.ssh/authorized_keys` -> 0 of 10.
- Remediation: Dedicated deploy user with a forced command (`command="make -C ... prod-deploy",restrict`) and only the docker/make rights it needs; store the host's public key in a secret/variable and write it to known_hosts instead of scanning; put deploy jobs in a GitHub `environment` with reviewers and branch protection on Prod-Sid.
- Prerequisites: owner access to GitHub settings
- Complexity: M
- Evidence: ```ssh-keyscan -H "$VPS_HOST" >> ~/.ssh/known_hosts 2>/dev/null    # deploy-prod.yml:87
(ALL) NOPASSWD: ALL```
- **Remediation status:** PREPARED — Host key now pinned from VPS_HOST_KEY secret in all three workflows (fail closed). Forced-command wrapper and authorized_keys template prepared; installing a new key and removing sudo are human steps.

#### OPS-11 — The next deploy will recreate every stateful container (postgres, redis, kafka, livekit, coturn) in the same rollout as the app, under a 60 s health ceiling
- Severity: P2 | Status: Probable | Platform: infra | Component: Makefile deploy_core
- Location: `Makefile:1021-1031` (`compose up -d ... "${CORE_SERVICES[@]}"` includes postgres redis kafka livekit coturn clamav); `Makefile:380-382, 1192-1200` (health ceiling 60 s, clamped, cannot be raised); `docker-compose.prod.yml` postgres/redis command and `oom_score_adj`/reservation diffs
- Explanation: The running containers predate the compose changes of 2026-11-26 and 2026-12-05 (e.g. live postgres `max_connections=200` vs source `1000`; live redis `maxmemory=2147483648` vs source removed; `oom_score_adj: -300` and memory reservations not applied; `HostConfig.Memory=0`). `compose up -d` over the whole core set will therefore recreate postgres, redis and kafka (and probably livekit/coturn) at once, which the compose header explicitly says was avoided. A Postgres recreate with a heavier config and a cold cache must become healthy inside the hard 60 s gate or the ERR trap triggers a rollback (which rolls images back but not the already-applied migrations, OPS-04). Compose comments are also stale (`6144M limit` / `~4GB of cache`, lines 556-562, but no limit exists).
- Root cause: Config drift between source and running prod (several source-only edits since 3d28c0ce).
- Impact: Unplanned brief outage of DB/Redis/Kafka (WebSocket drop, outbox stalls) during an unattended push-triggered deploy.
- Verification: `docker exec ... psql -c "show max_connections"` -> 200 vs compose 1000; `redis-cli config get maxmemory` -> 2147483648.
- Remediation: Do a planned, attended first deploy; stage stateful-tier changes in a maintenance window; make the health ceiling configurable per service (DB/Kafka need more) while keeping rollback.
- Prerequisites: none
- Complexity: S
- Evidence: ```postgres:  -c max_connections=1000   (source)   vs   live: 200
redis: --maxmemory removed (source)   vs   live: 2147483648```
- **Remediation status:** RESOLVED-SRC — App services start with --no-deps and postgres/redis/kafka/livekit/coturn use --no-recreate, so deploys no longer restart stateful containers; DEPLOY_RECREATE_STATEFUL=1 opts in. Static-tested only.

#### OPS-12 — Memory/CPU/pids are unlimited for every service except doc-converter; no swap; test and load-test workloads share the prod Docker daemon
- Severity: P2 | Status: Confirmed (facts); failure Potential | Platform: infra | Component: resource management
- Location: `docker-compose.prod.yml:171-172`; host `free -h` (Swap 0B), `docker ps -a`
- Explanation: Container memory shows `HostConfig.Memory=0` and no ulimits/pids limit on all inspected prod containers. FD limits are fine (ws-gateway/kafka/caddy soft 524287-524288, redis 10032, postgres soft 1024/hard 524288, `fs.file-max` effectively unlimited; ws-gateway currently has 135 fds). RAM 29 GiB total, ~21 GiB "available" mostly page cache, no swap, hypervisor balloon in use. `oom_score_adj` and `memory.low` reservations are in source only (not applied). The same Docker daemon hosts `test-pg`, `bliss-itest-kafka/redis/pg` (still running), and exited `ws-load-test-*` containers; 783 local volumes (40.5 GB, 89 % reclaimable) and 23.4 GB of build cache accumulate. Root disk is 70 % used (200 G of 290 G, 90 G free), so disk is not currently critical.
- Impact: One runaway service/build/test kills a random process (OOM killer) on a no-swap host; ws-gateway FD exhaustion is not bounded by anything but the VM.
- Verification: `docker inspect -f '{{.HostConfig.Memory}} {{json .HostConfig.Ulimits}}' task-board-prod-*`; `/proc/<pid>/limits`; `docker system df`.
- Remediation: Keep a global safety net: apply the already-written `oom_score_adj`/reservations via the deploy; give build/test workloads a separate Docker context or cgroup slice with a memory cap; prune unused volumes/build cache on a schedule (carefully; check creation time first); add a swap file or zram.
- Prerequisites: owner decision (limits were removed deliberately 2026-11-26)
- Complexity: M
- Evidence: ```task-board-prod-postgres-1: mem=0 ulimits=null pids=<nil>
Mem: 29Gi total, Swap: 0B```
- **Remediation status:** NEEDS-DECISION — Owner removed limits on purpose and CI forbids them in the deploy set, so none added. Opt-in docker-compose.pids-limit.yml (APP_PIDS_LIMIT, pids only) is not layered by deploy tooling. Recommend leaving off; cap pids only after measuring.

#### PY-02 — Credit/renewal subsystem in billing-svc is wired to nothing in prod; compose comment claims enforcement that does not exist
- Severity: P2 | Status: Confirmed | Platform: backend/infra | Component: billing-svc (credit ledger, renewals, membership commitment)
- Location: `docker-compose.prod.yml:841-845` (comment "credit enforcement on membership/role changes", `BILLING_INTERNAL_BASE`); `services/billing-svc/app/routes/internal.py:25-88`; `services/billing-svc/app/jobs/run_renewals.py:1-54`; `infra/systemd/` (no renewals unit)
- Explanation: (1) No Python caller of `/internal/v1/billing/*` exists: grep of the repo for `internal/v1/billing` outside billing-svc/rust billing returns nothing; `auth-svc/app/config.py:85` defines `billing_internal_base` but no module uses it, and `doc_converter_client.py:14` refers to a `billing_client.py` that does not exist. (2) `python -m app.jobs.run_renewals` is never scheduled: the only billing timers are `blisswork-billing-sync` (auth-svc AEIV job) and `blisswork-billing-reconciliation-staging`. (3) Razorpay is disabled, so no credits can be bought. Net: billing-svc runs 2 replicas with an unused ledger; trial/grace/suspension for "credit memberships" never advance. The real entitlement mechanism is the AEIV subscription state machine in auth-svc (`app/billing/state_machine.py`), surfaced to other services via the Redis org-suspension flag in `shared/authz_version`.
- Root cause: parallel billing models (credits vs AEIV subscription) with the credit model never integrated or retired.
- Impact: documentation drift and operator misbelief that credit gating protects the product; wasted replicas; if someone later wires auth-svc to the internal endpoint with a 0 balance every membership add returns 402 (`internal.py:75-80`).
- Verification: `grep -rnE 'internal/v1/billing|BILLING_INTERNAL_BASE'` over py/go/ts/rs/yml excluding billing-svc; `ls infra/systemd`.
- Remediation: decide to retire or integrate; if retired, remove the compose comment and scale billing-svc to 1/0; if kept, add the caller and a renewals timer.
- Prerequisites: product decision.
- Complexity: M
- Evidence: ```BILLING_INTERNAL_BASE: http://billing-svc:8010``` (compose) vs. no consumer in auth-svc code.
- **Remediation status:** NEEDS-DECISION — Renewal/ledger/reconciliation are wired to no timer in prod and Razorpay is off; wiring is an owner decision. Compose comment correction requested from W1 (handoff W3-to-W1 item 8). Code hardening (PY-06/10/11) is done so it is safe to wire later.

#### PY-03 — Reconciliation scan starves: abandoned `pending` purchases never leave `pending`, scan is `ORDER BY created_at ASC LIMIT 50`
- Severity: P2 | Status: Confirmed | Platform: backend | Component: billing-svc reconciliation (latent: Razorpay off)
- Location: `services/billing-svc/app/reconciliation.py:97-109` (`_find_stale_pending_purchase_ids`), `:253-262` (`left_pending` branch); `services/billing-svc/app/purchase_settlement.py` (`settle_purchase_order_failure` unused)
- Explanation: The scan selects the oldest 50 `pending` purchases that have an order id. Nothing ever moves a purchase out of `pending` unless a payment is captured: `attempt_cannot_succeed` only marks the ATTEMPT failed (`mark_attempt_failed`), the purchase stays `pending`; `settle_purchase_order_failure` has no caller (grep); ambiguous/unpaid orders are explicitly "never treated as failure". So every abandoned checkout and every failed-only purchase permanently occupies a slot among the 50 oldest. Once 50 such rows exist, newer purchases are never reconciled.
- Root cause: no terminal/expiry state for abandoned purchases and no cursor/rotation in the scan.
- Impact: when purchases are enabled, a customer who pays then closes the tab (so `/confirm` is never called) is not credited once the backlog of dead rows reaches 50; money captured, no credit. Also each pass re-queries Razorpay for the same dead rows (API quota).
- Verification: read the SQL above; `grep -rn settle_purchase_order_failure services/billing-svc/app` (only its definition); `grep -n "'expired'"` shows status only set inside that unused function.
- Remediation: expire purchases whose every attempt is failed/old (>24h) with `settle_purchase_order_failure`; add `reconciliation_checked_at` and order by it (or paginate with a keyset cursor); alert on rows older than N hours.
- Prerequisites: none.
- Complexity: M
- Evidence: ```"SELECT id FROM credit_purchases WHERE status = 'pending' AND gateway_order_id IS NOT NULL AND created_at < :cutoff ORDER BY created_at ASC LIMIT :limit"```
- **Remediation status:** RESOLVED-SRC — Reconciliation now terminalizes abandoned pending purchases (new 'expired' action after PURCHASE_ABANDON_AFTER_HOURS, default 48 h) and rotates its scan (migration 0015 adds last_reconciled_at) so old rows cannot starve new ones.

#### PY-04 — If purchases were enabled with default settings there is no automatic settlement path
- Severity: P2 | Status: Probable | Platform: backend/infra | Component: billing-svc Razorpay flow (latent)
- Location: `services/billing-svc/app/config.py:100-107` (`razorpay_ready`), `:96-98` and `routes/razorpay_webhook.py:80-85` (webhook 404 unless `RAZORPAY_DIRECT_WEBHOOK_ENABLED`); `infra/systemd/` (reconciliation unit is `...-staging` only); `infra/caddy/Caddyfile:143-147` (blocks `/webhooks/razorpay`)
- Explanation: `razorpay_ready` requires `RAZORPAY_ENABLED`, `RAZORPAY_PURCHASES_ENABLED` and a webhook secret, yet the webhook receiver is 404 by default and also blocked at the edge (`@rzdirect`), and the merchant account's single webhook belongs to AEIV. Credits are then granted only by the client calling `/purchases/{id}/confirm` or by the reconciliation job, which has only a staging systemd unit. `config.py:106` also contradicts the docstring on `razorpay_config_errors` ("API credentials alone make this service ready"): readiness passes without a webhook secret but `razorpay_ready` stays False.
- Root cause: settlement design depends on a scheduler and webhook that are both disabled by default.
- Impact: enabling purchases without also scheduling reconciliation leaves paid-but-uncredited purchases unless the browser completes `/confirm`.
- Verification: code reading above; `ls infra/systemd`.
- Remediation: add a prod reconciliation timer to the enable-checklist and make `razorpay_ready` also require it (or run reconciliation in-process); fix the `razorpay_ready`/`razorpay_config_errors` inconsistency.
- Prerequisites: PY-03.
- Complexity: S
- Evidence: ```return (self.razorpay_enabled and self.razorpay_purchases_enabled and not self.razorpay_config_errors and bool(self.razorpay_webhook_secret))```
- **Remediation status:** NEEDS-DECISION — No automatic settlement unless webhook/reconcile timers are installed and Razorpay enabled: a deployment/product decision. Source side: webhook no longer overwrites final rows and reconciliation terminalizes stale rows. Recommend installing the reconcile timer before enabling purchases.

#### PY-05 — FX rate trusted unbounded from a free third-party endpoint; INR price derives directly from it
- Severity: P2 | Status: Potential | Platform: backend | Component: billing-svc fx / pricing_quote (latent)
- Location: `services/billing-svc/app/fx.py:34-36, 73-79, 96-100`; `app/pricing_quote.py:118-122`
- Explanation: The only check on the rate is `isinstance(rate,(int,float)) and rate > 0`. There is no sanity band, no comparison with the previous cached rate, and no second source. The rate is cached in DB and memory for 1h and multiplied into the amount sent to Razorpay (`create_order(amount_paise=...)`). `open.er-api.com` is a no-key free "open access" endpoint with no SLA. A malformed or manipulated rate (e.g. 0.89 for 89) under-prices credits ~100x and the webhook/confirm validation compares against the stored (wrong) amount, so it would pass.
- Root cause: money amount derived from an unvalidated external value.
- Impact: mispriced real-money charges for up to the 1h TTL, repeated for every purchase in that window. Also an unknown `displayCurrency` (client-supplied, max 8 chars) misses the cache and triggers a live fetch per request (outbound amplification, org_admin only).
- Verification: read fx.py; no bounds constant exists (`grep -n 'min\|max\|band' fx.py` empty).
- Remediation: reject rates outside a configured band around last-known/seeded INR rate, refuse >X% jump; whitelist `displayCurrency`; cache negative results.
- Prerequisites: none.
- Complexity: S
- Evidence: ```if not isinstance(rate, (int, float)) or rate <= 0: raise FxUnavailableError(...)```
- **Remediation status:** RESOLVED-SRC — FX rate validated: currency format, absolute bounds (FX_INR_MIN/MAX), max jump vs last good rate (FX_MAX_JUMP_PCT) and provider staleness (FX_MAX_PROVIDER_AGE_SECONDS); bad/unavailable rates fail closed with negative cache. Tests added (not run).

#### PY-06 — Ledger debit calls auth-svc over HTTP (consuming an exemption) inside the open DB transaction
- Severity: P2 | Status: Probable | Platform: backend | Component: billing-svc ledger / exemptions (dormant, see PY-02)
- Location: `services/billing-svc/app/ledger.py:326-351` (`debit_credits`), `app/exemptions.py:26-61`, `app/renewal.py:213, 294-307`
- Explanation: `debit_credits` takes `pg_advisory_xact_lock`, then calls `exemptions.check(..., consume=True)` (HTTP POST, 2s timeout) before `_apply_delta`. The caller (`run_renewal_for_membership`) already holds `FOR UPDATE` on the membership row. The exemption "usage counter is consumed atomically by auth-svc" at call time, but the ledger write commits later; if the local transaction rolls back (insufficient funds path, DB error, crash) the exemption slot stays consumed with no compensation. Failure policy is fail-open ("not exempt, charge") which is documented.
- Root cause: non-transactional side effect (counter consume) inside a DB transaction.
- Impact: exemption allowance can be burned without a corresponding free ledger entry; DB row/advisory locks and a pooled connection are held across a network call (pool is 5+5).
- Verification: reading; the idempotency retry returns the existing entry before the check (`ledger.py:333-338`), which limits but does not remove the window.
- Remediation: do the check/consume after commit with an idempotent consume keyed by the ledger idempotency key, or two-phase (reserve then confirm).
- Prerequisites: none.
- Complexity: M
- Evidence: ```exemption = await exemptions.check(workspace_id=org_id, ..., consume=True)``` inside `debit_credits` before `_apply_delta`.
- **Remediation status:** RESOLVED-SRC — ledger.debit_credits no longer calls auth-svc inside the DB transaction: exemption is peeked, applied, and consumed after commit (at-most-once). Tests rewritten for the new exemption= contract.

#### PY-07 — Recurring-task schedule maths evaluated in UTC; client picks weekday/day-of-month in local time; DST not handled
- Severity: P2 | Status: Probable | Platform: backend | Component: task-svc schedule_worker (live)
- Location: `services/task-svc/app/schedule_worker.py:79-115` (`next_occurrence`, `candidate.weekday()` at :113, `timedelta(days=interval)` at :92), `:118-141` (`first_occurrence`), `:290-` (`_materialize`); `schemas.py` `RecurrenceSpec` (no time-zone field; only `DeadlineRuleSpec.timeZone`); client `apps/mobile/src/lib/taskCompose.ts:24,93-95` (`weekdayIndex(d)` from `d.getDay()`, `monthlyDay = start.getDate()` in device-local time)
- Explanation: `start_at` is stored as timestamptz and re-read by asyncpg as a UTC-aware datetime; all later weekday/day-of-month tests use that UTC value. The client computes weekdays/month-day from the user's local calendar. For a user whose local date differs from the UTC date at the chosen start time (e.g. IST before 05:30, US evening) a WEEKLY/MONTHLY schedule fires on the wrong calendar day relative to what the user picked. DAILY/WEEKLY steps add fixed 24h multiples, so wall-clock time shifts by an hour across a DST change for any zone with DST. Unit tests (`tests/test_schedule_worker.py`) only use `tzinfo=UTC`, so neither case is covered.
- Root cause: recurrence rule has no zone; evaluation uses UTC.
- Impact: recurring tasks assigned on the wrong day / hour for non-UTC users; deadline rule (which does carry `timeZone`) can then disagree with the occurrence.
- Verification: code trace above; `grep -n tz tests/test_schedule_worker.py` shows UTC only. Not executed.
- Remediation: persist the IANA zone on the schedule and iterate occurrences in local wall time (zoneinfo), converting to UTC for storage; add DST and offset tests.
- Prerequisites: client change to send zone (field already exists for deadlines).
- Complexity: M
- Evidence: ```if week_delta >= 0 and week_delta % interval == 0 and candidate.weekday() in weekdays:```
- **Remediation status:** PARTIAL — Server side done: nullable task_schedules.recurrence_tz (migration 022), optional validated recurrence.timeZone, rules evaluated on that zone's wall clock (DST-safe); NULL = old UTC behaviour. The web/desktop client must start sending timeZone; until then nothing changes.

#### PY-08 — Schedule materialisation holds a `FOR UPDATE` row lock and a DB connection across HTTP calls to messaging-svc
- Severity: P2 | Status: Probable | Platform: backend | Component: task-svc schedule_worker (live)
- Location: `services/task-svc/app/schedule_worker.py:259-285` (claim), `:354` (`_resolve_targets` -> `_resolve_channel_members` httpx, 5s read/2s connect each), `:423` (`sync_assignees_to_project_channel` HTTP) all inside the same `async with session()` transaction
- Explanation: The claimed schedule row is locked `FOR UPDATE OF s SKIP LOCKED` and the transaction stays open while it calls messaging-svc once per channel (up to 20 channels per schedule, `MAX_CHANNELS_PER_TASK`) plus a project-channel sync. Per poll up to 50 schedules (`BATCH_SIZE`) are processed serially. A slow messaging-svc keeps connections (pool 5+5, shared with API traffic) and row locks for many seconds; failures park the schedule but only after the timeout.
- Root cause: external I/O inside a DB transaction.
- Impact: pool exhaustion / API latency in task-svc when messaging-svc degrades (static risk, no measurement).
- Verification: read lines above; `_claim_due_schedule` opens `session()` at :253 and calls `_materialize(db,row)` before any commit.
- Remediation: resolve recipients before taking the lock (claim -> commit lease -> resolve -> short insert transaction), mirroring integrations-svc's refresh worker.
- Prerequisites: none.
- Complexity: M
- Evidence: ```assignee_ids, channel_ids, channel_origin = await _resolve_targets(row)``` (inside the transaction that holds the schedule row lock)
- **Remediation status:** RESOLVED-SRC — Schedule materialisation now claims+leases the row (next_run_at pushed 300 s) and commits, calls messaging-svc with no session open, then re-locks, checks the lease and persists in a short transaction. Failure releases the lease and parks. Unit tests with fake sessions added (not run).

#### PY-09 — Email-worker (Python path, not live): transient SMTP outage is converted to a DLQ message and the offset committed; DLQ publish failure is swallowed
- Severity: P2 | Status: Probable | Platform: backend | Component: email-worker worker.py (Python path not live; prod runs Rust)
- Location: `services/email-worker/app/worker.py:610-641` (`_on_failure`, `dead = n >= (max_failures or poison_max_failures)`), `:643-672` (`_to_dlq` catches all exceptions), `config.py:33-36` (`poison_max_failures` default 3), `mailer.py:272-315` (retry loop)
- Explanation: Failures are counted per event id in process memory; after 3 consecutive failed deliveries (an SMTP relay outage of a few minutes suffices, since each redelivery waits only `_RETRY_BACKOFF=2s`) the invite/password-reset/verification event is routed to `email-worker-dlq` and the offset is committed. If the DLQ publish itself fails, `_to_dlq` only logs and `_on_failure` still returns True, so the event is dropped with no durable record. There is no DLQ replay tool in the service.
- Root cause: poison-message logic treats transient provider outages as poison; best-effort DLQ.
- Impact: lost password-reset / invite emails during an SMTP incident. Counter resets on restart (in-memory dict).
- Verification: reading; tests named `test_provider_unavailable_bounded`, `test_poison_dlq` assert bounded behaviour (not run).
- Remediation: classify transient errors separately (do not count toward poison, pause consumer with backoff), persist failure counts in `email_consumed.attempts`, treat DLQ publish failure as retry (do not commit).
- Prerequisites: confirm whether the Rust worker shares the behaviour.
- Complexity: M
- Evidence: ```except Exception as exc:  # noqa: BLE001 - DLQ best-effort self._log.error("dlq_publish_failed", ...)``` followed by `return True` in `_on_failure`.
- **Remediation status:** RESOLVED-SRC — Transient SMTP/delivery errors now retry (no DLQ+commit) up to TRANSIENT_MAX_FAILURES (default 500) before dead-lettering; DLQ publish failure no longer commits. Python email-worker only.

#### RS-01 — Running Rust images are built from a stale tree; HEAD source for the same services is materially different and unvalidated in prod
- Severity: P2 | Status: Confirmed | Platform: backend/infra | Component: all 6 deployed Rust services
- Location: `docker images` (created 2026-11-25 10:55–11:08 UTC, tag `3d28c0ce`); `git diff --stat 3d28c0ce HEAD -- rust-services/<svc>`
- Explanation: Deployed images carry tag `3d28c0ce` (commit of 2026-11-25 10:45). HEAD (`56f4525a`, clean tree) differs: `crates/` 23 files +1325/-555; telemetry-svc 9 files +629/-84; sticky-svc 6 files +135/-57; integrations-svc 6 files +120/-43; email-worker 2 files; sticky-relay 1 file; doc-converter 1 file; whole `rust-services` 162 files +14855/-5900 (includes new tools/ws-loadgen, ws-gateway changes). The 629-line telemetry change is the heatmap 48-slot/rec_by_slot work and shared-crate changes (bliss-kafka/redis/outbox-worker) that every deployed service links.
- Root cause: images were built once and the tree kept moving; the commit-sha tag therefore does not describe what the running binary contains if built from a dirty tree, and cannot be reproduced from the tag alone.
- Impact: the next `make prod-deploy` (default `RUST_SERVICES` = these six) rebuilds all six on the prod host from HEAD and ships ~15k lines of change that never ran in prod, with only local test evidence. A tag-to-source mismatch also defeats rollback reasoning.
- Verification: `docker images --format ... | grep rust` (CreatedAt 2026-11-25); `git log -1 3d28c0ce --format=%ad` = 2026-11-25 10:45; per-dir `git diff --stat 3d28c0ce HEAD`.
- Remediation: deploy Rust services only via a reviewed release candidate built off-host (see RS-03), tag by digest, record the exact tree; diff-review the telemetry/shared-crate changes before rollout.
- Prerequisites: none
- Complexity: M
- Evidence: ```task-board/telemetry-svc-rust:3d28c0ce 2026-11-25 11:02:48 | telemetry-svc: 9 files changed, 629 insertions(+), 84 deletions(-) | crates: 23 files changed, 1325 insertions(+), 555 deletions(-)```
- **Remediation status:** NO-ACTION — Accepted: running images are 3d28c0ce, source is newer. Nothing to change in source; a deploy must rebuild. Host also has unused 56f4525a-tagged images (built 2026-12-05 07:12-07:16 UTC) showing HEAD compiled for 5 services; not running.

#### RS-02 — No CI executes any Rust gate; ~278 DB/Kafka/Redis-backed tests are `#[ignore]`d by default
- Severity: P2 | Status: Confirmed | Platform: ci | Component: Jenkinsfile, rust-services/tools/dev
- Location: `Jenkinsfile` (0 matches for `rust|cargo`); `rust-services/tools/dev/{cargo.sh,audit.sh,itest-infra.sh}`; ignore reasons e.g. `rust-services/sticky-svc/tests/postgres.rs`
- Explanation: `grep -c -i 'rust\|cargo' Jenkinsfile` = 0; no `.github/workflows`, no `.gitlab-ci`. fmt/clippy (`unwrap_used` etc. are only `warn`, workspace Cargo.toml:97-99), `cargo deny`, `cargo audit` and the tests live only as local helper scripts. Ignored tests total 278 (deployed svcs: sticky-svc 3, telemetry-svc 24, integrations-svc 33, email-worker 5; source-only: auth 128, task 37, billing 10, notification 7, messaging 1, ws-gateway 2; crates: kafka 15, redis 9, others 4). Top reasons: `"needs PostgreSQL"` (131), `"requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"` (92), throwaway Redis/Kafka (≈19). So even a plain `cargo test` in CI would skip every DB/consumer/outbox/RLS test.
- Root cause: Rust was added outside the Jenkins release pipeline; infra-backed tests need a runner nobody schedules.
- Impact: the clippy `unwrap_used`/`expect_used`/`panic` lints are `warn` not `deny`, so nothing prevents a regression into crash-on-input code from merging; advisory/licence/yanked checks (deny.toml) never run automatically; security-critical paths (RLS tenancy, outbox, consumer commit) are untested unless a human runs them.
- Verification: `grep -c -i 'rust\|cargo' Jenkinsfile`; `grep -rhn '#\[ignore' --include=*.rs rust-services | sort | uniq -c`.
- Remediation: add a Jenkins (or other) stage on a non-prod builder: `cargo fmt --check`, `clippy -D warnings`, `cargo test`, `tests/run-postgres-tests.sh`/`run-redis-tests.sh` with `--include-ignored`, `cargo deny check`, `cargo audit`; promote `unwrap_used`/`expect_used`/`panic` to `deny` for non-test code (already satisfied today, so free).
- Prerequisites: a build host separate from prod
- Complexity: M
- Evidence: ```$ grep -c -i 'rust\|cargo' Jenkinsfile → 0   |  #[ignore = "needs PostgreSQL"] ×131```
- **Remediation status:** PARTIAL — rust-services.yml gained a service-suites matrix running the 13 per-service run-*.sh (DB/Redis/Kafka) so #[ignore] tests execute; real job, never run on a runner, not deploy-gating unless DEPLOY_REQUIRE_RUST_GATE=true. Differential runners not wired.

#### RS-03 — `make prod-deploy` compiles Rust (librdkafka + vendored OpenSSL, 6 images) on the production host and drains replicas
- Severity: P2 | Status: Confirmed | Platform: infra | Component: Makefile, rust-services/*/Dockerfile
- Location: `Makefile:459-460,481-482`; `rust-services/sticky-svc/Dockerfile` (`ARG CARGO_BUILD_JOBS=3`, `cargo build --release --locked`), `doc-converter/Dockerfile` (`CARGO_BUILD_JOBS=6`)
- Explanation: Rust images are built by `docker compose ... build` on the deploy host (`RUST_DEFAULT_SERVICES := doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`). Each build compiles the full dependency tree (rdkafka `cmake-build`+`ssl-vendored`, sqlx, lettre, reqwest). `RUST_DRAIN_SERVICES ?= auth-svc task-svc telemetry-svc integrations-svc sticky-svc notification-svc` makes the rollout STOP all running replicas of those services before starting the other implementation (documented as "a short per-service outage").
- Root cause: no registry/build host; the Rust path only exists when `REGISTRY`/`PRELOADED` are unset (`Makefile:482`).
- Impact: build load on the prod VM (project memory records the hypervisor powering the VM off twice after parallel Rust work); a build failure mid-rollout hits the per-service fallback path; telemetry/integrations/sticky each take a full outage during deploy. Static risk (not measured).
- Verification: read Makefile 422-482 and the Dockerfiles; `grep -n 'cargo build' rust-services/*/Dockerfile`.
- Remediation: build images off-host, push by digest, deploy with `PRELOADED`/registry flow; make the Rust services part of that flow (see RS-04).
- Prerequisites: build host / registry
- Complexity: L
- Evidence: ```DEPLOY_RUST_SERVICES := $(if $(or $(REGISTRY),$(PRELOADED)),,$(filter-out none,$(RUST_SERVICES)))```
- **Remediation status:** MITIGATED — Build-mode deploy now runs a resource guard (RAM, memory PSI, load, disk) before compiling on the production VM; override is explicit. Registry/build-host deploys remain the real fix (owner decision).

#### RS-04 — Registry/PRELOADED (Jenkins) release path excludes Rust services but the compose layering still names Rust images
- Severity: P2 | Status: Potential | Platform: infra/ci | Component: Makefile, docker-compose.rust.d/*
- Location: `Makefile:85-91` (`RUST_ACTIVE_NOW` read from `.deploy/rust-active`, layers `-f docker-compose.rust.d/<svc>.yml`), `Makefile:482`; `docker-compose.rust.d/sticky-svc.yml` (`image: ${REGISTRY_PREFIX}/sticky-svc-rust:${IMAGE_TAG}` + `build:`)
- Explanation: With `REGISTRY` or `PRELOADED` set, `DEPLOY_RUST_SERVICES` is empty, so a digest-based release builds/deploys no Rust image, yet the compose command line still layers the rust.d override for every service listed in `.deploy/rust-active` (present, 6 names). The override points at `<prefix>/<svc>-rust:<tag>` which the release manifest does not produce.
- Root cause: Rust-first fallback logic and the Jenkins immutable-release flow were built independently.
- Impact (unverified, not executed): a Jenkins/registry deploy either fails to resolve the `-rust` image for six services or silently re-activates a stale locally cached Rust image; neither is a controlled outcome. I did not run `make` (read-only).
- Verification: static reading only.
- Remediation: make the release manifest include Rust service digests, or have the registry path clear `RUST_ACTIVE_NOW` and pin legacy explicitly; add a CI check that the compose command for each mode resolves.
- Prerequisites: RS-03
- Complexity: M
- Evidence: ```RUST_ACTIVE_NOW := $(shell cat .deploy/rust-active 2>/dev/null) ... $(foreach s,$(RUST_ACTIVE_NOW), -f docker-compose.rust.d/$(s).yml)```
- **Remediation status:** MITIGATED — Registry/PRELOADED release is refused on a host running Rust services unless RELEASE_LEGACY_ACK=1 (Makefile, deploy-release.sh pass-through, Jenkins parameter). Release manifest still carries no Rust digests.

#### RS-05 — 66 GB Cargo debug build cache lives on the production disk
- Severity: P2 | Status: Confirmed | Platform: infra | Component: rust-services/target
- Location: `rust-services/target` (git-ignored via `rust-services/.gitignore:2 /target/`; not tracked)
- Explanation: `du -sh target` = 67G (`target/debug` 66G, `target/release` 244M), modified as recently as 2026-12-05 05:55. `/` is 290G with 201G used / 90G free (70%). The 2026-11-20 Kafka outage was caused by this disk filling (project memory).
- Root cause: compiling/testing the workspace directly on the prod VM with a persistent target dir.
- Impact: 33% of used space is regenerable build output; a further full build/test run can add tens of GB and recreate the disk-full condition that killed Kafka. Not a repo-state problem (untracked, ignored; `git status` clean).
- Verification: `du -sh rust-services/target/*`, `df -h /home`, `git check-ignore -v target`.
- Remediation: delete `target/debug` (read-only audit: not done), build on a separate host, or set `CARGO_TARGET_DIR` on a dedicated volume with a quota.
- Prerequisites: none
- Complexity: S
- Evidence: ```66G target/debug ; /dev/sda1 290G 201G 90G 70% /```
- **Remediation status:** PREPARED — scripts/ops/clean-cargo-target.sh reports sizes (dry-run default) and removes only rust-services/target/debug with --apply; refuses while cargo runs. Nothing deleted.

#### SEC-A-03 — Per-IP rate limits and lockout keys likely collapse to one bucket behind the shared nginx hop
- Severity: P2 | Status: Probable (not live-verified; Redis key scan was denied) | Platform: infra/backend | Component: `services/auth-svc/app/net.py`, `services/shared/client_ip/client_ip.py`, `rate_limit.py`
- Location: `services/shared/client_ip/client_ip.py:54-75` (symbol: `client_ip`), `services/auth-svc/app/config.py:264` (`trusted_proxy_hops: int = 1`), `services/auth-svc/app/rate_limit.py:222-226`
- Explanation: Client IP = XFF element `parts[-hops]` with hops=1, i.e. the rightmost entry, "the address our edge (Caddy) saw". Topology: shared nginx-proxy (192.168.30.2) -> Caddy -> auth-svc, with Caddy `trusted_proxies static 192.168.30.2`. If nginx appends the client to XFF and Caddy appends nginx, the rightmost is nginx and every user maps to `192.168.30.2`; if Caddy does not append for trusted proxies the rightmost is the true client. Which holds depends on nginx config outside this repo, so I could not confirm.
- Root cause: The hop count is a static number tied to an external proxy chain.
- Impact: If collapsed: all users share one `authrl:{method}:{path}:{ip}` bucket, so (a) one attacker exhausts login/reset/invite budgets for everyone (auth DoS), and (b) per-IP brute-force protection is meaningless (the per-identity lockout of 8 failures/15 min still applies). If the other way (XFF spoof when Caddy is bypassed) not exploitable because rightmost is used.
- Verification: Code read only. To confirm: `redis-cli --scan --pattern 'authrl:*'` and inspect whether the IP segment is 192.168.30.2 (denied in this session by the permission classifier; not retried).
- Remediation: Confirm the live chain; set `TRUSTED_PROXY_HOPS` accordingly, or use `X-Real-IP`/PROXY protocol from the trusted nginx. Add a startup log of the resolved client IP for a canary request.
- Prerequisites: Access to the shared nginx config / Redis.
- Complexity: S
- Evidence: ```# Index from the right: hops=1 -> parts[-1], the address our edge saw.
if len(parts) >= hops:
    candidate = parts[-hops]```
- **Remediation status:** PREPARED — Caddyfile.internal: trusted_proxies_strict + header_up X-Forwarded-For {http.vars.client_ip}, so the service sees the real client as last XFF entry; TRUSTED_PROXY_HOPS=1 stays right. Needs Caddy recreate and live verification (runbook s.3); placeholder unexercised.

#### SEC-A-04 — CAPTCHA on /auth/login is skippable by self-declaring `clientPlatform` = macos/ios
- Severity: P2 | Status: Confirmed | Platform: backend | Component: auth-svc captcha
- Location: `services/auth-svc/app/routes/captcha_service.py:230-262` (symbol: `is_exempt_platform`, `verify_captcha`), `services/auth-svc/app/config.py:219`, caller `routes/auth.py:264`
- Explanation: The body field `clientPlatform` is attacker-controlled and, if it equals `macos` or `ios`, the CAPTCHA check returns immediately. The code's own docstring admits "any caller can claim it".
- Root cause: Policy exemption keyed on an unverifiable client claim.
- Impact: Credential stuffing/brute force against `/auth/login` is not CAPTCHA-challenged; remaining defences are the per-IP limiter (see SEC-A-03) and per-identity lockout (8/15 min), so identity lockout becomes a targeted-DoS vector instead (attacker locks any known user out of the whole org set).
- Verification: `grep -n captcha_exempt services/auth-svc/app/config.py`; read lines above.
- Remediation: Replace the exemption with a verifiable attestation (App Attest / DeviceCheck token verified server-side) or remove it; keep the limiter strict for exempted platforms.
- Prerequisites: Native client support for attestation.
- Complexity: M
- Evidence: ```The declaration is unverifiable, so this is a product policy, not a control:
any caller can claim it.
...
return client_platform.strip().lower() in settings.captcha_exempt_platform_set```
- **Remediation status:** RESOLVED-SRC — captcha_exempt_platforms now defaults to empty (every platform gets the challenge); CAPTCHA_EXEMPT_PLATFORMS env override kept; tests updated. Native macOS/iOS clients must handle the challenge or the operator opts in via env.

#### SEC-A-05 — Org deletion needs only the org slug from an owner session: no password/MFA step-up, and it immediately locks out all members
- Severity: P2 | Status: Confirmed (design) | Platform: backend | Component: auth-svc org_lifecycle
- Location: `services/auth-svc/app/routes/org_lifecycle.py:112-223` (symbol: `request_delete`, `_request_delete`), `services/auth-svc/app/schemas_core.py:258-266` (`DeleteOrgRequest`)
- Explanation: The only confirmation is the typed slug (not a secret). The owner role is re-read from the DB (`require_live_owner`), and a 7-day grace plus owner notice and cancel exist, but there is no re-authentication. `_request_delete` revokes other members' sessions (lines ~196-210).
- Root cause: Step-up not implemented for destructive owner actions.
- Impact: A stolen owner access token (300 s) or hijacked session can immediately lock out a whole tenant and start a purge timer; the cancel path is the only recovery and relies on the owner seeing the notice.
- Verification: Read `org_lifecycle.py:112-223` and `DeleteOrgRequest`.
- Remediation: Require fresh password/MFA (re-auth within N minutes) for `/org/delete`, ownership transfer and super-admin-level actions; defer member session revocation until grace ends or until a second confirmation.
- Prerequisites: Client UX for step-up.
- Complexity: M
- Evidence: ```class DeleteOrgRequest(BaseModel):
    """Typed confirmation for org deletion — must equal the org's slug.
...
    slug: str```
- **Remediation status:** NEEDS-DECISION — Implemented behind ORG_DELETE_REQUIRE_REAUTH (default OFF): optional stepUp {password|mfa} on DELETE org, verified server-side, with tests. Client does not send stepUp yet, so enabling needs a client change. Recommend ON once the client ships it.

#### SEC-B-02 — Production Postgres is published on every host interface; its only gate is an external, unverifiable host firewall rule
- Severity: P2 | Status: Potential | Platform: infra | Component: docker-compose.prod.yml postgres
- Location: `docker-compose.prod.yml:610-611`; `infra/host/db-allowlist.sh:16-19`; live: `docker ps` shows `task-board-prod-postgres-1 0.0.0.0:5432->5432/tcp`
- Explanation: Postgres is the only datastore bound to `0.0.0.0`. The compose comment states ufw does not protect published ports and that the only control is a DOCKER-USER allowlist installed by a root script that must be run out-of-band. The image uses stock `pg_hba` (no custom hba in infra/postgres), so any reachable client may attempt scram auth, including as the superuser whose password is also in every app container (see SEC-B-03). The allowlist (`-i <ext-if> ... -j DROP`) is scoped to the public NIC; this host's only NIC is eth0 192.168.30.200/24 on a LAN, and the hard-coded allow IP (183.82.156.92, same as DEPLOY_PUBLIC_IPS) is a public address, so whether the rule is installed, and what it does, cannot be inferred from the repo.
- Root cause: Convenience publish for admin tools instead of an SSH tunnel or 127.0.0.1 bind.
- Impact: If the DOCKER-USER rule is missing or mis-scoped, any LAN host (and anything NAT-forwarded to 5432) can brute-force/attack the production DB with superuser rights; one successful credential compromise exposes all tenants' data (RLS is bypassed by superuser).
- Verification: grep of compose + `docker inspect task-board-prod-postgres-1 --format '{{.HostConfig.PortBindings}}'` -> `map[5432/tcp:[{0.0.0.0 5432}]]`. `iptables -S DOCKER-USER` and `/etc/ufw/after.rules` need root and could not be read, so the live gate is Not verified.
- Remediation: Bind to `127.0.0.1:5432` (or drop `ports:`) and use `ssh -L` for admin access; if a host publish is required, verify with `iptables -S DOCKER-USER` as root and add a monitoring check.
- Prerequisites: root to verify live state.
- Complexity: S
- Evidence: ```ports:
      - "0.0.0.0:5432:5432"```
- **Remediation status:** RESOLVED-SRC — postgres 5432 published as ${POSTGRES_BIND_ADDR:-127.0.0.1}:5432; old behaviour via POSTGRES_BIND_ADDR=0.0.0.0 (then the host allowlist is mandatory). Applies when postgres is recreated. Host firewall is W2's.

#### SEC-B-03 — Every application container receives every secret (shared env_file), including the Postgres superuser, all DB passwords, the data-encryption master passphrase and other services' internal tokens
- Severity: P2 | Status: Confirmed | Platform: infra | Component: docker-compose.prod.yml x-svc-defaults
- Location: `docker-compose.prod.yml:153-156` (env_file in `x-svc-defaults`); `:198-199` (web-builder); comment `:114-122` documents the trade-off
- Explanation: All services inherit `env_file: .env.prod`. Live `docker inspect` (names only) shows that graph-gw (Node), ws-gateway, sticky-relay, integrations-svc, task-svc etc. each contain POSTGRES_PASSWORD, AUTH_DB_PASSWORD, DATA_MASTER_PASSPHRASE, DATA_BLIND_INDEX_KEY, MEDIA_URL_SECRET, LIVEKIT_API_SECRET, TURN_SECRET, REDIS_PASSWORD, SMTP_PASSWORD, GRAFANA_ADMIN_PASSWORD. The compose file itself notes an earlier per-service split was reversed in favour of one merged file.
- Root cause: Convenience/operational simplicity chosen over least privilege; no docker secrets, no per-service env files.
- Impact: Any single-service compromise (RCE, SSRF reading /proc/self/environ, debug endpoint, malicious dependency in the 1700-package Node tree of graph-gw) yields superuser DB credentials (bypasses the per-service least-privilege roles and RLS the platform is built on), the KEK passphrase that decrypts every org's DEK (SEC-B-06), the media-URL signing secret (universal attachment read) and all inter-service tokens. This voids the blast-radius containment that per-service roles and `cap_drop`/`read_only` are meant to give. Severity capped at P2 because a foothold is required.
- Verification: `docker inspect task-board-prod-graph-gw-1 --format '{{range .Config.Env}}{{println .}}{{end}}' | sed 's/=.*//' | grep -E '^(POSTGRES_PASSWORD|DATA_MASTER_PASSPHRASE|...)$'` printed all of them; same for ws-gateway-1, sticky-relay-1, integrations-svc-1, task-svc-1. nginx/coturn do not receive them.
- Remediation: Split env files per service (each gets only its own DB URL/password, its callee tokens, JWT public material); remove POSTGRES_PASSWORD from app services (init container only); use compose `secrets:` file mounts for KEK/signing keys.
- Prerequisites: container recreate window.
- Complexity: M
- Evidence: ```env_file:
    - path: .env.prod
      required: false   (x-svc-defaults, docker-compose.prod.yml:153-156)```
- **Remediation status:** RESOLVED-SRC — Same change as SEC-A-01: no container gets the superuser, other services' DB passwords, KEK material or foreign internal tokens; KEK vars only reach the five encrypting services. Static isolation tests added (unrun).

#### SEC-B-04 — Client IP behind the second (shared nginx) proxy resolves to the proxy's address: per-IP rate limits and audit IPs collapse into one bucket for app.blissworknetwork.com
- Severity: P2 | Status: Probable | Platform: infra/backend | Component: infra/caddy/Caddyfile.internal, TRUSTED_PROXY_HOPS consumers (auth-svc, task-svc, integrations-svc, telemetry-svc, messaging-svc, ws-gateway)
- Location: `infra/caddy/Caddyfile.internal:85` (`trusted_proxies static 192.168.30.2`), `:121` (`http://:8088`); `services/messaging-svc/internal/middleware/ratelimit_clientip.go:60,94`; `services/auth-svc/app/config.py:264` (`trusted_proxy_hops: int = 1`); `.env.prod.example:728`
- Explanation: App traffic for app.blissworknetwork.com now arrives client -> shared nginx-proxy (192.168.30.2) -> Caddy :8088 -> service. Caddy trusts 192.168.30.2 and APPENDS the observed peer to X-Forwarded-For, so the header becomes `<client>, 192.168.30.2`. Every service takes the entry `len(parts)-TRUSTED_PROXY_HOPS` with hops default 1 = the RIGHTMOST entry = 192.168.30.2. TRUSTED_PROXY_HOPS is not set in .env.prod nor in the running auth-svc/messaging-svc/integrations-svc containers (checked), so the default 1 applies. The repo's own .env.prod.example describes exactly this failure ("every per-IP bucket was ONE GLOBAL BUCKET") and says to raise hops only when a proxy is added in front of Caddy, which was done on the app domain but the value was not changed. The legacy communication.rnrtechs.com domain (direct to Caddy) correctly needs 1, so a single global value cannot satisfy both entry points.
- Root cause: Edge topology changed (shared proxy added) without a matching hop-count/per-site policy.
- Impact: Unauthenticated per-IP limits (login, captcha, refresh, ws-ticket, livekit webhook budget) become one shared bucket across all users of the web app: one attacker exhausting the bucket locks every user out of login (platform-wide DoS with a trivial request loop), while audit logs and lockout attribution record 192.168.30.2 instead of the real client. Rate-limit-based brute-force protection per source is effectively absent. Not measured live; derived from Caddy's documented XFF-append behaviour plus code.
- Verification: Read Caddyfile.internal + clientIP implementations; `docker inspect` confirms TRUSTED_PROXY_HOPS unset. Live confirmation would be to log the derived client IP for two different external clients (not done; no log carries it).
- Remediation: Make Caddy overwrite XFF with the client address taken from the nginx-proxy's header (e.g. `header_up X-Forwarded-For {http.request.header.X-Forwarded-For}` after `client_ip_headers X-Forwarded-For` + `trusted_proxies` so `{client_ip}` is the real client), or set hops=2 for the :8088 path via a per-site env; add a startup self-check/alert (an `eventpipeline.yml` rule already mentions this risk).
- Prerequisites: coordinate with whoever owns the shared nginx-proxy (outside repo).
- Complexity: S
- Evidence: ```if len(parts) >= trustedProxyHops { if ip := parts[len(parts)-trustedProxyHops]; ip != "" { return ip }``` and ```trusted_proxies static 192.168.30.2```
- **Remediation status:** PREPARED — Same Caddy change as SEC-A-03 (client IP collapsed behind the shared nginx hop). Needs Caddy recreate; verify via access-log client_ip and authrl:* Redis keys (steps in .env.prod.example and runbook s.3).

#### SEC-B-05 — Kafka is PLAINTEXT with no authentication/ACLs, Redis has no TLS, and all datastores share one flat bridge with the 15 app services
- Severity: P2 | Status: Confirmed | Platform: infra | Component: kafka, redis, taskboard network
- Location: `docker-compose.prod.yml:772-776` (KAFKA_LISTENERS PLAINTEXT, SECURITY_PROTOCOL_MAP), `:647-650` (redis requirepass only; TLS flags commented), `:1659-1660` (single `taskboard` bridge)
- Explanation: Any container on `taskboard` can produce/consume any topic with no credentials (outbox, billing, org-lifecycle, notification topics), and can reach Redis (password present in every container env, SEC-B-03) and Postgres. Compose comments acknowledge this and state it must not be exposed off-host (it is not published: only 9092/tcp in-network).
- Root cause: Single-broker dev-style Kafka retained in prod; in-tree clients historically lacked SASL/TLS wiring (the Rust bliss-kafka crate now has a security module).
- Impact: A compromised or buggy service can forge events (e.g. org purge, membership, entitlement, notification triggers) consumed by other services, and read all chat/event traffic. Combined with SEC-B-03 it removes lateral-movement barriers.
- Verification: Read compose; `docker ps` shows only `9092/tcp` unpublished. No ACL/SASL config in infra/kafka.
- Remediation: Segment networks (data tier vs app tier, per-service networks for Postgres/Redis), enable SASL_SCRAM + ACLs when clients support it, enable Redis TLS or at least ACL users per service.
- Prerequisites: client wiring (Python aiokafka, Go kafka-go) for SASL.
- Complexity: L
- Evidence: ```KAFKA_LISTENER_SECURITY_PROTOCOL_MAP: CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT```
- **Remediation status:** PARTIAL — Kafka auth/ACL prepared (SEC-A-02; SASL_PLAINTEXT does not encrypt, KRaft controller port still plaintext). Redis TLS and the flat bridge network unchanged: need certificates / network redesign and a restart window.

#### SEC-B-07 — web-builder runs `npm ci/build` on the production host with the entire repository (incl. .env.prod, keys/, TLS private keys) mounted read-write and all secrets in its environment
- Severity: P2 | Status: Confirmed | Platform: infra/ci | Component: docker-compose.prod.yml web-builder
- Location: `docker-compose.prod.yml:190-215` (env_file `.env.prod` at :198-199, volume `./:/workspace` at :209, command `npm ci --ignore-scripts && npx --no-install patch-package && npm run build`)
- Explanation: The builder container executes third-party code (vite, tailwind, swc plugins, patch-package) from a 1700-package lockfile while having every secret in env and the whole working tree, including `.env`, `.env.prod`, `keys/` (JWT private key is 0600 uid 10001 so protected), `infra/postgres/certs/*.key` and the Docker build contexts, bind-mounted read-write. `--ignore-scripts` removes install-script execution but not build-time plugin code; the lockfile is the only guard (and see SEC-B-17).
- Impact: A compromised or malicious npm dependency (or a hijacked build plugin) can exfiltrate every production secret and plant files in the repo/infra configs that the next `compose up` mounts (Caddyfile, nginx conf, init SQL). It is the weakest supply-chain link into production secrets.
- Verification: Read compose lines; the container is `restart: "no"` and not currently running, so impact is per-deploy.
- Remediation: Build the web bundle in CI/Jenkins (apps/web/Dockerfile already exists and does not need secrets) and ship the image; if kept, mount only `apps/`, `packages/`, lockfile read-only, pass only `VITE_*` variables, no env_file.
- Prerequisites: none.
- Complexity: S
- Evidence: ```env_file:
      - path: .env.prod
    volumes:
      - ./:/workspace```
- **Remediation status:** RESOLVED-SRC — web-builder: no env_file, no repo mount; read-only /src copied to a throwaway /workspace by an entrypoint on every run; dist kept in new volume web_build_dist so Makefile build/publish still work; only VITE_* passed. UNTESTED (no Docker run).

#### SEC-B-08 — Five Go service images run on alpine:3.20, which reached end of life in April 2026
- Severity: P2 | Status: Confirmed (version) / Probable (EOL date from release schedule) | Platform: infra | Component: Dockerfiles of ws-gateway, messaging-svc, notification-svc, sticky-relay, region-bridge
- Location: `services/ws-gateway/Dockerfile:51`, `services/messaging-svc/Dockerfile:51`, `services/notification-svc/Dockerfile:45`, `services/sticky-relay/Dockerfile:33`, `services/region-bridge/Dockerfile:34`
- Explanation: Runtime stage is `alpine:3.20@sha256:d9e853...` (digest-pinned; no automatic updates). Alpine 3.20 was supported through 2026-04-01; today is 2026-12-05, so musl/openssl/busybox/ca-certificates in the running ws-gateway, messaging-svc and notification-svc (the internet-facing realtime/chat tier) no longer receive security fixes. Digest pins everywhere (python:3.13-slim, node:22-alpine, nginx 1.27, postgres, redis) also mean no automatic patching: there is no scheduled rebuild/bump process in the repo (Jenkinsfile only scans at build time).
- Impact: Known-CVE exposure in base OS packages accumulates; static binaries limit but do not remove it (ca-certificates, busybox wget used by healthchecks).
- Verification: grep of FROM lines; compare with Alpine release schedule (not verified online).
- Remediation: Move to alpine:3.22+/distroless static, add a Renovate/Dependabot-style digest bump job and a periodic rebuild.
- Prerequisites: rebuild (not on prod host).
- Complexity: S
- Evidence: ```FROM alpine:3.20@sha256:d9e853e87e55526f6b2917df91a2115c36dd7c696a35be12163d44e6e2a4b6bc```
- **Remediation status:** MITIGATED — Five Go Dockerfiles: EOL alpine:3.20@sha -> alpine:3.22 (tag only; no digest verifiable offline). Needs rebuild; add the digest on the build host (command in the Dockerfile comment). Not built.

#### TEN-02 — Call recordings, chat, notes and call detail readable by any member of the hosting org (not just participants) given the call UUID
- Severity: P2 | Status: Confirmed (design, documented in code) | Platform: backend | Component: messaging-svc calls/recordings
- Location: `services/messaging-svc/migrations/0015_calls.sql:~134-155` (policy `call_access`), `0024_call_recordings.sql:~70-90` (`call_recording_access`), `services/messaging-svc/internal/api/recordings.go:52-77` (`getCallRecording`), `internal/store/call_recordings.go:268-289` (`RecordingForCall`), `internal/store/call_transcript.go:158-170` (`callHostOrgForRead`), `internal/store/calls.go:1452-1465` (`GetCall`)
- Explanation: The read path for a call, its recording (signed playback link), its chat and notes relies solely on the RLS disjunct `org_id = app.org_id` (plus participant disjunct for cross-org guests). No handler checks the caller is on the roster. Comments state this is deliberate ("any org member may read back their own org's meeting content"). Joining the media room is correctly gated by seat/channel membership (`AuthorizeCallAccess`, calls.go:1888+); only the read-back path is org-wide. This also covers 1:1 DIRECT calls and meetings the caller was never invited to.
- Root cause: org-wide read policy for call content; no per-participant object check.
- Impact: Any same-org member who obtains a call UUID can obtain a playback URL for a recording of a call they were not in, and read its chat/notes. Call IDs are UUIDv7, not enumerable via the list endpoints I read (`ListMyCalls`, `ListChannelCalls` are participant/channel-member gated), so exploitation needs the id (shared links, logs, screenshots, a colleague). Not cross-tenant.
- Verification: Read `getCallRecording` -> `RecordingForCall` (withCaller + SELECT with no participant predicate) and the policy text. Not run.
- Remediation: For DIRECT/ad-hoc and channel calls require roster/channel membership (or org_admin) in `RecordingForCall`, `RecordingForPlayback`, `callHostOrgForRead` and `GetCall`; keep org-wide only for meetings if that is the product decision, and document it.
- Prerequisites: authenticated member of the hosting org; call UUID; a recording existing.
- Complexity: M
- Evidence:
```
-- 0024_call_recordings.sql
USING ( org_id = NULLIF(current_setting('app.org_id', true), '')::uuid OR EXISTS (SELECT 1 FROM call_participants cp ...
```
- **Remediation status:** NEEDS-DECISION — Roster-only recording/chat/notes read-back is a product decision. Added OPT-IN CALL_CONTENT_PARTICIPANTS_ONLY (default off = unchanged) on RecordingForCall/ForPlayback/callHostOrgForRead. Options: keep org-wide / roster-only / roster+channel members+org_admin.

#### TEST-02 — CI job "ws-gateway presence vs real Redis" runs zero tests and always passes
- Severity: P2 | Status: Confirmed | Platform: ci/backend | Component: ws-gateway, ci.yml
- Location: `../.github/workflows/ci.yml:394-416` (job `test-go-integration`); test helper `services/ws-gateway/internal/store/presence_ttl_test.go:22-37`
- Explanation: The job sets `REDIS_TEST_URL` and runs `go test -race -count=1 ./internal/store/ -run Integration -v`. (a) No Go code reads `REDIS_TEST_URL` (grep over services/ finds only the ci.yml comment); the tests read `WS_GATEWAY_TEST_REDIS_URL` and default to `redis://127.0.0.1:16379/0`, not the job's `6379`. (b) No test in `./internal/store/` has "Integration" in its name (test names are `TestTouchPresence_*`, `TestRemoveOrgPresenceIfLast_*`, `TestReplay_*`). `-run Integration` therefore matches nothing and Go prints "no tests to run" with exit 0. The job comment claims it protects presence TTL / ZADD semantics.
- Root cause: env var and test-name drift between the workflow and the tests.
- Impact: The presence-vs-Redis regression suite (the bug that left users showing online for days) is not executed anywhere in CI; the green job is false assurance. Also in the plain `test-go` run the same tests `t.Skipf` because nothing listens on 16379.
- Verification: `grep -rn "REDIS_TEST_URL" --include=*.go services` (no hits); `grep -rn "Integration" services/ws-gateway/internal/store` (no hits); `sed -n 22,37p services/ws-gateway/internal/store/presence_ttl_test.go`.
- Remediation: set `WS_GATEWAY_TEST_REDIS_URL` and run `-run 'TestTouchPresence|TestRefreshesTTL|TestRemoveOrgPresenceIfLast|TestReplay'`, or drop `-run`; assert at least one test PASSed (not SKIP) via `go test -json`.
- Prerequisites: none
- Complexity: S
- Evidence: ```env: REDIS_TEST_URL: redis://127.0.0.1:6379/0  /  run: go test -race -count=1 ./internal/store/ -run Integration -v``` vs ```url := os.Getenv("WS_GATEWAY_TEST_REDIS_URL")```
- **Remediation status:** RESOLVED-SRC — ws-gateway Redis job now sets WS_GATEWAY_TEST_REDIS_URL, runs the store/wsticket/server packages (no bogus -run filter) and fails on Redis skips or too few passes. Never run.

#### TEST-03 — CI python unit leg for integrations-svc cannot run `--cov`: pytest-cov is not in its requirements
- Severity: P2 | Status: Confirmed (missing dependency verified; resulting pytest usage error is deterministic) | Platform: ci | Component: services/integrations-svc
- Location: `../.github/workflows/ci.yml:301` (`pytest -m "not integration" --cov=app --cov-report=term-missing`); `services/integrations-svc/requirements-dev.txt` (pytest, pytest-asyncio, testcontainers only); every other service lists `pytest-cov==6.0.0`
- Explanation: The matrix installs `-r requirements.txt -r requirements-dev.txt`. Neither contains pytest-cov (checked file contents; the local sandbox site `~/.cache/bliss-svc-site/integrations-svc-cp313` built from those two files has `pytest` but no `pytest_cov`). pytest then exits 4 ("unrecognized arguments: --cov=app"). The test-python matrix has `fail-fast: false`, so only this leg is red, but the "CI" workflow conclusion is then not success.
- Root cause: dev-requirements drift when `--cov` was added to the shared matrix command.
- Impact: Either CI is permanently red on this leg (and `deploy-prod.yml`'s `workflow_run.conclusion == 'success'` gate never fires automatically, pushing operators to workflow_dispatch/manual deploy, which bypasses CI), or the leg is being ignored. Both defeat the gate.
- Verification: `grep -n cov services/integrations-svc/requirements*.txt` (no hits) vs the same grep on auth-svc; `ls ~/.cache/bliss-svc-site/integrations-svc-cp313 | grep pytest_cov` (absent). GitHub run history not inspected (no network/API access used).
- Remediation: add `pytest-cov==6.0.0` to integrations-svc/requirements-dev.txt.
- Prerequisites: none
- Complexity: S
- Evidence: ```pytest==8.3.4  pytest-asyncio==0.25.2  testcontainers[postgres]==4.9.0   # no pytest-cov```
- **Remediation status:** RESOLVED-SRC — Added pytest-cov==6.0.0 to integrations-svc/requirements-dev.txt (same pin as the sibling services) so CI's --cov leg can run.

#### TEST-04 — Deploy gate is only the "CI" workflow; Rust, security, infra-policy and CodeQL workflows do not gate deploy, and `rust-services.yml` self-declares "never executed"
- Severity: P2 | Status: Confirmed | Platform: ci | Component: .github/workflows
- Location: `../.github/workflows/deploy-prod.yml:38-63` (`workflow_run: workflows: ["CI"]`, `conclusion == 'success'`); `../.github/workflows/rust-services.yml:9-10`
- Explanation: deploy-prod waits on the `CI` workflow only. `rust-services.yml` (fmt/clippy/cargo test/deny/audit + shared-crate DB/Kafka/Redis + parity jobs), `security-extra.yml` (gitleaks, semgrep, SBOM), `infra-policy.yml`, `codeql.yml` run as independent workflows: their failure does not block deploy. Six Rust images run in prod (sticky-svc, sticky-relay, telemetry-svc, integrations-svc, email-worker, doc-converter) and `rust-services.yml` states "written alongside the code and NOT yet executed on GitHub runners". `workflow_dispatch` on deploy-prod also bypasses CI entirely. `make prod-deploy` itself runs no tests (only health + smoke). Also path-filtered: Rust workflow only runs on Rust/shared paths.
- Root cause: separate workflows, `workflow_run` bound to one name.
- Impact: Rust production images can be built/deployed without any automated Rust test passing; secret-scan failures do not stop a deploy.
- Verification: `sed -n 38,65p ../.github/workflows/deploy-prod.yml`; `grep -n workflow_run ../.github/workflows/*.yml`.
- Remediation: use branch protection required checks for all workflows, or list them in `workflow_run.workflows` and require all success; make deploy-prod verify the head SHA's check-runs.
- Prerequisites: GitHub repo settings access
- Complexity: M
- Evidence: ```workflow_run:\n    workflows: ["CI"]``` / ```# STATUS: written alongside the code and NOT yet executed on GitHub runners.```
- **Remediation status:** MITIGATED — deploy-prod verify checks CI, Security, Infra policy (success-if-present) and Rust/CodeQL when they ran or when the repo variables make them mandatory, for the exact SHA; dispatch no longer bypasses CI. Untested in Actions.

#### TEST-05 — Rust per-service DB/Redis/Kafka tests (~250 `#[ignore]`) and all 15 per-service `run-*.sh` runners are not in any pipeline
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: rust-services
- Location: `rust-services/**/tests/run-postgres-tests.sh` etc. (24 `run-*.sh` files); `../.github/workflows/rust-services.yml:96-100` (`cargo test --workspace --locked`), `:150-182` (only 6 shared-crate runners + doc-converter + sticky-relay)
- Explanation: `cargo test --workspace` skips `#[ignore]`. Ignored counts: auth-svc 128, task-svc 37, integrations-svc 33, telemetry-svc 24, billing-svc 10, notification-svc 7, email-worker 5, sticky-svc 3, ws-gateway 2, messaging-svc 1 (+ crates: bliss-kafka 15, bliss-redis 9, authz 2, auth 1, crypto 1). The workflow executes only: bliss-db, bliss-crypto interop, bliss-kafka, bliss-redis, bliss-authz, bliss-auth runners, doc-converter and sticky-relay parity. Not run: `{auth,billing,email-worker,integrations,notification,sticky,task,telemetry}-svc/tests/run-postgres-tests.sh`, `sticky-svc/tests/run-{redis,kafka}-tests.sh`, `telemetry-svc/tests/run-redis-tests.sh`, `ws-gateway/tests/run-redis-tests.sh`, `messaging-svc/tests/run-pg-tests.sh`, and the `differential/run-differential.sh` (integrations-svc, sticky-svc) parity runners. Four of these services (sticky-svc, telemetry-svc, integrations-svc, email-worker) are deployed Rust images.
- Impact: RLS, outbox, migration and consumer behaviour of the deployed Rust services is verified only by manual local runs.
- Verification: `grep -rhE '#\[ignore' rust-services --include=*.rs | wc -l`; `grep -on "run-[a-z-]*\.sh" ../.github/workflows/rust-services.yml`.
- Remediation: add matrix job running each `run-*.sh` (they are already self-contained throwaway-container scripts).
- Prerequisites: CI runner with Docker
- Complexity: M
- Evidence: ```#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]``` (92 occurrences)
- **Remediation status:** PARTIAL — service-suites matrix runs the 13 self-contained per-service run-*.sh scripts; never run on a runner. integrations-svc and sticky-svc differential runners are not wired (need legacy images).

#### TEST-06 — GitHub CI skips whole components that Jenkins runs (and vice versa); several suites run in no pipeline
- Severity: P2 | Status: Confirmed | Platform: ci | Component: ci.yml / Jenkinsfile
- Location: `../.github/workflows/ci.yml:281` (python matrix), `:313` (shared matrix), `:345` (integration matrix), `:370` (Go matrix); `Jenkinsfile:492-510`
- Explanation: Not executed by GitHub CI:
  - `services/sticky-svc` pytest (13 files/84 tests unit + 8 files/47 integration) — in Jenkins unit only, never integration (pip-audit matrix includes it, test matrix does not).
  - `services/telemetry-svc` integration (21 files/165 tests; 19 modules `pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)`); no pipeline sets TELEMETRY_DATABASE_URL.
  - Go: `services/sticky-relay` (2 files/5 tests), `services/region-bridge` (2/12), `shared/jwtauth` (6 files/13 tests: JWT/JWKS verification used by messaging+notification), `shared/authzver` (18), `shared/workermetrics`. Matrix lists `shared/kafkaauth` and `shared/internalauth`, which have 0 test files (`go test` = "no test files", passes).
  - Python shared packages: matrix runs 4 of 14 (kafka_security, crypto, tracing, internal_auth). Not run: authz_version (19 tests), client_ip (9), db_pool_metrics, kafka_lazy_producer (15), kafka_stuck_metrics, logging_setup, org_purge_tables, outbox_dlq (38), prune_events, resilience (25). `jwks_auth` has no tests.
  - Jenkins: omits billing-svc pytest, `-race`, shared Go modules, Rust, mobile; requires pre-provisioned `.venv` in every services dir on the build VM (Jenkinsfile:41,509).
- Impact: shared auth/outbox/resilience code used by every service has no automated gate on GitHub.
- Verification: `find services/shared -name 'test_*.py' | sed 's|/tests.*||' | sort -u` vs matrix; `ls services/shared/{kafkaauth,internalauth}`.
- Remediation: generate matrices from `find services -name pytest.ini` / `go.mod`; add `shared/*` Python+Go modules; add sticky-svc/telemetry-svc to integration matrix with DSN.
- Prerequisites: none
- Complexity: S-M
- Evidence: ```service: [auth-svc, task-svc, telemetry-svc, email-worker, integrations-svc, billing-svc]``` (no sticky-svc); ```pkg: [kafka_security, crypto, tracing, internal_auth]```
- **Remediation status:** RESOLVED-SRC — Added sticky-svc unit+integration, 9 more shared Python packages, 5 Go modules, telemetry-svc integration vs Postgres; matrices extended. Unrun: dependencies or fixtures may need tuning.

#### TEST-07 — Outbox lease/fencing "failure injection" tests against real Postgres never run in any pipeline
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: services/shared/outbox_dlq
- Location: `services/shared/outbox_dlq/tests/test_outbox_lease_pg.py:1-25`, `test_worker_metrics_pg.py`; `services/task-svc/scripts/outbox-chaos.py`, `chaos_*.py`
- Explanation: Both PG tests are `pytest.mark.skipif(not OUTBOX_PG_DSN)`; outbox_dlq is not in the `test-python-shared` matrix; Jenkins doesn't run shared. Only `tools/dev/python-svc-sandbox.sh` injects `OUTBOX_PG_DSN`, and only when someone runs it. They also test a hand-written DDL copy of the outbox table (file builds its own `CREATE TABLE outbox`), not the services' migrated schema, so schema drift is not caught. Service-level outbox tests (`task-svc/tests/integration/test_outbox_single_drainer.py`, `test_outbox_poison_row.py`, `billing-svc/.../test_outbox_poller.py`) do run in CI for task-svc/billing-svc/auth-svc/integrations-svc via `-m integration`; sticky-svc's identical suite does not (TEST-06). The `chaos_*.py` / `outbox-chaos.py` scripts are manual tools, not tests.
- Impact: lease expiry, fencing of late completions and at-least-once semantics are unguarded in automation.
- Verification: `grep -rn OUTBOX_PG_DSN ../.github Jenkinsfile Makefile` (none).
- Remediation: add `outbox_dlq` to shared matrix with a PG service container and `OUTBOX_PG_DSN`.
- Prerequisites: none
- Complexity: S
- Evidence: ```pytestmark = pytest.mark.skipif(not DSN, reason="OUTBOX_PG_DSN not set")```
- **Remediation status:** RESOLVED-SRC — New test-outbox-pg job runs shared/outbox_dlq tests with OUTBOX_PG_DSN against Postgres 17 and fails if they skip. Never run; tests still use their own DDL copy.

#### TEST-08 — No coverage thresholds anywhere; coverage is reported for Python only
- Severity: P2 | Status: Confirmed | Platform: ci | Component: all
- Location: `../.github/workflows/ci.yml:301`; absence elsewhere
- Explanation: `pytest --cov=app --cov-report=term-missing` prints coverage; no `--cov-fail-under`, no `.coveragerc`/`[tool.coverage]`, no `fail_under` anywhere (grep across ini/toml/cfg/yml/sh/Makefile/Jenkinsfile). No `go test -cover/-coverprofile`, no vitest `coverage` block (packages/app/vitest.config.ts has none), no jest `coverageThreshold`, no cargo-llvm-cov/tarpaulin. Coverage numbers are therefore never recorded or enforced, and a service's coverage can drop to any value.
- Impact: no quantitative regression signal; combined with silent skips (TEST-01/02/06) there is no way to see what is untested.
- Verification: `grep -rniE "fail_under|fail-under|coverprofile|coverageThreshold|llvm-cov|tarpaulin" . ../.github --include=*.{ini,toml,cfg,yml,json,sh,ts,mjs} Makefile Jenkinsfile` (only unrelated "thresholds" hits).
- Remediation: add `--cov-fail-under` at current baseline, `go test -coverprofile` with `go tool cover` floor, vitest `coverage.thresholds`; upload reports.
- Prerequisites: baseline measurement on a dev host
- Complexity: M
- Evidence: ```pytest -m "not integration" --cov=app --cov-report=term-missing```
- **Remediation status:** NEEDS-DECISION — Python and Go coverage is now printed in CI; no floors, because a baseline must be measured on a dev host first. Default: add --cov-fail-under per service at the measured value minus 2 points.

#### TEST-09 — apps/web has 3 test files (31 tests) but no `test` script, so `npm test --workspaces` never runs them
- Severity: P2 | Status: Confirmed | Platform: web/ci | Component: apps/web
- Location: `apps/web/package.json:6-11` (scripts: dev/build/preview/typecheck only); tests `apps/web/src/prodCsp.test.ts`, `seoStatic.test.ts`, `resolveBase.test.ts`; `../.github/workflows/ci.yml:534`; `Jenkinsfile:486-487`
- Explanation: root `npm test` = `npm run test --workspaces --if-present`; `--if-present` silently skips web. Jenkins loops `npm run test --workspace=@taskboard/web --if-present` — same skip. prodCsp.test.ts (CSP header regression) and seoStatic.test.ts (noindex/robots) therefore never execute; `prodCsp.test.ts` is also marked "NOT RUN — written source-only; never executed" (line 1). Related: `scripts/ci/check-prod-csp.mjs` is only covered by Jenkins/`make`.
- Impact: CSP/noindex/base-URL regressions in the web bundle are not caught.
- Verification: `grep -n '"test' apps/web/package.json` (none).
- Remediation: add `"test": "vitest run"` to apps/web/package.json (vitest is already a devDependency).
- Prerequisites: none
- Complexity: S
- Evidence: ```"scripts": { "dev": "vite", "build": "tsc -b && vite build", "preview": ..., "typecheck": "tsc --noEmit" }```
- **Remediation status:** RESOLVED-SRC — Added "test": "vitest run --passWithNoTests" to apps/web/package.json (matches siblings); plus requiredEnv.test.ts. Jenkins/CI wiring is FE-08 (other owner).

#### TEST-11 — Post-deploy "real browser boot" smoke is inert: playwright is not installed anywhere and the fallback is exit 0
- Severity: P2 | Status: Confirmed | Platform: infra/ci | Component: scripts/smoke-web.mjs, Makefile deploy_smoke_test
- Location: `scripts/smoke-web.mjs:119-130,179-188`; `Makefile:1270-1289`
- Explanation: `import("playwright")` fails (no `playwright` in any package.json, `node_modules/playwright` absent) so `boot = "playwright not installed"`; unless `SMOKE_REQUIRE_BROWSER=1` is set the script prints a warning and `exit 0`. Makefile's `deploy_smoke_test` does not set it. The only automated post-deploy checks are edge reachability + HTML/asset/bundle-origin checks. No login/refresh/WebSocket/API-roundtrip is exercised after deploy. There is no Playwright/Cypress/Detox/wdio config in the repo (`find` found none); e2e = `scripts/security-authz.ts` (TEST-12) only. `Jenkinsfile:989` comment describes a real-browser test.
- Impact: a build that serves a shell but throws at boot (the incident that motivated the script) is not detected at deploy time on this host.
- Verification: `grep -n playwright package.json apps/*/package.json packages/*/package.json` (none); `sed -n 119,130p scripts/smoke-web.mjs`.
- Remediation: install playwright+chromium in a pinned sidecar image and set `SMOKE_REQUIRE_BROWSER=1`; add an authenticated login+WS smoke.
- Prerequisites: build image/ browser
- Complexity: M
- Evidence: ```boot = "playwright not installed"``` ... ```console.warn("web smoke test passed with the browser boot check INCOMPLETE ...); process.exit(0);```
- **Remediation status:** MITIGATED — deploy-prod post-deploy-smoke job installs Playwright+Chromium and runs smoke-web.mjs with SMOKE_REQUIRE_BROWSER=1 when SMOKE_BASE_URL is set; host smoke gets DEPLOY_REQUIRE_BROWSER_SMOKE=1 opt-in. No authenticated login/WS smoke.

#### TEST-12 — The only e2e/authz suite is thin and partly vacuous; no per-role matrix, no cross-org write tests
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: scripts/security-authz.ts, scripts/internal-token-identity.ts
- Location: `scripts/security-authz.ts:36-98`; run at `../.github/workflows/ci.yml:750-753` (job `e2e`, `needs: [lint-js, test-go]`)
- Explanation: 98 lines, 14 check/expectDenied sites: IDOR GET user, directory leak, 401 on missing/forged token, task list exclusion (`/tasks/sent`,`/tasks/assigned`), inbox overlap. The inbox check passes vacuously if either inbox is empty (no positive control: `overlap = daveInbox.some(i => aliceKeys.has(...))`), and the task exclusions pass if dave's lists are empty. It does not test writes (PATCH/DELETE of another org's task/channel/file), role-based authorization (member vs org_admin vs super_admin), WebSocket auth, internal-service-token endpoints (separate script, 4 checks), billing/entitlement endpoints, or telemetry/integrations tenant isolation. It is wired in CI (verified) but `docker compose up --build` of the full dev stack is the only e2e.
- Impact: authZ regressions on write paths/roles are only caught by per-service integration tests; the cross-service gate is minimal.
- Verification: `grep -c "check(\|expectDenied(" scripts/security-authz.ts` = 14.
- Remediation: seed each org with data first and assert positive visibility inside own org; add write/delete cross-org cases and per-role matrix.
- Prerequisites: none
- Complexity: M
- Evidence: ```const overlap = daveInbox.some((i) => aliceKeys.has(key(i)));  check("dave's inbox shares no items with alice's", !overlap, ...)```
- **Remediation status:** PARTIAL — NEW scripts/security-authz-writes.ts: cross-org writes, member-vs-admin matrix, positive controls and state checks; node --check only, NEVER RUN, not wired into CI (handoff #10); bodies/status sets read from code, may need adjustment.

#### TEST-13 — Performance gate (`loadtest/ci-gate.sh`) is wired to a workflow and a README that do not exist; no performance results are gated or stored
- Severity: P2 | Status: Confirmed | Platform: ci/infra | Component: loadtest/
- Location: `loadtest/ci-gate.sh:2-7,26-28,80-92`; `loadtest/results_prodlimits/` (empty); `ls loadtest/README*` (absent)
- Explanation: Script header says "Nightly k6 capacity gate ... see .github/workflows/loadtest-gate.yml" and anchors thresholds to `loadtest/README.md`; neither exists (workflows: build-msix, ci, codeql, deploy-prod, deploy-site, infra-policy, release*, rust-services, security-extra). Nothing in Makefile/Jenkinsfile/ci.yml references `ci-gate.sh`, `step.sh`, or k6. Only committed outputs are pprof/heap/goroutine profiles (`loadtest/pprof_profiles/`), no k6 summaries. The script runs `grafana/k6:latest` with `sudo -n docker run --network host` and ends k6 with `|| true` (the python thresholds are the real gate). Load scripts target `127.0.0.1` published ports and "are safe to run by hand on a box that also runs prod" per their own guard (aborts only if a `-prod-` container is unhealthy or load is high) — i.e. on this host they would compete with production. WS load test environment `docker-compose.ws-load.yml` exists; `ws-load-test-*` containers are exited on this host. Also `loadtest/provision.sh:27` and `mint-tokens.sh:15` carry a hard-coded default test password and tracked `users*.json` hold 26-char test emails (no tokens); accounts created by `provision.sh` would be weak if ever run against a real stack.
- Impact: no performance regression detection; any past capacity numbers in docs are unverifiable from the repo.
- Verification: `ls ../.github/workflows | grep -i load`; `grep -rn ci-gate ../.github Makefile Jenkinsfile`.
- Remediation: create the workflow against a dedicated runner (not prod), commit the baseline README/summary, pin the k6 image digest.
- Prerequisites: non-prod load host
- Complexity: M
- Evidence: ```# .github/workflows/loadtest-gate.yml``` (file absent)
- **Remediation status:** PARTIAL — ci-gate.sh no longer cites a missing workflow/README, pins k6 (K6_IMAGE), fails on k6 errors other than threshold breach; provision/mint refuse the default password off loopback. Still no workflow, dedicated runner or baseline.

#### TEST-14 — `check-meeting-lifecycle-contract.py` (Go/Rust contract check) crashes and is not run by any pipeline
- Severity: P2 | Status: Confirmed | Platform: ci/backend | Component: scripts/, messaging-svc (Go vs Rust)
- Location: `scripts/check-meeting-lifecycle-contract.py:113,119`
- Explanation: Executed read-only: `AttributeError: 'NoneType' object has no attribute 'group'` at the regex `pub const {name}: \[&str; \d+\] = \[(.*?)\];` against `rust-services/messaging-svc/src/metrics.rs`. No workflow/Makefile/Jenkinsfile references it (grep). `docs/architecture/meeting-lifecycle.md:363` lists it as gate G3 ("currently does not run"), `docs/README.md:105` and the markdown-cleanup report acknowledge the failure. The only cross-implementation contract with a live test is the WS ticket vector (Go only, TEST-10).
- Impact: Go-vs-Rust divergence in grace periods / termination reasons / metric names is not detected.
- Verification: `python3 -I scripts/check-meeting-lifecycle-contract.py` (stdlib only, read-only).
- Remediation: fix the regex to the current metrics.rs shape and add to the Rust workflow `rust-first-policy` job.
- Prerequisites: none
- Complexity: S
- Evidence: ```AttributeError: 'NoneType' object has no attribute 'group'```
- **Remediation status:** RESOLVED-SRC — Contract script regex handles rustfmt-wrapped constants, fails with a message if a constant is missing, now passes on the current tree (run read-only); wired into ci.yml and Jenkins, with a pytest wrapper.

#### TEST-15 — Desktop release workflow is not gated on tests and runs none
- Severity: P2 | Status: Confirmed | Platform: ci/desktop | Component: release.yml
- Location: `../.github/workflows/release.yml:40-52,169-170`; also release-macos.yml, build-msix.yml, deploy-site.yml (no test steps: grep for `npm test|vitest|pytest|go test` in them returns nothing)
- Explanation: release.yml triggers on push to Prod-Sid / tags / dispatch; the former `workflow_run: ["CI"]` gate was deliberately removed. Installers are signed and published to the update feed without any test job. (The only gate is `preflight` — secrets/config checks — and `check-*.mjs` build-artifact checks.) apps/desktop's own `test` script runs `node node_modules/electron/install.js && vitest run --passWithNoTests`.
- Impact: auto-updating clients can receive a build whose tests failed in CI.
- Verification: `grep -nE "npm test|vitest|jest" ../.github/workflows/release*.yml` (none).
- Remediation: add `needs`/`workflow_run` on CI for the same SHA or run `npm test -w @taskboard/desktop -w @taskboard/app` in `preflight`.
- Prerequisites: none
- Complexity: S
- Evidence: ```# This used to be `workflow_run: workflows: ["CI"]`, gated on CI passing first.```
- **Remediation status:** RESOLVED-SRC — release.yml gate job requires the CI workflow (which runs the JS/Go/Python tests) to succeed for the exact commit before builds with signing credentials and before publishing.

#### TEST-21 — Migration testing is partial: up/apply-from-empty covered for Python, Go upgrade tests skipped, no rollback test, no Rust-vs-legacy schema drift test beyond shared-crates job
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: migrations
- Location: `scripts/check-migrations.mjs` (CI lint-js: filenames/duplicate blocks), `scripts/check-migration-backcompat.mjs` (PR-only, `ci.yml:178-196`, `if: github.event_name == 'pull_request'`), python integration `db_app` fixtures (apply all migrations on empty PG17 as owner, then app role), `services/auth-svc/tests/integration/test_migration_lock.py`, `test_owner_migrations.py`, `services/billing-svc/tests/integration/test_migrations.py`, `services/task-svc/tests/integration/test_idempotency_migration_compat.py`, Go `migrate_upgrade_db_test.go` (TEST-01, skipped), rollback dirs `services/auth-svc/rollback/*.sql` (9 down scripts), `services/billing-svc/rollback/`
- Explanation: Apply-from-empty is exercised for auth/billing/task/integrations (CI integration matrix) but not sticky-svc/telemetry-svc (TEST-06), email-worker has `tests/test_migrations.py` unit only. Upgrade-from-previous-prod-schema test exists only for messaging-svc and is DB-gated. No test applies any `rollback/*_down.sql` (grep of tests/scripts for "rollback/" = none), so the down scripts are untested artefacts. backcompat lint runs only on pull_request events, not on direct pushes to Prod-Sid (the deploy branch).
- Impact: a migration that fails on upgrade of the real schema, or a broken down-script, is found in production.
- Verification: `grep -rn "rollback/" services/*/tests scripts` (none); `sed -n 178,182p ../.github/workflows/ci.yml`.
- Remediation: nightly job restoring a sanitized prod schema dump then applying pending migrations; test down scripts in the same job; run backcompat lint on push too.
- Prerequisites: schema-only dump
- Complexity: M
- Evidence: ```if: github.event_name == 'pull_request'```
- **Remediation status:** PARTIAL — NEW scripts/tests/test_rollback_scripts.py (static: rollback scripts have forward migrations, non-empty, drop only created tables; logic cross-checked by shell, test not run). DB round-trip/nightly job specified, not built.


### ═══ P3 (100) ═══

#### APP-05 — File-transfer and attachment IPC handlers bypass the sender-validation table (weaker `sender === mainWindow.webContents` check only)
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: `file-sink.ts`, `attachment-open.ts`
- Location: `apps/desktop/src/main/file-sink.ts:85-87,95,138,166,190,204,215`; `apps/desktop/src/main/attachment-open.ts:121-126,128`
- Explanation: `filesink:*`, `hash:*` and `attachment:open` use raw `ipcMain.handle/on` with a locally defined `fromMainWindow = e.sender === getMainWindow()?.webContents`. Unlike `trustedHandle`, this does not check the sending frame (top-level only), its URL (own renderer content) or window role. These channels ARE listed in `IPC_CHANNEL_ROLES`, so the table suggests they are covered; they are not. Preload exposure is main-window only and `harden.ts` blocks navigation, so exploitation requires a renderer compromise first (defence-in-depth gap, not an open hole).
- Root cause: Handlers predate the central table and were not migrated (`index.ts:197` has the stronger helper but these modules avoid importing it to prevent a cycle).
- Impact: A sub-frame or navigated main webContents could still invoke disk-write/fetch IPC.
- Verification: `grep -n "ipcMain\.\(on\|handle\)" apps/desktop/src/main/file-sink.ts apps/desktop/src/main/attachment-open.ts`.
- Remediation: Replace with `trustedHandle`/`trustedOn` from `ipc-sender.ts` (channels already in the table).
- Prerequisites: APP-04 validation.
- Complexity: S
- Evidence: ```const fromMainWindow = (e: { sender: Electron.WebContents }): boolean =>\n    e.sender === getMainWindow()?.webContents;```
- **Remediation status:** RESOLVED-SRC — filesink:*, hash:*, attachment:open now registered via trustedHandle/trustedOn (role main, top frame, own content); local fromMainWindow removed; tests updated incl. denial path. Untested.

#### APP-06 — `attachment:open` fetches any renderer-supplied https URL in the main process, no host allowlist or size cap; relies on an extension deny-list before `shell.openPath`
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: `attachment-open.ts`
- Location: `apps/desktop/src/main/attachment-open.ts:128-175` (symbol: `registerAttachmentOpen`), `:66-77` (`uniquePath`), `:79-98` (`EXECUTABLE_EXTENSIONS`)
- Explanation: Only `safeExternalUrl` (https, no credentials, <=2048 chars) is checked; the URL is fetched from main (any host, internal addresses included, no response-size limit, 5 min timeout), streamed to Downloads and, unless the extension is on a deny-list, opened with the OS default handler. `uniquePath` uses `existsSync` then `createWriteStream(path)` (flag "w"), so a file created between the two is overwritten (contrast `file-sink.ts` which uses exclusive `wx`). Types not on the deny-list (e.g. `.html`, `.svg`, `.xhtml`, `.mht`) open in the default app.
- Root cause: URL origin not constrained to the attachment/API origins that the CSP already enumerates.
- Impact: With a compromised renderer: SSRF from the user's machine, disk fill, opening attacker-chosen content. Needs renderer compromise first.
- Verification: read the handler; `grep -n "createWriteStream" apps/desktop/src/main/attachment-open.ts`.
- Remediation: Allowlist the API/attachment origins from `resolveEndpoints`, cap bytes, open with `wx`, and prefer reveal-in-folder over `openPath` except for a positive allowlist of safe types.
- Prerequisites: none
- Complexity: S
- Evidence: ```const res = await fetch(safe, { signal: AbortSignal.timeout(FETCH_TIMEOUT_MS) });```
- **Remediation status:** RESOLVED-SRC — attachment:open: https + origin allowlist from configured endpoints (+TB_ATTACHMENT_ORIGINS), 256 MiB cap (header + streamed), 5 min timeout, same-origin redirects only (manual, max 3), exclusive 'wx' create. Untested; a CDN-hosted attachment URL needs TB_ATTACHMENT_ORIGINS.

#### APP-07 — DevTools reachable in production builds via the View menu / accelerator
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: `menu.ts`
- Location: `apps/desktop/src/main/menu.ts:66-71`
- Explanation: The application menu includes `{ role: "toggleDevTools" }` with no `app.isPackaged` condition, so Ctrl+Shift+I / F12 opens DevTools on the main window in shipped installers. The console runs with the preload bridge (`window.taskboard`: `getRefreshToken`, `fileSink`, `openAttachment`, ...) and can neutralise the app's own screenshot-protection feature. This is the user's own session, so it is primarily a self-XSS / social-engineering vector and a control-bypass for the screenshot guard, not an external exploit.
- Root cause: Default template menu.
- Impact: Social-engineered "paste this in the console" token theft; screenshot-guard bypass.
- Verification: `grep -n toggleDevTools apps/desktop/src/main/menu.ts`.
- Remediation: Include `toggleDevTools` only when `!app.isPackaged`, and set `webPreferences.devTools: app.isPackaged ? false : true`.
- Prerequisites: none
- Complexity: S
- Evidence: ```{ role: "toggleDevTools" },```
- **Remediation status:** RESOLVED-SRC — DevTools off in packaged builds unless TB_ENABLE_DEVTOOLS=1: webPreferences.devTools on all 5 window factories + toggleDevTools removed from menu; no openDevTools calls. Untested.

#### APP-08 — Plaintext fallback for the refresh-token mirror and task cache when safeStorage is unavailable; synchronous main-thread file I/O on hot paths
- Severity: P3 | Status: Potential | Platform: desktop | Component: `session-token.ts`, `cache.ts`
- Location: `apps/desktop/src/main/session-token.ts:116-160` (`readMirror`/`writeMirror`), `apps/desktop/src/main/cache.ts:47-60` (`setTasks`), `apps/desktop/src/main/ws-bridge.ts:55-57`
- Explanation: (a) When `safeStorage.isEncryptionAvailable()` is false the 30-day refresh token is written as plaintext to `userData/session.bin` (mode 0600 requested; `cache.ts` writes plaintext task titles/descriptions with default mode). On Linux, `isEncryptionAvailable()` can still be true with the weak "basic_text" backend; the code never inspects `safeStorage.getSelectedStorageBackend()`. (b) `cache.ts:setTasks` runs `safeStorage.encryptString` + `writeFileSync` synchronously on the Electron main thread for every `sticky` message from the ws-process, and `session-token.ts:readMirror` does `existsSync`+`readFileSync` on every `auth:refresh-token` IPC. Not measured; static risk of main-thread stalls under event bursts (sticky windows and tray share that thread).
- Root cause: Convenience persistence design.
- Impact: Credential at rest unprotected on headless/basic_text Linux; potential UI jank.
- Verification: read the cited lines; `grep -n "getSelectedStorageBackend" -r apps/desktop/src` -> none.
- Remediation: Refuse to persist the refresh token when backend is `basic_text`/unavailable (force re-login); use async atomic writes, mode 0600, and debounce `setTasks`.
- Prerequisites: none
- Complexity: S
- Evidence: ```writeFileSync(file, body, { mode: 0o600 });``` (plaintext branch)
- **Remediation status:** RESOLVED-SRC — Refresh token and task cache never written plaintext: no keyring/basic_text => memory only + one-time user dialog + stale plaintext deleted. Writes async/atomic/serialised, mirror cached in memory, setTasks debounced (flush at quit). Chromium cookie jar persistence unchanged. Untested.

#### APP-09 — iOS push notifications are not functional; README documents a different mechanism than the code
- Severity: P3 | Status: Confirmed | Platform: mobile | Component: `usePushRegistration.ts`, notification-svc `push/store.go`
- Location: `apps/mobile/src/hooks/usePushRegistration.ts:69-71`, `services/notification-svc/internal/push/store.go:83-85`, `apps/mobile/README.md:154-158`, `apps/mobile/ios/BlissWorkMobile/BlissWorkMobile.entitlements`
- Explanation: The app calls `Notifications.getDevicePushTokenAsync()` (raw device token = APNs token on iOS) and registers it with `platform: 'android'` unconditionally. The server only sends to `platform = 'android'` rows and only via FCM, so on iOS the APNs token is stored as an "android" token and every FCM send to it fails. README claims an Expo push token registered to the telemetry endpoint on iOS, which the code contradicts (documentation drift). `aps-environment` is `development`.
- Root cause: Android-first implementation; iOS never wired end-to-end.
- Impact: iOS users get no push when the app is closed; wasted FCM sends / error noise server-side.
- Verification: `grep -n "platform: 'android'" apps/mobile/src/hooks/usePushRegistration.ts`; read `store.go:85`.
- Remediation: Decide iOS scope. If shipped: send `Platform.OS`, add an APNs/FCM-iOS path in notification-svc, and fix README. If not: gate registration to Android and mark iOS as unsupported.
- Prerequisites: Product decision on iOS.
- Complexity: M
- Evidence: ```register: (input) => api.registerDevice({ ...input, platform: 'android' }),```
- **Remediation status:** NEEDS-DECISION — Code already registers push only on Android (Platform.OS gate), so no misregistered iOS token in this tree; README corrected (iOS push NOT implemented). Shipping iOS push is a product/server decision (APNs sender, platform column).

#### APP-10 — Mobile has no reproducible build/sign/distribution pipeline and release metadata is inconsistent
- Severity: P3 | Status: Confirmed | Platform: mobile | Component: `android/app/build.gradle`, `eas.json`, `app.json`
- Location: `apps/mobile/android/app/build.gradle:104-106` (`versionCode 1`, `versionName "0.1.0"`), `apps/mobile/eas.json:3` (`appVersionSource: remote`), `apps/mobile/android/app/build.gradle:9-17` (google-services optional), `GIT/.github/workflows/` (no mobile build workflow)
- Explanation: No workflow builds or signs the Android/iOS app (only workspace `typecheck`/`jest` touch it). `android/app/google-services.json` is absent from the tree, so a build from this checkout "CANNOT receive push notifications while the app is closed" (the gradle warning says so). `versionCode 1` is hard-coded while `eas.json` uses remote version source + `autoIncrement`, which conflict for bare-workflow Gradle builds. Package/bundle id and URL scheme embed a personal identifier (`com.mayank2109.blissworkmobile`), which becomes permanent once published. Release signing is correctly env-supplied and fails closed (Verified-OK).
- Root cause: App not yet on a release track.
- Impact: Not shippable as-is; first store build risks wrong id / no push / version collisions.
- Verification: `ls apps/mobile/android/app/google-services.json` (absent); `grep -rn mobile GIT/.github/workflows/*.yml` shows only workspace-wide steps.
- Remediation: Decide final applicationId before first upload; add an EAS/Gradle workflow with signing from secrets and google-services.json injected; remove the `versionCode` duplication.
- Prerequisites: Release decision.
- Complexity: M
- Evidence: ```versionCode 1\n        versionName "0.1.0"```
- **Remediation status:** PARTIAL — Added apps/mobile/RELEASE.md runbook; unified versions (app.json version, eas appVersionSource local) + jest consistency test. Open: no CI workflow, google-services.json, final application id (personal id com.mayank2109...) is an owner decision.

#### APP-11 — Android release hardening: R8/shrinking off by default; unused dangerous permission `SYSTEM_ALERT_WINDOW` in the main manifest
- Severity: P3 | Status: Confirmed | Platform: mobile | Component: Android build/manifest
- Location: `apps/mobile/android/app/build.gradle:~85` (`enableMinifyInReleaseBuilds` default false), `apps/mobile/android/gradle.properties` (no `android.enableMinifyInReleaseBuilds`), `apps/mobile/android/app/src/main/AndroidManifest.xml:6`
- Explanation: Release builds are not minified/obfuscated or resource-shrunk unless a Gradle property is set (none is). `SYSTEM_ALERT_WINDOW` (draw-over-apps) is declared in the MAIN manifest but there is no use in Kotlin/TS (`grep canDrawOverlays|TYPE_APPLICATION_OVERLAY` empty); only the debug manifests legitimately need it. `USE_FULL_SCREEN_INTENT` and `SCHEDULE_EXACT_ALARM` are used by calls/reminders but are Play-policy-restricted permissions needing declaration. Positives: `allowBackup="false"`, no `usesCleartextTraffic`, iOS ATS `NSAllowsArbitraryLoads=false`.
- Root cause: Template defaults / leftover permission.
- Impact: Easier reverse engineering; Play review friction; unnecessary attack surface.
- Verification: `grep -rn SYSTEM_ALERT_WINDOW apps/mobile --include=*.xml --include=*.kt --include=*.ts`.
- Remediation: Remove from main manifest; set `android.enableMinifyInReleaseBuilds=true` and `android.enableShrinkResourcesInReleaseBuilds=true` and add keep rules; verify RN/LiveKit keep rules in a release build on a dev host.
- Prerequisites: Device test of release build.
- Complexity: S
- Evidence: ```<uses-permission android:name="android.permission.SYSTEM_ALERT_WINDOW"/>```
- **Remediation status:** RESOLVED-SRC — R8 + resource shrinking enabled for release (gradle.properties) with WebRTC/LiveKit/Firebase keep rules; SYSTEM_ALERT_WINDOW removed from main manifest after grep proved no overlay use (CallOverlay is in-app JS). Release APK device smoke test REQUIRED (RELEASE.md s5).

#### APP-12 — Documentation drift: desktop release docs and sources reference versions/paths that do not match the live feed and this host
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: docs/DESKTOP_RELEASE.md, scripts
- Location: `docs/DESKTOP_RELEASE.md:23-25,39-52`; live `/home/ubuntu/BlissWork/downloads/latest.yml`; `apps/desktop/package.json:3`
- Explanation: Docs record 0.3.24/0.3.26/0.3.27 as published with specific hashes; the live feed on this VM says `version: 0.1.1` (2026-11-25), `apps/desktop/package.json` version is `0.1.0`, and `apps/desktop/release/latest.yml` is also 0.1.1. Docs also say the feed is `communication.rnrtechs.com/downloads` (verify script) while `package.json` `build.publish.url` is `https://app.blissworknetwork.com/downloads`. Source comments (`fuses.cjs`, `update-integrity.ts`, `notarize.cjs`) cite `.github/workflows/release.yml`, which exists only at the git root, not under `Bliss-Work/`. Any installed 0.3.x client would not take the 0.1.1 feed (not newer), i.e. the live feed may be a regression relative to what docs describe.
- Root cause: Docs written for a previous VPS/feed.
- Impact: Operators following the runbook act on false state (wrong base version for `next-desktop-version.mjs`, wrong domain verification).
- Verification: `head -3 /home/ubuntu/BlissWork/downloads/latest.yml`; `sed -n 20,26p docs/DESKTOP_RELEASE.md`.
- Remediation: Reconcile docs with the real feed or re-publish; add a CI check that the docs' "current version" equals the feed.
- Prerequisites: none
- Complexity: S
- Evidence: ```version: 0.1.1``` vs docs ```| 0.3.27 | Published 2026-11-03```
- **Remediation status:** PARTIAL — In-tree source comments clarified (workflow lives at git root). The drifting docs (docs/DESKTOP_RELEASE.md versions/feed host, DEPLOY.md) are W8's: handoff written.

#### APP-13 — macOS entitlements broader than necessary (relevant only when a signed mac build is shipped)
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: `build/entitlements.mac.plist`
- Location: `apps/desktop/build/entitlements.mac.plist` (keys `cs.disable-library-validation`, `cs.allow-dyld-environment-variables`, `network.server`)
- Explanation: Beyond the JIT/unsigned-memory exceptions Electron needs, the app also requests disabled library validation, DYLD env vars, and an inbound-network server entitlement. `disable-library-validation` lets any dylib be loaded into the signed process; `allow-dyld-environment-variables` allows DYLD_INSERT_LIBRARIES injection. koffi native module may justify the first; the other two are not documented as needed. macOS is not shipped signed today, so this is forward-looking.
- Root cause: Copy of a permissive template.
- Impact: Weakens Hardened Runtime for a future signed release.
- Verification: read the plist.
- Remediation: Drop `allow-dyld-environment-variables` and `network.server` unless a concrete need is shown; test notarized build.
- Prerequisites: Apple signing path.
- Complexity: S
- Evidence: ```<key>com.apple.security.cs.allow-dyld-environment-variables</key>\n<true/>```
- **Remediation status:** PARTIAL — Removed com.apple.security.network.server (App Sandbox-only key, app unsandboxed, no listeners). disable-library-validation and allow-dyld-environment-variables kept: NEEDS-DECISION, only provable with a signed+notarized build on a Mac (macOS not shipped).

#### ARCH-10 — `mail.owner_state_changed` events have a producer but no consumer (integrations-svc `mail_sync_worker` does not exist)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc / integrations-svc
- Location: producers `services/messaging-svc/internal/store/mail_read.go:332-333`, `inbox.go:416-417` (Rust: `rust-services/messaging-svc/src/store/inbox.rs`, `mail_ops.rs`); documented consumer `services/messaging-svc/internal/events/events.go:630-633` ("integrations-svc's mail_sync_worker"); no file/symbol `mail_sync_worker` or `owner_state_changed` anywhere in services/integrations-svc, rust-services/integrations-svc, or any other consumer (repo-wide grep lists only messaging-svc files).
- Explanation: Each mark-read / hide of a mail (EXTMAIL_ENABLED=true in prod) writes an outbox row on messaging.events.v1 that nobody reads; ws-gateway also drops it (no routing case). The feature "mirror read/delete into the user's connected Outlook mailbox" therefore cannot work.
- Impact: documented behaviour absent; extra outbox/Kafka volume; confusing audit of the contract.
- Verification: `grep -rln "owner_state_changed\|OwnerStateChanged" --include=*.py --include=*.go --include=*.rs .` -> messaging-svc only.
- Remediation: implement the consumer or stop emitting; list producer->consumer pairs in a contract test.
- Prerequisites: product decision.
- Complexity: M
- Evidence: ```// should be mirrored out to their own connected Outlook mailbox ... see integrations-svc's mail_sync_worker```
- **Remediation status:** NEEDS-DECISION — Confirmed: mail.owner_state_changed is produced by messaging-svc (Go and Rust) and consumed nowhere in this tree (only a stale comment in integrations-svc config.py). Options: implement the mirror-to-mailbox consumer, or stop emitting. Product decision; no code changed.

#### ARCH-11 — billing-svc internal API (/internal/v1/billing/*) has no callers; compose/config still wire auth-svc -> billing-svc
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc, auth-svc config, docker-compose.prod.yml
- Location: `services/billing-svc/app/routes/internal.py:18,34,52,78` (org init, membership add/remove); `docker-compose.prod.yml:845` (`BILLING_INTERNAL_BASE: http://billing-svc:8010` for auth-svc); `services/auth-svc/app/config.py:85-86,300` (declared, never used); callers searched in all of services/, rust-services/, apps/, packages/ -> none (the only caller, auth-svc donations client, was deleted in commit dd0a302e).
- Explanation: `membership_commitment`/`renewal` (which create `org_membership_billing` rows and emit membership.grace_started/suspended) are reachable only through those endpoints, so the credit-membership subsystem and its billing.events.v1 membership events are dormant; auth-svc's comment in compose still says "credit enforcement on membership/role changes". Also auth-svc's startup validation requires BILLING_INTERNAL_TOKEN when the base is set - dead coupling.
- Impact: documentation/config drift; the notification-svc billing.events consumer and ~2 billing replicas serve little; risk that someone assumes credit enforcement exists.
- Verification: `grep -rn "internal/v1/billing" --include=*.py --include=*.go --include=*.rs --include=*.ts .` shows only billing-svc itself.
- Remediation: remove dead wiring or restore the caller; update docs.
- Prerequisites: confirm billing roadmap.
- Complexity: S
- Evidence: ```BILLING_INTERNAL_BASE: http://billing-svc:8010``` with no reader of `settings.billing_internal_base` outside config.py.
- **Remediation status:** PARTIAL — auth-svc BILLING_INTERNAL_BASE/TOKEN wiring removed (nothing calls it); billing comment corrected (jobs unscheduled, enforcement not active). Retiring billing-svc is an owner decision; service still deployed.

#### ARCH-12 — `.env.prod.example` omits variables production needs; many code-read variables are declared nowhere
- Severity: P3 | Status: Confirmed | Platform: infra | Component: configuration
- Location: `.env.prod.example` vs `.env.prod` (names only).
- Explanation: Present in `.env.prod` but absent from `.env.prod.example`: DATA_BLIND_INDEX_KEY (load-bearing: email login lookup; only in the dev `.env.example:148`), BILLING_DB_PASSWORD, INTEGRATIONS_DATABASE_URL, INTEGRATIONS_DB_PASSWORD, INTEGRATIONS_PORT, STICKY_DATABASE_URL, STICKY_DB_PASSWORD, STICKY_INTERNAL_BASE, TB_STICKY_BASE, VITE_STICKY_BASE, EXTMAIL_ENABLED/_AUTH_URL/_FREE_PROVIDERS/_OAUTH_REDIRECT_BASE/_WEB_BASE, EMAIL_PROVIDER, INVITE_BASE_URL, WEB_ORIGIN, DEPLOY_PUBLIC_IPS, BACKUP_RETENTION, DRY_RUN, STALE_AFTER_S, SWEEP_BATCH_LIMIT, SWEEP_INTERVAL_S, TELEMETRY_RAW_RETENTION_DAYS. A DR rebuild from the template leaves integrations-svc/sticky-svc without DB URLs and generates a different blind-index key (user lookups break). Variables read by deployed code but declared in none of compose/.env.prod/.env.prod.example (from a regex scan; some have safe defaults): auth-svc AUDIT_ARCHIVE_DATABASE_URL, AUTHZ_REDIS_URL, AUTH_SVC_DOC_CONVERTER_URL, ALERTMANAGER_URL, PROMETHEUS_URL, GRAFANA_PUBLIC_URL, JWT_KID_PREVIOUS, JWT_PUBLIC_KEY_PATH_PREVIOUS, AEIV_FEED_LOOKBACK_MINUTES, AEIV_MAX_SEATS, AEIV_PAYMENT_REFERENCE_PATTERN, AEIV_REQUIRE_PAYMENT_EVIDENCE, BILLING_BACKUP_* (4), BILLING_AEIV_NOTICE_MAX_ATTEMPTS, BILLING_DELETION_EXECUTE; messaging-svc DATA_KEK_PROVIDER/VERSION, DATA_KMS_BACKEND/KEY_ID, VAULT_ADDR/TOKEN, EXTMAIL_ALLOW_PRIVATE_HOSTS, EXTMAIL_CONNECT_PER_HOUR, PREVIEW_* (9), MEETING_PLAN_CACHE_SECONDS, CALL_RECONNECT_GRACE_SECONDS, CALL_PRESENCE_RECONCILE, GC_*; ws-gateway WS_TICKET_KEYS, WS_ALLOW_QUERY_TOKEN, REDIS_CA_CERT, REDIS_TLS_SKIP_VERIFY, TB_MESSAGING_INTERNAL_BASE, DELIVERY_PORT; email-worker EMAIL_DLQ_TOPIC, POISON_MAX_FAILURES, RELAY_MAX_CONCURRENCY, OFFLINE_THRESHOLD_SECONDS; task-svc TASK_SVC_OUTBOX_CONCURRENT_PUBLISH; Rust telemetry-svc (19 tuning vars), rust auth-svc (33 incl. SITE_ID, SITE_ENDPOINTS, SUPER_ADMIN_EMAIL, SUPER_ADMIN_PASSWORD_HASH, ORG_DELETE_GRACE_DAYS ...), region-bridge BRIDGE_* / NATS_*. Declared in `.env.prod.example` but unused by .env.prod (so defaulting): AEIV_API_BASE, AEIV_API_SECRETS, AEIV_EVENT_SECRETS, MEDIA_S3_*, OUTBOX_LISTEN, OUTBOX_POLL_INTERVAL_MS, WS_FANOUT_MODE, WS_ADVERTISE_ADDR, WS_FANOUT_PARK_*, TRUSTED_PROXY_HOPS, RAZORPAY_* (flags default off), FCM_SERVICE_ACCOUNT_JSON.
- Impact: undocumented knobs; non-reproducible environment; ws ticket feature is off in prod simply because WS_TICKET_KEYS is undeclared (running image predates it anyway).
- Verification: scan script output kept at /tmp/claude-1000/s/669172312203/scratchpad/env_missing.json (regex based: pydantic fields with implicit env names are not captured, so a few may be false positives).
- Remediation: generate .env.prod.example from the config schemas (single source), add a CI diff of code-read vs documented names.
- Prerequisites: none.
- Complexity: S
- Evidence: ```comm -23 .env.prod-names .env.prod.example-names -> DATA_BLIND_INDEX_KEY ... STICKY_DATABASE_URL ...```
- **Remediation status:** PARTIAL — Every variable wired in the compose files is declared in .env.prod.example (required ones as CHANGE_ME placeholders, tunables commented with meaning); CAPTCHA_EXEMPT_PLATFORMS now empty. Variables read by code but not wired in compose are not enumerated.

#### ARCH-13 — ws-gateway is a stateful singleton; scaling it by `--scale` silently splits Kafka partitions and loses events
- Severity: P3 | Status: Potential | Platform: infra/backend | Component: ws-gateway, docker-compose.prod.yml:1267-1310
- Location: `docker-compose.prod.yml:1275-1281` (`WS_BROADCAST_GROUP_ID: ${WS_BROADCAST_GROUP_ID:-ws-gateway-prod}`, no deploy.replicas); `services/ws-gateway/cmd/ws-gateway/main.go:176-226`; delivery-svc (routed mode) behind `profiles: [routed]` and not running.
- Explanation: Broadcast mode requires one Kafka group per pod (each pod must see the full stream). The compose pins a constant group id for restart-stability; if an operator runs `docker compose up --scale ws-gateway=2` both replicas share one group, Kafka splits partitions, and each pod drops events for users connected to the other with no error. Code only checks "empty group id". Also a gateway restart (every deploy) disconnects all sockets; there is no draining/rolling path.
- Impact: not an active defect; a trap + hard ceiling on connections of one process (WS_MAX_CONNECTIONS was removed 2026-12-05 => unlimited).
- Verification: compose comment says it is a singleton; env WS_BROADCAST_GROUP_ID visible in running container env names.
- Remediation: either enable routed mode (delivery-svc shared group, already implemented) or enforce one-instance with a Redis lease at startup that exits on duplicate group id.
- Prerequisites: none.
- Complexity: M
- Evidence: ```# No `deploy:` block: no `replicas:` — one gateway.```
- **Remediation status:** NEEDS-DECISION — Singleton documented; startup watcher (Redis lease) logs a warning if a second broadcast-mode ws-gateway shares the Kafka group. Real fix (per-replica group ids or sharded fanout) is an architecture decision.

#### ARCH-14 — Redis has no maxmemory; docs/code comments still describe 2 GiB noeviction
- Severity: P3 | Status: Potential (+ documentation drift Confirmed) | Platform: infra | Component: redis
- Location: `docker-compose.prod.yml:627-650` (command: appendonly yes, requirepass only; maxmemory removal noted at :701); `docs/architecture/REDIS_AND_SCALABILITY.md:22,155` and `services/ws-gateway/internal/store/outbox.go:14-21` still cite "2 GiB maxmemory + noeviction".
- Explanation: Per-user replay ZSET (<=100 entries ~605 B, 24 h inactivity TTL refreshed on every append) plus presence/rate-limit/authz/captcha keys now share an unbounded Redis on a 28 GB, no-swap VM that also hosts Postgres/Kafka. Redis currently uses ~15 MiB (docker stats), so risk is capacity-planning only; oom_score_adj -300 makes the kernel kill other services first.
- Remediation: set maxmemory with noeviction (as designed) or an alert on used_memory; fix docs.
- Prerequisites: none.
- Complexity: S
- Evidence: ```command: redis-server --appendonly yes --requirepass ...``` (no --maxmemory)
- **Remediation status:** NEEDS-DECISION — Redis cap removal is the owner's 2026-12-05 choice and CI forbids --maxmemory in the deploy set; nothing added. Runtime option documented (CONFIG SET maxmemory). Doc/comment drift handed off (REDIS_AND_SCALABILITY.md, outbox.go).

#### ARCH-15 — Event contract and routing logic are hand-duplicated across Go / Python / Rust / TypeScript with no generated schema or cross-language contract test; topics have no schema version
- Severity: P3 | Status: Confirmed | Platform: backend | Component: services/*, rust-services/*, packages/shared
- Location: topic/type constants repeated in `services/messaging-svc/internal/events/events.go`, `services/notification-svc/internal/events/events.go`, `services/task-svc/app/events.py`, `services/auth-svc/app/events/outbox.py`, `services/ws-gateway/internal/contract/contract.go`, `rust-services/*/src/events.rs`, `rust-services/ws-gateway/src/contract.rs`, `packages/shared/src/types/events.ts`; routing "must be made in both" (contract.go:50-54); billing events carry no `type`/`eventId` (notification events.go:120-130) and are deduplicated by raw-byte hash; `auth.events` topic is unversioned while others are `.v1`; no envelope version field (grep schemaVersion: none).
- Explanation: Contract evolution relies on "optional fields" convention. Concrete drift already found: ARCH-05, ARCH-06, ARCH-10. Parity between Python and Rust producers where checked (integrations activity event, partitioners) is good, but only by hand/tests inside each language.
- Impact: silent event drops on any new type; mixed Python/Rust rollouts risk divergence.
- Remediation: one schema source (JSON Schema/Protobuf) with codegen for all four languages and a CI step that fails on a produced type with no consumer/route (or an allow-listed "internal-only").
- Prerequisites: none.
- Complexity: L
- Evidence: ```// Neither side is generated from the other; a routing change must be made in both.```
- **Remediation status:** NEEDS-DECISION — NEW docs/architecture/EVENT_CONTRACT_PROPOSAL.md: single JSON Schema source + checked-in codegen + CI gates; alternative (a) restore routing spec + parity test. Notes missing event-routing-spec.ts. Owner chooses; recommended default (a) now.

#### ARCH-16 — API versioning is inconsistent and there is no client-version negotiation while desktop/mobile clients auto-update on their own cadence
- Severity: P3 | Status: Confirmed | Platform: backend/desktop/mobile | Component: all HTTP APIs, infra/caddy/Caddyfile.internal
- Location: auth-svc routers `/auth/*`, `/admin/v1`, `/auth/billing`; telemetry `/telemetry`; task/integrations/sticky `/api/v1`; billing `/api/v1/billing` and `/internal/v1/billing`; messaging `/api/v1`; edge prefix strip `handle_path /api/<svc>/*` (Caddyfile.internal:196-240); `grep -rniE 'x-client-version|minClientVersion|upgrade_required'` over services/, packages/, apps/ -> no hits.
- Explanation: Breaking a path/shape on `/auth` or `/telemetry` has no version escape hatch; old desktop builds in the field cannot be told to upgrade, and no deprecation headers exist. Back-compat is enforced for migrations (scripts/check-migration-backcompat.mjs) but not for API schemas.
- Remediation: add `X-Client-Version` + server min-supported check returning 426, publish OpenAPI snapshots and a diff gate in CI.
- Prerequisites: none.
- Complexity: M
- Evidence: n/a (absence verified by grep).
- **Remediation status:** NEEDS-DECISION — Documented as limitation in SERVICE_ARCHITECTURE s6 (inconsistent prefixes, no client-version negotiation, grep-verified) with deferred minimal design (X-Client-Version, 426, OpenAPI diff). Needs support-window decision.

#### ARCH-17 — billing purchase advisory lock: session lock on a pooled SQLAlchemy connection may leak if unlock fails
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc/app/purchase_order_orchestration.py
- Location: `services/billing-svc/app/purchase_order_orchestration.py:33-67`.
- Explanation: `_claim_order_lock` takes `pg_try_advisory_lock` on a connection checked out of the SQLAlchemy pool; `_release_order_lock` swallows unlock errors and then `conn.close()`, which returns the connection to the pool - it does not terminate the backend, contrary to the docstring ("released the moment its backend connection terminates"). If the unlock fails, the lock stays held by an idle pooled backend and later `pg_try_advisory_lock` for that purchase returns false ("in flight") until the connection is recycled. Impact limited: purchases are gated by RAZORPAY_PURCHASES_ENABLED (off).
- Remediation: use `pg_advisory_xact_lock` in a held transaction, or `conn.invalidate()` on unlock failure.
- Prerequisites: none.
- Complexity: S
- Evidence: ```That means a failure here is purely cosmetic (the lock still gets released, just not "early")```
- **Remediation status:** RESOLVED-SRC — Same fix as PY-21: try/finally around the claim and invalidate() of the connection when unlock fails, so a session advisory lock cannot stay on a pooled connection.

#### DB-10 — Migration runners re-execute edited migrations (with RLS bypass) instead of refusing; check-migrations.mjs comment claims the opposite
- Severity: P3 | Status: Confirmed | Platform: backend | Component: all migration runners
- Location: `services/auth-svc/app/db.py:150-181`, `rust-services/crates/bliss-db/src/migrate.rs:12-15`, `scripts/check-migrations.mjs:131`
- Explanation: A changed checksum only logs `migration_file_changed_after_apply` and re-runs the file (with `app.bypass_rls=on`) and overwrites the ledger. `scripts/check-migrations.mjs:131` says "the runner refuses a changed checksum" — documentation drift. Git shows 7 migrations were modified after their first commit (task 014_idempotency_actor_fingerprint [contains a DELETE/UPDATE backfill against idempotency_keys], sticky 002, messaging 0012, auth 0016/0017/0032/0033); any edit to a data-moving file re-executes its DML on the next boot of every environment.
- Root cause: back-compat with pre-ledger behaviour was kept ("behaviour is unchanged").
- Impact: Silent re-execution of backfills/DELETEs on a typo fix; inconsistent schemas between environments.
- Verification: read lines above; `git log --follow --oneline -- <file>` count ≥2 for the 7 files.
- Remediation: Make a checksum mismatch a hard failure (allow an explicit allowlist for the known edited files).
- Prerequisites: none
- Complexity: S
- Evidence: ```if previous is not None:
    log.warning("migration_file_changed_after_apply", …)   # then falls through and re-runs```
- **Remediation status:** RESOLVED-SRC — Changed checksum of an applied migration is refused (not silently re-run with RLS bypass) unless MIGRATIONS_ALLOW_CHANGED_CHECKSUM=true; tests per service (not run). || W9: W9 changed the default to non-strict: drift is logged + gauge, boot never refused; MIGRATIONS_STRICT_CHECKSUM=true refuses.

#### DB-11 — billing-svc has no row-level security on any of its 9 org-scoped money tables
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc
- Location: `services/billing-svc/migrations/0001_billing_schema.sql:1-164` (billing_accounts, credit_ledger, credit_purchases, org_billing_state, org_membership_billing, billing_renewal_runs…), later 0004/0006/0007
- Explanation: Every other org-bearing service (auth, task, messaging, telemetry, integrations, sticky) ENABLE+FORCE RLS with `org_isolation` policies (via `apply_org_isolation`). `grep -il "row level" services/billing-svc/migrations/*.sql` returns nothing. Tenant separation in billing depends solely on `WHERE org_id = …` in application SQL (not audited here).
- Root cause: billing-svc added after the RLS programme; check-migrations.mjs only polices services that already define the helper.
- Impact: Defence-in-depth gap on the ledger/purchase tables; any missing org filter leaks cross-tenant balances.
- Verification: grep above.
- Remediation: Add `apply_org_isolation()` + app-side `set_org_context`, starting with credit_ledger/credit_purchases/org_billing_state.
- Prerequisites: app changes to set `app.org_id`/`bypass_rls`
- Complexity: M
- Evidence: ```$ grep -il "row level" services/billing-svc/migrations/*.sql   → (no output)```
- **Remediation status:** NEEDS-DECISION — Enabling FORCE RLS on billing tables breaks every query unless app code first sets app.org_id / app.bypass_rls on every path (routes, renewal, reconciliation, outbox); no code sets it today. Recommend phased rollout starting with credit_ledger, in shadow. Nothing changed.

#### DB-12 — messaging-svc `threads`, `thread_members`, `task_discussions` carry org_id but no RLS (documented as deliberate)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc
- Location: `services/messaging-svc/migrations/0003_threads_inbox.sql`, `services/messaging-svc/migrations/0035_task_discussions.sql:29-31`
- Explanation: 0035 states "No RLS policy, matching threads/thread_members … access is gated at the store layer". All other messaging org tables are covered (0007, 0014, 0015, 0023, 0026, 0029, 0033, 0046/47/51). Also stale comment at 0035:5-6 ("Store.Migrate re-Execs every file on EVERY boot") contradicts the ledger.
- Impact: Defence-in-depth gap only.
- Verification: `grep -n "ROW LEVEL\|apply_org" services/messaging-svc/migrations/0003_threads_inbox.sql 0035_task_discussions.sql` → none.
- Remediation: `SELECT apply_org_isolation('threads'); …('thread_members'); …('task_discussions');` (needs app.org_id set on those code paths — verify first).
- Prerequisites: store-layer review
- Complexity: M
- Evidence: ```-- No RLS policy, matching threads/thread_members (0003_threads_inbox.sql): access is gated at the store layer```
- **Remediation status:** RESOLVED-SRC — All task_discussions SQL verified to run inside withOrg; migration 0053 applies apply_org_isolation. threads/thread_members left as documented decision (not asserted). Side note: task_discussions is absent from orgPurgeTables.

#### DB-13 — RLS is not a barrier to SQL injection or a compromised service: bypass GUC is session-settable and the runtime role owns the schema
- Severity: P3 | Status: Confirmed (design) | Platform: backend | Component: all service DB roles
- Location: `infra/postgres/init/02-create-roles.sh:60-72` (role owns `public`), policies in e.g. `services/task-svc/migrations/009_org_isolation.sql:75-92`
- Explanation: Policies allow `current_setting('app.bypass_rls', true) = 'on'`, a plain custom GUC any session can `set_config`. Each service role is the schema/table OWNER (migrations run as the same role), so it can also `ALTER TABLE … DISABLE ROW LEVEL SECURITY`/`NO FORCE`. FORCE RLS therefore protects against missing `SET LOCAL app.org_id` bugs (fail-closed, good) but not against SQLi or a stolen service credential. Positive: roles are per-service, per-database, PUBLIC CONNECT revoked, verify-full TLS in all nine `*_DATABASE_URL`s (names inspected, passwords not read).
- Impact: Limits what "RLS enforced" can claim; no separate migrator vs runtime roles.
- Remediation: Split migrator (owner) from runtime role (non-owner, NOBYPASSRLS), and gate bypass on a role/`pg_has_role` or a signed token instead of a GUC.
- Prerequisites: role redesign
- Complexity: L
- Evidence: ```OR current_setting('app.bypass_rls', true) = 'on'```
- **Remediation status:** NEEDS-DECISION — Splitting migrator (owner) from runtime (non-owner NOBYPASSRLS) roles is infra/role redesign (init scripts, per-service URLs), outside this ownership. Recommend a migrator role per service in a later phase. Nothing changed.

#### DB-14 — Retention gaps: billing-svc outbox is never pruned; integrations send-attempt tables and provider_activity have no retention
- Severity: P3 | Status: Confirmed (no job) / Not verified (size) | Platform: backend | Component: billing-svc, integrations-svc
- Location: `scripts/prune-event-tables.sh:63-70` (JOBS list has no billing-svc), `services/billing-svc/migrations/0001_billing_schema.sql:152-164` and `0005_outbox_dead_letter.sql`; `services/integrations-svc/app/jobs/prune_event_tables.py:75-103` (targets: outbox, consumed_events, oauth_states only)
- Explanation: billing-svc has an outbox (published rows with full JSON payload) and no prune job or `app/jobs/prune_event_tables.py`. integrations-svc `mail_send_attempts`/`message_send_attempts`/`webhook_events` are idempotency/ledger tables with no DELETE anywhere; `provider_activity` mirrors message bodies (encrypted) with no retention (product decision, but unbounded). All are low volume today.
- Remediation: Add billing-svc to the prune job set and retention for the integrations ledgers.
- Prerequisites: DB-04
- Complexity: S
- Evidence: ```declare -a JOBS=( "messaging-svc…" "notification-svc…" "task-svc…" "auth-svc…" "integrations-svc…" "sticky-svc…" )  # no billing-svc```
- **Remediation status:** PARTIAL — Added billing-svc prune job (outbox published >7 d; Dockerfile/requirements get shared prune_events) and integrations targets (terminal send attempts >90 d, webhook_events >30 d). provider_activity retention is an owner decision. Scheduling needs W2 (handoff) + image rebuild.

#### DB-15 — Go services have no statement/idle-in-transaction timeouts; Postgres runs near-stock tuning
- Severity: P3 | Status: Confirmed | Platform: infra/backend | Component: messaging-svc, notification-svc, postgres
- Location: `services/messaging-svc/internal/store/store.go:73-90`, `services/notification-svc/internal/db/db.go:42`, `docker-compose.prod.yml:523-572`
- Explanation: Python (`statement_timeout=30000`) and Rust (30 s default) set a server-side statement timeout; messaging-svc/notification-svc (pgx) set none, and the server sets none (no `statement_timeout`, `idle_in_transaction_session_timeout`, `log_min_duration_statement`, `pg_stat_statements`, autovacuum or checkpoint tuning in the `-c` list). A stuck transaction in a Go pod can hold row locks/vacuum horizon indefinitely. Connection budget (computed): Python 6 services × 2 replicas × (5+5) = 120; auth admin read engines 2 × (2+2) × 2 = 16; messaging 2 × 10 (+5 if replica URL) = 20–30; notification 2 × 10 = 20; Rust telemetry/integrations/sticky/email-worker use the same defaults (counted above/≈10 each) ⇒ roughly 200–220 backends worst case vs `max_connections=1000` (compose:553) — no exhaustion risk; the 1000 figure is ~5x demand (and costs per-backend memory), and comments at compose:73 ("128 of max_connections=200"), :545-549, :554 ("6144M limit") are stale (limits were removed; box has 29 GB RAM, 32 cores, no swap).
- Remediation: set `idle_in_transaction_session_timeout` (server) and pgx `RuntimeParams{"statement_timeout":…}`; enable `pg_stat_statements` and slow-query logging; refresh comments.
- Prerequisites: none
- Complexity: S
- Evidence: ```poolCfg.MaxConns = 10  (no statement_timeout in pgxpool config)  /  - max_connections=1000```
- **Remediation status:** RESOLVED-SRC — statement_timeout (30s) and idle_in_transaction_session_timeout (60s) set as pgx startup params in messaging-svc and notification-svc, env-overridable; SET LOCAL exemptions for migrations and org purge.

#### DB-16 — Backup design weaknesses (when it is installed): unauthenticated AES-CBC, per-DB non-atomic dumps, local pruning not tied to offsite, plain-format serial restore
- Severity: P3 | Status: Confirmed | Platform: infra | Component: scripts/backup-db.sh, backup-offsite.sh, restore-db.sh
- Location: `scripts/backup-db.sh:98-99,147,197` (openssl enc -aes-256-cbc -pbkdf2, no MAC), `:253-260` (local prune by mtime), `scripts/backup-offsite.sh`, `scripts/restore-db.sh`
- Explanation: (1) `openssl enc -aes-256-cbc` provides no integrity; tampering is only caught by the SHA-256 in the Ed25519-signed manifest (good, but restore-db.sh itself does not verify the manifest — it pipes straight into psql). (2) Each database is dumped by a separate `pg_dump`, so the nine dumps are not a single consistent snapshot across services (cross-service ids can dangle after restore; restore-test checks FK-sat only within DBs). (3) Local retention deletes sets older than KEEP_DAYS (14) after a successful local run regardless of whether offsite succeeded (offsite is a separate ExecStart; a failed offsite does not stop local pruning, and the remote has no retention/immutability). (4) Plain-format dumps restore serially via `psql --single-transaction` into an existing (must-be-empty) DB — slow RTO at scale; no guard against restoring over a populated DB beyond ON_ERROR_STOP. (5) Crypto-shred caveat: the backup header says shredded orgs stay unreadable "even from a backup", but backups taken before the shred (up to 14 days + offsite copies) contain the org_keys row. Memory use is not a concern: dumps stream container→openssl→file (no buffering). The restore-test design (isolated `--network none` container, signed evidence; scripts/restore-test.sh:1-30) is good but unproven on this host.
- Remediation: use `age`/`openssl enc -aead`-style or gpg AEAD; `pg_dump --snapshot`/quiesce or accept per-DB RPO and document; make restore-db.sh verify manifest; use `-Fc` + `pg_restore -j`.
- Prerequisites: DB-01
- Complexity: M
- Evidence: ```openssl enc -aes-256-cbc -pbkdf2 -salt -pass env:BACKUP_ENCRYPTION_KEY```
- **Remediation status:** PARTIAL — Backups now GnuPG AES-256 with integrity check, verified before restore, legacy files still restorable, prune tied to confirmed off-host copy, signed manifest with checksums, globals dump kept. Per-DB (non-atomic) dumps and serial restore remain.

#### DB-17 — Postgres CA private key is world-readable on the host and bind-mounted into the DB container
- Severity: P3 | Status: Confirmed | Platform: infra | Component: postgres TLS
- Location: `infra/postgres/certs/ca.key` (mode 0664), `docker-compose.prod.yml:598-600` (`./infra/postgres/certs:/etc/postgres/certs:ro`)
- Explanation: The whole certs directory (including `ca.key`) is mounted into the postgres container although the server only needs server.crt/server.key/ca.crt. `ca.key`, `ca.crt`, `server.crt` are `-rw-rw-r--`; only server.key is 0600 (owner uid 70). The directory is git-ignored (only `.gitignore` is tracked — verified with `git ls-files`), so no repo leak. Any local user (or a container escape/postgres RCE) can mint certs trusted by every service (`sslmode=verify-full` with this CA). Cert expiry 2028-09-27 (fine).
- Remediation: chmod 0600 ca.key, move it off the host, mount only the three needed files.
- Prerequisites: none
- Complexity: S
- Evidence: ```-rw-rw-r-- 1 blisswork blisswork 3272 Oct 27 04:58 ca.key```
- **Remediation status:** PARTIAL — Compose mounts only server.crt/server.key/ca.crt, not the whole certs dir (ca.key out of the container). ca.key is still world-readable on the HOST: a human must move it off the host or chmod 0600 (runbook s.2).

#### DB-18 — Duplicate / redundant indexes (messaging-svc call tables)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc
- Location: `services/messaging-svc/migrations/0015_calls.sql:120-121` (`idx_call_participants_user (user_id, call_id)`) duplicated by `0029_call_transcript.sql:123-124` (`idx_call_participants_user_call (user_id, call_id)`)
- Explanation: Byte-identical key definitions under two names → double write amplification on `call_participants`. (My scan of all migration dirs for same-table duplicate/prefix-redundant indexes found only this; `idx_call_screenshares_call` was already dropped by 0037.)
- Remediation: `DROP INDEX idx_call_participants_user_call;` in a new migration.
- Prerequisites: none
- Complexity: S
- Evidence: ```CREATE INDEX IF NOT EXISTS idx_call_participants_user_call ON call_participants (user_id, call_id);```
- **Remediation status:** RESOLVED-SRC — Migration 0052 drops the duplicate call_participants index idempotently with lock_timeout (runner is single-tx, so no CONCURRENTLY); static test added.

#### FE-02 — Web sign-out swallows a failed /auth/logout, so the refresh cookie stays valid
- Severity: P3 | Status: Confirmed | Platform: web | Component: packages/app/src/lib/signOut.ts
- Location: `packages/app/src/lib/signOut.ts:57-62` (symbol: `signOut`); caller `packages/app/src/features/ProfileMenu.tsx:47-50`
- Explanation: `await api.logout(bodyToken ?? undefined).catch(() => {});` ignores any failure (offline, 5xx, timeout), then clears the in-memory store, broadcasts logout, and navigates to /login. On web the only credential is the HttpOnly refresh cookie, and it is cleared only by the server's response to /auth/logout.
- Root cause: Sign-out is best-effort on the network leg, with no retry and no user-visible warning.
- Impact: After a "signed out" click on a flaky or offline connection, the refresh cookie and server session remain valid. The next page load runs `SessionBootstrap` → `/auth/refresh` and silently signs the user back in. On a shared computer this is an account-exposure window.
- Verification: Code trace as above. `SessionBootstrap.tsx` calls `refreshSessionDetailed` on every load. `signOut.ts` comments confirm the failure is intentionally ignored.
- Remediation: If the logout call fails, warn the user ("sign-out not confirmed") and retry, or persist a "pending logout" marker so the next load retries /auth/logout before refreshing.
- Prerequisites: none
- Complexity: S
- Evidence: ```await api.logout(bodyToken ?? undefined).catch(() => {});\n  useSession.getState().clear();```
- **Remediation status:** RESOLVED-SRC — signOut: failed/5xx/408 revoke still signs out locally, toasts 'sign-out not confirmed' (9 locales) and sets tb.pendingRevoke marker; SessionBootstrap retries /auth/logout first on next load and skips refresh while pending; setSession clears marker. Body-token platforms (desktop/mobile) warn only. Untested.

#### FE-03 — Meeting chat and notes persist in localStorage across sign-out and user switch
- Severity: P3 | Status: Confirmed | Platform: web/desktop | Component: lib/callChat.ts, lib/callNotes.ts, lib/meetingArtifact.ts, lib/conversationPrefs.ts
- Location: `packages/app/src/lib/callChat.ts:182,186-190`; `packages/app/src/lib/callNotes.ts:119,123-127`; `packages/app/src/lib/meetingArtifact.ts:74-92`; `packages/app/src/lib/signOut.ts:41-66`
- Explanation: Meeting chat and shared notes are copied to localStorage under `bliss.chat.<callId>` and `bliss.notes.<callId>` as plaintext JSON, and the keys are not scoped to a user. `signOut()` clears no localStorage. There is no `localStorage.clear/removeItem` anywhere in the sign-out path. Other per-user prefs (`tb.conversation.prefs`, `tb.mail.prefs`, `tb.mail.source`) are not cleared either.
- Root cause: Local persistence was added for reload-resilience with no lifecycle tied to identity.
- Impact: On a shared browser profile, the next user (or anyone with disk access) can read earlier users' meeting chat and notes. The `QueryClient` cache is correctly cleared on identity change (`clearCacheOnIdentityChange.ts`), but these stores are not.
- Verification: `grep -rn removeItem packages/app/src` shows only unrelated keys (theme, meetingEndingNotice, locale). Nothing removes `bliss.chat.*`, `bliss.notes.*` or `tb.*prefs`.
- Remediation: On `signOut()` and on an identity change, delete `bliss.chat.*`, `bliss.notes.*`, `tb.conversation.prefs`, `tb.mail.*`, or scope the keys by userId and expire them.
- Prerequisites: none
- Complexity: S
- Evidence: ```const KEY = (callId: string) => `bliss.notes.${callId}`;```
- **Remediation status:** RESOLVED-SRC — userLocalData.purgeUserLocalData removes bliss.chat.*, bliss.notes.*, tb.conversation.prefs, tb.mail.prefs, tb.mail.source and resets live createLocalStore stores; run on signOut and on user change via clearCacheOnIdentityChange; owner key tb.localData.owner purges on takeover (legacy un-owned data adopted, not wiped). Untested.

#### FE-04 — Access JWT still sent in the WebSocket URL query (`?token=`)
- Severity: P3 | Status: Confirmed (client); Not verified (live edge logging) | Platform: web | Component: shared/ws-client + ws-gateway
- Location: `packages/shared/src/ws-client/WsClient.ts:350` (`const url = \`${this.opts.url}?token=${encodeURIComponent(token)}\``); `services/ws-gateway/internal/server/server.go:69` (comment: legacy `?token=` allowed by default); `services/ws-gateway/internal/server/server.go:193` registers `/ws-ticket`, but nothing in `packages/` or `apps/` references `ws-ticket`
- Explanation: The client authenticates the socket by putting the access token in the URL, because browsers cannot set headers on a WebSocket. The server side of the ticket mechanism exists (`/ws-ticket`), but the web client does not use it. The Caddy edge rule at `infra/caddy/Caddyfile.internal:60-73` redacts `token` in logs. A prior note says the running Caddy container needs a recreate to pick this up. I could not verify the running config.
- Root cause: SEC-01 migration incomplete (client side not started).
- Impact: The token is valid for about 15 minutes. Without the redaction it would appear in proxy and access logs and in `docker logs` on every reconnect. Exposure is limited to log readers and proxy hops.
- Verification: `grep -rn "ws-ticket\|wsTicket" packages apps --include=*.ts --include=*.tsx` returned nothing. Read WsClient.ts:350.
- Remediation: Fetch a single-use ticket from `/ws-ticket` and connect with `?ticket=`. Then set the gateway `rejectQueryToken` to true. Confirm the running Caddy has the redaction block.
- Prerequisites: gateway ticket endpoint (exists in source)
- Complexity: M
- Evidence: ```const url = `${this.opts.url}?token=${encodeURIComponent(token)}`;```
- **Remediation status:** PARTIAL — WsClient (web only, via runtime.tsx ticketUrl) POSTs /ws-ticket with bearer and dials ?ticket=; falls back to ?token= on any failure, backs off 10min if 404/non-JSON. Edge does not route /ws-ticket yet and WS_ALLOW_QUERY_TOKEN stays true; desktop/mobile unchanged: see handoff/W6-to-infra.md. Untested.

#### FE-05 — ApiClient.req ignores caller AbortSignals: no cancellation on unmount or navigation
- Severity: P3 | Status: Confirmed | Platform: web | Component: shared/api/core.ts
- Location: `packages/shared/src/api/core.ts:318-326` (symbol: `CoreTransport.req`); the only caller-signal users are `uploadAttachment` (client.ts:1684-1764) and `staticMap` (client.ts:~1852-1895)
- Explanation: `fetch(url, { ...init, headers, credentials, signal: controller.signal })` overwrites any `init.signal`. `req()` has no signal parameter at all, and the grep shows only `useStaticMap` forwards TanStack Query's `signal`.
- Root cause: Cancellation is not part of the transport contract.
- Impact: Unmounting a view or changing the query key does not abort in-flight GETs, so slow requests keep running and the replies are discarded. This is wasted load, not a correctness bug (React Query ignores stale results). I have no measurements.
- Verification: Read core.ts:318-326; `grep -rn "{ signal }" packages/app/src` returns one hit.
- Remediation: Accept `init.signal`, link it to the internal controller (`signal.addEventListener('abort', ...)`), and pass `({signal})` from `queryFn`s on heavy lists.
- Prerequisites: none
- Complexity: S-M
- Evidence: ```res = await fetch(`${base}${path}`, { ...init, headers, credentials: "include", signal: controller.signal });```
- **Remediation status:** RESOLVED-SRC — CoreTransport.req links caller init.signal to its timeout controller (caller abort rethrown as AbortError, not 408; pre-aborted short-circuits; listener cleaned up). conversations/channels/directory/unreadCounts/channelMessages accept {signal}; ChatsList, DMView, MembersList, AppShell, ChannelsList, ChannelView pass it. ~120 other queryFns can adopt incrementally. Untested.

#### FE-06 — Admin Panel (about 5.4K LOC) is statically imported into the public entry bundle; AdminApi signs out on any 403
- Severity: P3 | Status: Confirmed | Platform: web | Component: App.tsx, features/admin
- Location: `packages/app/src/App.tsx:66-67` (eager `AdminLogin`, `AdminDashboard` imports); `packages/app/src/features/admin/api.ts:106-109,155-158`
- Explanation: Every other authed route is `lazyRoute`, but the operator admin surface is imported eagerly, so every anonymous visitor downloads it. Separately, `AdminApi.request` treats both 401 and 403 as "session expired" and calls `onUnauthorized()`, so a legitimate permission denial on one admin endpoint logs the operator out.
- Root cause: The "eager for signed-out" rule was applied to /admin/* with no code-split.
- Impact: Larger first-load JS for all users (about 5.4K LOC of admin UI; the bytes were not measured on a current build). It also advertises the admin client surface. The 403 behaviour is a UX bug only.
- Verification: Read App.tsx:49-67 and api.ts. The stale repo-local `apps/web/dist` (2026-11-25, git-ignored, root-owned) has a single `index-*.js` of 809,146 bytes raw (228,417 gzip) plus 5 modulepreloads. I did not confirm this is what prod serves.
- Remediation: Use `lazyRoute()` for AdminLogin and AdminDashboard. Treat only 401 as session expiry; show an error on 403.
- Prerequisites: none
- Complexity: S
- Evidence: ```import { AdminLogin } from "./routes/AdminLogin";\nimport { AdminDashboard } from "./routes/AdminDashboard";```
- **Remediation status:** RESOLVED-SRC — AdminLogin/AdminDashboard now lazyRoute (route tree already in Suspense+RouteErrorBoundary); AdminApi signs out only on 401, 403 surfaces as an AdminApiError (request and download). Bundle-size effect not measured. Untested.

#### FE-07 — Dead or misleading client surface and stale comments (documentation drift)
- Severity: P3 | Status: Confirmed | Platform: web | Component: shared/api/client.ts, apps/web/src/main.tsx
- Location: `packages/shared/src/api/client.ts:786-798` (`i18nLanguages`, `i18nCatalog`); `packages/shared/src/api/billingClient.ts:117-199` (purchase quote/initiate/get/retry/confirm); `apps/web/src/main.tsx:77-79` ("billing-svc has no checkout flow yet")
- Explanation:
  - `GET /i18n/languages` and `GET /i18n/catalog` have no route in any service (`rg "i18n/languages|i18n/catalog" services rust-services` finds only the client). No caller exists either; i18n is bundled JSON under `packages/app/src/i18n/locales`. The doc comment claims "live from Google Cloud Translation (Redis-cached server-side)", which is false for this codebase.
  - The billing purchase methods hit real backend routes but no UI uses them (`grep billingInitiatePurchase|billingPurchaseQuote` returns no non-test callers). The checkout UI would need Razorpay Checkout.js, which the CSP `script-src 'self'` would block.
  - The main.tsx comment contradicts billingClient (a purchase API exists).
- Root cause: Features were removed or deferred and the client was left behind.
- Impact: Misleads maintainers and auditors and adds surface area. No runtime failure.
- Verification: Greps above.
- Remediation: Delete the dead methods or mark them experimental. Fix the comments.
- Prerequisites: none
- Complexity: S
- Evidence: ```i18nLanguages() { return this.req(this.cfg.authBase, "/i18n/languages", {}, I18nLanguagesDTO); }```
- **Remediation status:** PARTIAL — Removed dead i18nLanguages/i18nCatalog (no route, no callers) and their DTOs; fixed stale billing comment in main.tsx. Purchase quote/initiate/get/retry/confirm kept (real backend routes, owner may want them) and marked as having no UI. Decision: delete them or keep as typed contract.

#### FE-08 — Frontend quality gates not wired into the Jenkins Quality Gate
- Severity: P3 | Status: Confirmed | Platform: ci/web | Component: Jenkinsfile, apps/web/package.json
- Location: `Jenkinsfile:462-490`; `apps/web/package.json:6-11`; `Makefile:2078-2101`
- Explanation:
  - `apps/web` has 3 vitest files (`prodCsp.test.ts`, `resolveBase.test.ts`, `seoStatic.test.ts`) but no `"test"` script. Jenkins runs `npm run test --workspace=@taskboard/web --if-present`, so these never run. They guard the production CSP stripping and the SEO/noindex posture.
  - `scripts/check-locales.mjs` runs only under `make test`/`make check-i18n`. The Jenkinsfile never calls `make test`, `i18n:check`, `check-bundle-parity.mjs` or `scripts/ci/check-prod-csp.mjs` (grep of Jenkinsfile, Makefile.release and scripts/ci found no invocation).
  - Lint is a thin ruleset (see FE-10).
- Root cause: Gates were added piecemeal.
- Impact: A regression in the prod CSP or locale parity could ship without the pipeline failing. Today `node scripts/check-locales.mjs` passes (8 locales × 23 namespaces, 3159 keys).
- Verification: `grep -n "\"test\"" apps/web/package.json` returns nothing; grep of the Jenkinsfile as above.
- Remediation: Add `"test": "vitest run"` to apps/web. Add `node scripts/check-locales.mjs` and `node scripts/ci/check-prod-csp.mjs --dist` to the Quality Gate.
- Prerequisites: none
- Complexity: S
- Evidence: ```"scripts": { "dev": "vite", "build": "tsc -b && vite build", "preview": "...", "typecheck": "tsc --noEmit" }```
- **Remediation status:** PARTIAL — Jenkins quality gate now runs check-locales, check-migrations and check-prod-csp (source). apps/web already has a test script. The --dist CSP check is not wired (web build happens in a container without the Caddy files).

#### FE-09 — Message lists are neither virtualized nor memoized
- Severity: P3 | Status: Potential (static; no measurements) | Platform: web | Component: features/ChatThread.tsx, lib/useOlderMessages
- Location: `packages/app/src/features/ChatThread.tsx:532` (`groupMessages(messages).map(...)`); zero `React.memo` and no windowing library anywhere (`grep -rn "react-window|virtuoso"` returns only test setup)
- Explanation: Every loaded message renders as a full DOM subtree. "Load older" pagination appends more and nothing trims them. 254 useMemo/useCallback exist, but there is no `memo()` on row components. Largest files: CallRoom.tsx 1606 LOC, queryBridge.tsx 1176, ChatThread.tsx 936, DMView.tsx 884.
- Impact: Likely slow scrolling and typing in very long threads. Not measured.
- Verification: grep results above.
- Remediation: Window the message list (or cap the loaded window), memoize the row component.
- Prerequisites: none
- Complexity: M
- Evidence: ```groupMessages(messages).map(({ msg: m, day, grouped }) => {```
- **Remediation status:** NEEDS-DECISION — No virtualization library is a dependency. Row is a ~250-line inline closure in ChatThread (many handler props), so a memo extraction is not safe to do blind. Options: add @tanstack/react-virtual, cap loaded window, or extract MessageRow + stabilise callbacks. Recommended: measure first, then window.

#### FE-10 — ESLint ruleset is minimal
- Severity: P3 | Status: Confirmed | Platform: ci | Component: eslint.config.mjs
- Location: `eslint.config.mjs:30-50`
- Explanation: Only `react/no-danger` (error), `react-hooks/rules-of-hooks` (error) and `react-hooks/exhaustive-deps` (warn) are enabled. `typescript-eslint` is used as a parser only, with no plugin rules, so there is no `no-floating-promises`, `no-misused-promises` or `no-explicit-any`. 28 `eslint-disable-next-line react-hooks/exhaustive-deps` suppressions exist in non-test source. `warn` is not failing in CI.
- Impact: Unhandled promise rejections and stale-closure bugs are not mechanically caught. Mitigated by strict TS, a global rejection handler, and the near-absence of `any`.
- Verification: Read the config; `grep -rn eslint-disable packages/*/src | grep -v .test.`.
- Remediation: Enable `@typescript-eslint/no-floating-promises` and `no-misused-promises`. Make exhaustive-deps an error with justified exceptions.
- Prerequisites: none
- Complexity: M
- Evidence: ```rules: { "react/no-danger": "error", "react-hooks/rules-of-hooks": "error", "react-hooks/exhaustive-deps": "warn" }```
- **Remediation status:** PARTIAL — Added @typescript-eslint plugin with no-explicit-any and eqeqeq at 'warn' (no type info needed). Type-aware no-floating-promises/no-misused-promises not added: need parserOptions.projectService and a lint run to tune. Lint not run.

#### FE-11 — Member-analytics UI strings are hard-coded English; locale checker cannot see them
- Severity: P3 | Status: Confirmed | Platform: web | Component: features/member/MemberAnalytics*.tsx
- Location: `packages/app/src/features/member/MemberAnalytics.tsx:204-238`; `MemberAnalyticsParts.tsx:138,219,307,334-335`; `MemberAnalyticsCharts.tsx:10` (`WEEKDAYS = ["Mon",...]`)
- Explanation: Titles and hints such as "Activity Distribution", "Work Rhythm Insights", "Today's Work", "First Activity" and the weekday labels are literals. `check-locales.mjs` validates only catalogs against English, so these are invisible to it. The admin panel is English-only (about 117 literal attributes), which looks intentional.
- Impact: Non-English users see mixed-language analytics. UX only.
- Verification: Greps for `(title|hint|aria-label)="[A-Z]` in non-admin files.
- Remediation: Move to the `members` namespace. Use `Intl.DateTimeFormat` for weekday names.
- Prerequisites: none
- Complexity: S
- Evidence: ```title="Work Rhythm Insights"```
- **Remediation status:** RESOLVED-SRC — All member-analytics literals (cards, distribution, rhythm, patterns, today) moved to members.analytics.* in 9 locale dirs (check-locales passes: 8 locales + en); weekday names via Intl (weekdays.ts), peak hours via toLocaleTimeString. English text unchanged except plural-less 'Affected days: N'/'Active days...: N'. Untested.

#### FE-12 — Unknown /app/tasks/:view values render a task list instead of a 404, and a few inputs have `outline-none` without a visible focus style
- Severity: P3 | Status: Probable | Platform: web | Component: routes/Tasks.tsx, features/*Picker, MeetingRepeatField
- Location: `packages/app/src/routes/Tasks.tsx:167-175` (`: <AssignedBucket view={view} />`, with `BUCKET_VIEWS` defined at :21); `packages/app/src/features/MeetingRepeatField.tsx:20`, `InviteePicker.tsx:56`, `NewMeetingDialog.tsx:423,538`, `MeetingAddSection.tsx:133`, `ChannelPicker.tsx:64`, `CallRoster.tsx:100`, `OrgSwitcher.tsx:178`
- Explanation: `/app/tasks/anything` falls through to `AssignedBucket` with an unrecognised view string. A static check could not confirm what it filters to. Several inputs set `outline-none` without a `focus:` ring in the same class (some may style focus through the interpolated `${c.control}`; not verified).
- Impact: Minor UX and keyboard-accessibility risk.
- Verification: Read the cited lines.
- Remediation: Validate `view` against `BUCKET_VIEWS` and redirect to allocated. Add `focus-visible:` styles.
- Prerequisites: none
- Complexity: S
- Evidence: ```: <AssignedBucket view={view} />```
- **Remediation status:** RESOLVED-SRC — /app/tasks/:view validates against the 7 buckets, else shows a not-found state with link back (new tasks.tasksPage.notFound.* in all locales). Added focus-within ring to CallRoster and OrgSwitcher search labels; other cited inputs already get focus styles from tone classes (c.control/c.input). Untested.

#### FE-13 — Production bundle silently falls back to localhost for optional service bases
- Severity: P3 | Status: Confirmed (code); Not triggered (all VITE_* names are present in .env.prod) | Platform: web | Component: apps/web/src/main.tsx
- Location: `apps/web/src/main.tsx:80-83` (`billingBase ... ?? "http://localhost:8010"`, `integrationsBase ?? "http://localhost:8005"`); `apps/web/vite.config.ts:11-18` (`REQUIRED_ENV` excludes both)
- Explanation: `VITE_BILLING_BASE` and `VITE_INTEGRATIONS_BASE` are not required at build time. If either is unset, a PROD bundle is baked with a loopback URL that the production CSP strip then blocks, and the feature breaks silently. `VITE_STICKY_BASE` has no fallback and leaves `stickyBase` undefined (feature off).
- Impact: Latent misconfiguration trap. `.env.prod` currently defines all VITE_ names (names-only check).
- Remediation: Make the fallbacks dev-only (`import.meta.env.DEV`) or add the vars to `REQUIRED_ENV`.
- Prerequisites: none
- Complexity: S
- Evidence: ```billingBase: http(env.VITE_BILLING_BASE) ?? "http://localhost:8010",```
- **Remediation status:** RESOLVED-SRC — VITE_BILLING_BASE and VITE_INTEGRATIONS_BASE added to a single REQUIRED_ENV (apps/web/src/requiredEnv.ts) used by vite.config.ts (build fails) and main.tsx (runtime backstop); localhost fallbacks remain reachable in dev only. Web Dockerfile defaults and .env.prod.example already define both. Untested.

#### GO-04 — WS tickets not enabled in prod; access JWT travels in the /ws query string (and /presence, /turn-credentials always accept ?token=)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: ws-gateway auth
- Location: `services/ws-gateway/internal/server/handle_wsticket.go:97-130` (`authenticateWS`), `services/ws-gateway/internal/server/presence_http.go:11-18` (`extractToken`), `services/ws-gateway/internal/wsticket/config.go:67` (`AllowQueryToken: true` default)
- Explanation: The ticket mechanism is implemented but `WS_TICKET_KEYS` is not set in the running container (env names checked), so `POST /ws-ticket` answers 404 and clients use `/ws?token=<JWT>`. `AllowQueryToken` defaults to true. Independently of that flag, `extractToken` used by `/presence`, `/presence/query` and `/turn-credentials` falls back to `?token=` unconditionally.
- Root cause: Feature shipped dark; no enable step.
- Impact: Short-lived access JWTs appear in URLs: reverse-proxy/WAF/Coraza logs, browser history of non-WS calls, error logs. Caddyfile.internal redacts `token` in the Caddy log, but that only helps if the running Caddy container loaded it (not verified) and does not cover other hops.
- Verification: `docker inspect task-board-prod-ws-gateway-1 --format '{{range .Config.Env}}{{println .}}{{end}}' | cut -d= -f1 | grep WS_` returns only BROADCAST_GROUP_ID, GATEWAY_INTERNAL_TOKEN, MAX_CONNECTIONS, MAX_CONNS_PER_USER; `grep WS_TICKET .env.prod docker-compose.prod.yml` empty.
- Remediation: Provision `WS_TICKET_KEYS`, roll out clients, then set `WS_ALLOW_QUERY_TOKEN=false`. Make `extractToken` Authorization-header-only for HTTP routes.
- Prerequisites: client rollout
- Complexity: M
- Evidence: ```return strings.TrimSpace(r.URL.Query().Get("token"))   // presence_http.go extractToken fallback```
- **Remediation status:** MITIGATED — /presence and /turn-credentials no longer accept ?token=; /ws query token controllable via WS_ALLOW_QUERY_TOKEN; tickets NOT enabled in prod config. Uncompiled ticket code reviewed line by line.

#### GO-05 — notification-svc HTTP server has only ReadHeaderTimeout
- Severity: P3 | Status: Confirmed | Platform: backend | Component: notification-svc
- Location: `services/notification-svc/cmd/server/main.go` (`httpServer := &http.Server{... ReadHeaderTimeout: 10 * time.Second}`)
- Explanation: No ReadTimeout, WriteTimeout or IdleTimeout. messaging-svc, ws-gateway and region-bridge set all four; sticky-relay also only has ReadHeaderTimeout (not deployed).
- Root cause: Omission.
- Impact: Slow-body and idle keep-alive connections can pile up on the service (Caddy fronts it but does not buffer request bodies by default). Handlers use MaxBytesReader so memory per request is bounded; the exposure is connection/goroutine count.
- Verification: read the struct literal; compare with `messaging-svc/cmd/server/main.go:523-538`.
- Remediation: Add ReadTimeout 30s, WriteTimeout 30s, IdleTimeout 60s as in messaging-svc.
- Prerequisites: none
- Complexity: S
- Evidence: ```httpServer := &http.Server{ Addr: ..., Handler: handler, ReadHeaderTimeout: 10 * time.Second, }```
- **Remediation status:** RESOLVED-SRC — notification-svc server built via newHTTPServer with Read/Write/Idle/ReadHeader timeouts; test added.

#### GO-06 — ws-gateway presence query is not tenant-scoped
- Severity: P3 | Status: Confirmed | Platform: backend | Component: ws-gateway /presence/query
- Location: `services/ws-gateway/internal/server/presence_http.go:36-75` (`handlePresenceQuery`), `services/ws-gateway/internal/store/presence.go:310-349` (`OnlineAmong`)
- Explanation: The handler authenticates, then calls `OnlineAmong(ctx, body.UserIDs)` with caller-supplied IDs; `claims.OrgID` is used only in a log line. `OnlineAmong` checks `presenceKey(uid)`, which is keyed by user ID only.
- Root cause: Presence keyed by user, no org membership check on the query.
- Impact: Any authenticated user of any org can learn whether any user UUID is currently online (up to 500 per call). Requires knowing the UUID; low sensitivity but a cross-tenant information leak. (Cross-org meetings are a legitimate reason users might share IDs, which is why this is not higher.)
- Verification: read both functions.
- Remediation: Intersect requested IDs with users sharing an org with the caller (or filter by `IsOnlineInOrg`-style org presence keys).
- Prerequisites: none
- Complexity: S
- Evidence: ```online, err := s.store.OnlineAmong(r.Context(), body.UserIDs)   // claims.OrgID unused```
- **Remediation status:** RESOLVED-SRC — Same fix as SEC-A-10: presence query scoped to caller org.

#### GO-07 — Background goroutines in messaging-svc without panic recovery
- Severity: P3 | Status: Potential | Platform: backend | Component: messaging-svc cmd/server workers
- Location: `services/messaging-svc/internal/kafka/outbox.go` (`OutboxPoller.Run`), `services/messaging-svc/internal/api/calls_sweepers.go:39-50,200-211` (`RunCallSweeper`, `RunRingSweeper`), started via `trackedGo` in `cmd/server/main.go:241-247`
- Explanation: `trackedGo` runs the worker with no `recover`. The HTTP path has a recoverer, the Kafka consumers and extmail workers have recover blocks, notification-svc's outbox tick has one, and ws-gateway wraps goroutines in `safego`. These three loops do not. A panic in any of them terminates the whole pod (all in-flight HTTP requests, both consumers).
- Root cause: Inconsistent recovery policy.
- Impact: A data-dependent nil-deref in a sweeper (they process call rows and fan out events) would crash both replicas repeatedly, since the same rows are reclaimed after restart. No concrete panic path found.
- Verification: `grep -rn 'recover()' services/messaging-svc --include=*.go` lists mimeparse, extmail send/syncer, kafka/consumer, kafka/task_projection, api_helpers (HTTP only); none in outbox.go or calls_sweepers.go.
- Remediation: Wrap each tick in a recover that logs and increments a counter (pattern at notification-svc outbox `tick`).
- Prerequisites: none
- Complexity: S
- Evidence: ```trackedGo(apiSrv.RunCallSweeper)
trackedGo(apiSrv.RunRingSweeper)```
- **Remediation status:** RESOLVED-SRC — Background goroutines (outbox, call sweepers, trackedGo) wrapped with recover+log+Prometheus counter BackgroundPanicsTotal; recover test added.

#### GO-08 — Unbounded list queries on channel endpoints (ListChannels, ChannelMemberIDs) against a 10-connection pool
- Severity: P3 | Status: Potential | Platform: backend | Component: messaging-svc store
- Location: `services/messaging-svc/internal/store/channels_read.go:104-200` (`ListChannels`), `services/messaging-svc/internal/store/channels_membership.go:335-366` (`ChannelMemberIDs` -> `channelMemberIDsAll`), `services/messaging-svc/internal/store/store.go:83` (`poolCfg.MaxConns = 10`)
- Explanation: `GET /api/v1/channels` has no LIMIT (a paged variant `/channels/mine` exists) and runs a correlated unread count (`SELECT count(*) FROM channel_messages ... seq > last_read_seq`) plus a LATERAL last-message lookup per channel. `GET /channels/{id}/members` returns every member ID by design. Pool size is a hard-coded literal 10 per replica (not env-configurable); code comments record a previous incident of ~260 goroutines waiting on pgxpool.Acquire.
- Root cause: Legacy un-paged endpoints retained; fixed small pool.
- Impact: Heavy users or very large channels hold pooled connections longer and can starve the pool, delaying all requests on that replica. Not measured.
- Verification: read the SQL (no LIMIT, `WHERE c.org_id = $1`), `MaxConns = 10` literal.
- Remediation: Deprecate `/channels` in favour of `/channels/mine`, bound the unread count (cap at e.g. 100, `LIMIT` subquery), page the member list, make pool size an env setting.
- Prerequisites: client migration for pagination
- Complexity: M
- Evidence: ```poolCfg.MaxConns = 10
... WHERE c.org_id = $1
ORDER BY c.last_msg_at DESC NULLS LAST, c.created_at DESC`   // no LIMIT```
- **Remediation status:** RESOLVED-SRC — ListChannels/ChannelMemberIDs take optional limit/offset with finite default and X-Next-Offset header; response body shape unchanged. DB and handler tests added, UNTESTED.

#### GO-09 — notification-svc consumer shuts the whole service down on any non-poison batch error
- Severity: P3 | Status: Confirmed (behaviour) | Platform: backend | Component: notification-svc consumer
- Location: `services/notification-svc/internal/consumer/consumer.go:229-255` (`runBatch`), `:89-135`
- Explanation: Transient errors (begin tx failed, commit failed, DB blip) call `c.stop()`, which is main's `signal.NotifyContext` cancel, so the whole process (HTTP API, outbox publisher, push dispatcher) exits and relies on the container restart policy for redelivery. Both replicas share the same DB, so a DB blip restarts both at once. A genuinely persistent non-permanent error becomes a crash loop that also takes down the notifications HTTP API.
- Root cause: Fail-fast design instead of in-process retry with backoff (messaging-svc's consumers retry in-process with 1-30 s backoff).
- Impact: Short notification API outages during DB incidents; log/metric noise; no data loss (offset uncommitted).
- Verification: read `runBatch`.
- Remediation: Retry the batch in-process with backoff; reserve `stop()` for unrecoverable states.
- Prerequisites: none
- Complexity: M
- Evidence: ```poison, err := c.projectBatch(ctx, batch)
if err != nil { c.stop(); return }```
- **Remediation status:** RESOLVED-SRC — Consumer retries transient batch errors in place with capped backoff (preserves kafka-go reader position) instead of exiting; poison handling unchanged. Tests added.

#### OPS-13 — Production runs the Rust migration partially: CI for those images is not executed on GitHub and is not a deploy gate
- Severity: P3 | Status: Confirmed | Platform: ci | Component: rust-services.yml
- Location: `GH:rust-services.yml:8-10` (header: "NOT yet executed on GitHub runners"); `Makefile:497-499` (`RUST_DEFAULT_SERVICES`); `GH:deploy-prod.yml:40-43`
- Explanation: The six services prod runs from Rust (doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker; `.deploy/rust-active`) are built on the prod host from `rust-services/*/Dockerfile`. Their fmt/clippy/test/parity jobs live in a separate path-filtered workflow that the deploy does not wait on. Makefile comments state none of the Rust services is parity validated and fallback only covers build/health failure. Rust toolchain consistency: `rust-toolchain.toml` 1.100.0, toolchain Dockerfile base `rust:trixie@sha256:0b0e...` documented as 1.100.0 (not re-verified), Go 1.26 consistent across go.mod/CI/Dockerfile, Python 3.13 and Node 22(.13.0) consistent.
- Impact: Behavioural regressions in Rust services reach production without a green parity run.
- Remediation: Make `rust-services.yml` jobs required for the deploy (single aggregate gate) or run them in the existing CI workflow.
- Prerequisites: OPS-06
- Complexity: S
- Evidence: ```# STATUS: written alongside the code and NOT yet executed on GitHub runners.```
- **Remediation status:** MITIGATED — deploy-prod verify requires the Rust workflow to have succeeded whenever it ran for the SHA, mandatory with DEPLOY_REQUIRE_RUST_GATE=true; added per-service Rust suites. Rust workflows remain unexecuted on runners.

#### OPS-14 — Systemd unit templates and docs describe a different host (documentation drift); a verbatim install would fail
- Severity: P3 | Status: Confirmed | Platform: infra/docs | Component: infra/systemd, docs
- Location: `infra/systemd/blisswork-backup.service:3-8,27,30` (`/home/ubuntu/BlissWork/...`, `Requires=snap.docker.dockerd.service`); `infra/systemd/README.md:3` ("Units installed on the production VPS"); `docker-compose.prod.yml:260` ("Caddy is the ONLY service that publishes host ports" while postgres publishes 5432, livekit 7880/7881 and coturn publish too); `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md:551` ("per-service memory/CPU limits that track real usage"); `docs/OBSERVABILITY-ALERTS.md:7` (Prometheus "loaded 32 rules"); `docker-compose.prod.yml:556-562` (6144M limit)
- Explanation: On this VM the checkout is `/home/blisswork/projects/Bliss-Work/Bliss-Work`, Docker is the apt `docker.service` (snap unit inactive/absent), and the downloads/nginx mount path `/home/ubuntu/BlissWork/downloads` is root-owned. `Requires=snap.docker.dockerd.service` makes the unit unstartable here (installers `install-backup-timers.sh`/`install-reconcile-timers.sh` rewrite this, but have not been run, see OPS-01). The listed docs describe the old VPS or removed limits as current state.
- Impact: Operators following the docs conclude backups/alerts exist when they do not.
- Remediation: Mark the docs as host-specific with a dated "verified on" line; add a `make prod-verify-host` that checks timers/containers/firewall and fails loudly; fix the stale comments.
- Prerequisites: none
- Complexity: S
- Evidence: ```Requires=snap.docker.dockerd.service   (blisswork-backup.service:7)
Units installed on the production VPS.   (infra/systemd/README.md:3)```
- **Remediation status:** RESOLVED-SRC — Systemd units are templates (@REPO@, @BACKUP_KEY_FILE@), use docker.service, snap references removed; the installer renders and rejects /home/ubuntu, snap and unsubstituted placeholders. systemd-analyze not run.

#### OPS-15 — CI coverage and supply-chain gaps (lower severity)
- Severity: P3 | Status: Confirmed | Platform: ci | Component: ci.yml
- Location: `GH:ci.yml:80-90, 364-376` (Go lint/test matrices omit `sticky-relay` and `region-bridge`; `security-go` includes them); `ci.yml:607-641` (Trivy image scan `exit-code: "0"`, matrix omits telemetry-svc, sticky-svc, graph-gw and all Rust images); `ci.yml:657` (`go install ...govulncheck@latest`); `ci.yml:448-455` (`minio/minio:latest`, `minio/mc:latest`); `ci.yml:68` (`ruff format --check` non-blocking); no image signing/provenance (cosign) in Jenkinsfile or release flow
- Explanation: Verified from the files. A deployed Go service (sticky-relay is still the legacy image option) has vulnerability scan but no test/lint job; image CVEs are informational only.
- Impact: Regressions and base-image CVEs can ship; floating scanner/test image tags make CI non-reproducible.
- Remediation: Add the missing services to the matrices, make Trivy image scan blocking at CRITICAL for deployed images, pin `govulncheck`, MinIO and mc by version/digest.
- Prerequisites: none
- Complexity: S
- Evidence: ```matrix: service: [notification-svc, messaging-svc, ws-gateway, shared/kafkaauth, shared/internalauth]   # lint-go / test-go
exit-code: "0"   # Trivy image scan```
- **Remediation status:** PARTIAL — Added sticky-relay, region-bridge, shared Go modules; CRITICAL image scan blocks; govulncheck, MinIO and mc pinned; sticky-svc/telemetry-svc scanned. No cosign/provenance; ruff-format still non-blocking (owner decision).

#### OPS-16 — Hard 60-second health ceiling plus migrations at container boot can turn a slow migration into a failed deploy and rollback
- Severity: P3 | Status: Potential | Platform: backend/ci | Component: Makefile deploy_wait_healthy
- Location: `Makefile:381-383` (`HEALTH_TIMEOUT_MAX := 60`), `Makefile:1192-1200`, `Makefile:1022`
- Explanation: Each replica applies its pending migrations before reporting healthy; any migration (index build, backfill, e.g. telemetry `0015_rec_by_slot`) exceeding the clamp fails the gate even though it is progressing, and the rollback then runs against a half-migrated schema. The clamp cannot be raised by operators (`HEALTH_TIMEOUT` clamped down to 60).
- Remediation: Run migrations as a separate pre-roll step (one-off job, advisory-locked, with its own timeout and backup) and keep the 60 s gate for readiness only.
- Prerequisites: OPS-04
- Complexity: M
- Evidence: ```HEALTH_TIMEOUT_MAX   := 60```
- **Remediation status:** RESOLVED-SRC — Health ceiling is configurable: default 180 s, cap HEALTH_TIMEOUT_MAX=900 (was fixed 60 s); documented. Static-tested only.

#### OPS-17 — Floating or tag-only third-party images; `:latest` defaults in compose
- Severity: P3 | Status: Confirmed | Platform: infra | Component: docker-compose
- Location: `docker-compose.extmail.yml:30` (`clamav/clamav:stable`, running in prod, ~1 GB RSS); `docker-compose.prod.yml:1433-1618` (otel-collector, prometheus, pushgateway, redis-exporter, kafka-exporter, alertmanager, tempo, loki, grafana pinned by version tag but no digest); every app image uses `${IMAGE_TAG:-latest}`
- Explanation: Core infra images (postgres, redis, kafka, caddy base, nginx, livekit, coturn, node) are digest-pinned, which is good; the clamav image is mutable (signature updates are handled in-container, but the engine can change on any pull) and `:latest` is the fallback if `IMAGE_TAG` is unset outside the Makefile (the Makefile errors when `.deploy/last-good` is absent, so this only bites manual `docker compose` use).
- Remediation: pin clamav and observability images by digest; drop the `:-latest` defaults (use `:?`).
- Prerequisites: none
- Complexity: S
- Evidence: ```image: clamav/clamav:stable```

---
- **Remediation status:** PARTIAL — clamav digest-pinned; alpine tag bumped. Observability images still tag-only; first-party ${IMAGE_TAG:-latest} default kept (deploy tooling sets IMAGE_TAG; a ':?' would break ad-hoc runs).

#### PY-10 — Renewal run aborts on first unexpected exception; one poison membership blocks all later ones
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc renewal (dormant)
- Location: `services/billing-svc/app/renewal.py:383-394` (`run_due_renewals`), `app/jobs/run_renewals.py:27-46`
- Explanation: The loop has no per-membership try/except. `_due_memberships` orders by `(org_id, user_id)`, so a membership that raises deterministically (e.g. DB constraint error, ValueError from the ledger) prevents every membership after it from ever renewing on every run. `main()` also returns 0 even when some outcomes are failures.
- Root cause/Remediation: wrap each membership in try/except with rollback, log and continue; exit non-zero on any error.
- Impact: dormant until renewals are scheduled (PY-02). Prerequisites: none. Complexity: S
- Verification: reading.
- Evidence: ```for org_id, user_id in memberships: async with db_factory() as db: outcome = await run_renewal_for_membership(...)```
- **Remediation status:** RESOLVED-SRC — Renewal loop isolates each membership (try/except, outcome 'error'); run_renewals exits 1 if any errored so the failure is visible; later memberships still run.

#### PY-11 — Lock-order inversion between renewal and membership-commitment updates
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc renewal / membership_commitment (dormant)
- Location: `services/billing-svc/app/renewal.py:213` (locks `org_membership_billing` row, then `ledger._lock_or_create_account`), `app/membership_commitment.py:68-72, 120-135` (locks `billing_accounts` row, then UPDATEs the membership row)
- Explanation: T1 (renewal) locks membership row then account row; T2 (role change for the SAME member) locks account row then updates membership row. Opposite order -> Postgres deadlock, one transaction aborted (500 / failed renewal).
- Impact: rare, self-resolving error; dormant. Remediation: lock account first in renewal too. Prerequisites none. Complexity: S
- Verification: reading both lock sequences.
- Evidence: ```FROM org_membership_billing WHERE org_id = :o AND user_id = :u FOR UPDATE``` (renewal) vs ```SELECT balance FROM billing_accounts WHERE org_id = :o FOR UPDATE``` (commitment).
- **Remediation status:** RESOLVED-SRC — Renewal now locks the account row before the membership row, the same order as membership-commitment updates; test asserts the order.

#### PY-12 — Non-UUID path/query values reach uuid columns and surface as HTTP 500
- Severity: P3 | Status: Probable | Platform: backend | Component: task-svc routes, sticky-svc pins, billing-svc ledger/internal
- Location: `services/task-svc/app/routes/transitions.py:35,98,149,199` (`task_id: str`), `routes/reassign.py:62,176`, `routes/participants.py:60,218`, `routes/projects_write.py:44,139`, `routes/schedules.py:88,108`, `tasks_analytics.py` (`projectId` str); `services/sticky-svc/app/routes/pins.py:116` (`ack_delivery(task_id: str)` while sibling routes use `uuid.UUID`); `services/billing-svc/app/routes/balance.py:29-36` (`before`), `routes/internal.py:25-60` (org_id/user_id path params); error handlers in each `app/errors.py` register only HTTPException, RequestValidationError and a catch-all 500.
- Explanation: a malformed id is bound to a `uuid` column (e.g. `tasks.id uuid`, `sticky_pins.task_id uuid`), asyncpg raises DataError, the catch-all returns 500 and logs a traceback via `log.exception`. Sticky-svc already proves the intended pattern (`uuid.UUID` path type).
- Impact: noisy 5xx, error-rate alert pollution, log amplification by any authenticated client; no data exposure.
- Remediation: type path params as `uuid.UUID` (or add a handler mapping `DataError` 22P02 to 404/422).
- Prerequisites: none. Complexity: S
- Verification: static; handler list in `task-svc/app/errors.py:88-90`; `sticky-svc/migrations/001_init.sql:29` (`task_id uuid`).
- Evidence: ```async def ack_delivery(task_id: str, principal: Principal = PrincipalDep) -> Response:```
- **Remediation status:** RESOLVED-SRC — Malformed ids no longer 500: billing and sticky ack_delivery take uuid.UUID (422); task-svc maps asyncpg 22P02 to 422 in a DBAPIError handler (route signatures left as str to avoid churn). Tests added (not run).

#### PY-13 — Integrations OAuth callback keeps a DB transaction open across IdP token exchange and userinfo calls (Python path not live)
- Severity: P3 | Status: Probable | Platform: backend | Component: integrations-svc routes/oauth.py
- Location: `services/integrations-svc/app/routes/oauth.py:90-156` (state row read/deleted under `session()`; `exchange_code` + `fetch_identity` at :149-150, each `retry_async(attempts=3)` with 10s timeout)
- Explanation: the pooled connection (pool 5+5) and the open transaction (state DELETE uncommitted) span up to ~60s of outbound HTTP on a public (unauthenticated, state-gated) endpoint. The refresh worker in the same service explicitly avoids this pattern (its Phase A/B/C split), so the callback is inconsistent with the service's own design.
- Impact: connection starvation if several users connect during an IdP slowdown. Remediation: consume state and commit, then exchange, then a second short transaction (as in refresh_worker). Prerequisites none. Complexity: S.
- Verification: reading. Evidence: ```tokens = await oauth.exchange_code(cfg, code, verifier or "", redirect_uri)``` inside `async with session() as db:`.
- **Remediation status:** RESOLVED-SRC — OAuth callback consumes the state and commits before the token exchange/userinfo calls, then persists the connection in a second short session; no session held across IdP HTTP. Unit test with fake sessions added (not run).

#### PY-14 — Webhook stores the full Razorpay payload (payer PII) in `credit_purchases.gateway_last_event`, overwritten on every delivery including replays
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc razorpay_webhook (latent)
- Location: `services/billing-svc/app/routes/razorpay_webhook.py:122-125`
- Explanation: `json.dumps(payload)` of the whole event (Razorpay payment entities include payer email/contact and instrument detail) is written in clear text, before any status check, so even no-op duplicates rewrite it. No retention/encryption (other services encrypt columns via `crypto.cryptor`).
- Remediation: store only event id/type/payment id/status/amount; or encrypt; keep first event. Prerequisites none. Complexity: S.
- Verification: reading. Evidence: ```text("UPDATE credit_purchases SET gateway_last_event = :ev WHERE id = :id"), {"ev": json.dumps(payload), ...}```
- **Remediation status:** RESOLVED-SRC — Webhook stores a redacted event (id/type/payment id/status/amount) in gateway_last_event instead of the full payload, and no longer overwrites it on replays of a final row.

#### PY-15 — Hard-coded individual's e-mail address as fallback support recipient
- Severity: P3 | Status: Confirmed | Platform: backend | Component: email-worker (Python path not live)
- Location: `services/email-worker/app/worker.py:64` (`SUPPORT_REQUEST_RECIPIENT`, used at :493)
- Explanation: a named person's address at an external domain is compiled into the worker as the destination if an event lacks `recipient`; support requests (user-written content) would be mailed to that person. Value not reproduced here.
- Remediation: move to settings (`support_contact_email` already exists in config) and fail the event rather than mail a default. Prerequisites none. Complexity: S.
- Verification: `grep -rnE '[A-Za-z0-9._-]+@[A-Za-z0-9.-]+\.(com|in)' services/*/app` -> sole hit.
- Evidence: ```SUPPORT_REQUEST_RECIPIENT = "<personal address>"```
- **Remediation status:** RESOLVED-SRC — Python email-worker: hard-coded fallback address removed; an event without a valid recipient is rejected with a clear error log. auth-svc requires SUPPORT_REQUEST_RECIPIENT (see SEC-A-08).

#### PY-16 — Dead, duplicated `_drain_once_legacy` outbox code in three services (and copy-paste of outbox/migration runners)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: task-svc/outbox.py:219, sticky-svc/outbox.py:188, billing-svc/outbox_poller.py:186 (also auth-svc/events/poller.py:193)
- Explanation: ~100-150 lines each, referenced by no caller or test (`grep -rn _drain_once_legacy` -> only the definitions). The comment blocks inside diverge between copies (task-svc/sticky-svc/billing). `run_migrations` is copy-pasted in 7 service `db.py` files; outbox pollers copy-pasted in 4. Drift risk when the shared `outbox_dlq` library is fixed.
- Remediation: delete legacy methods; factor the poller into `services/shared`. Complexity: M. Prerequisites none.
- Verification: grep above. Evidence: ```async def _drain_once_legacy(self) -> int:```
- **Remediation status:** RESOLVED-SRC — Dead _drain_once_legacy removed from auth, billing, task and sticky pollers (integrations/telemetry had none to remove).

#### PY-17 — paise->rupees conversion uses float division in three places before Decimal comparison
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc
- Location: `app/routes/razorpay_webhook.py:77`, `app/routes/purchase_resolution.py:169`, `app/reconciliation.py:319`
- Explanation: `str(int(paise) / 100)` then `Decimal(str(...))*100` in `purchase_settlement.validate_paid_amount`. For amounts below ~1e13 paise the round trip is exact, so this is currently correct, but it is fragile, triplicated, and `str()` of large floats switches to exponent notation. `validate_paid_amount` can take integer minor units directly.
- Remediation: pass integer paise and compare to `expected_cents` without any division. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```paid_amount = str(int(payment["amount"]) / 100)```
- **Remediation status:** RESOLVED-SRC — paise<->rupee conversion uses Decimal (scaleb(-2)) everywhere (webhook, resolution, settlement, reconciliation); no float division left. Tests added (not run).

#### PY-18 — Idempotency-Key replay does not verify the request matches the stored purchase
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc routes/purchases.py
- Location: `services/billing-svc/app/routes/purchases.py:88-97, 142-150`
- Explanation: A second `POST /purchases` with the same key but different `credits` returns the original purchase (no 409/422). A client bug or key reuse could cause the user to pay a different amount than the quote displayed to them.
- Remediation: store a request hash with the key and reject mismatches (as task-svc already does with its canonical-body hash, `tasks_write.py:40-46`). Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```existing = await _existing_by_key(db, principal.org_id, key)  ... return _row_to_response(row)``` with no comparison to `body.credits`.
- **Remediation status:** RESOLVED-SRC — Idempotency-Key replay now compares the request to the stored purchase and answers 409 on mismatch instead of returning an unrelated purchase.

#### PY-19 — Platform-operator pricing update accepts any JSON for any known key; keys the code reads cannot be changed via the API
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc routes/pricing.py
- Location: `services/billing-svc/app/routes/pricing.py:16-23, 47-85`; `app/schemas.py:58-59` (`value: object`)
- Explanation: `member_monthly_credits=-5` or a string is stored; `monthly_cost_for_role` then `int()`s it (negative cost -> `projected_total` lowered, renewal skips debit since `cost > 0` false). Conversely `credit_uplift_pct`, `credit_gst_pct`, `grace_period_days`, `first_purchase_min_credits`, `low_balance_threshold_credits`, `fx_rate_cache_ttl_seconds` are read by code but absent from `_KNOWN_KEYS` (DB-only edits, no audit event).
- Remediation: per-key typed/range validation; add the missing keys with validation and audit. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```class UpdatePricingRequest(BaseModel): value: object```
- **Remediation status:** RESOLVED-SRC — Pricing update validates each key with its own validator (type/range) and extends the known-key set to the keys the code reads; invalid values are 422.

#### PY-20 — AEIV event retry back-off in `process_event` ignores `retry_count`; failed events retried forever
- Severity: P3 | Status: Confirmed | Platform: backend | Component: auth-svc billing/events.py (business logic only)
- Location: `services/auth-svc/app/billing/events.py:117-121` (constant `min(3600, 30 * 2 ** 3)` = 240s), `:496-512` (`_backoff` uses `min(rc,7)` but only when `process_event` returns FAILED), `process_pending` orders by `event_id`
- Explanation: the inline failure path always schedules +240s regardless of attempts; `_backoff` later overwrites with a growing delay but there is no terminal/dead state: `failed` rows are retried every up to 3600s indefinitely and only logged `billing_event_stuck` at rc>=5.
- Remediation: use retry_count in the first path; add a dead-letter status after N attempts with an alert. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```"t": n + timedelta(seconds=min(3600, 30 * 2 ** 3))```
- **Remediation status:** MITIGATED — Inline failure path now uses retry_count (30 s*2^n, cap 1 h); after 10 attempts the event is parked (retried daily, billing_event_parked error log). No terminal status: the CHECK constraint has none and a new value needs an owner-approved migration.

#### PY-21 — Order-creation advisory-lock connection can leak, and a failed unlock returns a still-locked session to the pool
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc purchase_order_orchestration.py
- Location: `services/billing-svc/app/purchase_order_orchestration.py:33-51` (`_claim_order_lock`: no try/finally around `get_raw_connection`/`fetchval`), `:54-75` (`_release_order_lock`)
- Explanation: if `fetchval` raises, `conn` is never closed (connection leak until GC). The docstring claims Postgres frees the lock "the moment its backend connection terminates", but `conn.close()` returns the connection to the SQLAlchemy pool (it is not terminated), so an unlock that fails without killing the connection leaves a session-level advisory lock held on a pooled connection; later `pg_try_advisory_lock` from other connections for that purchase returns false (`409 retry in progress`).
- Impact: very low probability (unlock failure normally means a dead connection which pre-ping discards); dormant (Razorpay off). Remediation: wrap in try/finally; on unlock failure `await conn.invalidate()`. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```acquired = await apg.fetchval("SELECT pg_try_advisory_lock(hashtext($1))", ...)``` with no exception handling before `return conn`.
- **Remediation status:** RESOLVED-SRC — Advisory-lock claim wrapped in try/finally; a failed unlock invalidates the pooled connection (backend closed, lock dropped) instead of returning it still locked. Docstring corrected.

#### PY-22 — Migration runner re-executes any migration whose file content changed after apply
- Severity: P3 | Status: Confirmed | Platform: backend/infra | Component: db.py `run_migrations` (all services)
- Location: `services/billing-svc/app/db.py:run_migrations` (same in task-svc, others): `previous != checksum` -> logs a warning and runs the file again
- Explanation: editing an applied migration silently re-runs it on the next boot. For billing-svc, an edit to 0010/0011/0012 after 0014 dropped the donation tables would re-create them (the 0014 checksum is unchanged so it will not run again). Same hazard for non-idempotent data migrations anywhere. Task-svc also has two files with prefix `003_` (`003_column_encryption.sql`, `003_rls.sql`), ordered lexically.
- Remediation: refuse to boot (or require an explicit env override) on a changed checksum. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```if previous is not None: log.warning("migration_file_changed_after_apply", ...)``` then `await apg.execute(sql)`.
- **Remediation status:** RESOLVED-SRC — Runners compare stored checksums and refuse to start on a changed applied migration unless MIGRATIONS_ALLOW_CHANGED_CHECKSUM=true (MigrationChecksumError). RISK: drifted prod ledgers will block boot until pre-checked or overridden once. || W9: W9 changed the default to non-strict (see DB-10).

#### PY-23 — telemetry rollup filters events with a non-sargable expression (Python path not live)
- Severity: P3 | Status: Potential | Platform: backend | Component: telemetry-svc jobs/rollup.py
- Location: `services/telemetry-svc/app/jobs/rollup.py:129-139` (`WHERE (occurred_at AT TIME ZONE '{_TZ}')::date = :day`)
- Explanation: wrapping the column defeats any btree on `occurred_at`; the nightly job scans `activity_events` (90-day retention). `_TZ` is service config (not request input), so no injection. Remediation: compare `occurred_at >= :day_start AND < :day_end` computed as in `_SESSION_ROLLUP`. Complexity: S. Prerequisites none. No performance numbers claimed.
- Verification: reading; also whether the Rust rollup (live) shares this is not checked.
- Evidence: ```WHERE (occurred_at AT TIME ZONE '{_TZ}')::date = :day```
- **Remediation status:** RESOLVED-SRC — Rollup day filter is a half-open range on the bare occurred_at column (sargable) with DST-correct end bound; SQL-shape test added. Python path only.

#### RS-06 — `rust-services/tmp/` (17 tracked files) is test side-effect output committed by accident and not git-ignored
- Severity: P3 | Status: Confirmed | Platform: backend/ci | Component: rust-services/tmp, crates/bliss-kafka/tests/broker.rs
- Location: `rust-services/tmp/*.txt` (17 files, 881 bytes total, added in `dd0a302e`); writer: `rust-services/crates/bliss-kafka/tests/broker.rs:319`
- Explanation: the files are one-line benchmark results ("BENCHMARK: Batch size 500: 1160.72 ms (431 msg/s)", "Redis ZADD+TRIM ops: 3445 ops/s", "Speedup: 3.19x") produced by ignored broker/redis tests that `std::fs::write("/work/tmp/kafka_benchmark_results_{}.txt")` into the bind-mounted repo. No secrets. `.gitignore` has no `/tmp/`.
- Root cause: tests write into the working tree; the cleanup commit swept untracked files in.
- Impact: repo noise; numbers are single-run measurements on a shared VM and could be mistaken for benchmarks. No runtime impact.
- Verification: `git ls-files rust-services/tmp`; `grep -rn kafka_benchmark rust-services/crates`.
- Remediation: `git rm -r rust-services/tmp`, add `/tmp/` to `rust-services/.gitignore`, make the tests write under `std::env::temp_dir()`.
- Prerequisites: none
- Complexity: S
- Evidence: ```std::fs::write(format!("/work/tmp/kafka_benchmark_results_{}.txt", size), &result).ok();```
- **Remediation status:** RESOLVED-SRC — Deleted the 17 tracked rust-services/tmp/*.txt, added /tmp/ to rust-services/.gitignore, removed the std::fs::write('/work/tmp/...') lines from crates/bliss-kafka/tests/broker.rs and crates/bliss-redis/tests/live.rs (results already go to stderr via eprintln). Untested.

#### RS-07 — Stale "STATUS: written without a compiler; never compiled or executed" headers in code that is compiled and serving prod
- Severity: P3 | Status: Confirmed | Platform: backend | Component: email-worker, telemetry-svc, sticky-svc, integrations-svc, shared crates
- Location: e.g. `rust-services/email-worker/src/kafka_loop.rs:15`, `worker.rs:26`, `lettre_transport.rs:17-18`; count per dir: email-worker 22 files, telemetry-svc 22, sticky-svc 4, integrations-svc 3, crates 5 (grep `never compiled|written without a compiler`)
- Explanation: these module headers claim the code was never compiled/executed and that real SMTP STARTTLS handshake is "NOT yet exercised". The image is built `--locked` and running, and logs show `smtp_sent` / `password_reset_email_sent` at 2026-12-02 10:48 UTC via the Rust worker.
- Root cause: source-only-mode annotations never removed after the compile gate went green.
- Impact: misleading to reviewers/auditors; undermines trust in which modules are actually validated. Documentation drift only.
- Verification: `grep -rn 'never compiled\|written without a compiler' rust-services --include=*.rs`; `docker logs task-board-prod-email-worker-1`.
- Remediation: replace with accurate per-module validation status (unit / integration / parity) or delete.
- Prerequisites: none
- Complexity: S
- Evidence: ```//! STATUS: written without a compiler; never compiled or executed.  (email-worker/src/kafka_loop.rs:15)```
- **Remediation status:** RESOLVED-SRC — Replaced the stale 'never compiled' header with an accurate compiled-but-HEAD-may-differ note in 54 src files of email-worker, sticky-svc, telemetry-svc, integrations-svc, bliss-kafka, bliss-http-metrics (verified each is a declared module). Kept on tests/, bliss-outbox-worker, bliss-http-metrics/size.rs (not compiled), source-only svcs, TLS note in bliss-redis, lettre_transport.

#### RS-08 — Background-worker liveness is not part of readiness; panics are unwind-and-die-silently
- Severity: P3 | Status: Potential | Platform: backend | Component: sticky-svc, telemetry-svc, integrations-svc (consumer/outbox/refresh tasks)
- Location: `rust-services/sticky-svc/src/app.rs:213-232` (`readyz`), `sticky-svc/src/main.rs:150-160`, `sticky-svc/src/workers.rs:72,376`; same pattern `telemetry-svc/src/consumer.rs:99-135`, `integrations-svc/src/workers.rs:140,493`; `Cargo.toml` `[profile.release]` has no `panic` key (default unwind)
- Explanation: consumers/outbox are `tokio::spawn`ed and their `JoinHandle`s are only `.await`ed at shutdown; no `is_finished()`, no `catch_unwind`, no supervisor. `/readyz` (the container healthcheck) only runs `SELECT 1` with a 3 s timeout. A panic inside a worker task (e.g. in a dependency, since the workspace itself has none in non-test code) would kill that task while the container stays "healthy".
- Root cause: legacy parity (Python had equivalent behaviour) plus no supervisor in the shared worker crate.
- Impact: low likelihood (0 unwrap/expect/panic in non-test code), but consequence is silent stop of Kafka consumption (sticky pins, telemetry rows) or outbox publishing, detectable only via the `kafka_consumer_*` stuck gauges / alerts, not the health check.
- Verification: `grep -n 'is_finished\|catch_unwind' rust-services/{sticky-svc,telemetry-svc,integrations-svc}/src` → none; read readyz.
- Remediation: have each worker loop update a heartbeat (email-worker already has `health.rs` heartbeats), include it in `/readyz`, or abort the process (`panic = "abort"` + restart policy) on worker exit.
- Prerequisites: none
- Complexity: S
- Evidence: ```let server_result = server.await...; let _ = shutdown_tx.send(true); if let Err(error) = consumer.await {```  (handles awaited only after the server stops)
- **Remediation status:** RESOLVED-SRC — New bliss_kafka::liveness (Heartbeat, check_all, spawn_supervised). sticky/telemetry/integrations: each consumer/outbox/refresh/sweeper/roller ticks a heartbeat; /readyz returns 503 if silent or ended; a worker panic is logged, counted (worker_panics_total), flips readiness; WORKER_EXIT_ON_PANIC=1 exits. Untested.

#### RS-09 — 250 ms Redis budgets plus a single shared connection that is dropped on any timeout turn VM stalls into 503s / fail-open
- Severity: P3 | Status: Confirmed (code) / observed in logs | Platform: backend | Component: crates/bliss-redis, bliss-auth, telemetry-svc ratelimit
- Location: `rust-services/crates/bliss-redis/src/lib.rs:63-64` (default connect/response 250 ms), `:147-170` (`connection()` holds `self.conn.lock().await` across the connect attempt), `:172-190` (`run`: any error/timeout → `forget()`); `sticky-svc/src/config.rs:122-123`
- Explanation: one `MultiplexedConnection` behind a tokio Mutex. While reconnecting, the lock is held for up to the 250 ms connect timeout, so concurrent callers serialize behind failed connects during an outage (latency ≈ N × 250 ms). Any command that exceeds 250 ms drops the shared connection for everyone. The authz guard and rate limiter use this client.
- Impact (observed, last 72 h, per replica): telemetry-svc-1 logged 37× "telemetry rate limit store unavailable; failing open" and 3× `authentication rejected ... 503 redis_unreachable`; sticky-svc-1 4× `redis_unreachable` 503. So a Redis hiccup on this VM currently produces user-visible 503s on authenticated requests (auth fails closed) and disables rate limiting (fails open). Rates are low.
- Verification: read lib.rs 40-190; `docker logs --since 72h task-board-prod-telemetry-svc-1 | grep -c 'failing open'`.
- Remediation: raise response timeout to ≥1 s for authz/revocation lookups (or tolerate with a short stale cache), do not hold the mutex across connect (use a `OnceCell`/`ArcSwap` + single-flight reconnect), only reset the connection on I/O errors not on slow replies.
- Prerequisites: none
- Complexity: M
- Evidence: ```connect_timeout: Duration::from_millis(250), response_timeout: Duration::from_millis(250),```
- **Remediation status:** MITIGATED — bliss-redis: defaults 250->1000 ms (REDIS_CONNECT_TIMEOUT_MS/REDIS_RESPONSE_TIMEOUT_MS), shared connection kept on a slow reply/server error (dropped on broken socket or 3 timeouts in a row), 250 ms fail-fast cooldown after a failed connect. sticky/integrations/task rate limiters use guard(). ConnectionManager not used (not in use before, no new crates).

#### RS-10 — Graceful shutdown has no deadline; compose gives the Rust services the default 10 s stop window
- Severity: P3 | Status: Potential | Platform: backend/infra | Component: sticky-svc, telemetry-svc, integrations-svc (axum `with_graceful_shutdown`)
- Location: `rust-services/sticky-svc/src/main.rs:157-175`; `docker-compose.prod.yml` (only one `stop_grace_period: 20s`, line 1401); `docker inspect` StopTimeout nil for the Rust containers
- Explanation: `axum::serve(...).with_graceful_shutdown(shutdown_signal())` waits for every open connection with no timeout; after it returns the code awaits consumer then outbox then `db.close()`. Docker SIGKILLs at 10 s. doc-converter, by contrast, bounds drain to 8 s (`server.rs` `DRAIN`).
- Impact: a long in-flight request or keep-alive client turns every deploy into a SIGKILL: consumer group not left cleanly (rebalance waits up to `session.timeout.ms`=10 s), outbox lease must expire before another replica drains. Duplicates are tolerated (at-least-once + leases) so no data loss expected; availability blip only.
- Verification: read main.rs; `grep -n stop_grace_period docker-compose.prod.yml`.
- Remediation: wrap `server` in `tokio::time::timeout(8s)`, or set `stop_grace_period`.
- Prerequisites: none
- Complexity: S
- Evidence: ```.with_graceful_shutdown(shutdown_signal()); let server_result = server.await.map_err(...)```
- **Remediation status:** PARTIAL — sticky/telemetry/integrations: HTTP graceful drain capped at 8 s after SIGTERM, each worker join capped at 8 s (liveness::drain_deadline/join_bounded). stop_grace_period (30s) for the Rust services is W1's: handoff/W5-to-W1.md. email-worker/sticky-relay shutdown not reviewed.

#### RS-11 — Rust auth-svc promotion guard exists only in the Makefile; not in the binary and not wired into Jenkins
- Severity: P3 | Status: Confirmed | Platform: ci/infra | Component: Makefile, scripts/ci/check-rust-first.sh, docker-compose.rust.d/auth-svc.yml
- Location: `Makefile:461-473`; `scripts/ci/check-rust-first.sh`; `docker-compose.rust.d/auth-svc.yml`; `Jenkinsfile` (no reference)
- Explanation: the Makefile `$(error ...)` at parse time blocks auth-svc as Rust until `docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt` exists. `grep RUST_AUTH rust-services/auth-svc/src` finds nothing, and `check-rust-first.sh` is referenced by the Makefile comment and its own test but not by `Jenkinsfile`. The Rust auth-svc does reproduce much legacy behaviour (35k lines, 298 tests) but its own guard doc says it lacks AEIV subscription lifecycle/deletion safety.
- Impact: `docker compose -f docker-compose.prod.yml -f docker-compose.rust.d/auth-svc.yml up` (manual) bypasses the guard and swaps in an auth service that "would GRANT ACCESS Python denies" per the Makefile note (doc claim, not verified by me). Process control only, no exploit path from outside.
- Verification: `grep -rn 'RUST_AUTH' rust-services/auth-svc/src` → none; `grep -n check-rust-first Jenkinsfile` → none.
- Remediation: make the Rust auth-svc binary refuse to start in production without an explicit approval env/flag; run `check-rust-first.sh` in the Jenkins pipeline.
- Prerequisites: none
- Complexity: S
- Evidence: ```ifneq ($(filter $(RUST_BLOCKED_SERVICES),$(RUST_SERVICES) $(RUST_DEFAULT_SERVICES) $(RUST_ACTIVE_NOW)),) $(error RUST AUTH-SVC GUARD: ...```
- **Remediation status:** PARTIAL — check-rust-first.sh (auth-svc promotion guard) and its self-test now run in Jenkins and ci.yml. The Rust binary refusing to start without approval is Rust-owner work, not done.

#### RS-12 — Support-request recipient is a hard-coded individual's mailbox (fallback in email-worker, fixed in auth-svc)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: email-worker, auth-svc (Rust and legacy Python)
- Location: `rust-services/email-worker/src/worker.rs:72` (used at `:446` as fallback), `rust-services/auth-svc/src/routes/super_admin.rs:33` (`SUPPORT_RECIPIENT`); same in `services/email-worker/app/worker.py:64`, `services/auth-svc/app/routes/support.py:29`
- Explanation: support requests (user free text) are routed to a named person's address compiled into the binary; email-worker only uses it when the event lacks `recipient`, but auth-svc has no configuration for it.
- Impact: not secret, but a business-continuity and PII-in-source issue: changing recipient requires a rebuild/redeploy of two services; support mail depends on one mailbox.
- Verification: `grep -rn 'consultrnr.com' services rust-services --include=*.rs --include=*.py`.
- Remediation: make it an env setting (`SUPPORT_CONTACT_EMAIL` already exists in email-worker settings) and use a role mailbox.
- Prerequisites: none
- Complexity: S
- Evidence: ```pub const SUPPORT_REQUEST_RECIPIENT: &str = "<individual's address>";```
- **Remediation status:** PARTIAL — Rust email-worker: hard-coded mailbox removed; SUPPORT_REQUEST_RECIPIENT setting, event recipient wins, none configured -> error log + transient failure (retry then DLQ), nothing sent. Rust auth-svc: constant removed, recipient only if configured. Legacy Python copies + compose/.env pass-through handed off.

#### RS-13 — CORS accepts `Origin: null` / `file://` / `app://` with `Allow-Credentials: true` in production (legacy parity)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: sticky-svc, integrations-svc, telemetry-svc
- Location: `rust-services/sticky-svc/src/middleware.rs:316-335` (`allowed_origin`), `:340`; `integrations-svc/src/middleware.rs:361`; `telemetry-svc/src/http_layer.rs:438,451`
- Explanation: `origin == "null" || starts_with("app://") || starts_with("file://")` is accepted in all environments and credentials are allowed. Rust code reads only `Authorization: Bearer` (no cookie auth: `verify_bearer` in `crates/bliss-auth/src/authenticate.rs:89-100`), so a cross-origin page still needs a stolen bearer token; the Python legacy has the same policy (`services/sticky-svc/app/main.py:114-117`). This is for the Electron/file shells.
- Impact: low; sandboxed iframes (`null` origin) can make credentialed cross-origin reads, but with bearer-only auth there is no ambient credential to abuse. Listed for the web/desktop auditors' CORS inventory.
- Verification: read the three middleware files.
- Remediation: drop `Allow-Credentials` for the services that do not use cookies; restrict `null` to explicit desktop builds.
- Prerequisites: confirm no cookie-auth path exists in the gateway (Caddy)
- Complexity: S
- Evidence: ```if origin == web_origin || origin == "null" || origin.starts_with("app://") || origin.starts_with("file://") { return true; }```
- **Remediation status:** NEEDS-DECISION — Packaged desktop renderer sends Origin: null (apps/desktop, Go cors_desktop.go SEC-B-10), so unconditional rejection would break it. Added CORS_ALLOW_DESKTOP_ORIGINS (default true = unchanged; false rejects null/file:///app:// everywhere) in sticky/integrations/telemetry via bliss-config. Owner: set false if no desktop clients.

#### RS-14 — Latent secret exposure via `#[derive(Debug)]` on credential-bearing config structs
- Severity: P3 | Status: Potential | Platform: backend | Component: email-worker, integrations-svc
- Location: `rust-services/email-worker/src/config.rs:15` (`#[derive(Clone, Debug)] Settings` with `smtp_password: String` at `:42`); `rust-services/integrations-svc/src/creds.rs:20-26,29-36` (`ServerCreds`, `AppCredentials` with client secrets, `derive(Debug)`)
- Explanation: unlike `SecurityConfig`, `SecretUrl`, `Dek`, `BlindIndexKey` which have redacting `Debug` impls, these derive it. I found no current `{:?}`/`?settings`/`?creds` logging of them (grep of tracing macros in non-test code), so nothing leaks today.
- Impact: a future `tracing::info!(?settings)` or error `{:?}` would write the SMTP password / OAuth client secrets into container logs.
- Verification: `grep -nE '\?(creds|cfg|config|settings)\b' non-test code` → no hits.
- Remediation: wrap secrets in a redacting newtype (the workspace already depends on `zeroize`).
- Prerequisites: none
- Complexity: S
- Evidence: ```#[derive(Clone, Debug)] pub struct Settings { ... pub smtp_password: String, ...```

---
- **Remediation status:** RESOLVED-SRC — Hand-written redacting/opaque Debug for email-worker Settings, integrations ServerCreds/AppCredentials/Config, telemetry Config and bliss-redis RedisConfig (url redacted), each with a test. Not done: source-only auth-svc/other Settings structs still derive Debug.

#### SEC-A-06 — Purge job does not delete `invite_batches` rows for a purged org (data retention gap)
- Severity: P3 | Status: Confirmed | Platform: backend/db | Component: auth-svc purge
- Location: `services/auth-svc/app/jobs/purge_orgs.py:70-` (symbol: `PURGE_STATEMENTS`); table in `services/auth-svc/migrations/0032_invite_batches.sql:13-26`
- Explanation: `invite_batches` is org-scoped (ENABLE+FORCE RLS), added in migration 0032, but `grep -n invite_batches purge_orgs.py` returns no match. The job's own comment notes FK-missing tables fail the purge loudly, but this table has no FK blocking, so it silently persists after "purge".
- Root cause: Table added after the purge list was written.
- Impact: Residual per-org rows (idempotency records, possibly invitee emails) survive a deleted/crypto-shredded org; weakens the erasure promise.
- Verification: `grep -n "invite_batches" services/auth-svc/app/jobs/purge_orgs.py` (no output) vs migration file.
- Remediation: Add `DELETE FROM invite_batches WHERE org_id = :org` to `PURGE_STATEMENTS` and a test enumerating all org_id tables against the list.
- Prerequisites: none
- Complexity: S
- Evidence: ```PURGE_STATEMENTS: tuple[str, ...] = (
    "UPDATE identities SET last_user_id = NULL " ...   # no invite_batches entry```
- **Remediation status:** RESOLVED-SRC — purge_orgs now deletes invite_batches rows for the purged org (no migration needed); test added in test_org_deletion.py.

#### SEC-A-07 — Shared Redis password and non-atomic rate-limit INCR/EXPIRE (self-healing but racy)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: auth-svc rate limiter
- Location: `services/auth-svc/app/rate_limit.py:222-236` (symbol: `_check`)
- Explanation: `INCR` then `EXPIRE` is two round trips; a crash between them leaves a key without TTL. The code re-arms when `ttl < 0` on a later call, so impact is bounded. Redis is a single instance shared with the authz-version store, so a Redis outage degrades limiting to the in-process fallback (per-pod).
- Root cause: No Lua/`SET NX EX` atomic pattern.
- Impact: Minor: brief over-limit or lockout window; no bypass found.
- Verification: Read lines.
- Remediation: Use a single `INCR` with `EXPIRE ... NX` (Redis 7) in a pipeline/Lua.
- Prerequisites: none
- Complexity: S
- Evidence: ```count = await self._redis.incr(key)
if count == 1:
    await self._redis.expire(key, window)```
- **Remediation status:** RESOLVED-SRC — Rate limiter increments and sets the TTL atomically in one Lua script (no INCR/EXPIRE gap); fail-open/closed semantics kept; fake Redis in tests now evals the script.

#### SEC-A-08 — Hardcoded personal support recipient address in source; `/auth/support` has no dedicated rate limit
- Severity: P3 | Status: Confirmed | Platform: backend | Component: auth-svc routes/support.py
- Location: `services/auth-svc/app/routes/support.py:27-52` (symbol: `SUPPORT_RECIPIENT`, `submit_support_request`)
- Explanation: The recipient is a named individual's mailbox hardcoded in code (not configurable); the route is authenticated (`get_principal`) but not in `_SENSITIVE_LIMITS`, so only the global default limit applies. Each call enqueues an outbox event that becomes an email.
- Root cause: Config not externalised; no per-user limit.
- Impact: PII/ops coupling (changing recipient needs a deploy); an authenticated member can spam the support mailbox (limited by default limit and body size).
- Verification: grep of `rate_limit.py` for `/auth/support` shows no entry.
- Remediation: Move to settings; add a per-user limit (e.g. 5/hour).
- Prerequisites: none
- Complexity: S
- Evidence: ```SUPPORT_RECIPIENT = "<individual mailbox, redacted>"  # support.py:29```
- **Remediation status:** RESOLVED-SRC — Python auth-svc: hard-coded address removed; SUPPORT_REQUEST_RECIPIENT required (503 + log when unset); per-user limit 5/h added next to the existing per-IP 3/min. Compose must pass the env (handoff W3-to-W1). Rust copies handled by W5.

#### SEC-A-09 — ws-gateway still accepts the access JWT in the `?token=` query string; the ticket flow is uncompiled source
- Severity: P3 | Status: Confirmed (code) / deployment state per compose | Platform: backend | Component: ws-gateway
- Location: `services/ws-gateway/internal/server/server.go:60-70` (rejectQueryToken zero value = legacy allowed), `internal/server/presence_http.go:10-17` (`extractToken`), `internal/wsticket/*`, `contracts/ws-ticket/*`
- Explanation: The design in `contracts/ws-ticket` (30 s single-use sealed tickets in Redis) is source-only and, per project state, never compiled or deployed. Prod still uses `/ws?token=<JWT>`, and `rejectQueryToken` defaults to false, so a 300 s bearer lands in proxy/access logs and browser history. `/presence/query` also accepts `?token=`.
- Root cause: Migration to tickets not finished.
- Impact: Short-lived bearer leakage in URL logs (TTL 300 s limits the window). Compile status of the ticket code is unknown, so any claim that SEC-01 is mitigated is unverified.
- Verification: Read `server.go:60-70`, `presence_http.go:10-17`; no build performed (not permitted).
- Remediation: Finish and compile ticket flow, then set `rejectQueryToken=true`; scrub `token` from Caddy/nginx access logs meanwhile.
- Prerequisites: Build host, client change.
- Complexity: M
- Evidence: ```// rejectQueryToken is the zero value (false = legacy ?token= allowed) so```
- **Remediation status:** MITIGATED — ?token= now env-controlled (WS_ALLOW_QUERY_TOKEN, default true) with flip-over plan documented; header-only on /presence and /turn-credentials; ticket flow re-read statically. Tickets not enabled; needs Caddy /ws-ticket route + client rollout.

#### SEC-A-10 — `/presence/query` is an org-membership/online oracle for any user id supplied
- Severity: P3 | Status: Potential | Platform: backend | Component: ws-gateway presence
- Location: `services/ws-gateway/internal/server/presence_http.go:59-90` (symbol: `handlePresenceQuery`)
- Explanation: The handler verifies the bearer and caps the request at 500 ids, then queries presence for the caller's `claims.OrgID` (log line references org). Whether ids are filtered to the caller's org depends on the presence store key; I read the handler header but did not fully trace the store keying, so cross-org leakage is not confirmed.
- Root cause: n/a (unverified).
- Impact: If presence is keyed per org, none. If global, user-id enumeration of online state.
- Verification: Partial read only.
- Remediation: Confirm presence keys are `org:{id}:user:{id}`; add a unit test with a foreign-org id.
- Prerequisites: none
- Complexity: S
- Evidence: ```claims, err := s.verifier.VerifyFor(r.Context(), extractToken(r), r.Method)```
- **Remediation status:** RESOLVED-SRC — /presence/query now checks membership in the caller's org set (OnlineAmongInOrg); ids outside the org report offline. Tests added, UNTESTED.

#### SEC-A-11 — Super-admin helper scripts use default compose + `.env` and can touch prod credentials
- Severity: P3 | Status: Confirmed | Platform: ops | Component: `scripts/reset_super_admin.py` (root `reset_super_admin.py` is a 9-line wrapper), `verify_super_admin_password.py`
- Location: `reset_super_admin.py:1-9`, `scripts/reset_super_admin.py`, `verify_super_admin_password.py` (symbol: `main`)
- Explanation: Both run `docker compose exec/up` with the default compose file and read `.env` (not `.env.prod`); run on this host (prod) they resolve to whatever project is in cwd. The verify script handles a plaintext password in process/argv-adjacent paths. No auth beyond host shell access.
- Root cause: Operational scripts with no environment guard.
- Impact: Operator error (resetting the wrong stack) or password exposure in shell history/process list. Not remotely exploitable.
- Verification: Read the scripts; `mint_access_token` refuses `super_admin` unless `allow_super_admin=True` (verified OK).
- Remediation: Require explicit `--compose-file`/`--env-file`, read password via prompt/stdin only, log an audit entry.
- Prerequisites: none
- Complexity: S
- Evidence: ```# wrapper: delegates to scripts/reset_super_admin.py```
- **Remediation status:** PARTIAL — scripts/reset_super_admin.py refuses on a production-looking host without --confirm-prod plus explicit --compose-file/--env-file and host-name confirmation; syslog audit line; tests added, not run. Root verify_super_admin_password.py is not W2-owned (handoff).

#### SEC-B-06 — Production at-rest encryption uses the "dev" KEK provider: master key derived from an env-var passphrase present in every container
- Severity: P3 | Status: Confirmed | Platform: backend/infra | Component: services/shared/crypto, auth-svc config
- Location: `services/auth-svc/app/config.py:237` (default `"dev"`), `:303-313` (dev accepted in prod), `services/shared/crypto/crypto.py:117-122` (class docstring), `.env.prod` has DATA_KEK_PROVIDER unset (live container has no DATA_KEK_*/KMS vars)
- Explanation: Prod runs `DevKEKProvider` (Argon2id of DATA_MASTER_PASSPHRASE+SALT -> AES-GCM wrap of per-org DEKs). The class docstring says "NOT for production — prod uses KMSKEKProvider", while auth-svc's config deliberately accepts `dev` in production as long as the sentinel defaults are replaced (documentation drift). Passphrase and salt are real (64/32 chars, not placeholder-like) but live in env of every service (SEC-B-03) and in `.env.prod` (mode 664).
- Impact: Encryption at rest protects only against stolen DB files/dumps; anyone with host/docker access or any service foothold recovers the KEK and decrypts all tenants' columns. No key rotation/HSM/audit trail of KEK use.
- Verification: grep + `docker inspect task-board-prod-auth-svc-1` env names (no DATA_KEK_PROVIDER, DATA_KMS_*).
- Remediation: Move to Vault transit/KMS (code exists: KMSKEKProvider) or at minimum restrict the passphrase to the services that encrypt, fix the docstring.
- Prerequisites: KMS/Vault provisioning.
- Complexity: M
- Evidence: ```data_kek_provider: str = "dev"``` and ```AAD = org_id. NOT for production — prod uses KMSKEKProvider.```
- **Remediation status:** NEEDS-DECISION — dev KEK provider kept (changing it re-wraps every org DEK). Options: accept, Vault transit, cloud KMS; recommend KMS if a cloud account exists, else Vault. DATA_KEK_*/VAULT_* forwarded only to the five encrypting services; documented, off by default.

#### SEC-B-09 — WebSocket authenticates with the access JWT in the URL query by default; the ticket mechanism is disabled in prod and not routed by Caddy
- Severity: P3 | Status: Confirmed | Platform: backend/infra | Component: ws-gateway, Caddy
- Location: `services/ws-gateway/internal/wsticket/config.go:67` (`AllowQueryToken: true`), `services/ws-gateway/internal/server/handle_wsticket.go:112-122,97-109`; `infra/caddy/Caddyfile.internal` (matcher `@ws path /ws /ws/*` only)
- Explanation: Prod has no `WS_TICKET_KEYS` (ws-gateway env names checked), so `/ws-ticket` answers 404 and every browser connects with `?token=<JWT>`. Caddy has no route for `/ws-ticket` anyway (the SPA fallthrough would answer). Caddy redacts the `token` query in its own logs, but the shared nginx-proxy at 192.168.30.2 sits in front for the app domain and is outside this repo, so whether it logs full URIs is unknown. Access TTL is 300 s (limits the window).
- Impact: Short-lived bearer tokens may be written to proxy access logs/monitoring; a log reader can replay them for up to 5 minutes. Origin checks do not defend this (token is the credential).
- Verification: grep config defaults; `docker inspect task-board-prod-ws-gateway-1` env names (WS_MAX_*, WS_BROADCAST_GROUP_ID only).
- Remediation: Finish the SEC-01 rollout (generate WS_TICKET_KEYS, add `/ws-ticket` to Caddy `@ws`-style route, client change, then `WS_ALLOW_QUERY_TOKEN=false`); confirm shared nginx-proxy log format excludes query strings for /ws.
- Prerequisites: client release.
- Complexity: M
- Evidence: ```AllowQueryToken:  true,```
- **Remediation status:** MITIGATED — Same change as SEC-A-09: query-token acceptance gated, ticket path fixed and documented; remains enabled by default until tickets are rolled out by a human (default true per brief).

#### SEC-B-10 — Credentialed CORS is allowed for the opaque `null` origin and any `file://`/`app://` origin in production on every service
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc, task-svc, integrations-svc, telemetry-svc, sticky-svc, auth-svc, ws-gateway, notification-svc CORS
- Location: `services/messaging-svc/internal/api/api.go:234-241`; `services/task-svc/app/main.py:92-103`; `services/ws-gateway/internal/server/origin.go:15,38-41`
- Explanation: `^(file://.*|app://.*|null)$` is accepted in all environments with `Access-Control-Allow-Credentials: true` (comment: "browser sends the auth cookie cross-origin"). Any attacker page can obtain an `Origin: null` context (sandboxed iframe, data: URL) and the API will reflect it with credentials allowed. Exploitability today is limited because: API auth is a Bearer header (not ambient), and the refresh cookie is `SameSite=lax` (COOKIE_SAMESITE=lax in .env.prod) so the browser will not send it on a cross-site sub-request. The control therefore rests entirely on SameSite and on keeping tokens out of reach.
- Impact: Defence-in-depth gap: if cookie SameSite is ever set to `none` (the .env example mentions it for cross-site deployments) or any cookie-authenticated state-changing endpoint exists, any website can drive it. `file://.*` also matches arbitrary local HTML files.
- Verification: Read each CORS config.
- Remediation: Drop `null`/`file://` from the browser-facing CORS (desktop can use a fixed `app://bliss` origin only, exact match), or disable credentials for those origins and rely on Bearer.
- Prerequisites: desktop client origin audit.
- Complexity: S
- Evidence: ```desktopRe := regexp.MustCompile(`^(file://.*|app://.*|null)$`)```
- **Remediation status:** NEEDS-DECISION — Desktop renderer genuinely uses null/file:// with credentials, so not removed. Added CORS_ALLOW_DESKTOP_ORIGINS (default true) gate in ws-gateway, messaging-svc, notification-svc; other services not W4-owned. Recommend false once desktop uses a custom origin.

#### SEC-B-11 — ws-gateway `/presence/query` returns online status for arbitrary user IDs without org scoping
- Severity: P3 | Status: Confirmed | Platform: backend | Component: ws-gateway
- Location: `services/ws-gateway/internal/server/presence_http.go:64-81`; `services/ws-gateway/internal/store/presence.go:72,310-329`
- Explanation: The handler verifies the JWT but then passes the caller-supplied `userIds` straight to `OnlineAmong`, which reads `presence:u:<userId>` keys. Keys are per-user (no org in the key), and `claims.OrgID` is not applied to the query (it is only logged on error).
- Impact: Cross-tenant presence oracle: any authenticated user can learn whether any known user UUID (from any org) is currently online (up to 500 per call). Requires knowing the UUIDs (not guessable but they appear in shared channels, invites, etc.).
- Verification: Read both functions; no org filter or membership check between handler and store.
- Remediation: Intersect the requested IDs with the caller's org (cache of org member IDs) or key presence by `orgID:userID`.
- Prerequisites: none.
- Complexity: S
- Evidence: ```online, err := s.store.OnlineAmong(r.Context(), body.UserIDs)```
- **Remediation status:** RESOLVED-SRC — Same fix as SEC-A-10: presence query scoped to caller org.

#### SEC-B-12 — Infrastructure/edge containers run with default privileges: Caddy (internet edge) as root with all capabilities and writable rootfs; `no-new-privileges` is not used anywhere
- Severity: P3 | Status: Confirmed | Platform: infra | Component: caddy, postgres, redis, nginx, livekit, coturn, kafka, clamav
- Location: live `docker inspect` of running containers; compose `docker-compose.prod.yml:269-372` (caddy), `:164-173` (comment justifying no `no-new-privileges`); `docker-compose.extmail.yml:30`
- Explanation: All 15 app containers are non-root, `cap_drop: ALL`, `read_only: true` (verified live). The edge/infra tier is not: caddy `user=` (root), ro=false, no cap_drop; postgres, redis, nginx, livekit (host network, root), clamav, kafka (appuser but writable, no cap_drop). coturn and livekit use `network_mode: host`. `clamav/clamav:stable` is a floating tag, unlike the digest-pinned images.
- Impact: A memory-safety bug in the Caddy/Coraza binary (internet-facing, parses all untrusted HTTP) gives root-in-container with CAP_NET_RAW/SETUID etc.; livekit on host network widens that to the host network namespace.
- Verification: `docker ps ... | while read n; docker inspect $n --format 'user={{.Config.User}} ro={{.HostConfig.ReadonlyRootfs}} capdrop={{.HostConfig.CapDrop}}'` output recorded: only the app services and doc-converter are hardened.
- Remediation: Add `cap_drop: [ALL]` + `cap_add: [NET_BIND_SERVICE]` and `read_only` with tmpfs/volumes for caddy; `user:` for livekit; pin clamav by digest; revisit `no-new-privileges` (the stated overlayfs incompatibility applies to specific binaries only).
- Prerequisites: recreate window.
- Complexity: M
- Evidence: ```caddy-1 user= ro=false capdrop=[]``` (docker inspect output)
- **Remediation status:** PARTIAL — Caddy: cap_drop ALL + NET_BIND_SERVICE, read_only, tmpfs /tmp (rollback comment inline); clamav digest-pinned. nginx/redis/postgres/kafka/livekit/coturn hardening not attempted (untestable here). Caddy start with these flags UNTESTED.

#### SEC-B-13 — cAdvisor (declared in prod compose, not currently running) mounts `/var/run` including docker.sock, and `/` read-only, as root
- Severity: P3 | Status: Confirmed | Platform: infra | Component: cadvisor
- Location: `docker-compose.prod.yml:1557-1570` (`- /var/run:/var/run:ro` at :1565)
- Explanation: A read-only bind of `/var/run` does not stop a process from connecting to the Docker socket, so a cAdvisor compromise is host-root. The container has no `cap_drop`/`read_only`/user. `docker ps` shows the whole observability stack (prometheus, grafana, alertmanager, loki, cadvisor, exporters) is declared but not running on this host (declared-vs-live drift); images such as prom/prometheus:v3.1.0, grafana 11.4.0, otel 0.115.1 are tag-pinned only, not digest-pinned.
- Impact: Potential host takeover path when the monitoring stack is started.
- Verification: Read compose; `docker ps --format '{{.Names}}' | grep -E 'prom|grafana|cadvisor'` -> none.
- Remediation: Mount only `/var/run/docker.sock`-free paths (cadvisor works with `/var/lib/docker` + `/sys` + `/rootfs`) or use a socket proxy; set `read_only` and drop caps.
- Prerequisites: none.
- Complexity: S
- Evidence: ```- /var/run:/var/run:ro```
- **Remediation status:** MITIGATED — cAdvisor moved to its own opt-in profile, mounts only /var/run/docker.sock:ro (not all of /var/run); node-exporter added so host alerts do not need it. Docker-API socket risk remains if the profile is enabled.

#### SEC-B-14 — Secrets passed on container command lines; coturn peer-deny list incomplete
- Severity: P3 | Status: Confirmed | Platform: infra | Component: redis, coturn, livekit
- Location: `docker-compose.prod.yml:647-650` (`--requirepass ${REDIS_PASSWORD}`), `:380-381` (`--static-auth-secret=${TURN_SECRET...}`), `:383-386` (denied peers), `:663` (healthcheck `redis-cli -a "$$REDIS_PASSWORD"`), `infra/livekit/livekit.yaml` (`prometheus.port 7882`, host network)
- Explanation: Redis and coturn secrets are in the process argv and in `docker inspect` Config.Cmd (visible to every member of the `docker` group and via /proc inside the host-network coturn). coturn `--denied-peer-ip` omits 0.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16 and all IPv6 private/loopback ranges, so TURN relays can be pointed at link-local/metadata-style addresses and IPv6 loopback services on the host (coturn runs with `network_mode: host`).
- Impact: Credential disclosure to local/docker-group users; TURN-relay based SSRF/lateral reachability to host-local IPv6/link-local services. Limited because credentials are HMAC-gated.
- Verification: Read compose; `docker inspect` would show the same (not run to avoid printing secrets).
- Remediation: Use `--requirepass` via config file mount / `REDIS_PASSWORD` + `requirepass` in conf; coturn secret via config file; add `--denied-peer-ip` for 0.0.0.0-0.255.255.255, 100.64.0.0-100.127.255.255, 169.254.0.0-169.254.255.255, and IPv6 ::1, fc00::/7, fe80::/10 (or `--no-multicast-peers` + explicit allow).
- Prerequisites: none.
- Complexity: S
- Evidence: ```--denied-peer-ip=192.168.0.0-192.168.255.255
      --prometheus --prometheus-port=9641```
- **Remediation status:** PARTIAL — coturn --denied-peer-ip extended (0/8, CGNAT, link-local, ::1, ULA, fe80). Secrets still in argv for redis/coturn/kafka-exporter (no env/file option without image changes). IPv6 ranges untested on coturn 4.6.

#### SEC-B-15 — Secret files on the host are group/world-readable; the Postgres CA private key sits in the directory mounted into the DB container
- Severity: P3 | Status: Confirmed | Platform: infra | Component: .env, .env.prod, .env.ws-load, infra/postgres/certs
- Location: `.env`, `.env.prod`, `.env.ws-load` (mode 664 owner blisswork:blisswork); `infra/postgres/certs/ca.key` (mode 664); `docker-compose.prod.yml:595` (`./infra/postgres/certs:/etc/postgres/certs:ro`)
- Explanation: `stat` shows 664 on all three env files (readable by every local user) and on `ca.key`. `.env` also holds the compose-interpolation secrets for TURN/LiveKit/Redis (used by prod) mixed with dev placeholder values (DATA_KEK_PROVIDER=dev, VAULT_TOKEN, DOMAIN=communication.rnrtechs.com differing from .env.prod). `ca.key` is mounted into the Postgres container although only `server.crt/server.key/ca.crt` are needed; `server.key` itself is correctly 0600 (uid 70). `keys/ed25519_private.pem` is 0600 uid 10001 in a 0710 dir (good).
- Exposure classification (none printed): .env.prod/.env/.env.ws-load are untracked and gitignored (`git check-ignore` confirmed), never in git history (`git log --all -- .env .env.prod` empty), excluded from Docker contexts (`.dockerignore:61-69`), and no private key/secret literal exists in tracked files (regex scan clean). Tracked `.env.example`, `.env.prod.example`, `services/billing-svc/.env.staging.example` contain only placeholders. Exposure is therefore local-host only (other local users, docker-group members such as `blisswork`, backups of the home directory).
- Impact: Any local account (this host has `ubuntu` too) can read all production secrets and mint a DB server cert.
- Verification: `stat -c '%a %U %n' .env .env.prod .env.ws-load keys/*.pem infra/postgres/certs/*`; `git ls-files | grep -E '(^|/)\.env'` -> only examples.
- Remediation: `chmod 600` env files and `ca.key`; keep the CA key off the host (or in a separate dir not mounted); mount only the three needed files.
- Prerequisites: none.
- Complexity: S
- Evidence: ```664 blisswork .env.prod```
- **Remediation status:** PARTIAL — Installer tightens .env/.env.prod/.env.ws-load/keys/*.pem/ca.key to 0600 (dry-run default) and warns about the CA key; compose mount of the cert dir is not W2-owned (handoff) and ca.key must be moved off the host by a human.

#### SEC-B-16 — No rate limiting at the edge, and several public routes bypass the WAF
- Severity: P3 | Status: Confirmed | Platform: infra | Component: infra/caddy/Caddyfile.internal, coraza config
- Location: `infra/caddy/Caddyfile.internal:125-160` (routes before `coraza_waf`: /ws, /livekit, /downloads, attachment/media), `infra/caddy/Dockerfile:20-21` (only the coraza module is compiled in), `infra/caddy/coraza/coraza.conf:11-21`
- Explanation: Caddy is built with only coraza-caddy; there is no rate-limit module and no `limit_req` in nginx. All flood control is in-application (slowapi/Redis, Go limiter) and, per SEC-B-04, keyed on an address that is wrong for the app domain. `/ws`, `/livekit/*` (LiveKit Twirp admin API reachable with a valid API-key JWT), `/downloads`, `/api/messaging/api/v1/attachments`, `/media/*`, `/recordings/*` are routed before the WAF by design. Positive: Coraza is `SecRuleEngine On`, CRS PL1, 13 MB body limit, request body 1 MB cap on the AEIV webhook route.
- Impact: Volumetric or connection-level abuse of unauthenticated endpoints (login, captcha, `/ext/*`, `/.well-known/jwks.json`) is limited only by app limiters; the LiveKit signalling path gets no inspection.
- Verification: grep `rate_limit|limit_req` in infra/caddy and infra/nginx -> none; Caddyfile route order read.
- Remediation: Add a rate-limit plugin (caddy-ratelimit) or fail2ban on Caddy logs keyed on the real client IP; restrict `/livekit/twirp` at the proxy (the app needs only the websocket `/rtc`).
- Prerequisites: SEC-B-04 first.
- Complexity: M
- Evidence: ```@livekit path /livekit /livekit/*
		handle @livekit {
			uri strip_prefix /livekit
			reverse_proxy host.docker.internal:7880```
- **Remediation status:** PARTIAL — Done: /ws-ticket routed to ws-gateway; LiveKit Twirp block prepared but commented (messaging-svc derives its API URL from public LIVEKIT_URL unless LIVEKIT_API_URL is set; enable order in file). Not done: edge rate limiting (no module in the Caddy build), WAF-bypass routes.

#### SEC-B-17 — Supply-chain: `deepmerge` is aliased at the repo root to a third-party fork, with phantom root dependencies
- Severity: P3 | Status: Confirmed (config) / Not verified (package provenance) | Platform: ci/web | Component: package.json, package-lock.json
- Location: `package.json:102` (`"deepmerge": "npm:@stackline/deepmerge@^1.1.0"`), root `dependencies` (`cookie`, `deepmerge`, `set-cookie-parser`), lockfile entry `node_modules/deepmerge` -> `@stackline/deepmerge 1.1.0`
- Explanation: Commit 99f39326 replaced the ubiquitous `deepmerge` with a single-publisher scoped package that advertises itself as a "drop-in replacement ... CVE fixed". The installed `node_modules/deepmerge` IS that package; dependents (`@expo/config`, `@react-native-community/cli*`, `jest-config`) declare `^4.x` and now silently run the fork. Nothing in app source imports `cookie`/`set-cookie-parser`/`deepmerge` (grep), so these root dependencies exist only to force resolution. Lockfile otherwise clean: v3, all 1726 `resolved` URLs on registry.npmjs.org, 7 entries without integrity are the local workspaces.
- Impact: A compromise of that one scoped package would execute inside the dev/build toolchain and in web-builder (SEC-B-07). Mainly build-time for mobile/jest, but trust in an unknown single maintainer replaces trust in a vetted project.
- Verification: `python3` read of package-lock.json; `git log -S` for introduction.
- Remediation: Prefer upstream-patched versions or `overrides` to a pinned version of the original package; if the fork is kept, vet its maintainer/provenance and pin exact version with integrity (already integrity-pinned in the lock).
- Prerequisites: none.
- Complexity: S
- Evidence: ```"deepmerge": "npm:@stackline/deepmerge@^1.1.0",```
- **Remediation status:** PREPARED — Not applied in the patch: manifest edit without a regenerated package-lock.json would break `npm ci`. Steps: replace the "deepmerge": "npm:@stackline/deepmerge@^1.1.0" dependency with overrides "deepmerge": "4.3.1", run `npm install --package-lock-only`, review the lock diff, commit both together.

#### SEC-B-18 — Reproducibility gaps in dependency manifests (Python hashes, mobile native lockfiles, floating image tags)
- Severity: P3 | Status: Confirmed | Platform: ci | Component: services/*/requirements*.txt, apps/mobile, compose overlays
- Location: `services/*/requirements.txt` (no `--hash`), `apps/mobile/Gemfile`/`ios/Podfile` (no Gemfile.lock/Podfile.lock tracked), `docker-compose.extmail.yml:30` (`clamav/clamav:stable`), `docker-compose.yml:119` (`mailpit:latest`, dev), `docker-compose.prod.yml:1441-1620` (observability images tag-only)
- Explanation: Python requirements are exact `==` pins (good) but none uses `--require-hashes`, so a compromised index/mirror at build time is not detected; local path requirements point at `../shared/*`. iOS/Ruby dependencies resolve fresh on each mobile build. Go (go.sum for all modules with deps), Rust (Cargo.lock + deny.toml, all registry sources) and npm (lockfile v3) are properly locked.
- Impact: Build-time substitution risk; non-reproducible mobile builds.
- Verification: `git ls-files` for lockfiles; `grep -L -- '--hash' services/*/requirements.txt` lists all seven.
- Remediation: `pip-compile --generate-hashes`; commit Gemfile.lock/Podfile.lock; digest-pin clamav and observability images.
- Prerequisites: none.
- Complexity: S
- Evidence: ```fastapi==0.140.0   (no --hash lines in any services/*/requirements.txt)```
- **Remediation status:** PARTIAL — clamav digest-pinned; Go alpine bumped (SEC-B-08). Observability images still version-tagged without digests (no registry access); Python hashes, mobile lockfiles and first-party :latest defaults are outside these files.

#### SEC-B-19 — Chat attachments are not malware-scanned and accept any file type (ClamAV is wired only to external-mail attachments)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc uploadAttachment
- Location: `services/messaging-svc/internal/api/attachments.go:92-135` vs `internal/extmail/service/attachments.go:130-146` (fail-closed ClamAV only for extmail)
- Explanation: Chat uploads are size-capped (MEDIA_MAX_BYTES 100 MiB + 64 KiB framing), per-org daily quota checked, authorization checked before reading bytes, content type sniffed from bytes, filename sanitized, stored content-addressed with validated key (no path traversal), and served with an allowlist of inline types, `nosniff`, sandbox CSP, `Content-Disposition: attachment` for everything else. No antivirus scan is applied, and the executable-extension deny list used for external mail (`scan/policy.go`) is not applied to chat uploads. The extmail path is fail-closed (`scan_unavailable` refuses). The deployed ClamAV container is only on the `extmail-scan` network.
- Impact: Malware can be distributed through chat; on recipients' machines it is the client OS defense that matters. Not a server compromise.
- Verification: grep `clamav|Scan(` in messaging-svc -> only extmail packages.
- Remediation: Optionally scan on commit via the existing `scan.ClamAV` client or add the executable deny/warn list.
- Prerequisites: ClamAV network attachment.
- Complexity: M
- Evidence: ```mime := media.Sniff(head, declared, filename)``` (no scan call between sniff and WriteStream)
- **Remediation status:** PARTIAL — Added executable/dangerous-type denylist (415) with env extras/opt-out; size cap already enforced (MEDIA_MAX_BYTES). No ClamAV client exists in messaging-svc: malware scan needs owner design (clamd network attach + client).

#### TEN-03 — billing-svc has no RLS on any table (confirms prior claim; no exploit found)
- Severity: P3 | Status: Confirmed (absence of RLS), no exploitable handler | Platform: backend | Component: billing-svc
- Location: `services/billing-svc/migrations/*.sql` (no `ROW LEVEL SECURITY` anywhere); handlers `services/billing-svc/app/routes/*.py`
- Explanation: `billing_accounts`, `credit_ledger`, `credit_purchases`, `org_billing_state`, `org_membership_billing`, `org_low_balance_alert_state`, `billing_renewal_runs`, `membership_renewal_runs`, `support_donations` (org_id/user_id bearing) are unprotected by RLS, so isolation depends entirely on each `WHERE org_id = :org`. I enumerated every route and found every one scoped (see Verified-OK). The risk is regression: one future query without the org predicate leaks across orgs with no second wall.
- Root cause: RLS rolled out to other services but not billing.
- Impact: none today; defense-in-depth gap.
- Verification: `grep -rn "ROW LEVEL" services/billing-svc/migrations` returns nothing; route-by-route trace under Verified-OK.
- Remediation: add `apply_org_isolation`-style policies for org_id tables and set `app.org_id` per request transaction in `session()` like task-svc; add a CI check mirroring `scripts/check-migrations.mjs`.
- Prerequisites: none
- Complexity: M
- Evidence:
```
grep -rn "ROW LEVEL" services/billing-svc/migrations  -> (no output)
```
- **Remediation status:** NEEDS-DECISION — billing-svc RLS: no exploit; adding RLS needs per-request org GUC plumbing in every billing path + bypass for pollers/webhooks (same as DB-11 owner decision). Options: full FORCE RLS rollout (M-L), RLS only on credit_ledger/purchases, or keep + lint test. Nothing changed.

#### TEN-04 — GET /api/v1/billing/ledger `before` cursor subquery is not org-scoped
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc
- Location: `services/billing-svc/app/routes/balance.py:34-36` (symbol: `list_ledger`)
- Explanation: `clause = "AND created_at < (SELECT created_at FROM credit_ledger WHERE id = :before)"` looks the cursor row up by id only. With another org's ledger id the caller's page is filtered by a foreign timestamp (a 1-bit-per-query ordering oracle, only useful if a foreign ledger UUID is known); a non-UUID value probably yields a DB error 500 (id column is uuid; not verified).
- Root cause: cursor subquery omits `AND org_id = :org`.
- Impact: negligible information disclosure (relative timestamp of a foreign ledger row), requires a foreign UUIDv7.
- Verification: read the clause; the outer query is `WHERE org_id = :org`, the subquery is not.
- Remediation: add `AND org_id = :org` to the subquery and validate `before` as UUID (404/422).
- Prerequisites: authenticated user; foreign ledger id.
- Complexity: S
- Evidence:
```
clause = "AND created_at < (SELECT created_at FROM credit_ledger WHERE id = :before)"
```
- **Remediation status:** RESOLVED-SRC — Ledger `before` cursor subquery now scoped AND org_id = :org; integration test added (not run).

#### TEN-05 — RLS bypass is a plain custom GUC any statement on the app role can set; app roles own their tables
- Severity: P3 | Status: Confirmed (design weakness; no request path reaches it) | Platform: backend/infra | Component: messaging-svc, task-svc, auth-svc, integrations, telemetry, sticky RLS policies
- Location: `services/messaging-svc/migrations/0007_rls.sql:84,88` and `0026_org_isolation.sql` (`apply_org_isolation`), `services/task-svc/migrations/003_rls.sql`, `009_org_isolation.sql`; `infra/postgres/init/02-create-roles.sh`
- Explanation: every policy is `org_id = app.org_id OR current_setting('app.bypass_rls', true) = 'on'`. `app.bypass_rls` is an unprivileged custom GUC; `SET app.bypass_rls='on'` (or `set_config`) by the owning role disables isolation for the session/transaction. Roles are NOSUPERUSER/NOBYPASSRLS (good) and FORCE RLS stops the owner bypassing by default, but the owner role can also `ALTER TABLE ... DISABLE ROW LEVEL SECURITY`/`DROP POLICY`. So RLS only helps against missing predicates, not against SQL injection or a compromised service.
- Root cause: bypass keyed on a user-settable GUC rather than a role/`SECURITY DEFINER` function or separate bypass role.
- Impact: none exploitable found. I traced all `set_config('app.bypass_rls','on')` call sites: messaging-svc `withBypass`/`setBypassGUC`/`beginBypassGUC` (store.go:275,479,504) are used by Kafka consumers, the outbox, SFU/LiveKit webhooks, sweepers, and internal X-Internal-Token endpoints, plus request paths that do their own check first (`RedeemInvite` calls.go:1053, call transcript read/write after `callHostOrgFor*`, ext-mail OAuth callback after state consume, attachments reap); task-svc `set_bypass_rls` only in consumer.py, outbox.py, deadlines.py, schedule_worker.py, org_purge.py. No request-controlled value selects bypass. The only value ever set from request data is `app.org_id` (JWT claim, bound parameter). I did not find string-built SQL fed by request input in task-svc/billing-svc (dynamic clauses are fixed server fragments; `packages.py:118` builds the SET list from a fixed key set).
- Verification: grep of all bypass call sites, reading each request-path one; `grep` for f-string SQL in task-svc/billing-svc.
- Remediation: gate bypass via a dedicated role (`SET ROLE`/separate worker DSN with BYPASSRLS) or a SECURITY DEFINER check; REVOKE ALTER TABLE from the runtime role by using a separate migration-owner role.
- Prerequisites: SQL injection or code execution in a service.
- Complexity: L
- Evidence:
```
OR current_setting('app.bypass_rls', true) = 'on'   -- 0007_rls.sql:84
```
- **Remediation status:** NEEDS-DECISION — Bypass GUC is a plain custom GUC settable by any statement on the app role (roles own tables). Verified-safe hardening needs role split (owner vs app role, NO FORCE-bypass via GUC -> SECURITY DEFINER helper or signed bypass) = infra/DB design; not done. Options: split owner/app roles; wrap bypass in

#### TEST-10 — New WS-ticket (SEC-01) tests and some desktop/web tests were written source-only and "NOT RUN" but are committed to prod branch
- Severity: P3 | Status: Probable | Platform: backend/ci | Component: services/ws-gateway/internal/wsticket, internal/server
- Location: `services/ws-gateway/internal/wsticket/{ticket,service,envelope,store_redis}_test.go:1`, `services/ws-gateway/internal/server/wsticket_e2e_test.go:1`, `apps/desktop/src/main/ipc-sender-core.test.ts:1`, `apps/web/src/prodCsp.test.ts:1`
- Explanation: headers say "NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM; never executed)". ws-gateway production code already imports wsticket (`cmd/ws-gateway/main.go:33,264-269`). First CI execution of `go build ./... && go test -race ./...` for ws-gateway may fail to compile/pass; since `test-go` is part of the deploy gate chain, a red first run would block auto-deploy, a green one would be the first evidence. The e2e test additionally `t.Skip`s when Redis is unreachable (so in CI `test-go` it will skip, and only the broken `-run Integration` job (TEST-02) has Redis). The WS ticket known-answer vector `contracts/ws-ticket/vector.json` is consumed only by the Go test (`envelope_test.go:28`); Rust ws-gateway has no consumer, so the cross-language contract is unenforced.
- Impact: uncertain compile/pass status of security-critical ticket code; unknown until CI runs.
- Verification: `grep -rl "NOT RUN" services apps --include=*test*`.
- Remediation: run on a non-prod host (`go vet ./... && go test -race ./...` in ws-gateway) before merging; add Redis service container.
- Prerequisites: non-prod host with Go 1.26
- Complexity: S
- Evidence: ```// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM).```
- **Remediation status:** PREPARED — First-run protocol for ~47 NOT RUN test files in docs/operations/TEST_HYGIENE_PLAN.md s1; needs a non-production host with Go/Node/Python/Rust toolchains. Nothing run.

#### TEST-16 — Several test files/suites exist that no GitHub pipeline executes
- Severity: P3 | Status: Confirmed | Platform: ci | Component: scripts/, services/graph-gw, infra, tools
- Location: `scripts/tests/deepmerge-security.test.mjs`, `scripts/tests/macos-bundle.test.mjs` (ci.yml:550-553 runs only `ci-regressions.test.mjs` and `test_send_alert.py`); `scripts/ci/*.test.mjs` (pipeline 58, release-manifest 20, check-prod-csp 10 tests — Jenkins + `make check-ci-scripts` only); `services/graph-gw/test/*.node.mjs` and `infra/observability/tests/prometheus-discovery.node.mjs` (vitest glob doesn't match `*.node.mjs`; `make test` only — Makefile:2093 comment says they "were never run by anything"); `scripts/test-vm-memory-monitor.sh`; `tools/donation-archive/tests/test_donation_archive.py` (feature removed); `scripts/ci/backup-restore-selftest.sh` (6-10 min Docker self-test, manual); `scripts/restore-test.sh`.
- Impact: dependency-override security regression test (deepmerge GHSA) and release tooling tests silently rot on GitHub.
- Verification: `grep -rn "deepmerge-security\|macos-bundle.test" ../.github Makefile Jenkinsfile package.json` (none).
- Remediation: extend `test-scripts` to `node --test scripts/tests/*.test.mjs scripts/ci/*.test.mjs services/graph-gw/test/*.node.mjs infra/observability/tests/*.node.mjs`.
- Prerequisites: none
- Complexity: S
- Evidence: ```run: node --test scripts/tests/ci-regressions.test.mjs```
- **Remediation status:** PARTIAL — test-scripts now runs scripts/tests, scripts/ci, graph-gw and observability node tests, the Python contract and guard tests, check-rust-first self-test and the vm-memory test. backup-restore-selftest and donation-archive tests still unwired.

#### TEST-17 — Mock-only / fake-DB unit tests assert SQL strings and call wiring, not behaviour (samples) and ~120 tests have no assertion
- Severity: P3 | Status: Confirmed | Platform: backend | Component: python services
- Location: samples below; scan: AST scan of 2753 python `test_*` functions found 120 with no `assert`/`raises`/`assert_*` (e.g. `services/telemetry-svc/tests/test_file_audit_forward.py:143,148`, `services/billing-svc/tests/integration/test_migrations.py:40`, `services/auth-svc/tests/test_captcha_service.py:279,347,353`, 8+ `test_config_failclosed.py::test_prod_good_config_passes` style "does not raise", `*/test_org_purge.py::..._is_idempotent_...`)
- Explanation (8 mock-heavy samples examined; none bypass auth, all are labelled in their docstring as unit-level):
  1. `services/integrations-svc/tests/test_refresh_worker.py` — `_FakeDb` records SQL; asserts `"refresh_claimed_at = now()" in updates[0]` (string match on SQL).
  2. `services/task-svc/tests/test_outbox_lock_release.py` — fake session; asserts the *shape* of `FOR UPDATE SKIP LOCKED`/quarantine call order. Real lock behaviour is only in integration `test_outbox_single_drainer.py` (CI-run) so the pair is acceptable.
  3. `services/auth-svc/tests/test_password_reset_lockout.py` — every collaborator is `AsyncMock`; only `reset_lockout.assert_awaited_once_with(conn, "identity")`.
  4. `services/auth-svc/tests/test_change_password.py` — mocks service layer; asserts 401/422/429 + `assert_not_called` (status + call-wiring only).
  5. `services/auth-svc/tests/test_internal_org_entitlement.py` — fake engine returns canned row; only route function logic.
  6. `services/billing-svc/tests/test_exemption_enforcement.py` — fake `httpx.AsyncClient`; asserts captured request dict (contract with auth-svc is not tested against the real endpoint).
  7. `services/task-svc/tests/test_consumer_batching.py` — fake Kafka consumer; solid ordering/retry assertions with messages (good).
  8. `packages/app/src/features/CallRoom.test.tsx` — 22 `vi.fn/vi.mock`, DOM assertions on mocked LiveKit tracks.
  Weak tests: `telemetry-svc test_an_invalid_payload_is_not_retried...` and `test_a_refused_actor_is_logged_not_retried` assert nothing (name promises "not retried"/"logged"); `billing test_migrations_are_idempotent` comment says "must not re-insert ledger rows" but asserts nothing.
- Impact: Low individually; these names overstate coverage.
- Verification: `python3 -I <ast scan>` (script kept in scratchpad `noassert.py`); `grep -c assert` on cited files.
- Remediation: add assertions (call count on mock transport, caplog) or rename.
- Prerequisites: none
- Complexity: S
- Evidence: ```await audit_forward.forward_file_events("org-1", [{"eventId": "e1"}], client=c)   # test body ends here, no assert```
- **Remediation status:** NEEDS-DECISION — No mass edits. Plan: CI lint for assertion-free tests with a shrinking allowlist of the ~120, triage rules; owner decides allowlist-first vs fix-first (TEST_HYGIENE_PLAN s2).

#### TEST-18 — Timing-based tests: 134 `time.Sleep` in Go tests, 57 sleeps in Python tests; `-race` used only in GitHub CI
- Severity: P3 | Status: Probable | Platform: ci | Component: ws-gateway, notification-svc, messaging-svc, auth-svc
- Location: `services/ws-gateway/internal/server/presence_devices_test.go` (18 sleeps), `fanout/fanout_test.go` (7), `presence/batch_test.go`, `presence_grace_test.go`, `router/recovery_test.go`; notification `outbox_db_test.go` (6), messaging `kafka/outbox_poller_db_test.go` (5); python `auth-svc/tests/integration/test_billing_sync_job.py:217`, `test_ownership_transfer.py:337,390`, `test_deletion_safety.py:355` (0.6-1.8 s lock-overlap sleeps)
- Explanation: Presence/grace tests assert state after fixed `time.Sleep(testBatch+100ms)` / `testGrace/4`, which is sensitive to CI load under `-race`; concurrency tests use sleeps to force overlap. No `t.Parallel()` anywhere (0 hits), `-count=1`, no random-without-seed (0 hits for rand/shuffle in tests), no pytest-randomly/xdist → no ordering randomisation either (order-dependence untested). Jenkins runs `go test ./...` without `-race` and without `-count=1`.
- Impact: intermittent CI failures or, worse, habituation to re-runs.
- Verification: `grep -rn "time.Sleep(" --include=*_test.go services | wc -l` = 134.
- Remediation: replace with `eventually`-style polling helpers; add `-race` to Jenkins.
- Prerequisites: none
- Complexity: M
- Evidence: ```time.Sleep(testGrace / 4)\n r.device(t) // back well inside the grace period```
- **Remediation status:** NEEDS-DECISION — No mass edits. Plan: eventually() helper per Go module, barrier handshakes, Jenkins -race -count=1 (CI owner), shuffle in a scheduled run (TEST_HYGIENE_PLAN s3).

#### TEST-19 — Leftover test infrastructure on the prod host (read-only observation)
- Severity: P3 | Status: Confirmed | Platform: infra | Component: docker host
- Location: docker (live)
- Explanation: Running (Up 2 days): `bliss-itest-pg` (postgres:17-alpine, 85 MiB/1 GiB), `bliss-itest-kafka` (apache/kafka:3.9.0, ~414 MiB/1 GiB), `bliss-itest-redis` (4 MiB/256 MiB) — all on internal-only network `bliss-itest-net`, no published ports, mem-capped, tmpfs data, created by `rust-services/tools/dev/itest-infra.sh up` (state file `~/.cache/bliss-itest.env`, 0600, holds per-run random credentials). `test-pg` (postgres:17-alpine, Up 2 days, created 2026-12-03 06:57) on network `test-dns-net`, NO memory limit (reports 35 GiB limit), no itest label, not created by a repo script I found. Exited leftovers: `ws-load-test-{messaging-svc,ws-gateway,kafka-topic-init,jwks,kafka,postgres,redis}-1` (+ volume `ws-load-test_pgdata`, network `ws-load-test_ws-test`), `bw-donation-test-pg`, `rnr-test-redis`; networks `auth-itest-net-750520`, `bliss-itest-net`, `test-dns-net`; volumes `gopg-modcache`, `gopg-buildcache`, `gotest-gocache`. Total containers 52. The itest trio consume ~0.5 GiB RAM permanently on a VM that has been powered off under load twice.
- Impact: small but non-zero RAM and attack-surface; `test-pg` is uncapped. None published to host ports (Ports shows only internal exposes).
- Verification: `docker ps --format '{{.Names}}|{{.Status}}' | grep -E 'itest|test-pg'`; `docker inspect test-pg --format '{{.HostConfig.Memory}} {{json .NetworkSettings.Networks}}'`.
- Remediation: `rust-services/tools/dev/itest-infra.sh down` (touches only label `bliss.rust.itest=1`); remove `test-pg`, exited ws-load/bw-donation/rnr containers and unused volumes after owner OK. (Not performed — read-only audit.)
- Prerequisites: owner approval
- Complexity: S
- Evidence: ```bliss-itest-pg|postgres:17-alpine|Up 2 days``` / ```test-pg ... mem=0```
- **Remediation status:** PREPARED — Runbook entry HOST_RUNBOOK_AUDIT_2026-12 s12 (list, itest-infra.sh down, test-pg owner check, exited ws-load/donation/rnr containers). Host action; no container touched (read-only docker ps).

#### TEST-20 — Minor CI hygiene: non-blocking and filtered steps
- Severity: P3 | Status: Confirmed | Platform: ci | Component: ci.yml
- Location / explanation:
  - `ci.yml:68` `ruff format --check` `continue-on-error: true` (documented); ruff lint covers 8 paths only (not billing-svc, telemetry-svc, sticky-svc, doc-converter, shared/outbox_dlq etc.).
  - `ci.yml:641` Trivy image scan `exit-code: "0"` (non-blocking, documented); `:596-605` Trivy fs blocks only CRITICAL.
  - `ci.yml:572,601` `trivyignores: Bliss-Work/.trivyignore` — file was deleted (commit d9966bd9; `git ls-files | grep trivyignore` empty). Potential: trivy-action may error or ignore silently; not verified.
  - `--passWithNoTests` on packages/app, shared, ui, apps/desktop, services/graph-gw (package.json test scripts): an accidental glob/config break would still pass; currently each has tests (app 253 files, shared 42, ui 6, desktop 45, graph-gw 6).
  - `ci.yml:657` `go install govulncheck@latest` unpinned; `loadtest/ci-gate.sh` `grafana/k6:latest`.
  - `security-trivy-image` matrix omits Rust images and sticky-svc/telemetry-svc.
  - No required-skip guard: pytest `importorskip("fastapi"/"pytest_asyncio"/"httpx"…)` appears ~100 times; if a dependency fails to install the module silently skips rather than errors.
- Impact: low.
- Verification: grep the cited lines.
- Remediation: fail on `skipped` count increase (`pytest -rs` + `--strict-markers` + script), pin tools.
- Prerequisites: none
- Complexity: S
- Evidence: ```continue-on-error: true``` (ruff format) / ```exit-code: "0"```
- **Remediation status:** PARTIAL — Removed the deleted trivyignores reference, CRITICAL image scan blocks, tools pinned, importorskip-style skips fail unit jobs. ruff format stays non-blocking and ruff scope/--passWithNoTests/Rust-image scans are unchanged (NEEDS-DECISION on style).

#### TEST-22 — Developer hazard: testcontainers-backed integration tests spawn containers on whatever Docker daemon the runner uses
- Severity: P3 | Status: Confirmed | Platform: infra | Component: tests (auth/task/billing/integrations/sticky conftests)
- Location: `services/{auth,task,billing,integrations,sticky}-svc/tests/integration/conftest.py` (`PostgresContainer("postgres:17-alpine")` fallback when `TEST_DATABASE_URL` unset)
- Explanation: Running `pytest -m integration` on this prod host (host docker socket) creates containers next to production; the sandbox runner (`tools/dev/python-svc-sandbox.sh`) avoids this by passing `TEST_DATABASE_URL` and no docker socket. Not a defect in CI; a warning for whoever runs suites here.
- Impact: resource contention on a VM that has crashed under load.
- Verification: read conftests (dual-mode DSN/testcontainers).
- Remediation: document; always use the sandbox runner on this host.
- Prerequisites: none
- Complexity: S
- Evidence: ```dsn = os.environ.get("TEST_DATABASE_URL")\n if dsn: yield dsn; return\n from testcontainers.postgres import PostgresContainer```
- **Remediation status:** PREPARED — Rule + proposed fixture guard documented (sandbox runner only; never pytest -m integration on the prod Docker socket) in TEST_HYGIENE_PLAN s5 and host runbook s12.


### ═══ INFO (14) ═══

#### APP-14 — Third-party signing action pinned to a mutable branch commit; macOS release leg fails hard without credentials on every push-triggered run
- Severity: INFO | Status: Confirmed | Platform: ci | Component: `release.yml`
- Location: `GIT/.github/workflows/release.yml:483` (`sslcom/esigner-codesign@b7f8ff36... # develop`), `apps/desktop/build/notarize.cjs` (`MAC_NOTARIZE_REQUIRED`)
- Explanation: The action is SHA-pinned (good) but the SHA comes from the `develop` branch and the workflow itself carries a "SECURITY TODO (blocking, before first signed release)". Separately, with `MAC_NOTARIZE_REQUIRED=true` on non-`build_only` runs the mac matrix leg throws without Apple secrets, and the publish job is allowed to continue with a PARTIAL release (`Report platform coverage`), so each push-triggered run is red on macOS by design.
- Root cause / Impact: Noise; signing step unreviewed.
- Verification: read the cited lines.
- Remediation: Review and re-pin to a tagged release; move mac leg to `release-macos.yml` only.
- Prerequisites: none
- Complexity: S
- Evidence: ```uses: sslcom/esigner-codesign@b7f8ff36fc0de8690fbbab8e5b4421d29802f747 # develop```

---
- **Remediation status:** PARTIAL — Entirely workflow-side (release.yml pin to tagged SHA, move mac leg to release-macos.yml): handed to W2 in handoff/W7-to-W2.md; nothing changed in W7 tree.

#### ARCH-18 — Kafka and Redis are single-node with RF=1 / no replica; Postgres is single instance (accepted single-VM topology)
- Severity: INFO | Status: Confirmed | Platform: infra | Component: kafka, redis, postgres
- Location: `docker-compose.prod.yml:754-800` (`KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR: 1`, `REPLICATION_FACTOR` default 1 in kafka-init), redis block, postgres block (published `0.0.0.0:5432`, gated only by a host DOCKER-USER allowlist script I could not verify without root).
- Explanation: Any broker/VM loss is total event-bus loss; durability relies on the outbox tables (which ARCH-02 shows are not being pruned/backed up by timers). Port 5432 exposure depends on `infra/host/db-allowlist.sh` having been applied: Not verified (needs iptables root).
- Remediation: documented trade-off; verify allowlist with `nmap`/iptables as root.
- Complexity: L
- Evidence: ```ports: - "0.0.0.0:5432:5432"```
- **Remediation status:** NO-ACTION — Accepted single-node topology, now documented (DEPLOYMENT s11, SERVICE_ARCHITECTURE s6). Postgres is loopback-bound by default in source; DOCKER-USER allowlist still unverified (needs root).

#### ARCH-19 — Outbox claim transactions hold row locks across the Kafka produce (accepted trade-off, bounded)
- Severity: INFO | Status: Confirmed | Platform: backend | Component: messaging-svc/internal/kafka/outbox.go, notification-svc/internal/outbox, Python pollers
- Location: `services/messaging-svc/internal/kafka/outbox.go:48-60` (publishTimeout 10 s, batch 500), `services/messaging-svc/internal/store/outbox_drain.go:84-100`.
- Explanation: A broker stall holds up to 500 rows locked (and a pooled DB connection) for <=10 s per attempt; Python pollers use lease columns instead (`claim_rows` + `start_lease_renewal`). Documented and bounded; noted only because a broker outage multiplies connection hold time x replicas x services.
- Remediation: none required.
- Complexity: -
- Evidence: ```publishTimeout bounds one Kafka write. The claim transaction (and with it the row locks) is held open across the write```

---------------------------------------------------------------------------------------------------
- **Remediation status:** NO-ACTION — Premise stale: Store.Drain commits claim+lease before publish and completes in a separate tx, so row locks are not held across Kafka. OUTBOX s8 corrected; stale outbox.go comment handed off (#5).

#### DB-19 — Documentation drift (INFO)
- Severity: INFO | Status: Confirmed | Platform: docs | Component: infra/systemd, compose, docs
- Location: `infra/systemd/blisswork-backup.service:2` ("all six service DBs"; script covers nine: backup-db.sh:38), `docker-compose.prod.yml:73,545-549,554` (max_connections 200 / 6144M limit vs 1000 / no limit), `services/messaging-svc/migrations/0035_task_discussions.sql:5` and `scripts/check-migrations.mjs:131` (runner re-exec / refuses claims), `infra/postgres/audit/archive-init.sql` and `docs/BACKUPS.md:66-76` (accurate that nothing is deployed, but the "prepared" artifacts are not wired anywhere).
- Remediation: refresh comments with the next change to those files.
- Prerequisites: none
- Complexity: S
- Evidence: ```#   6 HTTP services x 10 max backends x 2 replicas   = 120 … 128 of max_connections=200```

---
- **Remediation status:** PARTIAL — Docs side: BACKUPS/DEPLOYMENT/ARCH notes, 0035 RLS correction recorded (migration 0053 + SERVICE_ARCHITECTURE). Stale compose max_connections/6144M comments are W1's (handoff #1); applied 0035 not editable.

#### GO-10 — Documentation/comment drift in Go source
- Severity: INFO | Status: Confirmed | Platform: backend | Component: messaging-svc, ws-gateway, compose
- Location: `services/messaging-svc/internal/store/store.go:188-190`; `services/messaging-svc/internal/api/api_helpers.go:160`; `docker-compose.prod.yml:676`
- Explanation: (a) store.go says "sixteen migration files" and that the media backend "pins it to one replica today"; there are 55 migration SQL files and prod runs 2 replicas on a shared volume. (b) api_helpers.go says the replay outbox keeps "7 days of Redis"; ws-gateway `outboxTTL` is 24 h ("Was 7 days"). (c) compose comment says "WS_MAX_CONNECTIONS=25000" while the value is now 0 (GO-03).
- Root cause: Comments not updated with code.
- Impact: Misleads operators reasoning about capacity and retention.
- Verification: `ls services/messaging-svc/migrations/*.sql | wc -l` = 55; `grep -n outboxTTL services/ws-gateway/internal/store/outbox.go`.
- Remediation: Fix the comments.
- Prerequisites: none
- Complexity: S
- Evidence: ```const outboxTTL = 24 * time.Hour   // vs "7 days of Redis" in api_helpers.go:160```

---
- **Remediation status:** PARTIAL — Verified: (a) store.go and (b) api_helpers.go comments fixed by W4; (c) compose still carries stale WS_MAX_CONNECTIONS=25000/7-day Redis comments (W1 file, handoff #1).

#### OBS-02 — Audit and remediation were therefore performed on an isolated export of 56f4525a
- Severity: INFO | Status: Confirmed | Platform: process | Component: audit method
- Location: `/home/blisswork/projects/Bliss-Work-remediation` (throwaway git repo, baseline commit of `git archive 56f4525a`) *(Corrected 2026-12-30: `~/projects/Bliss-Work-remediation/` no longer exists; the patch is in `~/archive/projects/`.)*
- Explanation: Findings carry line references to 56f4525a, the tree the investigators read before 07:21. The tenant-isolation tracer verified its cited paths are identical at 3d28c0ce except billing donation routes. All remediation edits are made in the export and delivered as a patch; the live checkout was not modified (a handful of stray edits made by early remediation agents after the reset were saved to the scratchpad and reverted).
- Root cause: n/a
- Impact: fixes are not live and not applied to the production checkout; applying them is an owner decision.
- Verification: `git -C /home/blisswork/projects/Bliss-Work-remediation log --oneline`
- Remediation: none required; see 13_REMEDIATION_STATUS.
- Prerequisites: none
- Complexity: S
- Evidence: ```baseline export of 56f4525a```
- **Remediation status:** NO-ACTION — Method note recorded in ENGINEERING_STATUS s11: audit/remediation done on an isolated export of 56f4525a; live checkout untouched; patch delivery is an owner decision.

#### PY-24 — Request body cap is Content-Length-only in every Python service
- Severity: INFO | Status: Confirmed | Platform: backend | Component: `*/app/middleware.py` (task, billing, telemetry, sticky, integrations, auth)
- Location: e.g. `services/task-svc/app/middleware.py:23-44`, `services/billing-svc/app/middleware.py:18-35`
- Explanation: the 1 MiB limit is enforced only from the `content-length` header; a chunked request bypasses it. Edge defence: Caddy `request_body max_size 1MB` is configured only for the AEIV webhook (`Caddyfile.waf:262`); other routes rely on the WAF default (not verified here).
- Remediation: wrap `receive()` to count bytes. Complexity: S.
- **Remediation status:** RESOLVED-SRC — Request-size limiter in task, billing, telemetry, sticky and integrations is now a pure-ASGI wrapper that counts streamed bytes (chunked bodies capped too); auth-svc already streamed. Tests added in each service (not run).

#### PY-25 — Purchase flow has no refund/dispute handling; `refunded` status unreachable; double-capture only logged
- Severity: INFO | Status: Confirmed | Platform: backend | Component: billing-svc (latent)
- Location: `app/routes/razorpay_webhook.py:55-57,184-189` (only `payment.captured`/`failed`/informational handled); `app/purchase_attempts.py:log_double_capture`
- Explanation: no code writes `status='refunded'` (grep), `payment.refunded`, chargeback and `refund.*` events fall to "unhandled event type"; credits are never clawed back and a refunded purchase stays `completed`. Double capture is surfaced only as a structured ERROR log (no metric/alert). Several Razorpay behaviours are documented in the code as NOT verified against a live account (automatic-capture hedge `payment_capture` + `payment.capture`; receipt-filter ambiguous-timeout recovery; duplicate-receipt error heuristic) and GST base is labelled "UNRESOLVED / flagged for confirmation" (`pricing_quote.py` module docstring). These are go-live gates, not current defects.
- **Remediation status:** NEEDS-DECISION — Refund/dispute handling is a product + accounting decision (credit clawback policy). Not implemented; webhook already no longer lets a replay corrupt a final row. Recommend: handle refund.processed by reversing credits via a ledger entry once policy is set.

#### PY-26 — Documentation/infra drift noticed while verifying
- Severity: INFO | Status: Confirmed | Platform: infra | Component: docker-compose.prod.yml, infra/systemd
- Explanation: (a) compose comment at `docker-compose.prod.yml:841-845` describes credit enforcement that has no caller (PY-02); (b) systemd units hard-code `/home/ubuntu/BlissWork/Bliss-Work` while this host's repo is `/home/blisswork/projects/Bliss-Work/Bliss-Work` (units would fail here as written; install state not checked); (c) `billing-svc/app/outbox_helpers.py:1-4` docstring says "No poller/Kafka producer exists yet" although `outbox_poller.py` exists and runs; (d) `billing-svc/app/jobs/run_renewals.py` docstring says not wired into infra, which is still true.
- **Remediation status:** PARTIAL — (a) compose comment now says NOT ACTIVE (W1), (b) systemd units templated with @REPO@ (W2), verified; (c) billing outbox_helpers.py docstring still stale (handoff #7); (d) still true, documented.

#### SEC-A-12 — Documentation drift: docs/comments state per-service secret isolation and WS ticket as shipped
- Severity: INFO | Status: Confirmed | Platform: docs | Component: docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, project memory
- Location: `docker-compose.prod.yml:108-122`, `services/ws-gateway/internal/server/server.go:60-70`
- Explanation: Older plan text describes per-service internal-secret files; the compose file says that was reversed. WS ticket docs describe a mitigation that is source-only.
- Root cause: Docs not updated after the revert.
- Impact: Misleading assurance for reviewers.
- Verification: compare compose comment vs plan.
- Remediation: Update docs to current state.
- Prerequisites: none
- Complexity: S
- Evidence: ```See the dated addendum in docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 2```

---
- **Remediation status:** RESOLVED-SRC — Docs corrected: AUTH_AUTHZ_REMEDIATION_PLAN status block + addendum (isolation reverted 2026-09-03, allowlist compose now source-only/untested/not deployed), WEBSOCKET_ARCHITECTURE s1.10 (tickets disabled everywhere), KEY-ROTATION, SECURITY; verified against compose/ws-gateway/client/Caddy.

#### SEC-B-20 — Hygiene and documentation drift items
- Severity: INFO | Status: Confirmed | Platform: repo | Component: misc
- Location: `services/messaging-svc/internal/extmail/syncer/worker.go.bak2` (tracked backup file in a production Go package); `infra/caddy/Caddyfile`, `Caddyfile.waf`, `Caddyfile.internal.proposed` (three inert edge configs next to the live `Caddyfile.internal`); `services/shared/crypto/crypto.py:117-122` docstring vs auth-svc config (see SEC-B-06); `docker-compose.prod.yml` header says "no per-service ... NOT"; observability stack declared in compose but not running; `.env.prod` `REQUIRE_EMAIL_VERIFICATION=false` and `EMAIL_PROVIDER=Hostinger Email` (display string) in production (auth investigator should assess); `.env` DOMAIN (communication.rnrtechs.com) differs from `.env.prod` DOMAIN (app.blissworknetwork.com) and is what compose interpolation (coturn realm, caddy ACME_EMAIL) uses.
- Impact: Operator confusion; wrong config could be mounted on rollback.
- Remediation: Delete .bak2; mark inert Caddyfiles clearly or move to docs/.
- **Remediation status:** PARTIAL — Docs/pointers done (DEPLOYMENT s11, OPERATIONS). Tracked worker.go.bak2 and inert Caddyfile/Caddyfile.waf/.proposed need non-docs owners (handoff W8-to-owners #8); .env DOMAIN item is host config.

#### SEC-B-21 — Desktop installers served from /downloads include unsigned test builds
- Severity: INFO | Status: Confirmed | Platform: infra/desktop | Component: nginx /downloads
- Location: `/home/ubuntu/BlissWork/downloads` (mounted at `docker-compose.prod.yml` nginx volume, `infra/nginx/default.conf:/downloads/`) contains `BlissWork-mac-arm64-unsigned-test.zip`, `BlissWork-mac-x64-unsigned-test.zip`, exe/deb/AppImage; served with `Content-Disposition: attachment`, `nosniff`.
- Explanation: Serving unsigned binaries from the production download path trains users to bypass OS warnings; update manifests (`latest*.yml`) integrity depends solely on TLS. Out of my scope to assess the updater (desktop investigator).
- Remediation: Remove unsigned artefacts from the public path; sign/notarize.

---
- **Remediation status:** PARTIAL — publish-macos-testing-builds.sh now refuses without ALLOW_UNSIGNED_TEST_PUBLISH=1. Existing unsigned files must be removed by hand and nginx/site configs are other owners' (handoff).

#### TEN-06 — Documentation drift: migration 0035 claims threads/thread_members have no RLS (they do); prior claim (b) partly refuted
- Severity: INFO | Status: Confirmed | Platform: backend | Component: messaging-svc migrations
- Location: `services/messaging-svc/migrations/0035_task_discussions.sql:29-31` vs `0007_rls.sql:41-56`
- Explanation: 0035 says "No RLS policy, matching threads/thread_members (0003_threads_inbox.sql)". But `0007_rls.sql` lists `'threads'` and `'thread_members'` in `org_tables` and ENABLEs+FORCEs RLS with the `org_isolation` policy on them (both have org_id). So only `task_discussions` (org_id column) truly lacks RLS in messaging; its handlers (`OpenTaskDiscussion`, `BulkTaskDiscussions`, `SendTaskDiscussionMessage`, store/task_discussions.go) gate by conversation membership (`OpenConversation` -> `requireSameOrgUser`) or `requireChannelMember` and `WHERE td.org_id = $1`, and the bulk query JOINs `conversation_members`/`channel_members` on the caller. `task_id` is opaque (not validated against task-svc) so a caller can tag their own DM/channel with any task id, but that only affects rows the caller already belongs to.
- Remediation: add `SELECT apply_org_isolation('task_discussions');` in a new migration; fix the 0035 comment.
- Complexity: S
- Evidence:
```
-- 0035: "No RLS policy, matching threads/thread_members"   -- 0007: 'threads', 'thread_members' in org_tables[]
```
- **Remediation status:** RESOLVED-SRC — Applied 0035 comment cannot be edited; migration 0053 header (W4) already states threads/thread_members have RLS since 0007 and enables RLS on task_discussions. Verified 0053 safe (all access via withOrg/begin_org or bypass). Docs correction handed to W8.

#### TEN-07 — billing-svc /webhooks/razorpay reachable through the public edge; stale docstring
- Severity: INFO | Status: Confirmed | Platform: infra/backend | Component: caddy + billing-svc
- Location: `services/billing-svc/app/routes/razorpay_webhook.py:80`; `infra/caddy/Caddyfile.internal` (`handle_path /api/billing/*`, no rule for `webhooks/razorpay`)
- Explanation: In the deployed tree the mounted Caddyfile has no block for the direct Razorpay receiver (the Prod-Sid version had a comment "must never be public"; the current one has none, `grep -c webhooks/razorpay` = 0 in all three Caddyfiles). Docstring cites a non-existent `config.razorpay_direct_webhook_enabled` ("OFF by default"). Safe today because `verify_webhook_signature` returns False when `RAZORPAY_WEBHOOK_SECRET` is empty (razorpay.py:229) and `.env.prod` has no RAZORPAY_* names; it becomes live the moment a secret is set.
- Remediation: block `*/webhooks/razorpay` at the edge or add the feature flag the docstring describes.
- Complexity: S
- **Remediation status:** RESOLVED-SRC — Docstring is accurate: config.razorpay_direct_webhook_enabled now exists (default false, route 404s) and W1's Caddyfile.internal now 404s */webhooks/razorpay. No W9 change needed beyond verification.

