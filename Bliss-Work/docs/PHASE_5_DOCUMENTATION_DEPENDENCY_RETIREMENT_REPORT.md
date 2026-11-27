# Documentation dependency retirement and cleanup record (Phase 5)

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/PHASE_6_DOCUMENTATION_FINALIZATION_REPORT.md` | [Documentation finalization — compatibility pointer retirement (Phase 6)](#merged-record-documentation-finalization--compatibility-pointer-retirement-phase-6) | `4855652aa1c44918` |
> | `docs/PHASE_7_DOCUMENTATION_CLOSURE_REPORT.md` | [Documentation closure — dependencies, findings and final consistency audit (Phase 7)](#merged-record-documentation-closure--dependencies-findings-and-final-consistency-audit-phase-7) | `2300285e3283f6aa` |


**Audience:** maintainers who decide what documentation stays, and anyone looking for a document that used to exist.
**Purpose:** the single record of the documentation cleanups (rounds 1–5): which source-cited documents were retired or reduced and why, the exact source edits that would retire the rest, the telemetry merge proposal, the user-manual audit, the open engineering findings, and where every removed document went.
**Owner / retirement trigger:** replaces the round 1–4 reports (all untracked working papers, now deleted; their durable registers are in Appendices A–B). Retire this file into `README.md` and the owning documents once §2.3 and §5 are resolved (`DOCUMENTATION_STANDARDS.md` §9).
**Date:** 2026-11-05 · **Basis:** the working tree on `Prod-Sid` (nothing committed). **Verdict: PARTIAL** (§9).
> **Phase 6 update:** the ten §2.3 edits were authorized and executed and the eight pointers deleted — **61 → 53 Markdown files** (§10; detail in `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md` (section below)). Sections 1–9 below describe the state at the end of Phase 5.

---

## 1. Executive summary

| | |
|---|---|
| Markdown files — original (2026-11-04) / start of this phase / **now** | 110 / 61 / **61** (a reduction of 49 files, 44.5 %, since the start) |
| In scope / other sessions' files | 54 / 7 |
| Files deleted in this phase | **1** — the Phase 4 report, folded into this one |
| Files reduced to compatibility pointers | **8**: 220 KB → 10 KB (`PERFORMANCE_PHASE_5_1/5_4/5_5/5_9`, `WEBSOCKET_PHASE1/3/4`, `MACOS_LINUX_DMG_EXPERIMENT`). Their unique evidence, procedures and risks moved into 5 authoritative documents first (§2) |
| Source-pinned documents (31 at the start) | 31 still cited by path: 8 are now pointers, 23 are full documents that are live references or normative |
| Total Markdown size | 1,338 KB → 1,174 KB |

**Why the file count did not fall this phase.** This phase may not edit source comments, config, tests or workflows, so every cited path must keep resolving. The audit found something that makes the position clearer: **no script, test, workflow or build step reads any Markdown file** — all 171 path-form citations in 3,369 non-Markdown files are comments, help text, error text or log messages (§2.1). They therefore need the *path* to exist, not the *content*; that is why eight historical reports could be shrunk to about 1 KB each without breaking anything. **Ten one-line comment edits (§2.3) would let all eight be deleted, taking the set from 61 to 53.** Those edits need separate authorization.

**What else changed.** The telemetry documents were compared with the code and `TELEMETRY.md` corrected (§3); the user manual was checked against the repository and four passages corrected (§4); the open engineering findings were re-verified unchanged (§5); `DOCUMENTATION_STANDARDS.md` now states the ten required rules and a pointer template; `docs/README.md` has a by-subject table.

---

## 2. Dependency retirement register

### 2.1 What the references are

Reference types across the 171 citations: comments in source and tests; comments in compose, `.env*`, Alertmanager and Prometheus files; help text (`Makefile` echo lines); and runtime strings printed to operators (`deploy-prod.yml` warning, `email-worker` log message, `build-appx.sh` and `sign-win-pfx.sh` messages, `ci-gate.sh`). **A `grep` for code that opens a `.md` file found none** (only `README.md` handling in a packaging test, and a string in `ci-gate.sh`). Classes used below: **A** active operational (an operator is sent here by a runtime message or runbook link); **B** historical citation (traceability to an old audit or decision); **C** stale (no purpose); **D** locator (a pointer to where documentation lives); **E** uncertain (none).

### 2.2 Register — all 31 source-pinned documents

| Document | Referenced from (count; types; first two) | Class | Action | Authoritative replacement | Remaining dependency |
|---|---|---|---|---|---|
| `INFRASTRUCTURE.md` | 10 in 10 files (config, script, source comment, workflow); e.g. `.github/workflows/ci.yml:716`, `apps/desktop/src/main/update-integrity.ts:24` | D — locator (names it in comments) | Retained whole | itself (scaling roadmap, point-in-time) | 10 comments |
| `DESKTOP_RELEASE.md` (section "Merged record: Code-signing & notarization — BlissWork desktop") | 10 in 6 files (config, script, source comment, workflow); e.g. `.github/workflows/release.yml:63`, `.github/workflows/release.yml:303` | A — active operational | Retained whole | itself; absorbed nothing new | release.yml, build scripts and `.gitignore` send operators here (several in echo/error text) |
| `DESKTOP_RELEASE.md` (section "Merged record: Microsoft Store submission — BlissWork desktop") | 3 in 1 files (script); e.g. `apps/desktop/build/build-appx.sh:26`, `apps/desktop/build/build-appx.sh:31` | A — active operational | Retained; absorbed the store-assets README (Phase 4) | itself | `build-appx.sh` error text names it |
| `apps/mobile/src/calls/CALLING.md` | 6 in 6 files (source comment); e.g. `apps/mobile/android/app/src/main/java/com/mayank2109/blissworkmobile/IncomingCallModule.kt:61`, `apps/mobile/src/calls/mailNotifications.ts:9` | D — locator | Retained whole (component document, content authoritative) | itself | 6 comments in Kotlin/TS |
| `docs/API-LAZY-LOADING-AUDIT.md` | 7 in 6 files (source comment, test); e.g. `packages/app/src/routes/AppShell.tsx:95`, `packages/shared/src/api/client.ts:1243` | B — historical citation (D1/S3 normative; S2 still open) | Retained whole | itself | 7 comments; to retire: move D1/S3 into `architecture/FRONTEND_LOADING_AND_NAVIGATION.md`, then reduce |
| `docs/AUTH_AUTHZ_REMEDIATION_PLAN.md` | 61 in 48 files (config, script, source comment, test, workflow); e.g. `.github/workflows/ci.yml:341`, `.env.example:43` | B — historical citation (phase numbers); also holds unverified phases | Retained whole | current state: `architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md` | 61 refs in 48 files; to retire: repoint the Phase 2/4/7/8 comments, move unresolved items, then reduce |
| `docs/BACKUPS.md` | 5 in 4 files (config, script, source comment); e.g. `infra/postgres/Dockerfile:18`, `infra/postgres/pgbackrest.conf:10` | A — active operational | Retained whole | itself | `pgbackrest.conf`, `Dockerfile`, restore/prune scripts |
| `docs/COMPLIANCE.md` | 1 in 1 files (test); e.g. `services/telemetry-svc/tests/test_visible_window.py:39` | D — locator / active compliance matrix | Retained whole (corrected in Phase 3) | itself | a telemetry test comment |
| `docs/CROSS-REGION.md` | 23 in 13 files (config, script, source comment); e.g. `.env.prod.example:570`, `.env.prod.example:576` | A — active operational | Retained whole | itself | compose overlay, `.env.prod.example`, NATS config, `.gitignore`, scripts (23 refs) |
| `docs/DEPLOY.md` | 9 in 7 files (config, source comment, workflow); e.g. `.github/workflows/deploy-prod.yml:33`, `.github/workflows/deploy-prod.yml:70` | A — active operational | Retained; absorbed the rollback incident record (Phase 4) | itself | workflow warnings print `See docs/DEPLOY.md`; update-integrity comments cite its sections |
| `docs/I18N.md` | 2 in 2 files (config, workflow); e.g. `.github/workflows/ci.yml:145`, `Makefile:1214` | D — locator | Retained; absorbed the 8 glossaries (Phase 4) | itself | CI workflow and Makefile comments |
| `docs/KEY-ROTATION.md` | 2 in 2 files (source comment, test); e.g. `services/auth-svc/app/security/auth_dep.py:55`, `services/shared/crypto/tests/test_crypto_interop_vectors.py:30` | A — active operational | Retained; absorbed the push-key recipe (Phase 4) | itself | `auth_dep.py` and a crypto test comment cite it |
| `docs/OBSERVABILITY-ALERTS.md` | 6 in 5 files (alert rule, config); e.g. `.env.prod.example:652`, `docker-compose.prod.yml:1384` | A — active operational | Retained (all 67 rules documented) | itself | compose, `.env.prod.example`, both Alertmanager configs |
| `docs/OPERATIONS.md` | 15 in 8 files (config, script, source comment); e.g. `.env.prod.example:4`, `.env.prod.example:142` | A — active operational | Retained whole | itself | compose, `.env.prod.example`, scripts, a runtime log message (`email-worker/app/mailer.py`) |
| `docs/PERFORMANCE_PHASE_5_1_REPORT.md` | 2 in 2 files (source comment, test); e.g. `services/auth-svc/app/service.py:159`, `services/auth-svc/tests/integration/test_user_dto_batch_decrypt.py:9` | B — historical citation | **Reduced to a compatibility pointer** (16 KB → 1.4 KB); benchmark numbers and the provisional-DEK edge case moved | `PERFORMANCE_REMEDIATION_STATUS.md` Appendix A | 2 comments (proposed edits §2.2) |
| `docs/PERFORMANCE_PHASE_5_4_REPORT.md` | 1 in 1 files (source comment); e.g. `services/messaging-svc/internal/crypto/metrics.go:4` | B — historical citation | **Reduced to a compatibility pointer** (35 KB → 1.2 KB); plateau evidence and next step moved | same | 1 comment |
| `docs/PERFORMANCE_PHASE_5_5_REPORT.md` | 1 in 1 files (source comment); e.g. `services/messaging-svc/internal/crypto/metrics.go:4` | B — historical citation | **Reduced to a compatibility pointer** (38 KB → 1.1 KB); Gate B/C activation and verification moved | same | 1 comment (same line as 5.4) |
| `docs/PERFORMANCE_PHASE_5_9_REPORT.md` | 1 in 1 files (config); e.g. `docker-compose.prod.yml:1484` | B — historical citation | **Reduced to a compatibility pointer** (28 KB → 1.3 KB); cAdvisor decision, Gate D checks, release requirements moved | same | 1 compose comment |
| `docs/RECORDING.md` | 4 in 4 files (config, script, source comment); e.g. `.env.prod.example:551`, `docker-compose.prod.yml:94` | A — active operational | Retained whole | itself | `.env.prod.example`, compose, a render script, an API error comment |
| `docs/REDIS-REPLAY-RECORD-OPTIMIZATION.md` | 9 in 8 files (source comment, test); e.g. `services/messaging-svc/internal/api/api.go:228`, `services/messaging-svc/internal/api/internal_hydrate.go:15` | B — historical citation (sections H/R/S normative) | Retained whole | capacity and status: `architecture/REDIS_AND_SCALABILITY.md` | 9 comments in 8 files; to retire: move H/R/S into the Redis document, then reduce |
| `docs/SEARCH-DECISION.md` | 1 in 1 files (source comment); e.g. `apps/mobile/src/screens/chats/ChatConversationScreen.tsx:162` | B — historical citation (decision record) | Retained whole (4.7 KB) | itself | 1 comment in the mobile app |
| `docs/SECURITY.md` | 4 in 4 files (source comment); e.g. `apps/desktop/src/main/screenshot-guard.ts:37`, `services/messaging-svc/internal/store/forward_link_write.go:56` | D — locator (§2 PII tier) | Retained whole (corrected in Phase 3) | itself | 3 migrations/comments cite §2 |
| `docs/TELEMETRY.md` | 1 in 1 files (source comment); e.g. `services/telemetry-svc/app/jobs/prune.py:241` | D — locator | Retained; the authoritative telemetry document (§3 of this report) | itself | `prune.py` comment cites its retention text |
| `docs/WEBSOCKET_PHASE1_REMEDIATION.md` | 2 in 2 files (alert rule, source comment); e.g. `infra/observability/prometheus/rules/eventpipeline.yml:247`, `services/messaging-svc/internal/metrics/metrics.go:126` | B — historical citation | **Reduced to a compatibility pointer** (32 KB → 1.6 KB); procedures → runbook §10, risks → architecture §5 | `WEBSOCKET_DEPLOYMENT_RUNBOOK.md`; `architecture/WEBSOCKET_ARCHITECTURE.md` | 2 refs |
| `docs/WEBSOCKET_PHASE3_REMEDIATION.md` | 1 in 1 files (test); e.g. `services/ws-gateway/internal/router/async_test.go:22` | B — historical citation | **Reduced to a compatibility pointer** (25 KB → 1.3 KB); limits and routed-path table → architecture §1.9 | `architecture/WEBSOCKET_ARCHITECTURE.md` | 1 test comment |
| `docs/WEBSOCKET_PHASE4_REMEDIATION.md` | 2 in 2 files (alert rule, test); e.g. `infra/observability/prometheus/rules/gateway.yml:357`, `services/ws-gateway/internal/server/lifecycle_e2e_test.go:11` | B — historical citation | **Reduced to a compatibility pointer** (29 KB → 1.6 KB); lifecycle and replay protocol → architecture §1.7–§1.8, checklist → runbook §8 | `architecture/WEBSOCKET_ARCHITECTURE.md`; runbook | 2 refs |
| `docs/architecture/REDIS_AND_SCALABILITY.md` | 3 in 3 files (config, source comment, test); e.g. `.env.prod.example:363`, `services/ws-gateway/internal/store/outbox.go:35` | D — locator (comments added in Phase 3) | Retained; authoritative | itself | 3 refs, all pointing at a current document |
| `docs/macos/MACOS_LINUX_APP_PACKAGING.md` | 4 in 3 files (config, script, source comment); e.g. `Bliss-Website/src/config/downloads.ts:87`, `Makefile:191` | A — active operational | Retained; absorbed the DMG experiment record as §9.1 | itself | `Makefile` help text, a build script, `downloads.ts` |
| `docs/macos/MACOS_LINUX_DMG_EXPERIMENT.md` | 1 in 1 files (script); e.g. `scripts/desktop-build-macos-linux.sh:17` | B — historical citation | **Reduced to a compatibility pointer** (19 KB → 1.0 KB); record → packaging §9.1 | `macos/MACOS_LINUX_APP_PACKAGING.md` | 1 script comment |
| `MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Release Security Hardening — 2026-11-03") | 2 in 2 files (test); e.g. `apps/desktop/build/notarize.test.mjs:9`, `apps/desktop/src/main/main-window-lifecycle.test.ts:6` | B — historical citation (audit finding record) | Retained whole (security evidence for the fail-closed notarization change) | itself | 2 test comments |
| `BACKUPS.md` (section "Merged record: Activating WAL archiving / PITR (A7) — prepared, not yet applied") | 2 in 2 files (config, source comment); e.g. `infra/postgres/Dockerfile:18`, `infra/postgres/pgbackrest.conf:3` | A — active operational | Retained whole | itself | `infra/postgres/Dockerfile`, `pgbackrest.conf` |

### 2.3 Proposed source edits — separate authorization required

Each edit is a comment or message only. Line numbers are as of 2026-11-05 and **will drift**: other sessions are editing these trees (one citing line in `packages/shared/src/api/client.ts` moved six lines during this phase) — match on the quoted text. After these ten (twelve citations, because one line cites two documents), the eight pointers have no inbound citation and can be deleted (**61 → 53**).

| # | File:line | Cited today | Proposed |
|---|---|---|---|
| 1 | `services/auth-svc/app/service.py:159` | `See docs/PERFORMANCE_PHASE_5_1_REPORT.md.` | `See docs/PERFORMANCE_REMEDIATION_STATUS.md (Appendix A, "/auth/me batching experiment").` |
| 2 | `services/auth-svc/tests/integration/test_user_dto_batch_decrypt.py:9` | `docs/PERFORMANCE_PHASE_5_1_REPORT.md` | same target as 1 |
| 3 | `services/messaging-svc/internal/crypto/metrics.go:4` | `docs/PERFORMANCE_PHASE_5_4_REPORT.md / PERFORMANCE_PHASE_5_5_REPORT.md` | `docs/PERFORMANCE_REMEDIATION_STATUS.md (Appendix A, "/auth/me" sections)` — one edit retires **both** 5.4 and 5.5 |
| 4 | `docker-compose.prod.yml:1484` | `docs/PERFORMANCE_PHASE_5_9_REPORT.md` | `docs/PERFORMANCE_REMEDIATION_STATUS.md (Appendix A, "Gate D (cAdvisor)")` |
| 5 | `infra/observability/prometheus/rules/eventpipeline.yml:247` | `(docs/WEBSOCKET_PHASE1_REMEDIATION.md)` | `(docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §10)` |
| 6 | `services/messaging-svc/internal/metrics/metrics.go:126` | `see docs/WEBSOCKET_PHASE1_REMEDIATION.md` | `see docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §10` |
| 7 | `services/ws-gateway/internal/router/async_test.go:22` | `docs/WEBSOCKET_PHASE3_REMEDIATION.md §5` | `docs/architecture/WEBSOCKET_ARCHITECTURE.md §1.9` |
| 8 | `infra/observability/prometheus/rules/gateway.yml:357` | `docs/WEBSOCKET_PHASE4_REMEDIATION.md.` | `docs/architecture/WEBSOCKET_ARCHITECTURE.md §1.7 and docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §10.` |
| 9 | `services/ws-gateway/internal/server/lifecycle_e2e_test.go:11` | `the staging checklist in docs/WEBSOCKET_PHASE4_REMEDIATION.md` | `the staging checklist in docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §8` |
| 10 | `scripts/desktop-build-macos-linux.sh:17` | `docs/macos/MACOS_LINUX_DMG_EXPERIMENT.md for the full investigation` | `docs/macos/MACOS_LINUX_APP_PACKAGING.md §9.1` |

Other stale references (not among the 31 documents; each names a document that no longer exists):

| File:line | Cited | Class | Proposed |
|---|---|---|---|
| `apps/desktop/src/main/assets.ts:16` | `Older versions of scripts/setup-branding.sh and BRANDING.md` | C — historical, describes past behaviour, no reader needs the file | none required; optionally "…and the former BRANDING.md (now `docs/DESKTOP_RELEASE.md`, *Branding assets*)" |
| `services/ws-gateway/internal/push/push.go:60` | `security-review.md S1/D3` | B — the reasoning (a shared secret gives full push authority to any connected user) is architecture §1.5 / F-16 | `see docs/architecture/WEBSOCKET_ARCHITECTURE.md §1.5 (F-16)` |
| `services/ws-gateway/internal/push/svcjwt.go:18` | `batch-2-push-auth-fix.md` | B — same | same |
| `loadtest/ci-gate.sh:3,83,153`; `loadtest/k6/phase13-open-channels.js:18` | `loadtest/README.md` | C — the README was deleted on purpose (2026-09-10); it is not a missing asset. `ci-gate.sh:153` is a message printed to the operator, not a comment | drop the sentence/clause; the gate's thresholds live in the k6 scripts |
| `loadtest/k6/blisswork.js:18` | `QUICK_START_OPTIMIZATION.md` | C — retired performance note | drop the reference (the request-mix weights are in the comment below it) |
| `scripts/synthetic-call-check.mjs:46`, `services/messaging-svc/internal/metrics/calls.go` | `CODING_PRACTICES.md` | D — exists at `.claude/rules/CODING_PRACTICES.md` (untracked) | none |

The retired WebSocket batch records `batch-7-replay-capacity-decision.md` and `batch-8-…` were already repointed in Phase 3 to `architecture/REDIS_AND_SCALABILITY.md` §1.3; their essential content (replay default lowered from 200 to 100 to match the write-time hard cap) was verified there. `loadtest/` was inspected only, not modified, and is not another session's file as far as git shows (no uncommitted changes), but it is outside the scope of this phase.

### 2.4 What was *not* reduced, and why

`API-LAZY-LOADING-AUDIT` (sections D1/S3 are normative for code; S2 is still open), `REDIS-REPLAY-RECORD-OPTIMIZATION` (sections H/R/S are normative), `AUTH_AUTHZ_REMEDIATION_PLAN` (phase numbers are cited 61 times and the plan holds phases its own banner says were not re-verified), `INFRASTRUCTURE` (a roadmap named from ~10 files), `MACOS_RELEASE_SECURITY_HARDENING` (the finding record behind a security change) and `SEARCH-DECISION` (a decision record). Each could be reduced once its normative sections are moved into the matching architecture document and its citations are repointed; reducing them first would have meant either dropping unresolved or unverified content or inventing a destination.

---

## 3. Telemetry consolidation

| | |
|---|---|
| Documents inspected | `TELEMETRY.md` (authoritative entry point; rewritten in Phase 3, edited concurrently by the other session — it now carries a §10 pointer) and `TELEMETRY.md` (section "Merged record: Cursor-primary activity measurement") (24 KB, created and last modified 2026-11-05 05:56 by **another session**, untracked) |
| Dependencies | Only `TELEMETRY.md` is cited from source (`jobs/prune.py:241`). Nothing outside Markdown cites the cursor-primary document |
| Authoritative destination | `TELEMETRY.md` (as requested). It stays the entry point for what is collected, retention, visibility, consent and erasure |
| Done now | Duplicate §1 table row removed; the **default-on** org switch and the real column name (`interval_tracking_enabled`) stated in §10; platform behaviour reconciled between §7 and §10 |
| Not done | The cursor-primary document was **not merged, edited, moved or deleted** — it belongs to another session and may still be changing. Merge proposal below; authorization needed |

**Verified against the code (2026-11-05), both documents:** routes `POST /telemetry/intervals`, `GET`/`PUT /telemetry/settings`; 60/min limit; migration `0013` tables and the `rec_*` columns; `max_intervals_per_user_day` = 10 000, `first_beat_max_credit_ms` = 120 000, `max_new_sessions_per_minute` = 10, `interval_retention_days` = 90; the engine in `packages/shared/src/activity/`; the Windows foreground-app tracker starting unconditionally at sign-in; OS idle counter on Windows and macOS only; no consent mechanism anywhere in the desktop or app code. **Not re-run:** the other session's unit and integration tests and benchmarks (they need a scratch Postgres and its fixtures).

**Accuracy comparison.** Neither document contains outdated architecture. The cursor-primary document is the more detailed on the interval subsystem (engine, reconcile precedence, wire contract, cross-device method, performance, security assessment, limitations, rollout) and is accurate in everything checked, with one naming slip (`enabled` for the real column `interval_tracking_enabled`). `TELEMETRY.md` is the only place that states collection overall, retention, who can see what, the removed agent/extension, and the consent position. **Unresolved decisions recorded across the two:** notice-only basis for tracking and org-level default-on (legal/product); `activity_intervals` is not partitioned (≈10⁸ rows at 1,000 people × 90 days — an estimate); org-setting changes are not audit-logged to auth-svc; `taskId` is not verified to belong to the user; no global kill switch beyond the org setting; mobile has no measurement; `DISCONNECTED` is never produced; two browser tabs can race on the outbox; Firefox/Safari untested; nothing has run on a real Windows, macOS or Linux desktop.

**Merge proposal (needs the owning session's or the user's authorization).**

| Cursor-primary document | Proposed home in `TELEMETRY.md` | Treatment |
|---|---|---|
| §1 status table, §2–§2.4 architecture, engine, precedence, cross-device | §10 *Cursor-primary measurement* — expand | keep verbatim (diagram, precedence rules) |
| §3 wire contract and storage, §4 legacy migration | §10 sub-sections | keep |
| §5 org setting and dashboard | §10 (merge with the bullet that already states the default-on switch) | keep; correct the column name |
| §6 platform capability | §7 *Desktop app* — one platform matrix for both | merge with §7's Windows-tracker text |
| §7 performance | §10 — keep the three defects found and fixed and the headline latencies only | trim |
| §8 security and privacy assessment, §9 limitations | §10 and *Known limitations* | keep (these are the unresolved items) |
| §10 operations | §5 *First deploy* / a *Rollout* subsection | keep |
| §11 regression status, §12 production-readiness checklist | commit message / PR, and the checklist as a short *Before enabling* list | drop §11 (time-bound) |

Alternative if the authors prefer to keep a subsystem document: move it to `architecture/ACTIVITY_MEASUREMENT.md` (its own note suggests this) and keep §10 of `TELEMETRY.md` as the summary and link. Either way there is one entry point and no second description of the same collection.

---

## 4. User manual audit (`USER_MANUAL.md`, `FEATURE_INVENTORY.md`)

| | |
|---|---|
| **Verified in code** | All 39 application routes cited exist in the route table (the two apparent misses are a dynamic `/app/tasks/:view` whose default is `allocated`, and a prefix of the `/super-admin/dashboard/*` wildcard); every implemented route's path appears somewhere in the manual or inventory (no undocumented route); password policy (10+ characters, letter + digit + special, common passwords refused — `passwords.py`); TOTP-only MFA (no WebAuthn); the five mobile tabs (Home, Chats, Tasks, Meetings, More); 221 distinct bold phrases matched against 2,167 English catalog strings — about 14 are real labels outside the catalog and were checked in the code individually |
| **Corrected** | (1) mobile activity entry is **Your activity**, not "My Activity" (`MyActivityScreen.tsx`, `SettingsScreen.tsx`); (2) the activity FAQ now says what is collected, that interval measurement is on by default per workspace with no per-person opt-out, and the 7-day / 90-day windows; (3) the "to be confirmed" session-expiry answer now states what the code does (background renewal ≈ every 5 min, 30-day refresh credential, no idle sign-out timer); (4) the password rule notes the common-password refusal. A review appendix records scope and limits |
| **Documented but not verifiable** | Every screen layout, control placement, empty state, error wording, permission-dependent visibility and feature flag — repository evidence only shows that a route or component exists, not that the feature works |
| **Hard-coded / platform-specific labels** | "Donate to BlissWork", "Request On-Prem Deployment", "Customizable Support" are hard-coded in the web app (not in the catalog, so untranslated); **Help & Support** exists on mobile only |
| **Required live checks** | Walk each chapter in a running web, desktop and mobile build; confirm the support contact; confirm what a deployed workspace has changed from defaults; capture the screenshots on the checklist (none exist; none were invented) |
| **Not found** | Features documented but unavailable: none found at route level. Features implemented but undocumented: none found at route level (a feature inside a documented route could still be missing) |

---

## 5. Outstanding engineering findings

Re-verified against the working tree on 2026-11-05: **all unchanged.** This table is the list of findings; other documents point here. **Dispositions with production evidence, a new finding S12 (the running Alertmanager routes every alert to a dev sink) and the corrected deployment picture are in `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md` (section below) §2; where the two differ, the Phase 7 report is current.** None was implemented in this phase.

| ID | Finding | Authoritative description | Owner / authorization needed | Evidence today |
|---|---|---|---|---|
| S1 | `RedisRejectingWrites` uses `redis_rejected_connections_total` (refused *connections*) and cannot fire on a `noeviction` OOM rejection (HIGH). Proposed: `sum(rate(redis_errors_total{err="OOM"}[5m])) > 0` (`for: 1m`, critical, summary "Redis is rejecting writes (OOM under noeviction)"), plus the old expression as `RedisRejectingConnections`, plus `promtool test rules` cases | `architecture/REDIS_AND_SCALABILITY.md` §4; row in `OBSERVABILITY-ALERTS.md` | monitoring owner; changes production alerting | `saturation.yml:155` unchanged |
| S2 | `TELEMETRY_RAW_RETENTION_DAYS` in `.env.prod.example` is ignored; the service reads `RAW_RETENTION_DAYS` / `VISIBLE_WINDOW_DAYS` (HIGH) | `TELEMETRY.md` §3 | ops; env template and live `.env.prod` | no `env_prefix` in `config.py`; example line 68 unchanged |
| S3 | `Makefile:153`/`:928` says mobile has "no native workspace" (wrong: `apps/mobile` is React Native/Expo with tracked `android/` and `ios/`); `make demo` runs a removed `npm run demo` script. Proposed: line 153 → `@echo "Client apps (desktop is Electron; mobile is React Native/Expo in apps/mobile — built with npm/EAS, no make target):"`; lines 928–930 → "Mobile (apps/mobile, React Native/Expo) has no make target: build it with `npm run android\|ios -w @taskboard/mobile`, `apps/mobile/build-apk.sh` (debug APK) or EAS. `web-build` is the web bundle only…"; fix or delete the `demo` target | `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` | build owner | `Makefile:153`, `:1179` unchanged; root `package.json` has no `demo` script |
| S4 | Consent for desktop activity tracking (HIGH, legal/product). Windows desktop starts foreground-app and idle tracking at sign-in; **and the org-level interval measurement defaults to ON** (no row = enabled). No per-person or per-machine consent step exists. Members are told by `ActivityNotice` | `TELEMETRY.md` §7, §10 | product + legal | migration `0013` `DEFAULT true`; no `consent` in desktop/app tracking code |
| S5 | No image provenance (HIGH): CI builds 9 images only to scan them; production images are built on the host or by the `Jenkinsfile`; nothing signs or attests | `COMPLIANCE.md` §4 | release owner | no `attest`/`cosign`/`provenance` in any workflow or the Jenkinsfile |
| S6 | Dangling references in `loadtest/` and `ws-gateway` comments | §2.3 above | author of the files | unchanged (4 `loadtest/README.md` mentions, 1 `QUICK_START`, 2 `ws-gateway`) |
| S7 | Dead leftovers of removed features: zod `MfaWebauthnRegisterFinishResult`, telemetry `Source` value `extension`, tables `ingest_tokens` and `site_usage_daily` | `TELEMETRY.md` §1 | optional; the tables need a migration | all still present |
| S8 | `postgres-exporter` pinned to v0.17.1 in compose; the running container was v0.16.0 on 2026-11-02, current state unknown | `DEPLOY.md` incident record | operator: `docker inspect` | compose pin unchanged |
| S9 | `scripts/preflight-db-roles.sh` not wired into `make prod-deploy` | `DEPLOY.md` incident record | Makefile review | 0 mentions in the Makefile |
| S10 | Production verification missing: running containers' `JWT_ACCESS_TTL_SECONDS` (host env files say 300), effective `RAW_RETENTION_DAYS`, Alertmanager delivery, how production images are built today, Windows tracking on a real machine, all macOS behaviour (the ~15 s module-switch delay is **not** resolved and has not been validated on a Mac) | the documents above | operator | not checkable from the repository |
| S11 | graph-gw has 12 unit tests in 4 files and no end-to-end test; the N+1 guarantee the old document claimed is not guarded | `architecture/SERVICE_ARCHITECTURE.md` §5 | optional | `services/graph-gw/test/` holds two `.node.mjs` files |

Other discrepancies recorded elsewhere and still open: the 8 compatibility pointers' citing comments (§2.3); the performance gates A–D (none granted; `PERFORMANCE_REMEDIATION_STATUS.md` §11–§15); the WebSocket deployment conditions (`WEBSOCKET_ARCHITECTURE.md` §4).

---

## 6. Deletion register (this phase)

| Document | State | Reason | Where its content is |
|---|---|---|---|
| `docs/PHASE_4_AGGRESSIVE_DOCUMENTATION_CLEANUP_REPORT.md` | **deleted** (untracked working paper, no git history) | one cleanup record, per `DOCUMENTATION_STANDARDS.md` §9 | this file (§5, Appendices A–B) |
| The 8 compatibility pointers (§2.2) | **reduced, not deleted** | cited by path | full text: `git show 8e2fe50a:Bliss-Work/docs/<FILE>` (the HEAD copies are the committed originals); unique content moved as listed in the register |

No tracked document was deleted outright in this phase; deleting any of the eight pointers waits for the §2.3 edits. Earlier deletions are in Appendix A.

---

## 7. Retained exceptions

- **Live references (class A/D) — 18 documents:** `SIGNING`, `STORE`, `BACKUPS`, `CROSS-REGION`, `DEPLOY`, `KEY-ROTATION`, `OBSERVABILITY-ALERTS`, `OPERATIONS`, `RECORDING`, `MACOS_LINUX_APP_PACKAGING`, `PGBACKREST-SETUP` (operators are sent there by runtime text or runbooks), and `CALLING`, `I18N`, `SECURITY`, `TELEMETRY`, `COMPLIANCE`, `INFRASTRUCTURE`, `REDIS_AND_SCALABILITY` (current references or locators). They are the authoritative document for their subject, so there is nothing to merge them into.
- **Normative historical (class B) — 5 documents:** `API-LAZY-LOADING-AUDIT`, `AUTH_AUTHZ_REMEDIATION_PLAN`, `REDIS-REPLAY-RECORD-OPTIMIZATION`, `SEARCH-DECISION`, `MACOS_RELEASE_SECURITY_HARDENING` — see §2.4 (`INFRASTRUCTURE`, a roadmap, is also left whole). 18 + 5 + the 8 pointers = 31.
- **Operational runbooks retained on their own:** `WEBSOCKET_DEPLOYMENT_RUNBOOK`, `macos/MACOS_HARDWARE_VALIDATION_RUNBOOK`, `DESKTOP_RELEASE`, `BACKUPS`, `KEY-ROTATION`, `infra/systemd/README`.
- **Security, privacy and compliance traceability retained:** `SECURITY`, `THREAT_MODEL`, `COMPLIANCE`, `TELEMETRY`, `KEY-ROTATION`; nothing describing a proposed control as implemented was added.
- **Another session's files — 7, untouched:** `OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT`, `…PHASE_3_{REMEDIATION_PLAN,SECURITY_VALIDATION,IMPLEMENTATION_REPORT}`, `DOCKER_CONTAINER_OPTIMIZATION_REPORT`, `macos/MACOS_ARM64_RELEASE_RUNBOOK`, `CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION` (ownership from git status — all untracked — and modification times; several were edited during this phase). Source files in `auth-svc`, `telemetry-svc` and others were also being edited by other sessions meanwhile.
- **Outside the canonical inventory, untouched:** `.regression-variants/` (352 Markdown files, untracked), the legal `.txt` files, `loadtest/` data, agent worktrees (`.claude/worktrees`) and the other worktrees under `/home/ubuntu`.

---

## 8. Validation

| Check | Result |
|---|---|
| Markdown inventory rebuilt (tracked + untracked, not ignored; excludes `.regression-variants/`, `node_modules`, worktrees) | **61** files |
| **Markdown links** | **368 checked, 0 broken** |
| **Source/configuration/workflow/test references** (path-form `docs/…`, `apps/…`, `infra/…`, `services/…` `.md` citations in non-Markdown files), reported separately | **171 citations, 29 distinct documents, 1 missing** — the one miss is a *forward reference*: another session's new `infra/observability/prometheus/rules/authorization.yml:3` cites `docs/operations/OWNER_GOVERNANCE.md`, a runbook that session has not written yet (the `OWNER_GOVERNANCE_PHASE_*` documents are its in-flight records). Not created here: no verified material, and the file is that session's to write |
| Retired paths | Every path removed in rounds 1–5 searched across all files: Markdown mentions are "merged from / recover with git show" notes; non-Markdown: the single historical `assets.ts` comment and the dangling mentions listed in §2.3 (pre-existing) |
| Indexes | `docs/README.md` rewritten with a by-subject table; every row resolves; root `README.md` rows resolve |
| Operational runbook completeness | `DEPLOY`, `OPERATIONS`, `BACKUPS`, `KEY-ROTATION`, `DESKTOP_RELEASE`, `WEBSOCKET_DEPLOYMENT_RUNBOOK` (+ §10 additions), both macOS runbooks, `infra/systemd/README`, `PGBACKREST-SETUP` all present; procedures moved from retired reports (push-key recipe, `reproject` and dead-letter redrive, Gate B/C/D activation and verification, cAdvisor checks) are in them |
| Unique content preserved before reduction | Checked section by section against the destination before each report was reduced: benchmark numbers, edge cases, activation and rollback steps, lifecycle, protocol, limits, residual risks and the staging checklist are in `PERFORMANCE_REMEDIATION_STATUS.md` Appendix A, `WEBSOCKET_ARCHITECTURE.md` §1.7–§1.9 and §5, the runbook §10, and `MACOS_LINUX_APP_PACKAGING.md` §9.1. Narrative, test diaries and per-file change lists were dropped (recoverable from git) |
| **Non-Markdown files changed by this phase** | **None.** Files modified after this phase began were all edited by other sessions: service `Dockerfile`s, `requirements.txt`, `go.mod`/`go.sum` across the Python and Go services (dependency and container work) and, earlier, `auth-svc`, `telemetry-svc` and `shared/authz_version`; this phase edited Markdown only. Verified by modification time against the files this phase could have touched (`Makefile`, `assets.ts`, `.env*`, alert rules, workflows: all older than this phase) |
| Concurrent working tree preserved | No `git reset`, `clean`, `checkout`, `restore`, `stash` or commit; the 8 pre-existing stash entries are unchanged; 9 worktrees untouched; the seven other-session documents unchanged by this work |
| Ran | `npm run test -w @taskboard/graph-gw` (local, 12 tests passed); read-only searches; link and reference scripts. Nothing was deployed, built for release or published |
| Not verified | Production state; macOS behaviour; the running product vs the user manual; the other session's tests and benchmarks; Alertmanager delivery |

---

## 9. Final verdict: **PARTIAL**

Major consolidation was completed without losing procedures or unresolved findings: eight historical reports (220 KB) were reduced to pointers after their unique content moved into five authoritative documents; the telemetry position is stated once, accurately, with the default-on org setting now disclosed; the user manual's checkable claims were verified and four corrected; governance rules are explicit; and the whole dependency set was classified, with the exact edits that would retire the remaining pointers written down. It is not CLEAN because the file count cannot fall further until those §2.3 source edits are authorized, the cursor-primary document belongs to another session and its merge needs their authorization, and the S1–S11 engineering findings are still open.

**Last verified:** 2026-11-05 against the working tree; not against production.

---

## 10. Phase 6 completion (2026-11-05)

- **Ten reference edits executed** (comment, help-text and alert-annotation text only; matched on the quoted text, not line numbers): `auth-svc/app/service.py` and `…/tests/integration/test_user_dto_batch_decrypt.py` → `PERFORMANCE_REMEDIATION_STATUS.md` (Appendix A); `messaging-svc/internal/crypto/metrics.go` (one edit, retires both 5.4 and 5.5) → same; `docker-compose.prod.yml` (cAdvisor comment) → same, *Gate D*; `eventpipeline.yml` and `messaging-svc/internal/metrics/metrics.go` → `WEBSOCKET_DEPLOYMENT_RUNBOOK.md` §10; `ws-gateway/internal/router/async_test.go` → `architecture/WEBSOCKET_ARCHITECTURE.md` §1.9; `gateway.yml` → architecture §1.7 and runbook §10; `ws-gateway/internal/server/lifecycle_e2e_test.go` → runbook §8; `scripts/desktop-build-macos-linux.sh` → `macos/MACOS_LINUX_APP_PACKAGING.md` §9.1. All ten applied; none skipped.
- **Eight pointers deleted:** `PERFORMANCE_PHASE_5_1/5_4/5_5/5_9_REPORT.md`, `WEBSOCKET_PHASE1/3/4_REMEDIATION.md`, `macos/MACOS_LINUX_DMG_EXPERIMENT.md`. The staging-checklist content that only the Phase 4 pointer carried was first added to the runbook §8. Full originals: `git show 8e2fe50a:Bliss-Work/docs/<FILE>`.
- **Telemetry:** authorization to merge `TELEMETRY.md` (section "Merged record: Cursor-primary activity measurement") was **not available**; both files left as they were, `TELEMETRY.md` remains the authoritative entry point, merge proposal in §3 stands.
- **Owner-governance forward reference:** `docs/operations/OWNER_GOVERNANCE.md` still does not exist; `authorization.yml` (another session's, untracked, still being edited) cites it twice. Not created.
- **Final inventory:** **53** Markdown files (54 with the Phase 6 report). **Remaining exceptions:** the 23 full source-cited documents (§7), the 7 other-session files, the pending telemetry merge, and the owner-governance forward reference. S1–S11 (§5) are unchanged.

---

## Appendix A — Registers from rounds 1–4

### 3. Consolidation register

| # | Original documents | Destination | Unique information preserved | Redundant information removed |
|---|---|---|---|---|
| 1 | 8 × `packages/app/src/i18n/locales/<lang>/GLOSSARY.md` (de, es, fr, hi, ja, ko, pt, zh) | `I18N.md` → *Locale glossaries* | Every glossary verbatim, headings demoted (3,994 words; every table row verified present). No tooling reads them. | Eight single-purpose files |
| 2 | 12 × `docs/user-manual/*` (README, 01–08, FEATURE-INVENTORY, OPEN-QUESTIONS, SCREENSHOT-CHECKLIST) | `USER_MANUAL.md` (cover + chapters 1–8) and `FEATURE_INVENTORY.md` (inventory + *Open questions* + *Screenshot checklist*) | All text (7,701 → 8,091 words incl. new table of contents and provenance note; 4,398 → 4,395 inventory words — only three retitled headings differ). Internal links rewritten to anchors; repository links re-based (a double-rewrite bug was caught by the link check and fixed). | Per-chapter files, the README table of contents, the duplicate "contents" lists |
| 3 | `BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md`, `GRAPH-GATEWAY.md` | new `architecture/SERVICE_ARCHITECTURE.md` (communication, request lifecycle, critical paths, graph-gw) **and** `PERFORMANCE_REMEDIATION_STATUS.md` Appendix A | Audit sections B.2/B.3/D.1/D.2 and the whole gateway document (design, invariants, trusted documents, operations); audit findings F-01…F-06 **dispositioned** (F-01 fixed, F-02 and F-04 refuted, F-03/F-06 open) and its validation approach; service counts corrected (8 Python, not 7). Spot-checked against code on 2026-11-05. | The audit's own register wording, roadmap (P0–P3) and testing-strategy prose (superseded by the status document's §11–13) |
| 4 | `DEPLOYMENT_ROLLBACK_99f39326_ANALYSIS.md` | `DEPLOY.md` → *Troubleshooting → Incident record* | Root cause (database and role never created on an existing volume; missing role looks like a wrong password), the unrelated postgres-exporter drift, the three open pipeline proposals (preflight wiring etc.) | Timeline, reproduction transcript, per-file remediation narrative |
| 5 | `WEBSOCKET_PHASE2_REMEDIATION.md` | `KEY-ROTATION.md` §5 *Generating the push signing keys*; `WEBSOCKET_ARCHITECTURE.md` §5 | The key recipe and variable table (cited by three docs), behaviour changes (5 s offline grace, resync jitter, one reconnect chain), and all residual risks (per-recipient authorization, seed distribution, never-succeeding outbox write, narrow replay-miss window, restart redelivery) | Per-fix narrative, test diary, "files changed" |
| 6 | `macos/MACOS_ARCHITECTURE_AUDIT.md`, `MACOS_RELEASE_READINESS_AUDIT.md`, `MACOS_SIGNING_CREDENTIALS_ACTION_PLAN.md` | `macos/MACOS_RELEASE_DECISION.md` Appendices A, B, C | Unabridged (4,899 words), headings prefixed A./B./C., cross-references rewritten to "Appendix X" | Three files and their mutual cross-links |
| 7 | `apps/desktop/INSTALL.md`, root `BRANDING.md`, `apps/desktop/src/main/refactor-log.md` | `DESKTOP_RELEASE.md` (*Installing a build*, *Branding assets*, *Desktop main-process notes and open follow-ups*) | Install steps; the brand/asset guide; the refactor facts and the **four deferred/flagged items** (`rtc:send` sender check, `bootstrapApp` split, `window-paths` consolidation, HIGH: unsigned app + no-op second-source integrity check) | Log formatting |
| 8 | `apps/desktop/build/store-assets/README.md` | `DESKTOP_RELEASE.md` (section "Merged record: Microsoft Store submission — BlissWork desktop") → *Store listing assets* | Whole file | — |
| 9 | `apps/mobile/PUSH_NOTIFICATIONS.md`, `ios/IOS.md`, `src/meetings/MEETINGS.md` | `apps/mobile/README.md` (three sections) | Whole files; the table of notes now links to anchors | Three files |
| 10 | 3 earlier cleanup reports | this file (§3–§5, Appendices A–B) | Deletion registers and recovery commands for rounds 1–4, the source-reference list, the open-items register and the findings register | Per-round narrative, the 110-file inventory table, repeated validation tables |

Pointer and cross-reference updates only (8 documents): `OPERATIONS.md`, `WEBSOCKET_DEPLOYMENT_RUNBOOK.md`, `CALLING.md`, `WEBSOCKET_PHASE3_REMEDIATION.md`, `MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Release Security Hardening — 2026-11-03"), `MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Apple Silicon release runbook") (section "Merged record: macOS Real-Hardware Validation Runbook"), `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`, `TELEMETRY.md`. Root `Bliss-Work/README.md` had two table rows repointed.

---

### 4. Deletion register

All 38 files below were checked for inbound references first (§6): **no source, configuration, workflow, alert rule or test cites any of them by path.** Tracked files are recoverable with `git show 8e2fe50a:Bliss-Work/<path>` (the committed copy predates some small earlier edits, all of which are carried in the destination).

#### 4.1 This phase

| Removed | Tracked | Reason | Now in |
|---|---|---|---|
| `packages/app/src/i18n/locales/{de,es,fr,hi,ja,ko,pt,zh}/GLOSSARY.md` (8) | yes | merged | `I18N.md` |
| `docs/user-manual/README.md`, `01-product-overview.md` … `08-faq-and-support.md` (8), `FEATURE-INVENTORY.md`, `OPEN-QUESTIONS.md`, `SCREENSHOT-CHECKLIST.md` (12) | yes | merged | `USER_MANUAL.md`, `FEATURE_INVENTORY.md` |
| `docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md` | yes | merged | `architecture/SERVICE_ARCHITECTURE.md`; `PERFORMANCE_REMEDIATION_STATUS.md` |
| `docs/GRAPH-GATEWAY.md` | yes | merged | `architecture/SERVICE_ARCHITECTURE.md` §5 |
| `docs/DEPLOYMENT_ROLLBACK_99f39326_ANALYSIS.md` | yes | merged | `DEPLOY.md` |
| `docs/WEBSOCKET_PHASE2_REMEDIATION.md` | yes | merged; not source-cited | `KEY-ROTATION.md`, `WEBSOCKET_ARCHITECTURE.md` |
| `docs/macos/MACOS_ARCHITECTURE_AUDIT.md`, `MACOS_RELEASE_READINESS_AUDIT.md`, `MACOS_SIGNING_CREDENTIALS_ACTION_PLAN.md` (3) | yes | merged | `MACOS_RELEASE_DECISION.md` appendices |
| `apps/desktop/INSTALL.md`, `BRANDING.md`, `apps/desktop/src/main/refactor-log.md` (3) | yes | merged | `DESKTOP_RELEASE.md` |
| `apps/desktop/build/store-assets/README.md` | yes | merged | `DESKTOP_RELEASE.md` (section "Merged record: Microsoft Store submission — BlissWork desktop") |
| `apps/mobile/PUSH_NOTIFICATIONS.md`, `ios/IOS.md`, `src/meetings/MEETINGS.md` (3) | yes | merged | `apps/mobile/README.md` |
| `apps/mobile/.expo/README.md` | yes | deleted: Expo-generated boilerplate ("Why do I have a folder named .expo?"), no project information | — |
| `docs/MARKDOWN_DOCUMENTATION_CLEANUP_REPORT.md`, `DEEP_DOCUMENTATION_CLEANUP_REPORT.md`, `DOCUMENTATION_IMPLEMENTATION_CONSISTENCY_REPORT.md` (3) | **no** (untracked working papers) | folded into this report | this file |

The one remaining non-Markdown mention of a removed file is a **historical** comment in `apps/desktop/src/main/assets.ts` ("Older versions of scripts/setup-branding.sh and BRANDING.md …"); it describes past behaviour, not a pointer, and source is not edited here.
**Untracked deletions have no git history:** the three cleanup reports existed only on disk. Their durable content is here; a full copy of each is **not** recoverable except from the session scratchpad, which is temporary.

#### 4.2 Earlier rounds (2026-11-04), kept for recovery

| Removed | Destination |
|---|---|
| 12 performance reports: `PERFORMANCE_REMEDIATION_BASELINE`, `PERFORMANCE_PHASE_1`, `_2`, `_3`, `_4`, `_5`, `_5_2`, `_5_3`, `_5_6`, `_5_7`, `_5_8`, `_5_10` | `PERFORMANCE_REMEDIATION_STATUS.md` (+ Appendix A) |
| `docs/USER_MANUAL.md` (older single file) | the user-manual folder (its keyboard-shortcut table), now `USER_MANUAL.md` §3 |
| 3 navigation reports → `MODULE_NAVIGATION_PERFORMANCE.md` (untracked, **not in git**) | `architecture/FRONTEND_LOADING_AND_NAVIGATION.md` |
| `macos/MACOS_IMPLEMENTATION_MASTER_PROMPT`, `MACOS_RELEASE_VALIDATION_REPORT`, `MACOS_REMAINING_IMPLEMENTATION_PLAN` | the macOS documents they summarised |
| `scan-reports/1-BUGS.md`, `2-BOTTLENECKS.md`, `3-OPTIMISATIONS.md`; root `refactor-log.md` | none (findings verified resolved / stubs / completed refactor) |
| `REDIS-40K-CAPACITY-PLAN.md` | `architecture/REDIS_AND_SCALABILITY.md` |
| `WEBSOCKET_ENTERPRISE_AUDIT.md`, `WEBSOCKET_CONSOLIDATED_REVIEW.md` | `architecture/WEBSOCKET_ARCHITECTURE.md` |
| `macos/MACOS_TECHNICAL_FEASIBILITY`, `MACOS_RISK_REGISTER`, `MACOS_IMPLEMENTATION_ROADMAP`, `MACOS_FEATURE_PARITY_MATRIX`, `MACOS_LINUX_CROSS_BUILD_FEASIBILITY`, `MACOS_SIGNING_CREDENTIALS_CHECKLIST` | `macos/MACOS_RELEASE_DECISION.md`, `MACOS_LINUX_APP_PACKAGING.md` §9 |

---

---

### Appendix B — Findings register from the consistency audit (all corrected in documentation unless noted)

| ID | Sev | Finding | Status |
|---|---|---|---|
| K1 | MEDIUM | Access TTL is 300 s (config, both env examples, host env files), not 900 s (`session-token.ts`) or "900→3600" (`channels_roles.go`); 900 was the initial default, 3600 the old production template | Comments corrected |
| K2 | MEDIUM | Replay limit is 100 (`maxReplayDefault` = `maxReplayHard` = 100, trimmed to 100, TTL 24 h), not 200 (`reconnectResync.ts`) | Comment corrected |
| K3 | LOW | Makefile mobile text wrong | S3 |
| K4 | HIGH | `RedisRejectingWrites` | S1 (docs corrected) |
| K5 | LOW–MED | Dangling references: `.env.example` → `INTEGRATIONS-SETUP.md` and `ws-gateway` comments → `batch-7/8` records, **corrected**; `.env.prod.example` → `loadtest/README.md` **corrected** (and the stale "≈9,500 weekly actives" figure replaced); `loadtest/*` → S6; "mobile `spacing.md`" was a **false positive** (a design-token identifier) | Corrected / S6 |
| E1 | CRITICAL | `SECURITY.md`, `THREAT_MODEL.md`, `COMPLIANCE.md` claimed WebAuthn MFA; removed by migration `0020`; TOTP only | Corrected |
| E2 | HIGH | `COMPLIANCE.md` cited a CI image-build workflow that does not exist | Corrected; S5 |
| E3 | HIGH | `TELEMETRY.md` documented the removed agent, browser extension, window titles and macOS sensor (commit `10d17352`, 2026-09-07) | Rewritten |
| E4 | HIGH | No consent gate for Windows tracking | S4 |
| E5 | HIGH | Telemetry env names ignored | S2 (docs corrected) |
| E6 | MEDIUM | `SECURITY.md` described a screenshot-reporting route through the removed agent | Corrected |
| E7 | LOW | Six alert rules undocumented | All 67 documented |
| E8 | MEDIUM | `make demo` / `npm run demo` broken | README corrected; S3 |
| E9 | LOW | Service counts (8 Python, not 7) | Corrected |
| E10–E13 | LOW | `RemoveOrg` path in `COMPLIANCE.md`; user-manual extension question; a historical sentence naming a retired report; a stale note in the auth architecture document | Corrected / left as history |
| E14 | LOW | Dead leftovers of removed features | S7 |

Evidence pointers: `services/auth-svc/app/config.py:31`; `services/ws-gateway/internal/store/outbox.go`; `infra/observability/prometheus/rules/saturation.yml:154`; redis_exporter v1.67.0 `exporter/exporter.go` (metric map) and `info.go`; `services/auth-svc/migrations/0020_remove_webauthn.sql`; `git show --stat 10d17352`; `services/telemetry-svc/app/config.py` (no `env_prefix`); `.github/workflows/ci.yml` (`security-trivy-image`); Dockerfile `FROM` lines for the language counts.


---

## Merged record: Documentation finalization — compatibility pointer retirement (Phase 6)

> **Former file:** `docs/PHASE_6_DOCUMENTATION_FINALIZATION_REPORT.md` (last modified 2026-11-12, SHA-256 `4855652aa1c44918…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Audience:** maintainers who want to know exactly what source text and which documents changed when the last compatibility pointers were retired.
**Purpose:** execution and validation record for the ten authorized reference edits and the deletion of eight pointer documents. The standing cleanup record, registers and open findings stay in `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md` (§10 summarises this phase).
**Owner / retirement trigger:** delete this file together with the Phase 5 report when they are folded into `README.md` (`DOCUMENTATION_STANDARDS.md` §9).
**Date:** 2026-11-05 · nothing committed. **Verdict: PARTIAL** (§11): every authorized action completed; two items remain open because of ownership, not because of failures.

---

### 1. Executive summary

All ten authorized edits were applied by matching the exact quoted text, and the eight compatibility-pointer documents were deleted. **Markdown went from 61 to 53** (54 counting this report, which the task requires). No non-Markdown file other than the ten authorized locations was changed by this work. The telemetry merge was not done (no authorization; the other session's file is untracked and was modified 26 minutes before this phase's checks). The owner-governance runbook cited by another session's alert rules still does not exist; it was not created.

One deviation from the task's reading list: several documents are not where the list puts them. The real paths, which the Phase 5 report and the edits use, are `docs/PERFORMANCE_REMEDIATION_STATUS.md` (not under `architecture/`) and `docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md` (not under `operations/`; `docs/operations/` holds only `DEPLOYMENT_AND_INFRASTRUCTURE.md`). I used the Phase 5 §2.3 targets as written.

### 2. Markdown counts

| | |
|---|---|
| Start of phase | 61 |
| Deleted | 8 |
| **After deletions** | **53** |
| With this report | 54 |
| In scope / other sessions' files | 46 / 7 (7 = `OWNER_GOVERNANCE_PHASE_2…`, `…PHASE_3_{REMEDIATION_PLAN,SECURITY_VALIDATION,IMPLEMENTATION_REPORT}`, `DOCKER_CONTAINER_OPTIMIZATION_REPORT`, `macos/MACOS_ARM64_RELEASE_RUNBOOK`, `CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION`) |
| Since the original 110 | −57 (51.8 %) |
| Size | 1,174 KB → 1,164 KB |

### 3. The ten reference edits

Each was located by its quoted text (line numbers had drifted), read in context, and replaced in place with a single exact-string substitution that required exactly one match; a mismatch would have skipped the edit. Two target files (`service.py`, `docker-compose.prod.yml`) carry other sessions' uncommitted changes, which were preserved. Line numbers below are as found.

| # | File (line when edited) | Before | After |
|---|---|---|---|
| 1 | `services/auth-svc/app/service.py` (159) | `See docs/PERFORMANCE_PHASE_5_1_REPORT.md.` | `See docs/PERFORMANCE_REMEDIATION_STATUS.md` + next line `(Appendix A, "/auth/me batching experiment").` (comment wrapped onto one extra comment line) |
| 2 | `services/auth-svc/tests/integration/test_user_dto_batch_decrypt.py` (9, docstring) | `docs/PERFORMANCE_PHASE_5_1_REPORT.md. The implementation…` | `docs/PERFORMANCE_REMEDIATION_STATUS.md (Appendix A, "/auth/me batching experiment"). The implementation…` |
| 3 | `services/messaging-svc/internal/crypto/metrics.go` (4) | `docs/PERFORMANCE_PHASE_5_4_REPORT.md / PERFORMANCE_PHASE_5_5_REPORT.md for` | `docs/PERFORMANCE_REMEDIATION_STATUS.md (Appendix A, "/auth/me" sections) for` |
| 4 | `docker-compose.prod.yml` (1484, cAdvisor comment) | `# docs/PERFORMANCE_PHASE_5_9_REPORT.md).` | `# docs/PERFORMANCE_REMEDIATION_STATUS.md, Appendix A, "Gate D (cAdvisor)").` |
| 5 | `infra/observability/prometheus/rules/eventpipeline.yml` (247, comment) | `(docs/WEBSOCKET_PHASE1_REMEDIATION.md)` | `(docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §10)` |
| 6 | `services/messaging-svc/internal/metrics/metrics.go` (126) | `see docs/WEBSOCKET_PHASE1_REMEDIATION.md.` | `see docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §10.` |
| 7 | `services/ws-gateway/internal/router/async_test.go` (22) | `docs/WEBSOCKET_PHASE3_REMEDIATION.md §5.)` | `docs/architecture/WEBSOCKET_ARCHITECTURE.md §1.9.)` |
| 8 | `infra/observability/prometheus/rules/gateway.yml` (357, **alert annotation text shown to on-call**) | `docs/WEBSOCKET_PHASE4_REMEDIATION.md.` | `docs/architecture/WEBSOCKET_ARCHITECTURE.md §1.7 and` + next line `docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §10.` |
| 9 | `services/ws-gateway/internal/server/lifecycle_e2e_test.go` (11) | `the staging checklist in docs/WEBSOCKET_PHASE4_REMEDIATION.md.` | `the staging checklist in docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §8.` |
| 10 | `scripts/desktop-build-macos-linux.sh` (17) | `docs/macos/MACOS_LINUX_DMG_EXPERIMENT.md for the full investigation.` | `docs/macos/MACOS_LINUX_APP_PACKAGING.md §9.1 for the full investigation.` |

**Verification of the edits.** `git diff -U0` on the eight files that had no other uncommitted changes shows only these lines changed; in the two files with other sessions' changes, the hunks containing the new text are the only ones touched. YAML parses for `eventpipeline.yml`, `gateway.yml` and `docker-compose.prod.yml`; Python `ast.parse` passes for both Python files; `gofmt -l` reports nothing for the four Go files; `bash -n` passes for the script. No executable statement, signature, test, configuration value or alert expression changed. Edits 5 and 8 touch alert text: #8 changes only the pointer in an annotation description (what on-call reads), #5 a YAML comment; Prometheus must be reloaded to see #8, which is the same reload the existing alerts already await (F-08), so nothing was reloaded here.

### 4. Deleted compatibility pointers

| Deleted | Pointer / HEAD original | Destination (verified to hold the unique content) |
|---|---|---|
| `docs/PERFORMANCE_PHASE_5_1_REPORT.md` | 1.4 KB / 16 KB | `PERFORMANCE_REMEDIATION_STATUS.md` Appendix A — benchmark numbers, provisional-DEK edge case |
| `docs/PERFORMANCE_PHASE_5_4_REPORT.md` | 1.2 KB / 35 KB | same — plateau evidence, single-target Prometheus visibility, next step |
| `docs/PERFORMANCE_PHASE_5_5_REPORT.md` | 1.1 KB / 38 KB | same — Gate B/C activation, verification and rollback; DEK metrics |
| `docs/PERFORMANCE_PHASE_5_9_REPORT.md` | 1.3 KB / 28 KB | same — cAdvisor decision (`v0.60.5`, `#3643`/`#3709`), Gate D checks |
| `docs/WEBSOCKET_PHASE1_REMEDIATION.md` | 1.6 KB / 31 KB | `WEBSOCKET_DEPLOYMENT_RUNBOOK.md` §10 (redrive, `reproject`, `no_address`, migration `0040`); `architecture/WEBSOCKET_ARCHITECTURE.md` (renewal, `ws-origin.ts`, §5 risks) |
| `docs/WEBSOCKET_PHASE3_REMEDIATION.md` | 1.3 KB / 25 KB | architecture §1.9 (limits, routed path, `asyncpush.go`) |
| `docs/WEBSOCKET_PHASE4_REMEDIATION.md` | 1.6 KB / 28 KB | architecture §1.7 (lifecycle, parking, `outbox-redrive`, `ErrTooLarge`) and §1.8 (`replay.failed`); runbook §8 (staging checklist — **added in this phase**, because only the pointer had carried it) |
| `docs/macos/MACOS_LINUX_DMG_EXPERIMENT.md` | 1.0 KB / 19 KB | `macos/MACOS_LINUX_APP_PACKAGING.md` §9.1 |

Before each deletion: the file was confirmed tracked and still a pointer (nothing else had been written into it); 30 key facts from the pointers were matched by string search in the destinations (all present); the destinations' section anchors (`§1.7`, `§1.9`, runbook `§8` and `§10`, packaging `§9.1`, status Appendix A and its three named subsections) were confirmed to exist; and a repository-wide search showed no remaining non-Markdown reference to the old path. Recovery: `git show 8e2fe50a:Bliss-Work/docs/<FILE>` (macOS file under `docs/macos/`).

### 5. Live Markdown references updated

`PERFORMANCE_REMEDIATION_STATUS.md` (header note and matrix rows now carry † instead of links), `architecture/WEBSOCKET_ARCHITECTURE.md` (related-documentation list; retired-reports line), `macos/MACOS_LINUX_APP_PACKAGING.md` (four prose mentions → §9.1), `macos/MACOS_RELEASE_DECISION.md` (one table cell), `README.md` (three entries removed or rewritten; heading renamed), `PHASE_5_…REPORT.md` (completion section). The remaining Markdown mentions are intentional: "merged from / recover with `git show`" notes in the destinations and the history in the Phase 5 report.

### 6. Telemetry consolidation status — **not merged**

Authorization is not available: this task does not grant it, `CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md` is untracked and was last modified 2026-11-05 05:56, and the same session was still changing source files (including `authorization.yml`) after 06:15. Both files are untouched by this phase. `TELEMETRY.md` stays the authoritative entry point; it states that collection starts at sign-in on the Windows desktop, that the org-level interval measurement is **on by default**, and that no per-person or per-machine consent step exists — nothing here claims opt-in. The section-by-section merge proposal is in the Phase 5 report §3 and still applies (one naming slip in the other document to fix on merge: `enabled` vs the real column `interval_tracking_enabled`).

### 7. Owner-governance forward reference — **unresolved, owner's**

`docs/operations/OWNER_GOVERNANCE.md` does not exist (`docs/operations/` contains only `DEPLOYMENT_AND_INFRASTRUCTURE.md`). It is cited twice by `infra/observability/prometheus/rules/authorization.yml` (lines 3 and 60), an untracked file that another session was still editing. Related documents by that session exist (`OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT`, `…PHASE_3_*`) but none is a runbook at that path. Not created (no verified material, and it is that session's to write); `authorization.yml` not modified. **Action for the owner:** write the runbook at that path, or repoint the two comments to the document they intend.

### 8. Markdown link validation

346 relative links checked across 53 files, **0 broken**. No empty or tiny (< 200 B) files. Every file under `docs/` is listed in `docs/README.md`; a handful of entries appear twice by design (the by-subject table points to the same documents as the grouped tables). The documentation tree is the Phase 5 tree minus the eight deleted files, plus this report.

### 9. Repository-wide reference validation (source/config/tests/workflows, separate from §8)

| Check | Result |
|---|---|
| Non-Markdown files scanned | 3,373 |
| Path-form `docs/`, `apps/`, `infra/`, `services/` `.md` citations | 173, covering 25 distinct documents |
| Citations to a missing document | **1** — `docs/operations/OWNER_GOVERNANCE.md` from `authorization.yml` (§7) |
| Non-Markdown files still naming any of the 8 retired paths | **0** (searched by file name in every file type) |
| The ten original quoted strings | none remain; all ten new texts present |
| Replacement targets exist | all four documents exist; all section anchors exist |
| Unrelated historical references changed | none — only the ten locations were edited |

### 10. Exact modified and deleted files

**Non-Markdown, modified (10, all authorized):** `Bliss-Work/services/auth-svc/app/service.py`; `…/auth-svc/tests/integration/test_user_dto_batch_decrypt.py`; `…/messaging-svc/internal/crypto/metrics.go`; `Bliss-Work/docker-compose.prod.yml`; `…/infra/observability/prometheus/rules/eventpipeline.yml`; `…/messaging-svc/internal/metrics/metrics.go`; `…/ws-gateway/internal/router/async_test.go`; `…/infra/observability/prometheus/rules/gateway.yml`; `…/ws-gateway/internal/server/lifecycle_e2e_test.go`; `Bliss-Work/scripts/desktop-build-macos-linux.sh`.
**Markdown, deleted (8):** see §4. **Markdown, modified:** `docs/README.md`, `PERFORMANCE_REMEDIATION_STATUS.md`, `WEBSOCKET_DEPLOYMENT_RUNBOOK.md` (+ staging checklist), `architecture/WEBSOCKET_ARCHITECTURE.md`, `macos/MACOS_LINUX_APP_PACKAGING.md`, `macos/MACOS_RELEASE_DECISION.md`, `PHASE_5_…REPORT.md`. **Markdown, created:** this report.
**Non-Markdown files modified by other sessions during this phase (not by this work):** 14 found by modification time after the first edit — `authorization.yml`, `packages/shared/src/types/domain.ts`, `auth-svc` (`jobs/purge_orgs.py`, migration `0031_audit_integrity.sql`, integration tests), `email-worker` (`templates.py`, `worker.py`, migration `0005`, a test), and `notification-svc/internal/consumer/*` and `events/events.go`. Org-delete notice and audit-integrity work by the other session; untouched.

### 11. Working-tree preservation and safety

No `git reset`, `clean`, `checkout`, `restore`, `stash` or commit; the 8 pre-existing stash entries are unchanged; nothing staged; no deployment, publication, build or migration; no environment, schema, test, configuration or alert-expression change; no scratch directory deleted. The other sessions' uncommitted changes in `service.py` and `docker-compose.prod.yml` were preserved by single-passage replacement. The seven other-session documents were not touched. Ran only read-only searches, parse checks (`yaml`, `ast`, `gofmt`, `bash -n`) and the link and reference scripts.

### 12. Remaining manual-review items

1. **Telemetry merge** — needs the other session's or the owner's authorization (Phase 5 report §3).
2. **`docs/operations/OWNER_GOVERNANCE.md`** — owner to write or repoint (§7).
3. **Prometheus reload** — edit #8 changes alert annotation text and the rule files await the reload that F-08 already requires.
4. **S1–S11** (Phase 5 report §5) — all still open and unchanged by this phase: alert semantics, retention variable, Makefile text and `make demo`, desktop-tracking consent and the default-on org setting, image provenance, dangling `loadtest/` and `ws-gateway` references, dead leftovers, `postgres-exporter` drift, preflight wiring, production verification, graph-gw test gap.
5. **Further reduction** needs source edits for the six normative historical documents (`API-LAZY-LOADING-AUDIT`, `AUTH_AUTHZ_REMEDIATION_PLAN`, `REDIS-REPLAY-RECORD-OPTIMIZATION`, `SEARCH-DECISION`, `MACOS_RELEASE_SECURITY_HARDENING`, `INFRASTRUCTURE`) — Phase 5 §2.4.

### Final verdict: **PARTIAL**

Every authorized action was completed and verified: ten edits, eight deletions, 61 → 53, 0 broken Markdown links, 0 references to a retired path. PARTIAL (not CLEAN) because one source file still cites a document nobody has written and the telemetry merge awaits authorization — both are ownership matters, not execution failures.

**Last verified:** 2026-11-05 against the working tree; not against production.


---

## Merged record: Documentation closure — dependencies, findings and final consistency audit (Phase 7)

> **Former file:** `docs/PHASE_7_DOCUMENTATION_CLOSURE_REPORT.md` (last modified 2026-11-12, SHA-256 `2300285e3283f6aa…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Audience:** maintainers and operators who need to know what is true of production today, what the documentation now says about it, and who must act on what.
**Purpose:** disposition of every open finding (S1–S12), the state of the three ownership-sensitive dependencies, the evidence-backed corrections made in this phase, and the final inventory. Standing registers stay in `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md`; the execution record of the previous step is `PHASE_6_DOCUMENTATION_FINALIZATION_REPORT.md`.
**Owner / retirement trigger:** retire this file with the Phase 5 and Phase 6 reports once §2 and §10 are actioned (`DOCUMENTATION_STANDARDS.md` §9).
**Date:** 2026-11-05 ~06:25–06:55 UTC · nothing committed. **Verdict: PARTIAL** (§11).

**How production was examined.** This host *is* the production host (containers `task-board-prod-*`). Everything below marked "production" is a **read-only** check: `docker ps`/`inspect` (only the named variables were read; no secret printed), `GET` requests to Prometheus on `127.0.0.1:9091`, Kafka list/describe, and existence/size tests on files. Nothing was changed, reloaded, restarted, recreated or sent. The observations are recorded once, with method, in `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1 and are dated; they will drift.

---

### 1. Executive summary

- **The documentation understated production in two directions, and both are corrected.** (a) The WebSocket remediation (Phases 1–4) and the Phase 5.6 metrics were documented as "not deployed / staging only"; they have been **running in production since 2026-11-03** (commit `99244974`; metrics scraped, parked topic and consumer group present). (b) Operations documents implied alerts reach people; in fact production Prometheus last loaded its config on **2026-09-29** (32 of the 72 alert rules in the repository are loaded; the 40 added since, including all the WebSocket parking/dead-letter alerts, do not exist in production) and the **running Alertmanager still routes every alert to a dev log sink** (new finding **S12**), so **no alert reaches a human today**.
- **S1–S11 each have an evidence-backed disposition (§2)**; one new finding (S12) was added. None can be closed by documentation; ten are implementation or operational actions, two need an owner decision, one is partly resolved and partly unverifiable from the repository.
- **Telemetry:** the concurrent session's document is unchanged (untracked, last modified 05:56) and was not touched; `TELEMETRY.md` remains authoritative; merge outline in §3. **Owner governance:** `docs/operations/OWNER_GOVERNANCE.md` still does not exist; pending on its owner (§4). **Prometheus reload:** pending, and now larger than assumed (§5).
- **Files:** 13 existing Markdown files corrected, this report created; **no file deleted, no non-Markdown file touched** (§9). Markdown inventory: **54 → 55** (the 53-file baseline plus the Phase 6 and Phase 7 reports).

---

### 2. S1–S12 disposition

Classification: VERIFIED_RESOLVED · DOCUMENTATION_FIXED · IMPLEMENTATION_OPEN · OWNER_DECISION_REQUIRED · EXTERNAL_DEPENDENCY · VERIFICATION_REQUIRED · FALSE_POSITIVE. "Static" = repository inspection; "production" = the read-only checks above.

| ID | Original issue | Status | Evidence (2026-11-05) | Required action · owner |
|---|---|---|---|---|
| S1 | `RedisRejectingWrites` counts refused *connections*, so it cannot fire on a `noeviction` OOM rejection (HIGH) | **IMPLEMENTATION_OPEN** (docs already fixed in Phase 3) | Static: `saturation.yml:155` unchanged. **Production:** the rule *loaded* in Prometheus has the same expression (health ok, inactive), so the defect is live. Compensating `RedisMemoryCritical`, `RedisMemoryHigh`, `WSGatewayRedisSlow`, `WSGatewayOutboxWriteErrors` are loaded — but see S12 (nobody receives them) | Authorize the rule change in `REDIS_AND_SCALABILITY.md` §4 (`sum(rate(redis_errors_total{err="OOM"}[5m])) > 0` + the old rule renamed `RedisRejectingConnections` + `promtool` tests), then a reload · monitoring owner |
| S2 | `TELEMETRY_RAW_RETENTION_DAYS` is ignored; the service reads `RAW_RETENTION_DAYS` (HIGH) | **IMPLEMENTATION_OPEN** (docs fixed) | Static: no `env_prefix`; `.env.prod.example:68` prefixed. **Production:** the live `.env.prod` and the running `telemetry-svc` carry only the prefixed name; `RAW_RETENTION_DAYS` unset → effective value is the default **90**, equal to the configured intent, so **no current impact** | Rename the key in the template and in `.env.prod`; recreate telemetry-svc · ops |
| S3 | Makefile says mobile has "no native workspace"; `make demo` runs a removed script | **IMPLEMENTATION_OPEN** | `Makefile:153` unchanged; root `package.json` has no `demo`; `Makefile` carries another session's uncommitted edits (coordinate) | Apply the wording in the Phase 5 report §5 S3; fix or delete `demo` · build owner |
| S4 | No consent step for desktop activity tracking; org measurement defaults on (HIGH, legal/product) | **OWNER_DECISION_REQUIRED** | Static: no `consent` in desktop/app tracking code; `interval_tracking_enabled DEFAULT true` (migration `0013`). **Deployment nuance (production-derived):** `0013`, the cursor engine and the org switch are **not** in the deployed commit, so the *org-level default is not live*; the older Windows foreground-app/idle tracker (`activity-tracker.ts`) **is** in the deployed commit — which desktop builds users actually run is not knowable from the repository | Decide: add a consent gate, or document the notice-only basis with counsel, before the cursor-primary work is deployed · product + legal |
| S5 | No image provenance (HIGH) | **OWNER_DECISION_REQUIRED** | Static: no `attest`/`cosign`/`provenance` in any workflow or the Jenkinsfile. **Production:** images are tagged `task-board/<svc>:99244974` with no registry prefix, i.e. built on the host (`make prod-build`), not pulled from a registry | Decide whether signed provenance or an image-build workflow is wanted · release owner |
| S6 | Dangling references in `loadtest/` and `ws-gateway` comments | **IMPLEMENTATION_OPEN** (comment-only) | Still present: `loadtest/README.md` ×4 (`ci-gate.sh` ×3 incl. a printed message, `phase13-open-channels.js` ×1), `QUICK_START_OPTIMIZATION.md` ×1, `security-review.md` ×1, `batch-2-push-auth-fix.md` ×1 | Reword when those files are next edited; proposed text in Phase 5 §2.3 · file owners |
| S7 | Dead leftovers of removed features | **IMPLEMENTATION_OPEN** (optional) | Still present: zod `MfaWebauthnRegisterFinishResult` ×2, telemetry `Source` value `extension`, table `ingest_tokens` (only `org_purge.py` touches it), `site_usage_daily` | Optional cleanup; tables need a migration · telemetry owner |
| S8 | `postgres-exporter` pinned v0.17.1 in compose, running v0.16.0 | **IMPLEMENTATION_OPEN** (operational) — drift now **verified** | **Production:** running image `postgres-exporter:v0.16.0` (created 2026-09-08); compose pins `v0.17.1` | Recreate the one container · operator (authorization) |
| S9 | `preflight-db-roles.sh` not wired into `make prod-deploy` | **IMPLEMENTATION_OPEN** | 0 mentions in the Makefile | Makefile review · build owner |
| S10 | Production verification missing | **VERIFICATION_REQUIRED** (partly resolved) | **Now VERIFIED (production):** `JWT_ACCESS_TTL_SECONDS=300` in the running `auth-svc` and `telemetry-svc`; effective retention 90 (S2); deployed build = `99244974`, 8 commits behind `HEAD`, built locally; WebSocket and Phase 5.6 code live. **Alertmanager delivery was checked and is broken → S12.** **Still unverifiable from the repository:** the database migration ledger (only inferred from healthy services and scraped metrics), the web bundle and desktop/mobile builds in users' hands, Windows tracking on a real machine, mobile Origin, all macOS behaviour (the ~15 s module-switch delay remains unresolved and unvalidated) | Operator checks · operator |
| S11 | graph-gw has no end-to-end N+1 guard | **IMPLEMENTATION_OPEN** (optional) | `services/graph-gw/test/` holds two `.node.mjs` files; 12 unit tests (run in Phase 5) | Add the test if the guarantee matters · gateway owner |
| **S12** *(new)* | The running production Alertmanager uses the dev-sink config and no alert reaches a human (HIGH) | **IMPLEMENTATION_OPEN** (operational) | **Production:** container mounts `alertmanager.yml` (dev sink → `otel-collector` webhook), not `alertmanager.prod.yml`; `/etc/alertmanager/secrets/webhook_url` missing inside the container; up 5 weeks, never recreated. The **host** side is provisioned (`.env.prod` sets `ALERTMANAGER_WEBHOOK_URL_FILE`; the file exists and is non-empty — content not read). Prometheus → Alertmanager: 1 active, ≈2.3 million notifications, 0 errors | Recreate the `alertmanager` container with the prod config, then send a test alert and confirm receipt (a reload will not remount a file) · operator (authorization) |

Documentation items closed in this phase (not S-items): WebSocket "not deployed/staging only" statements, performance Gate A/B/C/D status, the claim that production uses the prod Alertmanager config, two stale code paths (§6).

---

### 3. Telemetry ownership

| | |
|---|---|
| `TELEMETRY.md` | authoritative; tracked; the only telemetry document cited from source (`jobs/prune.py:241`). Corrections this phase: production evidence for the retention variable (S2) |
| `CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md` | **exists, still untracked, unchanged since 2026-11-05 05:56** (modified by another session; the same session was editing source after 06:15). Nothing outside Markdown cites it. **Not touched** |
| Authorization | **not available** — this task grants none and the owner has not given any. Both files left as they are |
| Conflicts | **None in substance.** Both state: not deployed (confirmed — `0013`, `reconcile.py` and the engine are not in `99244974`); Windows foreground-app/idle tracking starts at sign-in with no consent step (§7); org interval measurement defaults on (migration `0013`); retention 90 days / visibility 7 days. One naming slip in the other document (`enabled` for the real column `interval_tracking_enabled`) |
| Information in the other document and not in `TELEMETRY.md` | engine states and rules, precedence/reconcile algorithm and cross-device method, wire contract and refusal reasons, storage detail, legacy migration strategy, platform matrix, performance measurements and the three defects fixed, the security/privacy assessment table, known limitations (partitioning, taskId verification, audit logging of org-setting changes, cross-tab outbox race), rollout order, regression status, production-readiness checklist |
| Remaining decisions | consent basis (S4); partitioning/retention for `activity_intervals` at scale; audit-logging org-setting changes; whether to merge into `TELEMETRY.md` or move to `architecture/ACTIVITY_MEASUREMENT.md` |

**Proposed merge outline** (for the owner; unchanged from Phase 5 §3): move §2–§2.4 (engine, precedence, cross-device) and §3–§4 (wire contract, storage, legacy migration) into `TELEMETRY.md` §10 verbatim; merge §6 (platform matrix) with `TELEMETRY.md` §7 into one matrix; keep §8 (security assessment) and §9 (limitations) as *Known limitations*; keep §10 (operations) as a *Rollout* subsection; keep from §7 only the three fixed defects and the headline latencies; drop §11 (regression status, time-bound); keep §12 as a short *Before enabling* list; correct the column name. No consent behaviour is described as existing.

---

### 4. Owner governance — **pending on its owner**

| | |
|---|---|
| Document | `docs/operations/OWNER_GOVERNANCE.md` — **does not exist** (`docs/operations/` contains only `DEPLOYMENT_AND_INFRASTRUCTURE.md`) |
| Referenced from | `infra/observability/prometheus/rules/authorization.yml` lines 3 and 60 (untracked; the same session edited it after 06:15). This phase added a note about the missing runbook to `OBSERVABILITY-ALERTS.md` |
| Expected content (from those comments) | (1) **Authorization freshness**: how auth-svc publishes the authorization version to Redis (`app/authz_publish.py`, migration `0029`, `services/shared/authz_version`, `authzver`), why a broken half makes administrators **fail closed with 503** (`AUTHZ_PROPAGATION_PENDING`), and what to do for each alert — `AuthzPublisherStalled`, `AuthzPublishFailing`, `AuthzFailClosed`, `AuthzDegradedFallback`. (2) **Owner deletion notices**: `app/org_delete_notices.py` → email-worker, the per-notice status in `email_consumed.state = 'failed'`, the DLQ topic `email-worker-dlq` watched through kafka-exporter, and how to handle `OwnerNoticeEmailDeadLettered` |
| Existing coverage | The four `OWNER_GOVERNANCE_PHASE_*` documents (the same session's) mention fail-closed behaviour and `authz_version`, but **none** mentions the five alert names, `email-worker-dlq` or `org_delete_notices`; no authoritative document covers either topic operationally |
| Not created | No speculative runbook or placeholder; `authorization.yml` not modified |
| **Status** | **Pending (not blocked):** the owner writes the runbook at that path, or repoints the two comments. Until then 1 of 177 path citations in source resolves to nothing |
| Operational note | None of `authorization.yml`'s five alerts is loaded in production (§5) and the feature's code (migrations `0026` and `0029` verified absent from the deployed commit; `0031` is newer still) is not deployed, so the runbook is not yet urgent operationally — it becomes urgent at the first deploy of that work |

**Proposed outline for the owner:** purpose and scope · architecture of authz-version publication (publisher, Redis keys, readers, fail-closed rules and the 503 contract) · per-alert response table (cause, check, fix, escalation) for the four `Authz*` alerts · owner-deletion notice flow and the `OwnerNoticeEmailDeadLettered` procedure (inspect the DLQ, `email_consumed` rows, re-drive or resolve) · prerequisites (Prometheus reload, Alertmanager delivery — S12) · rollback.

---

### 5. Prometheus reload dependency

| | |
|---|---|
| File changed in Phase 6 | `infra/observability/prometheus/rules/gateway.yml`, annotation `description` of `WSGatewayRecipientsParked` (lines ≈ 357–358) |
| Change | the pointer text only: `docs/WEBSOCKET_PHASE4_REMEDIATION.md.` → `docs/architecture/WEBSOCKET_ARCHITECTURE.md §1.7 and docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §10.` |
| Still present | **yes** — `git diff -U0` against `HEAD` shows only those three lines (one removed, two added) in this file |
| Expression / thresholds | **unchanged**: `sum(increase(ws_fanout_parked_recipients_total[24h])) > 0`, `for: 1m`, `severity: warning` |
| Syntax | `yaml.safe_load` parses the file (28 alerts); the earlier `promtool`-style load was not available, so rule semantics were not re-validated |
| Reload status | **not reloaded — and never since 2026-09-29.** Evidence: Prometheus `lastConfigTime` 2026-09-29T09:36:29Z; `WSGatewayRecipientsParked` is **not among the loaded rules** at all |
| Scope of what a reload will activate | far more than the annotation: **40 alert rules** that exist in the repository and not in production (every rule added since 2026-09-29: the WebSocket parking/backlog/consumer-pause/dead-letter alerts, other gateway and event-pipeline rules, and — if `authorization.yml` is still present — its five alerts), plus the `sticky-relay` and `otel-collector-self` scrape jobs (Gate B) |
| Risk to weigh before reloading | newly activated alerts could fire immediately on existing conditions (for example `ConsumerDeadLettersPending` for already-parked events) and, because Alertmanager still routes to a dev sink (S12), would reach no one — so **fix S12 first or together**. `RedisRejectingWrites` would still be the defective rule (S1) |
| Required operator action | after S12 is addressed: validate (`promtool check config` / `check rules` in the Prometheus container), then reload (`kill -HUP` or `POST /-/reload` if lifecycle is enabled, otherwise recreate), then confirm `lastConfigTime`, that 72 rules are loaded and every target is up. Authorized operator only |
| **No reload, restart, recreate or any change was performed in this phase** | |

---

### 6. Documentation consistency

**Method.** Mechanical: references to nonexistent documents (all 54 files), code-path/make-target/alert-name resolution, contradiction searches (consent, token TTL, service counts, WebAuthn, retention), then evidence checks against production. Evidence labels used in the corrections: *implemented* (in the committed tree) · *deployed* (in the production image) · *runtime verified* (scraped/queried) · *planned*.

| # | Issue found | Evidence | Correction |
|---|---|---|---|
| 1 | WebSocket docs said "not deployed / staging only / unknown" | commit `99244974` (2026-11-03) contains migrations `0041`–`0043`, `outbox-redrive`, parked topic, signed push, renewal, replay; images built from it have run 2 days; six WebSocket metrics scraped; topic exists; group `ws-gateway-prod` active, lag 0 | `WEBSOCKET_ARCHITECTURE.md` (header, §1.7, §4 now has a per-condition "Today" status), `WEBSOCKET_DEPLOYMENT_RUNBOOK.md` status line, `README.md` row |
| 2 | Performance status listed Gates A–D "none granted" and Phase 5.6 "not deployed" | `dek_cache_hits_total` and `db_pool_acquire_duration_seconds_count` scraped (Gate A live); no `otel-collector-self` job, no `OTEL_*` env, cAdvisor still v0.49.1 (B, C, D not applied) | dated addendum in `PERFORMANCE_REMEDIATION_STATUS.md` (rows left as history) |
| 3 | Alert docs implied alerts fire in production | 32/72 rules loaded; Prometheus last load 2026-09-29 | activation-status paragraph in `OBSERVABILITY-ALERTS.md`; `authorization.yml`'s 5 alerts noted as undocumented (another session's) |
| 4 | Docs said production uses `alertmanager.prod.yml` / delivery "not verified" | container mounts `alertmanager.yml` (dev sink); secret absent in container; host file present | `OBSERVABILITY-ALERTS.md`, `REDIS_AND_SCALABILITY.md` §4, `DEPLOYMENT_AND_INFRASTRUCTURE.md` §5/§5.1, `SECURITY.md` incident-response row |
| 5 | `postgres-exporter` recreation "unknown" | running v0.16.0 | `DEPLOY.md` incident record |
| 6 | Redis defect only a repository finding | loaded rule has the same expression | `REDIS_AND_SCALABILITY.md` §4 |
| 7 | Retention variable had no production evidence | live env names | `TELEMETRY.md` §3 note |
| 8 | Stale code paths in normative documents | `test_active_sessions.py` does not exist; `outbox.go:25-34` is now `insertOutbox` in `outbox_write.go` (UUIDv7 confirmed) | `AUTH_AUTHZ_REMEDIATION_PLAN.md` (coverage marked unverified), `REDIS-REPLAY-RECORD-OPTIMIZATION.md` |
| 9 | Deployment map said "nothing was executed against production" and "state not asserted" | §5.1 now records read-only checks | header of `DEPLOYMENT_AND_INFRASTRUCTURE.md` reworded |
| 10 | Index said "all 67 alerts documented" and the runbook "not executed" | see 1, 3 | `README.md` rows |

**Checked and found consistent:** no contradictory statements on consent/opt-in, token TTL (300 s), service counts (8 Python, 5 Go, 1 Node), WebAuthn (removed), retention periods (raw 90, visibility 7, intervals 90), replay caps (100); all make targets, npm scripts, routes (39/39) and alert names resolve; no document describes the retired pointers as active; the only prose references to nonexistent document names are marked historical or are deliberate examples in the standards.

**Outstanding contradictions:** none known between documents. Open *factual* gaps are the S-items above; the frontend rework and cursor-primary telemetry are documented as undeployed and that is **true** (not in the deployed commit).

**Not upgraded:** nothing was promoted to "production verified" without a query; inferences are labelled (for example "migration ledger not queried").

---

### 7. Documentation inventory and dependency map

**54 Markdown files today** (55 with this report): 24 authoritative (one per subject, incl. index, standards, user manual and feature inventory) · 12 operational runbooks and procedures (`DEPLOY`, `OPERATIONS`, WebSocket runbook, `CROSS-REGION`, `RECORDING`, `PGBACKREST-SETUP`, `systemd/README`, both macOS runbooks, packaging, `SIGNING`, `STORE`) · 7 historical/normative references kept for cited sections · 3 component READMEs · 6 other-session files (+ their ARM64 runbook counted above) · 2 cleanup records (3 with this one). User-facing guides: 2. Documents with an unresolved reference: 1 (`OBSERVABILITY-ALERTS.md` mentions the missing owner-governance runbook, flagged). Documents with overlapping responsibilities: 1 pair (`TELEMETRY.md` / the cursor-primary document); `DEPLOY`, `OPERATIONS` and the deployment map overlap by design (map → runbooks).

| Subject | Authoritative document (actual path) | Supporting | Outstanding dependency |
|---|---|---|---|
| Telemetry | `docs/TELEMETRY.md` | `docs/CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md` (other session) | merge authorization; S4 consent decision |
| Governance | **missing** `docs/operations/OWNER_GOVERNANCE.md` | `docs/OWNER_GOVERNANCE_PHASE_*` (4, other session); `authorization.yml` | owner writes or repoints (§4) |
| Performance | `docs/PERFORMANCE_REMEDIATION_STATUS.md` (not under `architecture/`) | Appendix A, `SERVICE_ARCHITECTURE.md` | Gates B, C, D; S1; S8 |
| WebSocket | `docs/architecture/WEBSOCKET_ARCHITECTURE.md` | `docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md` (not under `operations/`), `KEY-ROTATION.md` §5 | Prometheus reload; S12 |
| Security / privacy / compliance | `docs/SECURITY.md`, `THREAT_MODEL.md`, `COMPLIANCE.md` | `KEY-ROTATION.md`, `TELEMETRY.md` | S4, S5, S12 (incident-response row now caveated) |
| Deployment & infrastructure | `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` (+ §5.1 observed state) | `DEPLOY.md`, `OPERATIONS.md`, `macos/MACOS_LINUX_APP_PACKAGING.md`, `DESKTOP_RELEASE.md` | S8, S9, S12, reload |
| Monitoring | `docs/OBSERVABILITY-ALERTS.md` | `infra/observability/*` | reload, S12, `authorization.yml` alerts undocumented |

`docs/README.md` already carries the by-subject table and every `docs/` file; only the row text for the runbook, the alerts runbook and the governance/history section was changed (§9).

---

### 8. Validation

| Check | Result |
|---|---|
| Markdown files | **55** (54 before this report) |
| Relative Markdown links | **348 checked, 0 broken** (final run, including this report) |
| Empty or tiny files | none |
| Every `docs/` file in `docs/README.md` | yes |
| References to the 8 retired pointers | none in any file type; replacement targets exist |
| Source/config path citations (separate from links) | 177 in 3,379 non-Markdown files covering 26 distinct documents; 1 missing (the owner-governance forward reference); 0 others |
| Unresolved nonexistent-document names in prose | 0 outside deliberate examples and historical notes |
| S1–S12 each has a disposition | yes (§2) |
| Git diff review (non-Markdown) | **no non-Markdown file was modified by this phase.** Every non-Markdown file changed since this phase began (`authorization.yml`, `infra/postgres/audit/archive-init.sql`, `auth-svc` `audit_archive.py`, `jobs/audit_reconcile.py`, `main.py` and two integration tests — audit-integrity and ownership-transfer work) was edited by another session (the last list in §9) |
| Alert expressions/thresholds | unchanged (`gateway.yml` diff is the Phase 6 annotation only) |
| Concurrent work | preserved: no reset/clean/checkout/restore/stash/commit; 8 stash entries unchanged; no untracked file of another session modified (`CURSOR_PRIMARY…`, `authorization.yml`, `OWNER_GOVERNANCE_*`, `DOCKER_CONTAINER…`, `MACOS_ARM64…`) |
| Production contact | read-only only (§ preamble); no reload, restart, recreate, write, send |

---

### 9. Changed files

**Created:** `docs/PHASE_7_DOCUMENTATION_CLOSURE_REPORT.md`. **Deleted:** none. **Non-Markdown modified:** none.
**Markdown modified (13, counting the Phase 5 pointer line):** `docs/README.md`; `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` (§5, new §5.1, header); `docs/architecture/WEBSOCKET_ARCHITECTURE.md`; `docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md`; `docs/PERFORMANCE_REMEDIATION_STATUS.md` (addendum); `docs/OBSERVABILITY-ALERTS.md`; `docs/architecture/REDIS_AND_SCALABILITY.md`; `docs/DEPLOY.md`; `docs/TELEMETRY.md`; `docs/SECURITY.md`; `docs/REDIS-REPLAY-RECORD-OPTIMIZATION.md`; `docs/AUTH_AUTHZ_REMEDIATION_PLAN.md`; plus a pointer line in `docs/PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md`.
**Edited by other sessions during this phase (not by this work):** `authorization.yml`, `packages/shared/src/types/domain.ts`, `auth-svc` (`jobs/purge_orgs.py`, migration `0031_audit_integrity.sql`, tests), `email-worker` (`templates.py`, `worker.py`, migration `0005`, tests), `notification-svc/internal/consumer/*`, `events/events.go`, and service Dockerfiles/`requirements.txt`/`go.mod` — dependency and org-delete-notice work.

---

### 10. Remaining work

| Kind | Items |
|---|---|
| **Operational actions (authorized operator)** | **S12** recreate Alertmanager with the prod config and send a test alert · then a validated **Prometheus reload** (72 rules, Gate B jobs) · S8 recreate `postgres-exporter` · Gate C/D when wanted |
| **Owner decisions** | S4 consent basis (before cursor-primary ships) · S5 image provenance · telemetry merge (and where) · the owner-governance runbook (write or repoint) |
| **Implementation dependencies** | S1 alert expression · S2 env key rename · S3 Makefile text and `demo` · S6 comment rewording (the cited lines in `loadtest/` and `ws-gateway`) · S7 dead code and tables · S9 preflight wiring · S11 graph-gw test |
| **Runtime verification** | DB migration ledger · web bundle and desktop/mobile builds in use · Windows tracking on a real machine · mobile WebSocket Origin · all macOS behaviour · staging history for the WebSocket rollout |
| **Documentation** | document `authorization.yml`'s five alerts once that session commits it; update §5.1 after any of the operational actions; the Phase 5/6/7 reports retire together |

---

### 11. Final verdict: **PARTIAL**

The audit and every safe, evidence-backed correction are complete: all twelve findings have a disposition backed by static or production evidence, the three ownership-sensitive items are handled without touching another session's files, the reload dependency is characterised, and the documentation now says what production actually runs. It is not CLEAN because owner decisions (consent, provenance, telemetry merge, governance runbook), operational actions (Alertmanager, Prometheus reload, exporter) and runtime verification remain — none of which documentation work may perform.

**Last verified:** 2026-11-05 against the working tree and read-only checks of the production host; not verified: Alertmanager receipt by a human, the migration ledger, and client builds.
