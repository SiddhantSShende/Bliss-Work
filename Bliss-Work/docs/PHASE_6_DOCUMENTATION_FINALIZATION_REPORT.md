# Documentation finalization — compatibility pointer retirement (Phase 6)

**Audience:** maintainers who want to know exactly what source text and which documents changed when the last compatibility pointers were retired.
**Purpose:** execution and validation record for the ten authorized reference edits and the deletion of eight pointer documents. The standing cleanup record, registers and open findings stay in `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md` (§10 summarises this phase).
**Owner / retirement trigger:** delete this file together with the Phase 5 report when they are folded into `README.md` (`DOCUMENTATION_STANDARDS.md` §9).
**Date:** 2026-11-05 · nothing committed. **Verdict: PARTIAL** (§11): every authorized action completed; two items remain open because of ownership, not because of failures.

---

## 1. Executive summary

All ten authorized edits were applied by matching the exact quoted text, and the eight compatibility-pointer documents were deleted. **Markdown went from 61 to 53** (54 counting this report, which the task requires). No non-Markdown file other than the ten authorized locations was changed by this work. The telemetry merge was not done (no authorization; the other session's file is untracked and was modified 26 minutes before this phase's checks). The owner-governance runbook cited by another session's alert rules still does not exist; it was not created.

One deviation from the task's reading list: several documents are not where the list puts them. The real paths, which the Phase 5 report and the edits use, are `docs/PERFORMANCE_REMEDIATION_STATUS.md` (not under `architecture/`) and `docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md` (not under `operations/`; `docs/operations/` holds only `DEPLOYMENT_AND_INFRASTRUCTURE.md`). I used the Phase 5 §2.3 targets as written.

## 2. Markdown counts

| | |
|---|---|
| Start of phase | 61 |
| Deleted | 8 |
| **After deletions** | **53** |
| With this report | 54 |
| In scope / other sessions' files | 46 / 7 (7 = `OWNER_GOVERNANCE_PHASE_2…`, `…PHASE_3_{REMEDIATION_PLAN,SECURITY_VALIDATION,IMPLEMENTATION_REPORT}`, `DOCKER_CONTAINER_OPTIMIZATION_REPORT`, `macos/MACOS_ARM64_RELEASE_RUNBOOK`, `CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION`) |
| Since the original 110 | −57 (51.8 %) |
| Size | 1,174 KB → 1,164 KB |

## 3. The ten reference edits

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

## 4. Deleted compatibility pointers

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

## 5. Live Markdown references updated

`PERFORMANCE_REMEDIATION_STATUS.md` (header note and matrix rows now carry † instead of links), `architecture/WEBSOCKET_ARCHITECTURE.md` (related-documentation list; retired-reports line), `macos/MACOS_LINUX_APP_PACKAGING.md` (four prose mentions → §9.1), `macos/MACOS_RELEASE_DECISION.md` (one table cell), `README.md` (three entries removed or rewritten; heading renamed), `PHASE_5_…REPORT.md` (completion section). The remaining Markdown mentions are intentional: "merged from / recover with `git show`" notes in the destinations and the history in the Phase 5 report.

## 6. Telemetry consolidation status — **not merged**

Authorization is not available: this task does not grant it, `CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md` is untracked and was last modified 2026-11-05 05:56, and the same session was still changing source files (including `authorization.yml`) after 06:15. Both files are untouched by this phase. `TELEMETRY.md` stays the authoritative entry point; it states that collection starts at sign-in on the Windows desktop, that the org-level interval measurement is **on by default**, and that no per-person or per-machine consent step exists — nothing here claims opt-in. The section-by-section merge proposal is in the Phase 5 report §3 and still applies (one naming slip in the other document to fix on merge: `enabled` vs the real column `interval_tracking_enabled`).

## 7. Owner-governance forward reference — **unresolved, owner's**

`docs/operations/OWNER_GOVERNANCE.md` does not exist (`docs/operations/` contains only `DEPLOYMENT_AND_INFRASTRUCTURE.md`). It is cited twice by `infra/observability/prometheus/rules/authorization.yml` (lines 3 and 60), an untracked file that another session was still editing. Related documents by that session exist (`OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT`, `…PHASE_3_*`) but none is a runbook at that path. Not created (no verified material, and it is that session's to write); `authorization.yml` not modified. **Action for the owner:** write the runbook at that path, or repoint the two comments to the document they intend.

## 8. Markdown link validation

346 relative links checked across 53 files, **0 broken**. No empty or tiny (< 200 B) files. Every file under `docs/` is listed in `docs/README.md`; a handful of entries appear twice by design (the by-subject table points to the same documents as the grouped tables). The documentation tree is the Phase 5 tree minus the eight deleted files, plus this report.

## 9. Repository-wide reference validation (source/config/tests/workflows, separate from §8)

| Check | Result |
|---|---|
| Non-Markdown files scanned | 3,373 |
| Path-form `docs/`, `apps/`, `infra/`, `services/` `.md` citations | 173, covering 25 distinct documents |
| Citations to a missing document | **1** — `docs/operations/OWNER_GOVERNANCE.md` from `authorization.yml` (§7) |
| Non-Markdown files still naming any of the 8 retired paths | **0** (searched by file name in every file type) |
| The ten original quoted strings | none remain; all ten new texts present |
| Replacement targets exist | all four documents exist; all section anchors exist |
| Unrelated historical references changed | none — only the ten locations were edited |

## 10. Exact modified and deleted files

**Non-Markdown, modified (10, all authorized):** `Bliss-Work/services/auth-svc/app/service.py`; `…/auth-svc/tests/integration/test_user_dto_batch_decrypt.py`; `…/messaging-svc/internal/crypto/metrics.go`; `Bliss-Work/docker-compose.prod.yml`; `…/infra/observability/prometheus/rules/eventpipeline.yml`; `…/messaging-svc/internal/metrics/metrics.go`; `…/ws-gateway/internal/router/async_test.go`; `…/infra/observability/prometheus/rules/gateway.yml`; `…/ws-gateway/internal/server/lifecycle_e2e_test.go`; `Bliss-Work/scripts/desktop-build-macos-linux.sh`.
**Markdown, deleted (8):** see §4. **Markdown, modified:** `docs/README.md`, `PERFORMANCE_REMEDIATION_STATUS.md`, `WEBSOCKET_DEPLOYMENT_RUNBOOK.md` (+ staging checklist), `architecture/WEBSOCKET_ARCHITECTURE.md`, `macos/MACOS_LINUX_APP_PACKAGING.md`, `macos/MACOS_RELEASE_DECISION.md`, `PHASE_5_…REPORT.md`. **Markdown, created:** this report.
**Non-Markdown files modified by other sessions during this phase (not by this work):** 14 found by modification time after the first edit — `authorization.yml`, `packages/shared/src/types/domain.ts`, `auth-svc` (`jobs/purge_orgs.py`, migration `0031_audit_integrity.sql`, integration tests), `email-worker` (`templates.py`, `worker.py`, migration `0005`, a test), and `notification-svc/internal/consumer/*` and `events/events.go`. Org-delete notice and audit-integrity work by the other session; untouched.

## 11. Working-tree preservation and safety

No `git reset`, `clean`, `checkout`, `restore`, `stash` or commit; the 8 pre-existing stash entries are unchanged; nothing staged; no deployment, publication, build or migration; no environment, schema, test, configuration or alert-expression change; no scratch directory deleted. The other sessions' uncommitted changes in `service.py` and `docker-compose.prod.yml` were preserved by single-passage replacement. The seven other-session documents were not touched. Ran only read-only searches, parse checks (`yaml`, `ast`, `gofmt`, `bash -n`) and the link and reference scripts.

## 12. Remaining manual-review items

1. **Telemetry merge** — needs the other session's or the owner's authorization (Phase 5 report §3).
2. **`docs/operations/OWNER_GOVERNANCE.md`** — owner to write or repoint (§7).
3. **Prometheus reload** — edit #8 changes alert annotation text and the rule files await the reload that F-08 already requires.
4. **S1–S11** (Phase 5 report §5) — all still open and unchanged by this phase: alert semantics, retention variable, Makefile text and `make demo`, desktop-tracking consent and the default-on org setting, image provenance, dangling `loadtest/` and `ws-gateway` references, dead leftovers, `postgres-exporter` drift, preflight wiring, production verification, graph-gw test gap.
5. **Further reduction** needs source edits for the six normative historical documents (`API-LAZY-LOADING-AUDIT`, `AUTH_AUTHZ_REMEDIATION_PLAN`, `REDIS-REPLAY-RECORD-OPTIMIZATION`, `SEARCH-DECISION`, `MACOS_RELEASE_SECURITY_HARDENING`, `INFRASTRUCTURE`) — Phase 5 §2.4.

## Final verdict: **PARTIAL**

Every authorized action was completed and verified: ten edits, eight deletions, 61 → 53, 0 broken Markdown links, 0 references to a retired path. PARTIAL (not CLEAN) because one source file still cites a document nobody has written and the telemetry merge awaits authorization — both are ownership matters, not execution failures.

**Last verified:** 2026-11-05 against the working tree; not against production.
