# BlissWork Bug and Security Audit

Audit date: 2026-11-30. Read-only source/config audit. No secret values were read or included. No P0 defect was confirmed.

## Scope and method

Compared Rust ports against legacy Go/Python implementations for auth-svc, billing-svc, task-svc, notification-svc, messaging-svc, ws-gateway, sticky-svc, sticky-relay, doc-converter, email-worker, telemetry-svc and integrations-svc. Reviewed auth/session handling, tenant isolation, webhook contracts, RLS migrations, API contracts, deploy rollback behavior, CI triggers, and common web/security classes (SQLi, command injection, SSRF, XSS, CSRF, CORS, secrets logging, rate limiting, payload limits, WebSocket authorization).

## Confirmed functional defects

### FUNC-01 — Rust auth/billing still implement retired AEIV hosted donation flow

- **Severity / category:** P2 now, P1 if enabled; migration parity.
- **Affected:** `rust-services/auth-svc`, `rust-services/billing-svc`, frontend billing client.
- **Evidence:** Rust still serves hosted donation routes at `rust-services/auth-svc/src/routes/billing.rs:383-399,449-483,512-543`; Python retired them at `services/auth-svc/app/routes/billing_donation.py:1-32`; Rust billing route set at `rust-services/billing-svc/src/app.rs:41-141` lacks config/checkout/verify/refresh/cancel/receipt/internal-event routes that Python has (`services/billing-svc/app/routes/__init__.py:19-27`, `donations.py:125-137`, `donation_payments.py:27-56`, `internal_donations.py:56`); frontend expects them at `packages/shared/src/api/billingClient.ts:209,284,296`; `GET /donations/config` falls into a UUID route and 404s at `rust-services/billing-svc/src/routes/donations.rs:51-55`.
- **Root cause:** Rust port targeted an earlier donation design; modern Razorpay donation state machine exists only in Python. Approved exception: `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt:9-10`.
- **Impact:** Enabling Rust auth/billing breaks donation purchase, verification, refund/dispute handling and reconciliation.
- **Recommendation:** Keep these services on Python until the full state machine, AEIV event receiver and hand-over behavior are ported and differentially tested.
- **Complexity / regression risk:** L / H.
- **Verification:** Mocked Razorpay + AEIV differential run, route matrix, signed webhook replay tests.

### FUNC-02 — Rust direct Razorpay webhook guard/readiness differs

- **Severity / category:** P2 now, P1 if enabled; webhook contract.
- **Affected:** `rust-services/billing-svc`.
- **Evidence:** Python disables direct webhook by default and returns 404 unless explicitly enabled (`services/billing-svc/app/routes/razorpay_webhook.py:81-85`; `services/billing-svc/app/config.py:133`; readiness `:95-108`). Rust always exposes the route (`rust-services/billing-svc/src/app.rs:111`, `routes/webhook.rs:79-93`) and requires a webhook secret whenever Razorpay is enabled (`rust-services/billing-svc/src/config.rs:182-204`).
- **Root cause:** Missing `RAZORPAY_DIRECT_WEBHOOK_ENABLED` port.
- **Impact:** Readiness can fail when AEIV owns the only registered webhook; if a secret is configured, a second direct webhook may be accepted that Python deliberately hides.
- **Recommendation:** Port the flag and readiness semantics exactly.
- **Complexity / regression risk:** M / M-H.
- **Verification:** Flag-off/flag-on contract tests against Python vectors.

### FUNC-03 — Rust task-svc timed recurring deadlines return 501

- **Severity / category:** P2 now, P1 if enabled; migration parity.
- **Affected:** `rust-services/task-svc`.
- **Evidence:** `rust-services/task-svc/src/create.rs:16-21` returns 501 until a time-zone resolver is configured; `deferred.rs:667-672` returns a D-T1 owner-decision 501; `create.rs:1219-1226` asserts the 501. Exception: `RUST_APPROVED_EXCEPTIONS.txt:11`.
- **Impact:** Timed recurring tasks unavailable if Rust task-svc becomes default.
- **Recommendation:** Keep Python task-svc until the resolver and deferred semantics are ported.
- **Complexity / regression risk:** L / H.
- **Verification:** Differential recurring-task tests with multiple time zones.

### FUNC-04 — Refresh rejection response omits `reason` on common paths

- **Severity / category:** P2; API contract.
- **Affected:** `rust-services/auth-svc` refresh route.
- **Evidence:** Python always carries a reason (`RefreshError.reason = reason or code`) and emits `{detail,code,reason}` (`services/auth-svc/app/routes/auth.py:398-419,461-463`; `service.py:778-795`). Rust emits `reason` only when it differs from `code` (`rust-services/auth-svc/src/routes/auth.rs:225-234,272-282`). Python integration tests assert `reason` (`services/auth-svc/tests/integration/test_refresh_reuse.py:111-132`); Rust tests only check detail/code (`rust-services/auth-svc/tests/postgres/auth.rs:594-606`).
- **Impact:** `reused`, `expired`, `deactivated` and `unknown` responses differ from the legacy contract; clients or contract tests expecting the field can break.
- **Root cause:** "Additive field" interpretation diverged during port.
- **Recommendation:** Emit `reason` for every Python-shaped rejection; add body-equality tests.
- **Complexity / regression risk:** S / L.
- **Verification:** Differential refresh-rejection vector suite.

### FUNC-05 — Refresh-token reuse race remains open in both implementations

- **Severity / category:** P2; session security / race condition.
- **Affected:** Python and Rust auth-svc.
- **Evidence:** `docs/migration/rust/R7-refresh-token-reuse-race.md:3-40` marks the issue OPEN. Both implementations use `FOR UPDATE` on the presented token but judge freshness with `issued_at`, which defaults to PostgreSQL transaction start time (`services/auth-svc/migrations/0001_init.sql:43-52`). Rust logic at `rust-services/auth-svc/src/service.rs:634-745` checks `later.issued_at > successor.issued_at` at `:665-678`. A Rust burst test reproduced 3 successes out of 8 concurrent refreshes with one token; Python was not executed in that reproduction, but source equivalence is documented.
- **Root cause:** Lock acquisition order and transaction-start timestamp disagree under overlapping transactions.
- **Impact:** An attacker holding a current refresh token can obtain more than the single tolerated sibling session before reuse detection revokes the family; minted access tokens remain valid until their own expiry or invalidation. Not an indefinite token mint.
- **Recommendation:** Add nullable `refresh_tokens.replay_granted_at` under the existing row lock in a backward-compatible migration; only the first replay gets a row back. Apply to Python and Rust together.
- **Complexity / regression risk:** M / H.
- **Verification:** 8-way burst against both implementations plus family-state assertions.

### FUNC-06 — Rollback can create a mixed Rust/legacy fleet

- **Severity / category:** P2; deploy reliability.
- **Affected:** deploy machinery.
- **Evidence:** Rate-limiter models are incompatible and rollout drains affected services (`Makefile:463-467`, `:1021-1037`); rollback uses plain compose up without `rust_drain` (`Makefile:1298-1320`, `:1381-1399`).
- **Impact:** A rollback may leave replicas of both implementations running; callers can consume up to double the intended rate limit.
- **Recommendation:** Call `rust_drain` for `RUST_DRAIN_SERVICES` before rollback and assert `RUST_ACTIVE` state.
- **Complexity / regression risk:** S / M.
- **Verification:** Rollout/rollback simulation in staging with rate-limit counters.

### FUNC-07 — Migration check fails on inlined org-isolation policies

- **Severity / category:** P2; tenant-isolation hardening / CI.
- **Affected:** auth-svc and messaging-svc migrations.
- **Evidence:** `npm run check:migrations` failed with 3 problems: `services/auth-svc/migrations/0032_invite_batches.sql`, `services/messaging-svc/migrations/0046_ext_mail.sql`, `0047_ext_mail_hardening.sql` inline the policy block instead of calling `apply_org_isolation` defined at `auth-svc/migrations/0013_org_isolation.sql:57-95` and `messaging-svc/migrations/0026_org_isolation.sql:66-104`. `0032_invite_batches.sql:29-38` checks `pg_policies` by `policyname`/`tablename` only, lacking `schemaname = current_schema()`; the helper includes the schema guard at `0013:66,78`.
- **Root cause:** Copy-pasted RLS policy definitions drifted from the single helper; the check script explicitly warns that earlier copies lost the schemaname guard.
- **Impact:** Cross-schema policy confusion risk and red migration CI. Database-per-service reduces exploitability, but the invariant is broken.
- **Recommendation:** Replace each inline block with `SELECT apply_org_isolation('<table>')`; add the schema guard where a custom policy must remain.
- **Complexity / regression risk:** S-M / M.
- **Verification:** `npm run check:migrations` plus fresh-DB RLS cross-schema test.

### FUNC-08 — CI path filter omits rust-first self-test

- **Severity / category:** P3; CI.
- **Evidence:** `.github/workflows/rust-services.yml:16-28` triggers on `scripts/ci/check-rust-first.sh` but not `scripts/ci/check-rust-first.test.sh`; the job runs the self-test at `:70-71`.
- **Impact:** Changes to the self-test alone may not trigger CI.
- **Recommendation:** Add the `.test.sh` path to the workflow filter.
- **Complexity / regression risk:** S / L.
- **Verification:** Workflow trigger simulation.

### FUNC-09 — Duplicate migration numbers

- **Severity / category:** P2; migration reliability.
- **Evidence:** Duplicate numeric prefixes include `services/messaging-svc/migrations/0014_forward_link.sql` vs `0014_message_features.sql`, `0022_channel_message_actions.sql` vs `0022_repair_channel_owners.sql`, `0029_call_recordings_one_active_per_call.sql` vs `0029_call_transcript.sql`, `0034_idempotency_state.sql` vs `0034_message_stars.sql`; task-svc has `003_column_encryption.sql` vs `003_rls.sql` and `014_idempotency_actor_fingerprint.sql` vs `014_task_reassignment.sql`.
- **Impact:** Depending on runner ordering, migrations may apply in different orders across fresh and existing databases; checksum ledgers may be ambiguous.
- **Recommendation:** Verify runner semantics before renumbering; if renumbering is needed, preserve applied-migration ledger compatibility.
- **Complexity / regression risk:** M / H.
- **Verification:** Fresh DB migration, existing DB migration, checksum comparison.

## Confirmed security findings

### SEC-01 — Messaging media routes bypass Coraza WAF

- **Severity / category:** P2; WAF exposure, verification required.
- **Evidence:** `infra/caddy/Caddyfile.internal:144-154` handles attachment, media and recording paths before `coraza_waf` at `:156-167`; comments at `:145-147` explain the deliberate bypass for large uploads and HMAC query strings.
- **Impact:** OWASP CRS body rules do not inspect these upload/playback endpoints. This is acceptable only if messaging-svc enforces authentication, tenant ownership, content type and size limits itself.
- **Recommendation:** Verify handler-level controls; add equivalent WAF checks where gaps exist. Do not simply move small-file rules in front of large uploads.
- **Verification:** Authorized negative tests with oversized bodies, wrong content types, cross-tenant object ids and unauthenticated requests.

### SEC-02 — Postgres published on all host interfaces

- **Severity / category:** P2; network exposure, verification required.
- **Evidence:** `docker-compose.prod.yml:594-609` binds `0.0.0.0:5432`; safety depends on the DOCKER-USER rule installed by `infra/host/db-allowlist.sh`.
- **Impact:** A firewall mistake exposes the database off-host.
- **Recommendation:** Bind to a private interface and verify the live firewall rule; no database change performed in this audit.
- **Verification:** External port scan and `iptables -S DOCKER-USER` on the host.

### SEC-03 — Dirty-tree deploy override

- **Severity / category:** P2; change control.
- **Evidence:** `Makefile:732-752` refuses a dirty tree unless `DEPLOY_ALLOW_DIRTY=1`; worktree had 121 modified, 69 untracked and 1 deleted file at audit start.
- **Impact:** Unreviewed changes can be deployed if the override is used.
- **Recommendation:** Require clean tree or reviewed artifact digest for production.
- **Verification:** Deploy dry-run with dirty tree and with reviewed digest.

### SEC-04 — Redis password-only transport

- **Severity / category:** P3; accepted residual risk.
- **Evidence:** `docker-compose.prod.yml:628-643` documents why bundled Redis stays password-only on the private compose network; custom-CA verification in ws-gateway is a known blocker.
- **Impact:** If network isolation fails, credentials and replay data are exposed on the wire.
- **Recommendation:** Keep Redis unpublished; move to managed TLS Redis with a publicly trusted CA or implement private-CA verification in ws-gateway.
- **Verification:** Confirm no published Redis port and private-network membership.

## Checks performed with no confirmed defect

- Static scan found no confirmed production SQL injection, command injection, secret logging, or user-controlled SSRF in the audited paths.
- Authz verification uses a single Redis `MGET` for sentinel/user/org in Python, Go and Rust (`services/shared/authz_version/authz_version.py:184-186`, `services/shared/authzver/authzver.go:176`, `crates/bliss-authz/src/lib.rs:444-465`).
- `readcache` is org/reader-scoped and invalidates after commit (`services/messaging-svc/internal/readcache/readcache.go:113-122,240-266,279-333`).
- WebSocket cleanup/resync behavior was reviewed and not flagged (`packages/shared/src/ws-client/WsClient.ts:183-215,240-259,503-520,798-820`; `reconnectResync.ts:44-56,92-118`).
- `.env`, `.env.prod` and `keys/` are untracked; no committed secret file was found. `loadtest/k6/tokens.json` is an empty tracked blob, not a credential.
- Notification, sticky, sticky-relay, doc-converter, email-worker, telemetry and integrations route matrices matched their legacy counterparts; no confirmed contract defect beyond the items above.

## Verification status

Rust full test suite executed: 1427 passed, 0 failed, 283 ignored. Clippy with `-D warnings` failed on 3 test-code lints only; formatting check failed on auth-svc source/tests. Migration check failed as recorded in FUNC-07. Go/Python/frontend suites were blocked by missing toolchains/dependencies; see `BLISSWORK_COMPLETE_CODEBASE_AUDIT.md` for exact blockers. No live security probe was run.
