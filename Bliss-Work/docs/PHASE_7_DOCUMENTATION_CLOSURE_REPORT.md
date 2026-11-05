# Documentation closure — dependencies, findings and final consistency audit (Phase 7)

**Audience:** maintainers and operators who need to know what is true of production today, what the documentation now says about it, and who must act on what.
**Purpose:** disposition of every open finding (S1–S12), the state of the three ownership-sensitive dependencies, the evidence-backed corrections made in this phase, and the final inventory. Standing registers stay in `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md`; the execution record of the previous step is `PHASE_6_DOCUMENTATION_FINALIZATION_REPORT.md`.
**Owner / retirement trigger:** retire this file with the Phase 5 and Phase 6 reports once §2 and §10 are actioned (`DOCUMENTATION_STANDARDS.md` §9).
**Date:** 2026-11-05 ~06:25–06:55 UTC · nothing committed. **Verdict: PARTIAL** (§11).

**How production was examined.** This host *is* the production host (containers `task-board-prod-*`). Everything below marked "production" is a **read-only** check: `docker ps`/`inspect` (only the named variables were read; no secret printed), `GET` requests to Prometheus on `127.0.0.1:9091`, Kafka list/describe, and existence/size tests on files. Nothing was changed, reloaded, restarted, recreated or sent. The observations are recorded once, with method, in `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1 and are dated; they will drift.

---

## 1. Executive summary

- **The documentation understated production in two directions, and both are corrected.** (a) The WebSocket remediation (Phases 1–4) and the Phase 5.6 metrics were documented as "not deployed / staging only"; they have been **running in production since 2026-11-03** (commit `99244974`; metrics scraped, parked topic and consumer group present). (b) Operations documents implied alerts reach people; in fact production Prometheus last loaded its config on **2026-09-29** (32 of the 72 alert rules in the repository are loaded; the 40 added since, including all the WebSocket parking/dead-letter alerts, do not exist in production) and the **running Alertmanager still routes every alert to a dev log sink** (new finding **S12**), so **no alert reaches a human today**.
- **S1–S11 each have an evidence-backed disposition (§2)**; one new finding (S12) was added. None can be closed by documentation; ten are implementation or operational actions, two need an owner decision, one is partly resolved and partly unverifiable from the repository.
- **Telemetry:** the concurrent session's document is unchanged (untracked, last modified 05:56) and was not touched; `TELEMETRY.md` remains authoritative; merge outline in §3. **Owner governance:** `docs/operations/OWNER_GOVERNANCE.md` still does not exist; pending on its owner (§4). **Prometheus reload:** pending, and now larger than assumed (§5).
- **Files:** 13 existing Markdown files corrected, this report created; **no file deleted, no non-Markdown file touched** (§9). Markdown inventory: **54 → 55** (the 53-file baseline plus the Phase 6 and Phase 7 reports).

---

## 2. S1–S12 disposition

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

## 3. Telemetry ownership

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

## 4. Owner governance — **pending on its owner**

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

## 5. Prometheus reload dependency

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

## 6. Documentation consistency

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

## 7. Documentation inventory and dependency map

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

## 8. Validation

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

## 9. Changed files

**Created:** `docs/PHASE_7_DOCUMENTATION_CLOSURE_REPORT.md`. **Deleted:** none. **Non-Markdown modified:** none.
**Markdown modified (13, counting the Phase 5 pointer line):** `docs/README.md`; `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` (§5, new §5.1, header); `docs/architecture/WEBSOCKET_ARCHITECTURE.md`; `docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md`; `docs/PERFORMANCE_REMEDIATION_STATUS.md` (addendum); `docs/OBSERVABILITY-ALERTS.md`; `docs/architecture/REDIS_AND_SCALABILITY.md`; `docs/DEPLOY.md`; `docs/TELEMETRY.md`; `docs/SECURITY.md`; `docs/REDIS-REPLAY-RECORD-OPTIMIZATION.md`; `docs/AUTH_AUTHZ_REMEDIATION_PLAN.md`; plus a pointer line in `docs/PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md`.
**Edited by other sessions during this phase (not by this work):** `authorization.yml`, `packages/shared/src/types/domain.ts`, `auth-svc` (`jobs/purge_orgs.py`, migration `0031_audit_integrity.sql`, tests), `email-worker` (`templates.py`, `worker.py`, migration `0005`, tests), `notification-svc/internal/consumer/*`, `events/events.go`, and service Dockerfiles/`requirements.txt`/`go.mod` — dependency and org-delete-notice work.

---

## 10. Remaining work

| Kind | Items |
|---|---|
| **Operational actions (authorized operator)** | **S12** recreate Alertmanager with the prod config and send a test alert · then a validated **Prometheus reload** (72 rules, Gate B jobs) · S8 recreate `postgres-exporter` · Gate C/D when wanted |
| **Owner decisions** | S4 consent basis (before cursor-primary ships) · S5 image provenance · telemetry merge (and where) · the owner-governance runbook (write or repoint) |
| **Implementation dependencies** | S1 alert expression · S2 env key rename · S3 Makefile text and `demo` · S6 comment rewording (the cited lines in `loadtest/` and `ws-gateway`) · S7 dead code and tables · S9 preflight wiring · S11 graph-gw test |
| **Runtime verification** | DB migration ledger · web bundle and desktop/mobile builds in use · Windows tracking on a real machine · mobile WebSocket Origin · all macOS behaviour · staging history for the WebSocket rollout |
| **Documentation** | document `authorization.yml`'s five alerts once that session commits it; update §5.1 after any of the operational actions; the Phase 5/6/7 reports retire together |

---

## 11. Final verdict: **PARTIAL**

The audit and every safe, evidence-backed correction are complete: all twelve findings have a disposition backed by static or production evidence, the three ownership-sensitive items are handled without touching another session's files, the reload dependency is characterised, and the documentation now says what production actually runs. It is not CLEAN because owner decisions (consent, provenance, telemetry merge, governance runbook), operational actions (Alertmanager, Prometheus reload, exporter) and runtime verification remain — none of which documentation work may perform.

**Last verified:** 2026-11-05 against the working tree and read-only checks of the production host; not verified: Alertmanager receipt by a human, the migration ledger, and client builds.
