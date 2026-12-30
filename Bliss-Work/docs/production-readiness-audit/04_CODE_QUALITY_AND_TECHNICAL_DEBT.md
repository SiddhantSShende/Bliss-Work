# 04 — Code Quality and Technical Debt

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** code-quality, architecture-coupling and technical-debt findings across Go, Python, Rust, web, desktop and mobile. **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

Method note: no linters, complexity tools or dead-code scanners were executed (no installs/builds on the production host). Findings come from reading code. File size alone is not treated as a defect. Marker scan results from the investigators: no TODO/FIXME/HACK/XXX markers in non-test Go source, none in Python services; Rust has stale 'never compiled' status headers (RS-07).

**34 findings in scope:** P0 0 · P1 0 · P2 0 · P3 29 · INFO 5



## Findings

### APP-12 — Documentation drift: desktop release docs and sources reference versions/paths that do not match the live feed and this host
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

### ARCH-10 — `mail.owner_state_changed` events have a producer but no consumer (integrations-svc `mail_sync_worker` does not exist)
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

### ARCH-11 — billing-svc internal API (/internal/v1/billing/*) has no callers; compose/config still wire auth-svc -> billing-svc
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

### ARCH-12 — `.env.prod.example` omits variables production needs; many code-read variables are declared nowhere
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

### ARCH-15 — Event contract and routing logic are hand-duplicated across Go / Python / Rust / TypeScript with no generated schema or cross-language contract test; topics have no schema version
- Severity: P3 | Status: Confirmed | Platform: backend | Component: services/*, rust-services/*, packages/shared
- Location: topic/type constants repeated in `services/messaging-svc/internal/events/events.go`, `services/notification-svc/internal/events/events.go`, `services/task-svc/app/events.py`, `services/auth-svc/app/events/outbox.py`, `services/ws-gateway/internal/contract/contract.go`, `rust-services/*/src/events.rs`, `rust-services/ws-gateway/src/contract.rs`, `packages/shared/src/types/events.ts`; routing "must be made in both" (contract.go:50-54); billing events carry no `type`/`eventId` (notification events.go:120-130) and are deduplicated by raw-byte hash; `auth.events` topic is unversioned while others are `.v1`; no envelope version field (grep schemaVersion: none).
- Explanation: Contract evolution relies on "optional fields" convention. Concrete drift already found: ARCH-05, ARCH-06, ARCH-10. Parity between Python and Rust producers where checked (integrations activity event, partitioners) is good, but only by hand/tests inside each language.
- Impact: silent event drops on any new type; mixed Python/Rust rollouts risk divergence.
- Remediation: one schema source (JSON Schema/Protobuf) with codegen for all four languages and a CI step that fails on a produced type with no consumer/route (or an allow-listed "internal-only").
- Prerequisites: none.
- Complexity: L
- Evidence: ```// Neither side is generated from the other; a routing change must be made in both.```
- **Remediation status:** NEEDS-DECISION — NEW docs/architecture/EVENT_CONTRACT_PROPOSAL.md: single JSON Schema source + checked-in codegen + CI gates; alternative (a) restore routing spec + parity test. Notes missing event-routing-spec.ts. Owner chooses; recommended default (a) now.

### ARCH-16 — API versioning is inconsistent and there is no client-version negotiation while desktop/mobile clients auto-update on their own cadence
- Severity: P3 | Status: Confirmed | Platform: backend/desktop/mobile | Component: all HTTP APIs, infra/caddy/Caddyfile.internal
- Location: auth-svc routers `/auth/*`, `/admin/v1`, `/auth/billing`; telemetry `/telemetry`; task/integrations/sticky `/api/v1`; billing `/api/v1/billing` and `/internal/v1/billing`; messaging `/api/v1`; edge prefix strip `handle_path /api/<svc>/*` (Caddyfile.internal:196-240); `grep -rniE 'x-client-version|minClientVersion|upgrade_required'` over services/, packages/, apps/ -> no hits.
- Explanation: Breaking a path/shape on `/auth` or `/telemetry` has no version escape hatch; old desktop builds in the field cannot be told to upgrade, and no deprecation headers exist. Back-compat is enforced for migrations (scripts/check-migration-backcompat.mjs) but not for API schemas.
- Remediation: add `X-Client-Version` + server min-supported check returning 426, publish OpenAPI snapshots and a diff gate in CI.
- Prerequisites: none.
- Complexity: M
- Evidence: n/a (absence verified by grep).
- **Remediation status:** NEEDS-DECISION — Documented as limitation in SERVICE_ARCHITECTURE s6 (inconsistent prefixes, no client-version negotiation, grep-verified) with deferred minimal design (X-Client-Version, 426, OpenAPI diff). Needs support-window decision.

### DB-10 — Migration runners re-execute edited migrations (with RLS bypass) instead of refusing; check-migrations.mjs comment claims the opposite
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

### DB-18 — Duplicate / redundant indexes (messaging-svc call tables)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc
- Location: `services/messaging-svc/migrations/0015_calls.sql:120-121` (`idx_call_participants_user (user_id, call_id)`) duplicated by `0029_call_transcript.sql:123-124` (`idx_call_participants_user_call (user_id, call_id)`)
- Explanation: Byte-identical key definitions under two names → double write amplification on `call_participants`. (My scan of all migration dirs for same-table duplicate/prefix-redundant indexes found only this; `idx_call_screenshares_call` was already dropped by 0037.)
- Remediation: `DROP INDEX idx_call_participants_user_call;` in a new migration.
- Prerequisites: none
- Complexity: S
- Evidence: ```CREATE INDEX IF NOT EXISTS idx_call_participants_user_call ON call_participants (user_id, call_id);```
- **Remediation status:** RESOLVED-SRC — Migration 0052 drops the duplicate call_participants index idempotently with lock_timeout (runner is single-tx, so no CONCURRENTLY); static test added.

### FE-05 — ApiClient.req ignores caller AbortSignals: no cancellation on unmount or navigation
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

### FE-06 — Admin Panel (about 5.4K LOC) is statically imported into the public entry bundle; AdminApi signs out on any 403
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

### FE-07 — Dead or misleading client surface and stale comments (documentation drift)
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

### FE-09 — Message lists are neither virtualized nor memoized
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

### FE-10 — ESLint ruleset is minimal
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

### FE-11 — Member-analytics UI strings are hard-coded English; locale checker cannot see them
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

### FE-12 — Unknown /app/tasks/:view values render a task list instead of a 404, and a few inputs have `outline-none` without a visible focus style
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

### FE-13 — Production bundle silently falls back to localhost for optional service bases
- Severity: P3 | Status: Confirmed (code); Not triggered (all VITE_* names are present in .env.prod) | Platform: web | Component: apps/web/src/main.tsx
- Location: `apps/web/src/main.tsx:80-83` (`billingBase ... ?? "http://localhost:8010"`, `integrationsBase ?? "http://localhost:8005"`); `apps/web/vite.config.ts:11-18` (`REQUIRED_ENV` excludes both)
- Explanation: `VITE_BILLING_BASE` and `VITE_INTEGRATIONS_BASE` are not required at build time. If either is unset, a PROD bundle is baked with a loopback URL that the production CSP strip then blocks, and the feature breaks silently. `VITE_STICKY_BASE` has no fallback and leaves `stickyBase` undefined (feature off).
- Impact: Latent misconfiguration trap. `.env.prod` currently defines all VITE_ names (names-only check).
- Remediation: Make the fallbacks dev-only (`import.meta.env.DEV`) or add the vars to `REQUIRED_ENV`.
- Prerequisites: none
- Complexity: S
- Evidence: ```billingBase: http(env.VITE_BILLING_BASE) ?? "http://localhost:8010",```
- **Remediation status:** RESOLVED-SRC — VITE_BILLING_BASE and VITE_INTEGRATIONS_BASE added to a single REQUIRED_ENV (apps/web/src/requiredEnv.ts) used by vite.config.ts (build fails) and main.tsx (runtime backstop); localhost fallbacks remain reachable in dev only. Web Dockerfile defaults and .env.prod.example already define both. Untested.

### GO-07 — Background goroutines in messaging-svc without panic recovery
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

### OPS-14 — Systemd unit templates and docs describe a different host (documentation drift); a verbatim install would fail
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

### OPS-17 — Floating or tag-only third-party images; `:latest` defaults in compose
- Severity: P3 | Status: Confirmed | Platform: infra | Component: docker-compose
- Location: `docker-compose.extmail.yml:30` (`clamav/clamav:stable`, running in prod, ~1 GB RSS); `docker-compose.prod.yml:1433-1618` (otel-collector, prometheus, pushgateway, redis-exporter, kafka-exporter, alertmanager, tempo, loki, grafana pinned by version tag but no digest); every app image uses `${IMAGE_TAG:-latest}`
- Explanation: Core infra images (postgres, redis, kafka, caddy base, nginx, livekit, coturn, node) are digest-pinned, which is good; the clamav image is mutable (signature updates are handled in-container, but the engine can change on any pull) and `:latest` is the fallback if `IMAGE_TAG` is unset outside the Makefile (the Makefile errors when `.deploy/last-good` is absent, so this only bites manual `docker compose` use).
- Remediation: pin clamav and observability images by digest; drop the `:-latest` defaults (use `:?`).
- Prerequisites: none
- Complexity: S
- Evidence: ```image: clamav/clamav:stable```

---
- **Remediation status:** PARTIAL — clamav digest-pinned; alpine tag bumped. Observability images still tag-only; first-party ${IMAGE_TAG:-latest} default kept (deploy tooling sets IMAGE_TAG; a ':?' would break ad-hoc runs).

### PY-12 — Non-UUID path/query values reach uuid columns and surface as HTTP 500
- Severity: P3 | Status: Probable | Platform: backend | Component: task-svc routes, sticky-svc pins, billing-svc ledger/internal
- Location: `services/task-svc/app/routes/transitions.py:35,98,149,199` (`task_id: str`), `routes/reassign.py:62,176`, `routes/participants.py:60,218`, `routes/projects_write.py:44,139`, `routes/schedules.py:88,108`, `tasks_analytics.py` (`projectId` str); `services/sticky-svc/app/routes/pins.py:116` (`ack_delivery(task_id: str)` while sibling routes use `uuid.UUID`); `services/billing-svc/app/routes/balance.py:29-36` (`before`), `routes/internal.py:25-60` (org_id/user_id path params); error handlers in each `app/errors.py` register only HTTPException, RequestValidationError and a catch-all 500.
- Explanation: a malformed id is bound to a `uuid` column (e.g. `tasks.id uuid`, `sticky_pins.task_id uuid`), asyncpg raises DataError, the catch-all returns 500 and logs a traceback via `log.exception`. Sticky-svc already proves the intended pattern (`uuid.UUID` path type).
- Impact: noisy 5xx, error-rate alert pollution, log amplification by any authenticated client; no data exposure.
- Remediation: type path params as `uuid.UUID` (or add a handler mapping `DataError` 22P02 to 404/422).
- Prerequisites: none. Complexity: S
- Verification: static; handler list in `task-svc/app/errors.py:88-90`; `sticky-svc/migrations/001_init.sql:29` (`task_id uuid`).
- Evidence: ```async def ack_delivery(task_id: str, principal: Principal = PrincipalDep) -> Response:```
- **Remediation status:** RESOLVED-SRC — Malformed ids no longer 500: billing and sticky ack_delivery take uuid.UUID (422); task-svc maps asyncpg 22P02 to 422 in a DBAPIError handler (route signatures left as str to avoid churn). Tests added (not run).

### PY-16 — Dead, duplicated `_drain_once_legacy` outbox code in three services (and copy-paste of outbox/migration runners)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: task-svc/outbox.py:219, sticky-svc/outbox.py:188, billing-svc/outbox_poller.py:186 (also auth-svc/events/poller.py:193)
- Explanation: ~100-150 lines each, referenced by no caller or test (`grep -rn _drain_once_legacy` -> only the definitions). The comment blocks inside diverge between copies (task-svc/sticky-svc/billing). `run_migrations` is copy-pasted in 7 service `db.py` files; outbox pollers copy-pasted in 4. Drift risk when the shared `outbox_dlq` library is fixed.
- Remediation: delete legacy methods; factor the poller into `services/shared`. Complexity: M. Prerequisites none.
- Verification: grep above. Evidence: ```async def _drain_once_legacy(self) -> int:```
- **Remediation status:** RESOLVED-SRC — Dead _drain_once_legacy removed from auth, billing, task and sticky pollers (integrations/telemetry had none to remove).

### PY-17 — paise->rupees conversion uses float division in three places before Decimal comparison
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc
- Location: `app/routes/razorpay_webhook.py:77`, `app/routes/purchase_resolution.py:169`, `app/reconciliation.py:319`
- Explanation: `str(int(paise) / 100)` then `Decimal(str(...))*100` in `purchase_settlement.validate_paid_amount`. For amounts below ~1e13 paise the round trip is exact, so this is currently correct, but it is fragile, triplicated, and `str()` of large floats switches to exponent notation. `validate_paid_amount` can take integer minor units directly.
- Remediation: pass integer paise and compare to `expected_cents` without any division. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```paid_amount = str(int(payment["amount"]) / 100)```
- **Remediation status:** RESOLVED-SRC — paise<->rupee conversion uses Decimal (scaleb(-2)) everywhere (webhook, resolution, settlement, reconciliation); no float division left. Tests added (not run).

### PY-22 — Migration runner re-executes any migration whose file content changed after apply
- Severity: P3 | Status: Confirmed | Platform: backend/infra | Component: db.py `run_migrations` (all services)
- Location: `services/billing-svc/app/db.py:run_migrations` (same in task-svc, others): `previous != checksum` -> logs a warning and runs the file again
- Explanation: editing an applied migration silently re-runs it on the next boot. For billing-svc, an edit to 0010/0011/0012 after 0014 dropped the donation tables would re-create them (the 0014 checksum is unchanged so it will not run again). Same hazard for non-idempotent data migrations anywhere. Task-svc also has two files with prefix `003_` (`003_column_encryption.sql`, `003_rls.sql`), ordered lexically.
- Remediation: refuse to boot (or require an explicit env override) on a changed checksum. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```if previous is not None: log.warning("migration_file_changed_after_apply", ...)``` then `await apg.execute(sql)`.
- **Remediation status:** RESOLVED-SRC — Runners compare stored checksums and refuse to start on a changed applied migration unless MIGRATIONS_ALLOW_CHANGED_CHECKSUM=true (MigrationChecksumError). RISK: drifted prod ledgers will block boot until pre-checked or overridden once. || W9: W9 changed the default to non-strict (see DB-10).

### RS-06 — `rust-services/tmp/` (17 tracked files) is test side-effect output committed by accident and not git-ignored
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

### RS-07 — Stale "STATUS: written without a compiler; never compiled or executed" headers in code that is compiled and serving prod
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

### RS-14 — Latent secret exposure via `#[derive(Debug)]` on credential-bearing config structs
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

### SEC-B-17 — Supply-chain: `deepmerge` is aliased at the repo root to a third-party fork, with phantom root dependencies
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

### TEST-17 — Mock-only / fake-DB unit tests assert SQL strings and call wiring, not behaviour (samples) and ~120 tests have no assertion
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

### TEST-18 — Timing-based tests: 134 `time.Sleep` in Go tests, 57 sleeps in Python tests; `-race` used only in GitHub CI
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

### DB-19 — Documentation drift (INFO)
- Severity: INFO | Status: Confirmed | Platform: docs | Component: infra/systemd, compose, docs
- Location: `infra/systemd/blisswork-backup.service:2` ("all six service DBs"; script covers nine: backup-db.sh:38), `docker-compose.prod.yml:73,545-549,554` (max_connections 200 / 6144M limit vs 1000 / no limit), `services/messaging-svc/migrations/0035_task_discussions.sql:5` and `scripts/check-migrations.mjs:131` (runner re-exec / refuses claims), `infra/postgres/audit/archive-init.sql` and `docs/BACKUPS.md:66-76` (accurate that nothing is deployed, but the "prepared" artifacts are not wired anywhere).
- Remediation: refresh comments with the next change to those files.
- Prerequisites: none
- Complexity: S
- Evidence: ```#   6 HTTP services x 10 max backends x 2 replicas   = 120 … 128 of max_connections=200```

---
- **Remediation status:** PARTIAL — Docs side: BACKUPS/DEPLOYMENT/ARCH notes, 0035 RLS correction recorded (migration 0053 + SERVICE_ARCHITECTURE). Stale compose max_connections/6144M comments are W1's (handoff #1); applied 0035 not editable.

### GO-10 — Documentation/comment drift in Go source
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

### PY-24 — Request body cap is Content-Length-only in every Python service
- Severity: INFO | Status: Confirmed | Platform: backend | Component: `*/app/middleware.py` (task, billing, telemetry, sticky, integrations, auth)
- Location: e.g. `services/task-svc/app/middleware.py:23-44`, `services/billing-svc/app/middleware.py:18-35`
- Explanation: the 1 MiB limit is enforced only from the `content-length` header; a chunked request bypasses it. Edge defence: Caddy `request_body max_size 1MB` is configured only for the AEIV webhook (`Caddyfile.waf:262`); other routes rely on the WAF default (not verified here).
- Remediation: wrap `receive()` to count bytes. Complexity: S.
- **Remediation status:** RESOLVED-SRC — Request-size limiter in task, billing, telemetry, sticky and integrations is now a pure-ASGI wrapper that counts streamed bytes (chunked bodies capped too); auth-svc already streamed. Tests added in each service (not run).

### PY-26 — Documentation/infra drift noticed while verifying
- Severity: INFO | Status: Confirmed | Platform: infra | Component: docker-compose.prod.yml, infra/systemd
- Explanation: (a) compose comment at `docker-compose.prod.yml:841-845` describes credit enforcement that has no caller (PY-02); (b) systemd units hard-code `/home/ubuntu/BlissWork/Bliss-Work` while this host's repo is `/home/blisswork/projects/Bliss-Work/Bliss-Work` (units would fail here as written; install state not checked); (c) `billing-svc/app/outbox_helpers.py:1-4` docstring says "No poller/Kafka producer exists yet" although `outbox_poller.py` exists and runs; (d) `billing-svc/app/jobs/run_renewals.py` docstring says not wired into infra, which is still true.
- **Remediation status:** PARTIAL — (a) compose comment now says NOT ACTIVE (W1), (b) systemd units templated with @REPO@ (W2), verified; (c) billing outbox_helpers.py docstring still stale (handoff #7); (d) still true, documented.

### SEC-B-20 — Hygiene and documentation drift items
- Severity: INFO | Status: Confirmed | Platform: repo | Component: misc
- Location: `services/messaging-svc/internal/extmail/syncer/worker.go.bak2` (tracked backup file in a production Go package); `infra/caddy/Caddyfile`, `Caddyfile.waf`, `Caddyfile.internal.proposed` (three inert edge configs next to the live `Caddyfile.internal`); `services/shared/crypto/crypto.py:117-122` docstring vs auth-svc config (see SEC-B-06); `docker-compose.prod.yml` header says "no per-service ... NOT"; observability stack declared in compose but not running; `.env.prod` `REQUIRE_EMAIL_VERIFICATION=false` and `EMAIL_PROVIDER=Hostinger Email` (display string) in production (auth investigator should assess); `.env` DOMAIN (communication.rnrtechs.com) differs from `.env.prod` DOMAIN (app.blissworknetwork.com) and is what compose interpolation (coturn realm, caddy ACME_EMAIL) uses.
- Impact: Operator confusion; wrong config could be mounted on rollback.
- Remediation: Delete .bak2; mark inert Caddyfiles clearly or move to docs/.
- **Remediation status:** PARTIAL — Docs/pointers done (DEPLOYMENT s11, OPERATIONS). Tracked worker.go.bak2 and inert Caddyfile/Caddyfile.waf/.proposed need non-docs owners (handoff W8-to-owners #8); .env DOMAIN item is host config.


## Verified-OK controls (checked and found correct)

#### Go services (C)

- SQL injection: all store queries parameterised. Only `Sprintf`/concat SQL: `messaging-svc/cmd/prune-event-tables/main.go:180` and `notification-svc/cmd/prune-event-tables/main.go:154` (table/where from a static in-code list, offline tool); `store/channels_receipts.go:322-338` and `store/calls_sharing.go:254-258` concatenate fixed SQL fragments chosen by code, not input.
- Tenant isolation: Postgres RLS ENABLE+FORCE with `app.org_id` set via transaction-local `set_config` (`store/store.go:341-545`, `withOrg`/`withBypass`); bypass reserved for workers/internal routes; app connects as plain role `messaging_user` (`infra/postgres/init/02-create-roles.sh:47`). Handlers pass `claims.OrgID` into every store call (e.g. `api/calls.go:536-549`). DB tests assert the test role is not superuser/bypassrls (`store/calls_lifecycle_db_test.go:79`).
- Internal routes: every `/internal/*` handler in messaging-svc checks `internalAuthOK` (constant-time, empty token rejected: `shared/internalauth/internalauth.go`); Caddy returns 404 for `*/internal/*` and `*/metrics` (`infra/caddy/Caddyfile.internal:170-175`). ws-gateway `/internal/push` requires token + optional Ed25519 role JWT, replay guard, per-role payload-type authorization (`server/push.go`).
- Outbox (messaging-svc): claim in a short tx under `pg_advisory_xact_lock`, lease + commit, Kafka publish OUTSIDE any DB tx with owner-fenced lease renewal, oversize rows quarantined pre-publish, per-row rejection backoff, LISTEN/NOTIFY wake with poll fallback, release on shutdown (`store/outbox_drain.go:75-275`, `kafka/outbox.go`). Producer `RequireAll`, `AllowAutoTopicCreation=false`, 10 s publish timeout. Insert rejects oversized payload in-tx (`outbox_write.go:69-80`).
- Consumers: manual `FetchMessage`/`CommitMessages`, per-event dedup tables, bounded retry with 1-30 s backoff, malformed/permanent-DB errors counted and skipped, task projection parks poison events into `consumer_dead_letters` after 8 attempts, panic recovery in handlers (`kafka/consumer.go`, `skip.go`, `task_projection.go:105-260`). ws-gateway fan-out: tracker-based offset commit only after durable Redis write, bounded outstanding records (5000), 8 writers + retrier, `safego` guards (`fanout/fanout.go`).
- Graceful shutdown: messaging-svc `cmd/server/main.go:548-566` stops HTTP then waits for tracked workers before `st.Close()`; ws-gateway `gracefulShutdown` drains sockets then consumer then HTTP; notification-svc drains workers with 10 s bound.
- HTTP hardening: messaging-svc ReadHeader 10 s / Read 30 s / Write 30 s / Idle 60 s with explicit per-route lifting for uploads (`api_helpers.go:14-30`); `MaxBytes(smallBody=1 MiB)` on JSON groups, 8 KiB message cap; per-IP + per-user token buckets with Redis-backed fleet-wide limiter and bounded in-memory shards (`middleware/ratelimit*.go`); XFF handling trusts exactly N hops from the right (`ratelimit_clientip.go`). All outbound `io.ReadAll` calls use LimitReader/MaxBytesReader. Outbound HTTP to map providers uses fixed hosts and a context timeout (`api/maps.go:100-136`).
- WebSocket: origin allow-list parsed and normalised (`server/origin.go`), single-use ticket via atomic `GETDEL` (`wsticket/store.go:175`), no cookie auth, per-frame size/rate limits with abuse close, bounded per-conn frame queue, 64-slot send channel with shed-and-replay for slow consumers, ping every 20 s with 10 s timeout, write timeout 10 s, token expiry/authz re-check each ping, per-conn goroutine cleanup ordering, replay buffer capped at 100 entries per user with 24 h TTL (`store/outbox.go`), RTC signalling restricted to same-org online peers plus block-list check (`signal/dispatcher.go:73-120`).
- Rate-limit/ack dispatcher: delivery ack batching bounded (1024 ids per recipient, 256 per POST, 8 parallel flushes) with circuit breaker (`delivery/delivery.go`).
- Webhook: LiveKit webhook verifies signature before any action and refuses unsigned posts even with the SFU unconfigured (`api/recordings.go:150-200`).
- Idempotency middleware: per-user key, route binding, stale-claim recovery, release on non-2xx, 64 KiB stored-response cap (`middleware/idempotency.go`).
- Redis: ws-gateway and rate-limit keys all carry TTLs (`EXPIRE` in Lua / pipeline); read-cache keys set with TTL backstop (`readcache.go:122,266`).
- Migrations: advisory-locked, single-transaction, checksum-verified (`store/store.go:152-215`).

#### Web frontend (G)

- Access token is memory-only (`packages/app/src/store/session.ts`; `authChannel.ts:19-23` states and code confirm it is never written to localStorage/sessionStorage). The refresh token is an HttpOnly cookie (web). The super-admin token is in sessionStorage by design (`lib/superAdminAuth.ts:10-17,30-52`).
- Refresh flow is robust: single-flight, Web Locks cross-tab serialization, sibling-session adoption, terminal-code circuit breaker, ambiguous-outcome handling with no replay, epoch guard against stale writes, 30 s abort, and 3 s failure cooldown (`lib/refresh.ts`). 401 → one refresh → one retry (`shared/api/core.ts:332-344`).
- Multi-tab logout propagates over BroadcastChannel (`lib/authChannel.ts:127-129`); the query cache is cleared on identity or org change (`lib/clearCacheOnIdentityChange.ts`).
- Route guards: `RequireAuth` (`lib/RequireAuth.tsx`) wraps /app and /call; `SessionBootstrap` holds rendering until the session is decided; the post-login `redirect` param goes through `safeRedirect` (`lib/safeRedirect.ts:12-17`) and rejects `//` and `/\`. Legacy redirects exist (/super-admin→/admin, /inbox→/mail, /chats/:id), and the catch-all redirects to /app. All ~60 literal navigation targets map to defined routes (/app/home and /app/boom occur only in a test).
- Permission UI is cosmetic only, and the backend enforces:
  - Org admin: `require_org_admin` on members, invites and org routes (`auth-svc/app/routes/members.py`, `invites.py`, `org_lifecycle.py`).
  - Telemetry member roster and timeline: `require_admin` (`telemetry-svc/app/routes/subject.py:35-38`).
  - Operator pricing: `require_platform_operator` against the `platform_operators` table (`billing-svc/app/platform_authz.py`). `OperatorPricing.tsx` states this by design.
  - Admin panel: separate credential, re-verified server-side on mount.
- API client: base URLs come from VITE_* with a build-time `requireServiceUrls` gate for the six core services (`apps/web/vite.config.ts:55-77`); 30 s default timeout with the timer armed across body read; path-traversal guard `assertSafeRequestPath` (core.ts:55-70); bounded JSON size and array limits; Zod validation of responses (invalid → local 502 that is not retried); `Retry-After` parsing; `ApiError` carries `requestId`. Mutations never auto-retry (`appQueryClient.ts`); the idempotency-key header is used for task, inbox and billing writes.
- XSS: no `dangerouslySetInnerHTML`, `innerHTML`, `eval`, `document.write` or `insertAdjacentHTML` in non-test source (only comments mention them), and eslint `react/no-danger` is an error. Chat bodies are linkified into text children with http(s)-only links and `rel="noopener noreferrer"` (`features/messageBody.tsx:19-23`, `lib/chatFormat.ts:11-18`). External mail HTML is rendered in an iframe `sandbox` without allow-scripts, with a per-document CSP meta and a no-referrer policy (`features/extmail/SandboxedHtml.tsx:79-90`, `lib/extMail.ts:61-71`). Doc previews use re-typed blob URLs with `sandbox=""` for non-PDF (`features/Lightbox.tsx:236-246`). Billing hand-over validates https and origin equality (`lib/billingHandover.ts:38-45`). `window.open` calls use `noopener,noreferrer`. The one `target="_blank"` with `rel="noreferrer"` on a server recording URL (`routes/MeetingDetail.tsx:381-386`) is acceptable (noreferrer implies noopener).
- CSP: no `unsafe-eval` and `script-src 'self'`; the edge header adds `frame-ancestors 'none'` and X-Frame-Options (`infra/caddy/Caddyfile.internal:272,289`); `productionCsp` strips localhost from the meta in prod builds and fails the build if any remains (`vite.config.ts:92-120`). No Workers or AudioWorklets are used, so there is no worker-src conflict. Note `connect-src https: wss:` is broad (any https host); this is a tradeoff for LiveKit and S3, not a bug.
- Logging: `console.*` appears only inside `shared/src/logging.ts`, which redacts tokens, emails, UUIDs, URLs and bearer strings; default level is warn in prod. The refresh logger omits the token (`refresh.ts` logs status/code/source only).
- WS client: exponential backoff with equal jitter (`WsClient.ts:833-836`), a pong dead-man's switch, pre-connect token expiry check, `auth.renew` in-band, replay and resync (`reconnectResync.ts`, `WsClient.replay.test.ts`), close() clears timers (`WsClient.ts:240-258`). A heuristic scan of addEventListener/setInterval balance across non-test sources found no unmatched cleanups (the 6 hits are module-level singletons or per-track listeners).
- Hygiene: non-test `any` is 1 (`WsClient.ts:348` `(globalThis as any).WebSocket`); `@ts-ignore`/`@ts-expect-error` is 0 in non-test code (4 `@ts-expect-error` in tests); `strict` and `noUncheckedIndexedAccess` are on in all four packages; no TODO/FIXME/"coming soon"/empty onClick handlers/fake-success setTimeout in non-test source. Math.random is used only for jitter and idempotency-style IDs (`TransferOwnershipDialog.tsx:13-19` has a secure-context fallback).
- Tests: 304 test files (app 253, shared 42, ui 6, web 3) and about 2,459 `it/test` cases; 0 `.skip`/`.todo`/`xit`/`.only`. (Run status not verified: no execution.)
- i18n: `node scripts/check-locales.mjs` → "OK — 8 locale(s) [es, fr, de, hi, pt, ja, zh, ko] match English (23 namespaces, 3159 keys/plural groups)".
- Code splitting: all authed routes are lazy (`App.tsx:75-111`) with `RouteErrorBoundary` above `Suspense`, chunk-reload recovery for stale deploys, vendor `manualChunks` for react/query/charts, a lowered 350 kB warning limit, and livekit and exceljs behind dynamic imports.
- Error and loading states: `ErrorBoundary` at app and route level surfaces the requestId and resets on route change (`features/ErrorBoundary.tsx`); `SessionBootstrap` has explicit slow/offline/unconfirmed states (`lib/SessionBootstrap.tsx`).
- Accessibility: all `<img>` have `alt`; 604 `aria-`/`role=` usages; only 1 non-interactive element has an `onClick` (a stopPropagation wrapper); `RouteFallback` has `aria-busy`. No duplicate runtime deps: single versions of react-dom 19.3.1, zod 4.6.7, react-router 7.18.4 and @tanstack/react-query 5.105.1 in the lockfile (react 19.2.3 is nested only under apps/mobile).
- Known-open docs items:
  - `lib/telemetryQueue.ts` (383 lines, committed in dd0a302e): bounded queue (MAX_QUEUED 200), exponential backoff, a frozen retry payload with idempotent clientEventId, never throws. I found no defect, and the docs' "open owner item" is not reproducible statically.
  - `features/member/MemberAnalyticsCharts.tsx`: the file exists and its four exports (`WorkHeatmap`, `MiniSparkline`, `ActivityStackedChart`, `ActivityTrendChart`) match the importers. All its imports from `./heatmapSlots` exist (`DEFAULT_WORKING_WINDOW`, `slotLabel`, `toLocalSlotGrid`, `windowSlotRange`, `windowSplit`, `WorkingWindow`) and `ActivityDaySlots` is exported from shared (`types/domain.ts:304`). I found no static build blocker, but a compile was not run (not permitted), so "build blocker resolved" is Not verified.

#### Desktop & mobile (H)

Electron window/webPreferences
- `contextIsolation:true`, `nodeIntegration:false`, `sandbox:true` on all 5 window factories: `main-window-factory.ts:58-60`, `sticky-window.ts:109-111`, `chat-sticky-window.ts:36-38`, `meeting-invite-window.ts:49-51`, `meeting-window-manager.ts:203-205`. No `webSecurity:false`, `allowRunningInsecureContent`, `webviewTag`, `enableRemote`, `nodeIntegrationInWorker` anywhere (`grep` clean). No `openDevTools()` call.
- `harden.ts:96-140`: `setWindowOpenHandler` -> deny + `safeExternalUrl`; `will-navigate` blocks non-own content (file path boundary check, origin compare for dev URL); `will-attach-webview` denied; applied to every window via `hardenWindow`.
- `shared/external-url.ts:44-70`: https-only, no credentials, 2048 cap, re-serialised URL. `shell:open-external` and `billing:open-handover` (origin-pinned) both go through it (`ipc-system.ts:23-35`). `geo:open-settings`/`media:*-settings` take no argument (`ipc-system.ts:55-70`).
- Permission handler allowlist (5 permissions) additionally requires own-content requester URL: `index.ts:155-162`, `permissions.ts:42-60`.
- Preload surface is a fixed typed object via `contextBridge.exposeInMainWorld("taskboard", api)` (`preload/index.ts:124`); no raw `ipcRenderer` exposed; all 23 `ipcRenderer.on` registrations return remover functions (23 `removeListener` matches) — no listener leaks found.
- CSP present on all 4 renderer HTML pages; `script-src 'self'`, `object-src 'none'`, `base-uri 'self'`, `form-action 'self'`; sticky/invite pages `connect-src 'none'`; connect/img/media origins generated from resolved endpoints (`renderer/index.html`, `electron.vite.config.ts` `cspPlugin`). Only weakness: `style-src 'unsafe-inline'` (low).
- Fuses: `fuses.cjs` sets RunAsNode off, NodeOptions env off, CLI inspect off, cookie encryption on, ASAR integrity on, OnlyLoadAppFromAsar on; independently asserted by `scripts/check-packaged-fuses.mjs:19-33` reading real bytes of win/linux/mac binaries. (`GrantFileProtocolExtraPrivileges=true` is a documented, deliberate exception tied to `loadFile`.)
- Deep links: `taskboard://` parsed by pure `shared/deeplink.ts` (scheme check, token only), single-instance lock, cold-start queue (`index.ts:171-178,225-252`). Token stored via safeStorage when available (`session-token.ts:116-160`); access token never persisted by main.
- File sink: exclusive-create `wx`, size cap (`MAX_SINK_BYTES`), free-space check, per-transfer byte cap, sha256 verify, idle reaper (`file-sink.ts:55-105,138-217`); shared `sanitize()` strips separators/ADS/reserved names (`attachment-open.ts:40-60`).
- Auto-update: `autoDownload=false`, HTTPS generic feed baked into `app-update.yml`, Store builds skip updater (`updater.ts:46-52`); `publish-desktop.sh` refuses downgrades; CI check that publish config is the generic feed (`ci.yml:250-262`).
- Child processes: only `utilityProcess` ws-process + argument-array `execFileSync("git")` in `publish-second-source-manifest.mjs`; no `exec`/shell string in app code.
- Logging: denied-IPC logs contain channel + reason only (`ipc-sender.ts:44-52`). (Minor: `harden.ts:41,127` log the rejected URL, which could carry a query token; low.)
- Release pipeline: pinned builder image digest, packaged renderer/fuse/artifact checks, workflow third-party actions SHA-pinned (`release.yml`, `release-macos.yml`, `build-msix.yml`), `permissions: contents: read`, `concurrency` serialised.
- Mobile: refresh token in OS Keychain/Keystore with `WHEN_UNLOCKED_THIS_DEVICE_ONLY` (`services/secureStore.ts:20-45`); AsyncStorage only used for non-secret prefs (theme, muted, pinned, recent emoji, push device id); `android:allowBackup="false"`; no `usesCleartextTraffic`; iOS ATS `NSAllowsArbitraryLoads=false`; prod endpoints are `https`/`wss` (`constants/endpoints.ts:26-33`), dev `http://` only when `__DEV__`; `FORCE_PROD_BACKEND=false` committed.
- Android release signing is not in the repo: env `BLISSWORK_UPLOAD_*`, release build throws if absent (`build.gradle:~165-185`); the committed `android/app/debug.keystore` is the standard public debug key and is used only by the `debug` build type. Native receivers/services not exported; `QuickActionActivity` exported but takes a whitelisted mode only (`QuickActionActivity.kt:76-80`); `blisswork://` call links go through a confirm prompt (`CallProvider.tsx:430-456`).
- WebView (only one: attachment `DocPreview`, `AttachmentViewerHost.tsx:179-196`) loads only the signed URL and blocks any navigation away via `onShouldStartLoadWithRequest={(req) => req.url === url}`.
- Hermes enabled, new architecture on (`gradle.properties`). Token logging masked (`push/pushRegistration.ts:maskToken`).
- No placeholder/mock screens found (`grep -i "coming soon|not implemented|mock data"` over `apps/mobile/src` empty outside tests); app talks to the real backend and shares `@taskboard/app` and `@taskboard/shared`.

#### Python services & billing (D)

- Razorpay webhook signature: HMAC-SHA256 over raw bytes, `hmac.compare_digest`, empty secret/signature => False (`billing-svc/app/razorpay.py:225-236`); route 404 unless explicitly enabled (`routes/razorpay_webhook.py:80-85`) and also blocked at the edge (`infra/caddy/Caddyfile:143-147`).
- Checkout confirm: order id compared with server-stored id, signature verified with server id, payment re-fetched from Razorpay and must be `captured` with matching order before settlement (`routes/purchase_resolution.py:134-185`); never trusts client amount.
- Settlement: single place (`purchase_settlement.py`), `FOR UPDATE` on the purchase row in webhook/confirm/reconciliation, amount/currency compared in Decimal against stored paise before any UPDATE, ledger grant keyed `purchase:{id}` (idempotent), final statuses never regress.
- Ledger: balance row locked `FOR UPDATE` before read, append-only ledger, partial unique idempotency key, integer credits only (no float money), debit idempotency serialised by `pg_advisory_xact_lock` (`ledger.py:104-139, 313-352`).
- Quote maths: all INR via `Decimal` with `ROUND_HALF_UP` to paise; pricing never accepts client price/tax (`pricing_quote.py`); `QuoteRequest.credits` bounded 1..1,000,000.
- Order creation: durable receipt persisted before the Razorpay call, ambiguous-timeout recovery by receipt, advisory-lock serialisation, DB session closed before network call (`purchase_order_orchestration.py`).
- Org scoping in billing routes: `principal.org_id` always from verified JWT; purchases/reconcile are `OrgAdminDep`; package/pricing writes need `platform_operators` membership (`platform_authz.py`); internal routes use constant-time fail-closed `internal_token_matches`.
- Prod config guard: billing-svc refuses to start in production with dev DB password, without `sslmode=verify-full`, or without internal token (`config.py:_enforce_prod_safety`).
- Outbox pollers: single-drainer advisory lock, leases, oversize quarantine, bounded attempts/DLQ, no row marked published before ack (`billing-svc/app/outbox_poller.py:_drain_locked`).
- AEIV webhook (auth-svc): raw-body HMAC `t.body`, `compare_digest`, +-300s tolerance, bounded header parsing (`billing/signing.py:verify_event_signature`); store-first with unique event id (`events.store_event` ON CONFLICT DO NOTHING); duplicate => 200 no-op; 401 stores nothing; version monotonic check, conflicting second subscription/other-org/live-complimentary all recorded as `conflict`; payment evidence required to extend period/seats and a reference can be used once (`subscription_payments` unique) (`events.py:_apply`); state machine is a pure function of stored facts + clock (`state_machine.py`).
- Entitlement enforcement point: `shared/authz_version.AuthzGuard.check` reads Redis org-suspension flag and raises 403 `organization_suspended` on JWT paths; background workers exclude suspended orgs in SQL (`task-svc/app/schedule_worker.py:249-273`, `deadlines.py:220-233`). Production refuses to start without Redis URL (`build_guard`).
- Donations: no donation code in billing-svc `app/`; archival gate in 0014/0043 refuses to drop unarchived data; AEIV `donation.*` events are stored as `stale` and never applied (`events.py:153`).
- task-svc: pydantic bounds on all list/text fields (`schemas.py:MAX_ASSIGNEES=500`, channel cap 20, description 10k); RLS context set first in every transition; status transitions are compare-and-set UPDATEs with idempotent re-reads and deadline guard (`routes/transitions.py`); recipients resolved before opening the create transaction (`tasks_write.py:452` then `:472`); Kafka consumer commits only after handlers succeed, seeks back on failure, poison skip after 8 attempts (`consumer.py:_consume_loop/_process_batch`); analytics SQL fragments are code constants, user values bound (`tasks_analytics.py:606-621`).
- integrations-svc (Python path): refresh worker claims row with UPDATE before IdP call, no transaction/connection across HTTP, guarded persist against disconnect/reconnect, rotated-token persist retried (`refresh_worker.py:_refresh_one`); OAuth state single-use with browser-session cookie binding and credential snapshot (`routes/oauth.py:92-104`); token endpoints use `idempotent=False` retry for single-use codes/rotating tokens (`providers/oauth_tokens.py`); tokens stored encrypted via `cryptor()`.
- sticky-svc: every handler sets org context first, queries scoped by `org_id`+`assignee_id` from token, capped LIMIT/OFFSET with tie-break (`routes/pins.py`).
- telemetry-svc beacon: org/user from the verified token only, timestamp clamped, client categories whitelisted, reserved security actions dropped, batch idempotency via `beacon_batches` (`routes/ingest.py`); `rec_by_slot` maths: 48 x 30-min UTC slots, exact ms split, `sum(by_slot)==active_ms`, dense expansion capped at 50 slots (`reconcile.py:_add_slots`, `analytics_dto.py:_dense_slots`).
- email-worker (Python path): claim-before-send with three-state result so a DB error never commits the offset or drops an email (`worker.py:_claim`), secrets fetched from an outbox row rather than Kafka and stripped from the DLQ envelope (`worker.py:_SECRET_URL_FIELDS`), SMTP 20s timeout with bounded retries and permanent-code classification (`mailer.py:272-315`).
- Background tasks: all `asyncio.create_task` calls keep a reference (`self._task`) and wrap the loop in try/except with backoff; every httpx client created in `app/` has an explicit timeout (grep: only `providers/httpclient.py:66` lacks inline timeout; shared client config not read); no `time.sleep`/`requests`/blocking subprocess in `app/` trees; no string-built SQL from request input found (f-string SQL uses code constants or service config only).
- Pools: `pool_size=5, max_overflow=5, pool_recycle=1800, pool_pre_ping=True, statement_timeout=30000ms, hide_parameters=True` in billing/task-svc db.py.

#### Rust workspace (E)

- No `.unwrap()`, `.expect()`, `panic!`, `unreachable!`, `todo!` in non-test code of sticky-svc, sticky-relay, telemetry-svc, integrations-svc, doc-converter, and all 14 `crates/*` (counted with a script that stops at the first `#[cfg(test)]`); email-worker has one `unreachable!` in `src/testkit.rs:369` (test kit module, not on a request path). `unsafe_code = "forbid"` at `Cargo.toml:90`; all members inherit workspace lints except `tools/ws-loadgen` (dev tool, not deployed).
- Slicing on external strings is guarded: `telemetry-svc/src/interval_wire.rs:155-163` rejects non-ASCII before byte-offset slicing; `sticky-svc/src/app.rs:655-668` checks empty; `email-worker/src/templates.rs:37-51` slices at `find()` offsets.
- SQL: only identifier interpolation from fixed const lists (`integrations-svc/src/workers.rs:405-424`, `telemetry-svc/src/purge.rs:40-60`, `integrations-svc/src/maintenance.rs:87` with `target.table/eligibility` constants); all values bound with `.bind()`. RLS: request handlers use tenant-scoped `Db::begin(tenant)`; `begin_system` is limited to two purposes behind a cargo feature, refuses BYPASSRLS/superuser roles (`crates/bliss-db/src/system.rs:1-40`); `db.require_forced_rls(["sticky_pins"])` at startup (`sticky-svc/src/main.rs:81`); `PrivilegedRolePolicy::Refuse` in prod.
- JWT: EdDSA only via `ring` ED25519 (`crates/bliss-auth/src/jwt.rs`), strict canonical base64url, issuer/exp/iat/sub required, 30 s leeway, kid lookup with unknown-kid → 401, JWKS breaker → 503; no alg confusion possible. Authz guard (suspension / stale-version) wired into every service main.
- Request bodies: 1 MiB Content-Length cap + `to_bytes(…, 1<<20)` in sticky/telemetry/integrations (`middleware.rs:258-278`, `telemetry-svc/src/{beacon,settings,api}.rs`); 400 on malformed Content-Length; oversize drains max 16 MiB/5 s then 413.
- Kafka consumers (shared `crates/bliss-kafka/src/consumer.rs:66-72`): `enable.auto.commit=false`, `enable.auto.offset.store=false`, explicit commit of last offset+1 only after the whole batch succeeded; on transient failure every partition is `seek`ed back to the batch start (`sticky-svc/src/workers.rs:466-478`, `telemetry-svc/src/consumer.rs:140-150`, `email-worker/src/kafka_loop.rs`); idempotency tables (`consumed_events`, claim-many, `email_consumed`) make replays safe; permanent DB errors (SQLSTATE 22/23) skipped+counted, malformed JSON skipped. Producers `acks=all`, `enable.idempotence=true` (`producer.rs:55-56`).
- Outbox: lease-based claim in its own tx, session advisory lock on a dedicated connection, NO transaction held across the Kafka publish (`sticky-svc/src/workers.rs:150-247`), poison rows dead-lettered after `max_attempts`, oversize rows quarantined. (`drain_once_legacy` at `:249` holds a tx across publish but has no non-test caller — dead code.)
- Email: at-least-once with durable dedup row `email_consumed`, claim-before-send, `mark_sent` retried 3×; poison → DLQ topic with secret fields stripped; raw reset secrets never on Kafka (fetched from DB by `outboxId`, `worker.rs:285-300`); SMTP credentials force STARTTLS (`lettre_transport.rs:48-55`); recipient logged only as hashed `recipient_ref`; real send confirmed in logs 2026-12-02.
- integrations-svc OAuth: state single-use (deleted before token exchange), bound to browser-session cookie hash, provider match, expiry; PKCE verifier + client secret stored encrypted; provider endpoints hardcoded (`provider/http.rs:106-114`), `redirect(Policy::none())`, connect/read timeouts 10/15 s; no DB connection held during provider HTTP (`oauth_routes.rs:215`).
- doc-converter: sandbox layering is sound — per-job 0700 workspace, fresh LibreOffice profile copy, `prlimit` CPU/NOFILE/FSIZE/NPROC/AS, own process group killed on timeout and after exit, `env_clear`, magic + zip-bomb validation before spawn, output size cap and `%PDF-` check, workspace wiped before response, semaphore `try_acquire` → 429-style busy, read timeout per frame 60 s, drain 8 s on SIGTERM; container is read-only, internal-only `converter` network, cap_drop ALL, cpu/mem/pid limits retained (`docker-compose.prod.yml:1064-1091`).
- Async hygiene: no `std::thread::sleep`; the only `std::fs` in async-adjacent code is in `spawn_blocking` (doc-converter `convert.rs`) or startup/healthcheck (email-worker `health.rs` heartbeat touch is a tiny sync write); `std::sync::Mutex` guards are never held across `.await` (checked `email-worker/src/relay.rs:290-318`, `telemetry-svc/src/ratelimit.rs:148-170`, sticky/integrations middleware, doc-converter metrics); tokio Mutex used where awaiting (`workers.rs producers`, dropped before publish). No unbounded channels (`grep unbounded` hits only comments). Spawns are 1–3 per service, all long-lived loops with shutdown `watch` channels; join on shutdown.
- Release profile: `lto=thin`, `strip=symbols`, `debug=false`, default `panic=unwind` (a handler panic is isolated per task); Dockerfiles pin base images by digest, build `--locked`, run as uid 10001, `HEALTHCHECK` via the binary (no shell/curl), tests excluded from the build context; `rust-services/target` is in the Docker ignore allow-list exclusion.
- Dependency hygiene: Cargo.lock (version 4, 416 packages, 385 crates.io registry, 31 path crates, 0 git deps) is consistent with every one of the 31 workspace manifests (script compared declared vs locked dependency names: 0 mismatches). `deny.toml`: `yanked=deny`, `unknown-git=deny`, `unknown-registry=deny`, wildcards denied, permissive-licence allow-list; single advisory ignore `RUSTSEC-2026-0543` (chrono unmaintained, informational, with reason) plus `.cargo/audit.toml` ignores for rsa/libsqlite3-sys (present only via unused sqlx-mysql/sqlite). Duplicate versions only in rand(3), tungstenite(2), thiserror(2), nix(2), base64, syn, getrandom, hashbrown + windows-* — normal. TLS is rustls+ring (no `openssl` crate in the lock); rdkafka uses vendored OpenSSL via `ssl-vendored`.
- Route parity vs legacy for deployed services (by route/decorator lists): sticky-svc 5 routes + /healthz /readyz match Python exactly (+ Rust-only `/metrics`); telemetry-svc 9 `/telemetry/*` routes + health match Python (the `/internal/calls/stints` route in Rust is a test mock; real client at `meeting_sync.rs:74` calls Go messaging-svc `internal_call_stints.go:30`); integrations-svc 9 routes + callback + `/internal/messages/send` match. No frontend-called endpoint found missing for these three. Not done: field-level response differential (see Not examined).
- Observed prod health (docker): all 9 Rust containers healthy 3 days, 0 OOM, restarts=0/1 (the 1 is the 2026-12-02 04:12 host event), memory 12–31 MiB each, no `panicked` lines. Historic Kafka-unavailable error storms (Nov 26 disk-full incident) are the bulk of ERROR log lines; last 72 h are only Redis timeouts and slow COMMITs (1–7 s on sticky/telemetry — `slow statement ... summary COMMIT elapsed 7.0s`, consistent with host stalls, not code).

## Not examined / Blocked

#### Go services (C)

- No database access (denied), so table sizes, dead-lettered counts, RLS policy completeness per table (0007_rls.sql and later) and actual DB role attributes in prod were not verified; RLS reliance is read from code and migrations only.
- messaging-svc call lifecycle (calls.go, calls_lifecycle.go, calls_reconcile.go ~4K lines) and extmail IMAP/SMTP/OAuth stack (~6K lines) were sampled, not read line by line; netguard/SSRF logic for IMAP/SMTP host entry was not reviewed.
- crypto package (KEK/DEK handling, key rotation `rotateOrgDEK`) not reviewed for cryptographic correctness.
- messaging-svc attachment upload/download paths (disk quota enforcement, clamav scan, signed URL checks) only skimmed for body limits and deadlines.
- sticky-relay and region-bridge read only at main/export level (not deployed).
- ws-gateway router/delivery-svc routed mode, push (cross-node) transport, and durable parker/retrier internals were not read in full.
- Running image (3d28c0ce / meetfix1) differs from tree HEAD (56f4525a); findings are against the tree, behaviour of the running images assumed equal for these files.
- Whether the running Caddy container loaded the log-redaction block of Caddyfile.internal was not verified (relevant to GO-04).
- No builds or tests were run (hard rule), so the test counts above are file counts, not pass/fail status.

#### Web frontend (G)

- No build, typecheck, lint or test execution (rule). Test counts are static greps; pass/fail unknown. The MemberAnalyticsCharts "build blocker" was checked only by import/export reading.
- The live prod web bundle and live Caddy/nginx config could not be inspected (docker exec denied). Whether the running Caddy has the `?token=` redaction (FE-04) and which bundle is served are not verified. The repo-local `apps/web/dist` is stale and git-ignored.
- apps/desktop (Electron main/preload, IPC trust, file:// refresh-token body path) and apps/mobile were out of scope.
- Rust ports of the services were not compared to the client contract; I used the Python/Go sources that the brief says are deployed. Rust differential parity for these routes was not checked.
- Bundle/render performance, memory growth and WS behaviour under load were not measured (no performance claims made).
- Per-IP rate limits and lockouts on /auth/login (relevant to FE-01 impact) were not reviewed.
- Accessibility was checked only statically by grep (alt text, roles, outline); colour contrast, keyboard traps and screen-reader behaviour were not tested. Form validation was only sampled (Login, ResetPassword, InviteAccept; backend validates).
- Meeting/call UI internals (CallRoom 1.6K LOC, LiveKit usage), the admin panel's individual sections, mail composer and sticky features were sampled, not read in full.

#### Desktop & mobile (H)

- Nothing was built/run: no `vitest`, `jest`, `tsc`, electron launch, Gradle or Xcode. Test counts are grep-based, pass/fail unknown. The IPC sender layer (APP-04) is unvalidated at runtime.
- Windows/macOS-specific native code (`foreground-win32.ts`, `desktop-layer.ts`, `desktop-level-mac.ts`, `screenshot-guard.ts`) read only superficially; koffi FFI signatures not audited for memory-safety.
- Renderer-side React code in `packages/app` shared with web (token handling, `refresh.ts`) not reviewed here; belongs to web/shared reviewers.
- Kotlin native modules beyond manifest/permission review (IncomingCallModule, ChatNotifications, AttachmentDownloadModule SSRF-style behaviour with `http` URLs) not line-audited; `ChatActionService` headless-JS reply path not traced.
- iOS `AppDelegate.swift`, Podfile, `PrivacyInfo.xcprivacy` not reviewed; `ios_backup/` (180 KB) not reviewed.
- GitHub secrets, actual workflow run history, branch protection and whether `AE-4pvt/blisswork-update-manifest` exists/is private: cannot be verified from this host (so whether the mirror could ever be fetched unauthenticated is Not verified).
- Windows installer correctness on a real Windows machine; NSIS script behaviours (per-user install, uninstall data) not examined.
- Live feed is outside the repo and root-owned; I only read files, did not curl the public URL.

#### Python services & billing (D)

- No prod DB or container access: could not verify donation-row counts (PY-01), actual billing_accounts/membership data, which migrations the running images already applied, or whether Rust ports share PY-07/PY-09 behaviour.
- Rust implementations (`rust-services/*`) of the four services live in prod were out of scope; the Python findings for telemetry/sticky/integrations/email-worker describe the legacy path only.
- Not read in depth: task-svc `tasks_write.py` body (only head/validation/assignee resolution), `reassign.py`, `participants.py`, `projects*.py`, `tasks_comments.py`, `deadlines.py` (beyond suspended-org filter), task-svc `outbox.py`/`org_purge.py`; telemetry `intervals.py`, `sessions.py`, `consumer.py`, `timeline.py`, `meeting_sync.py`; integrations-svc `internal*.py`, `app_credentials.py`, `outbound.py`, providers gmail/microsoft; sticky-svc consumer/transitions/outbox; email-worker `relay_consumer.py` (1,583 lines), templates, attachments; auth-svc billing modules other than signing/state_machine/events/webhook route (`reconcile.py`, `scheduler.py`, `complimentary.py`, `deletion.py`, `backup_verification.py`, `entitlement.py`).
- Attachments handling in task-svc (not located in scope; may live in messaging/auth).
- Tests were not run; counts are static. Integration tests need a live Postgres/Kafka environment (not available under the no-build rule); I did not verify that task/billing/sticky/integrations integration tests skip or fail without one.
- `httpclient.shared()` timeout configuration in integrations-svc not read (individual calls pass `timeout=10.0`).

#### Rust workspace (E)

- No builds, no `cargo`, no test execution (brief): clippy/test status at HEAD, `cargo deny`/`cargo audit` results and RustSec advisory status for the locked versions (Cargo.lock holds tokio 1.54.1, hyper 1.12.0, rustls 0.23.46, rustls-webpki 0.103.17, sqlx 0.8.6, reqwest 0.12.28, rdkafka 0.38.0 / librdkafka 2.12.1, zip 9.6.1, lettre 0.11.24, redis 1.8.2, axum 0.8.9) are NOT verified; the advisory DB is not available offline.
- Not verified that the images tagged `3d28c0ce` were built from a clean checkout of that commit versus a dirty working tree (cannot rebuild/inspect layers beyond `docker images`).
- No response-level parity/differential run against legacy; route parity was by registered-path lists only. Frontend call inventory against Rust routes was spot-checked for telemetry only (`web/src` grep returned no direct `/telemetry/` literals, so calls may go through a base-URL helper).
- telemetry-svc analytics/timeline/reconcile SQL (≈16.7k LOC) and integrations-svc Gmail MIME builder were read only for panic/injection patterns, not for logic correctness; email-worker `relay.rs` (1.1k LOC) and `templates*.rs` (HTML/header injection in subject/body) not reviewed line by line.
- Source-only services (auth, billing, messaging, task, notification, ws-gateway: ≈124k LOC) were assessed only by stub/501/lint/test counts and header comments, not by line-by-line review; billing/AEIV/Razorpay-removal parity not examined.
- `rust-services/tools/*` (loadgen, golden-capture, parity-runner) and `tools/ws-load` not reviewed.
- Prod compose env/secret wiring for the Rust containers and live Kafka/Redis/PG state were not inspected beyond `docker ps/inspect/logs/stats` (read-only); no `.env.prod` values were read.
