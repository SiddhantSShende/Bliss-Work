# BlissWork documentation index

**Audience:** engineers and operators. Start with [`../README.md`](../README.md) (what BlissWork is, repository layout, local development), then use this index. Documents are **point-in-time** unless stated: before acting on a "not deployed" / "not applied" statement, check the real state (`docker ps`, `git log`, the live `.env.prod`). Every deployment statement in these documents carries a date and says what it was checked against; where nothing says so, treat it as **Unknown**.

Documentation was consolidated on 2026-12-04 (317 Markdown files → 53) and again on 2026-12-05 (45 reports written by later sessions folded into their owning documents → 54 files in total; see [cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md](cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md), §13 for the second pass). Documents that no longer exist, and where their content went, are listed in [cleanup/MARKDOWN_CLEANUP_FILE_MAPPING.md](cleanup/MARKDOWN_CLEANUP_FILE_MAPPING.md) (including a table of former paths that source code and config still cite in comments). Tracked files are recoverable with `git show <commit>:<path>`; untracked files from the cleanups are in the two backup archives named in the final report (`~/markdown-cleanup-backup-20261204.tar.gz`, `~/markdown-cleanup-backup-20261205-pass2.tar.gz`). A third pass on 2026-12-09 folded 53 further session reports (AEIV, task/auth capacity, bug audit, optimisation programme) into five documents (see [cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md](cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md) §14); the standing rule stands: do not add a new report file per phase.

## By subject — the authoritative document

| Subject | Document |
|---|---|
| Project overview, local development | [`../README.md`](../README.md) |
| System and service architecture | [architecture/SERVICE_ARCHITECTURE.md](architecture/SERVICE_ARCHITECTURE.md) (+ [`../INFRASTRUCTURE.md`](../INFRASTRUCTURE.md) scaling roadmap) |
| Authentication, authorization, sessions | [architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md](architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md) · remediation plan cited from code: [AUTH_AUTHZ_REMEDIATION_PLAN.md](AUTH_AUTHZ_REMEDIATION_PLAN.md) |
| WebSocket / real-time (incl. rollout runbook §6) | [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md) · ticket-auth design (SEC-01): [`architecture/WS_TICKET_FINAL_DESIGN.md`](architecture/WS_TICKET_FINAL_DESIGN.md) |
| Redis, scalability, replay record (§6) | [architecture/REDIS_AND_SCALABILITY.md](architecture/REDIS_AND_SCALABILITY.md) |
| Transactional outbox, Kafka publishing, Phase 6/6B verification | [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](architecture/OUTBOX_AND_EVENT_PUBLISHING.md) |
| Frontend loading, navigation, API lazy-loading audit (§7) | [architecture/FRONTEND_LOADING_AND_NAVIGATION.md](architecture/FRONTEND_LOADING_AND_NAVIGATION.md) |
| Meeting lifecycle (incl. migration 0049 rollout, validation) | [architecture/meeting-lifecycle.md](architecture/meeting-lifecycle.md) |
| Security, threat model (§10), compliance (§11) | [SECURITY.md](SECURITY.md) |
| Privacy / member-activity telemetry (incl. §6a heatmap time zones and half-hour slots, with its evidence artefacts) | [TELEMETRY.md](TELEMETRY.md) |
| Telemetry heatmap investigation evidence (read-only analysis scripts and SQL, superseded diffs; history, not a runbook) | [telemetry/BLISSWORK_TELEMETRY_HEATMAP_EVIDENCE/](telemetry/BLISSWORK_TELEMETRY_HEATMAP_EVIDENCE/recon.py) · superseded proposal, not applied: [telemetry/BLISSWORK_PHASE6B_TELEMETRY_PROPOSED_FIX.diff](telemetry/BLISSWORK_PHASE6B_TELEMETRY_PROPOSED_FIX.diff) |
| Cryptographic keys and secrets | [KEY-ROTATION.md](KEY-ROTATION.md) |
| Deployment and infrastructure map (dual-domain, Jenkins, Rust-first) | [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) → [DEPLOY.md](DEPLOY.md), [OPERATIONS.md](OPERATIONS.md) |
| Backup and recovery (incl. the subscription-deletion backup-verification runbook and organisation-level recovery) | [BACKUPS.md](BACKUPS.md) |
| Monitoring, alert rules, worker metrics | [OBSERVABILITY-ALERTS.md](OBSERVABILITY-ALERTS.md) |
| Incidents, hardening, credential/backup audits | [operations/INCIDENTS_AND_HARDENING.md](operations/INCIDENTS_AND_HARDENING.md) |
| VM / container memory policy | [operations/memory-reservations.md](operations/memory-reservations.md) |
| Owner governance, recovery, analytics/meeting visibility governance | [operations/OWNER_GOVERNANCE.md](operations/OWNER_GOVERNANCE.md) |
| Donations (**removed 2026-12-05; not supported**): removal record, retained data, archive and schema-removal procedure, owner decisions | [billing/DONATIONS.md](billing/DONATIONS.md) · tool: [`../tools/donation-archive/README.md`](../tools/donation-archive/README.md) (history only, never to be applied: [billing/DONATION/](billing/DONATION/README.md)) |
| AEIV subscription/payment integration: contract, AEIV-side reconciliation, subscription lifecycle state machine, deletion safety, readiness and gap register | [billing/AEIV_SUBSCRIPTION_INTEGRATION.md](billing/AEIV_SUBSCRIPTION_INTEGRATION.md) |
| External mail (**deferred to V2, disabled**) | [architecture/DEFERRED_EXTERNAL_MAIL_V2.md](architecture/DEFERRED_EXTERNAL_MAIL_V2.md) · [external-mail/ARCHITECTURE.md](external-mail/ARCHITECTURE.md) · [external-mail/DEPLOYMENT.md](external-mail/DEPLOYMENT.md) |
| Cross-region replication (incl. region-bridge code layout §12) | [CROSS-REGION.md](CROSS-REGION.md) |
| Desktop release (Windows/Linux, signing, Store) | [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md) |
| macOS packaging and release decision | [macos/MACOS_LINUX_APP_PACKAGING.md](macos/MACOS_LINUX_APP_PACKAGING.md) |
| Mobile build and run; in-app calling | [`../apps/mobile/README.md`](../apps/mobile/README.md) · [`../apps/mobile/src/calls/CALLING.md`](../apps/mobile/src/calls/CALLING.md) |
| Internationalization | [I18N.md](I18N.md) |
| Performance: status, profiling, benchmarks, remaining bottlenecks | [PERFORMANCE_REMEDIATION_STATUS.md](PERFORMANCE_REMEDIATION_STATUS.md) · [performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md) |
| Task-svc / auth-svc capacity, overload protection and the `/detail` hotfix (consolidated from 12 root reports, 2026-12-08/09) | [performance/TASK_AUTH_CAPACITY.md](performance/TASK_AUTH_CAPACITY.md) |
| Platform optimisation programme 2026-12 (Phase 1 audit + Phase 2 verification: status, measurements, blockers, host findings on backups, Postgres exposure and permissions, load-test plan) · full 137-finding register and patch reconciliation | [performance/OPTIMISATION_2026-12.md](performance/OPTIMISATION_2026-12.md) · [performance/OPTIMISATION_2026-12_FINDINGS.md](performance/OPTIMISATION_2026-12_FINDINGS.md) (harnesses and raw outputs: [`optimisation-2026-12/bench/`](optimisation-2026-12/bench/)) |
| Bug audit 2026-12 (rounds 1–4: verdict, registers, root causes, plans, SI-01 / DA-02 / GO-01 / RL-01 decisions; backup deployment readiness stays at [`bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md`](bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md) because a systemd unit cites it) | [BUG_AUDIT_2026-12.md](BUG_AUDIT_2026-12.md) · [BUG_AUDIT_2026-12_REGISTER.md](BUG_AUDIT_2026-12_REGISTER.md) |
| Engineering status: blockers, verification state, Phase 6B programme state and decision log, technical debt, significant changes | [ENGINEERING_STATUS.md](ENGINEERING_STATUS.md) |
| Technical audit findings, remediation programme, CSP, IPC inventory, SEO, search decision | [TECHNICAL_AUDIT_AND_REMEDIATION.md](TECHNICAL_AUDIT_AND_REMEDIATION.md) |
| Production-readiness audit (audit 2026-12-05, remediation 2026-12-07; verdict at that date: not ready for production; 14 numbered reports plus the 2026-11-30 audit coverage record; point-in-time, remediation patch not applied) | [production-readiness-audit/01_MASTER_PRODUCTION_READINESS_REPORT.md](production-readiness-audit/01_MASTER_PRODUCTION_READINESS_REPORT.md) · [02 findings register](production-readiness-audit/02_COMPLETE_FINDINGS_REGISTER.md) · [10 release checklist](production-readiness-audit/10_PRODUCTION_RELEASE_CHECKLIST.md) · [13 remediation status](production-readiness-audit/13_REMEDIATION_STATUS.md) · [14 isolated validation](production-readiness-audit/14_ISOLATED_REMEDIATION_VALIDATION.md) · [`BLISSWORK_AUDIT_COVERAGE.json`](production-readiness-audit/BLISSWORK_AUDIT_COVERAGE.json) |
| Product: user manual · feature inventory (product overview, FAQ, glossary, screenshot checklist) | [USER_MANUAL.md](USER_MANUAL.md) · [FEATURE_INVENTORY.md](FEATURE_INVENTORY.md) |
| Rust migration: status, per-service details, owner decisions | [migration/rust/MIGRATION_STATUS.md](migration/rust/MIGRATION_STATUS.md) · [migration/rust/SERVICE_MIGRATIONS.md](migration/rust/SERVICE_MIGRATIONS.md) · [migration/rust/OWNER_DECISIONS_REGISTER.md](migration/rust/OWNER_DECISIONS_REGISTER.md) · deployment guard (Rust auth-svc may not be deployed): [migration/rust/RUST_AUTH_SVC_GUARD.md](migration/rust/RUST_AUTH_SVC_GUARD.md) |
| Rust target architecture, mixed-fleet and rollback | [architecture/rust-target/README.md](architecture/rust-target/README.md) · [architecture/rust-target/mixed_fleet_and_rollback_strategy.md](architecture/rust-target/mixed_fleet_and_rollback_strategy.md) |
| Rust workspace: build, test, shared crates | [`../rust-services/README.md`](../rust-services/README.md) |
| systemd units on the production host | [`../infra/systemd/README.md`](../infra/systemd/README.md) |
| Documentation standards, link maintenance, retiring documents | [Documentation standards](#documentation-standards) (below) |
| Markdown cleanup records (historical): final report, per-file mapping of removed documents and where their content went, counting inventory | [cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md](cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md) · [cleanup/MARKDOWN_CLEANUP_FILE_MAPPING.md](cleanup/MARKDOWN_CLEANUP_FILE_MAPPING.md) · [cleanup/MARKDOWN_CLEANUP_INVENTORY.md](cleanup/MARKDOWN_CLEANUP_INVENTORY.md) |

Per-component documents beside the code: [`../tools/donation-archive/README.md`](../tools/donation-archive/README.md) (donation data archive tool), [`../services/doc-converter/README.md`](../services/doc-converter/README.md) (Office-document sandbox), `../services/messaging-svc/internal/extmail/NOTICE.md` (third-party licence notice — legal, do not remove), [`../rust-services/README.md`](../rust-services/README.md) (shared crates). The marketing website (`Bliss-Website/`) is not part of this checkout.

*No document exists, deliberately, for database architecture, cryptography design or desktop-application architecture: there is no verified material to consolidate; the relevant facts are in the authentication, security, key-rotation, Rust-target and desktop-release documents.*

## Reading order by task

- **Deploying or releasing:** [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) → [DEPLOY.md](DEPLOY.md) → [OPERATIONS.md](OPERATIONS.md).
- **Responding to an incident:** [operations/INCIDENTS_AND_HARDENING.md](operations/INCIDENTS_AND_HARDENING.md), [BACKUPS.md](BACKUPS.md), [OBSERVABILITY-ALERTS.md](OBSERVABILITY-ALERTS.md), owner recovery in [operations/OWNER_GOVERNANCE.md](operations/OWNER_GOVERNANCE.md).
- **Understanding what is true right now:** [ENGINEERING_STATUS.md](ENGINEERING_STATUS.md) (blockers, verification matrix), then the subject document. Tree facts (source in the working tree) and deployed facts (what runs in production) are kept apart in every document.

## Documentation standards

*(Condensed from the former `DOCUMENTATION_STANDARDS.md`; authoritative for this repository.)*

> **Do not create a new Markdown report for every completed task or investigation. Update the existing authoritative document whenever practical.**

1. **One authoritative document per technical subject.** If two documents answer the same question, one is wrong or redundant: merge them.
2. **Findings go into the owning document, not into a report.** When an audit, investigation or remediation finishes, put its conclusions, decisions, measurements (with method) and *unresolved* findings into the document that owns the subject.
3. **Every document states its audience and purpose** in the first lines.
4. **History is kept only for continuing value** (technical, operational, legal, compliance). Git is the archive; there is no `docs/archive/`.
5. **Do not move documents to look smaller.** A cleanup is measured by documents merged or removed.
6. **No duplicate documents on one subject.** A second document on an existing subject is merged into the first or not created.
7. **A new document needs a written justification** in the change that adds it: the subject, why no existing document can own it, the audience, and the retirement trigger if it is temporary.
8. **Changing an authoritative document keeps its neighbours true:** update this index, inbound links, *Last verified*.

**Where things belong.** How a subsystem works now → `docs/architecture/<TOPIC>.md`. How to deploy, release, back up, rotate or recover → `docs/operations/<TOPIC>.md` (focused runbooks stay at `docs/` when code, config or workflows cite their path). Security/compliance → `SECURITY.md`. A platform with its own release chain → `docs/<platform>/`. One package/app/service → beside the code. Decisions that explain *why* → a section of the architecture document the decision shapes. Naming: `UPPER_SNAKE_CASE.md` by **subject**, never by event/phase/date (`REDIS_AND_SCALABILITY.md`, not `REDIS_PHASE_3_REPORT.md`); older hyphenated runbooks are not renamed because code cites them.

**Standard structure** for architecture and operations documents, in this order, omitting a heading only when it truly does not apply: Purpose · Scope · Current implementation (mark each claim's evidence: *measured* with how/when, *verified in code* with file, *documented only*, or *unverified*) · Technical details · Operational instructions (mark state-changing commands **[WRITE]**; owner-authorization steps **[AUTH]**) · Known limitations (including what has not been tested or deployed) · Related documentation · Last verified (absolute date and what it was verified against).

**Status vocabulary** — use these words only for what they mean:

| Word | Meaning |
|---|---|
| **Implemented / verified** | in the tree, and a test or measurement the document cites exercised it |
| **Implemented / unverified** | in the tree, no test or measurement cited |
| **Deployed** | running in production — state how and when this was checked; otherwise "deployment unknown" |
| **Proposed** | a design nobody has built |
| **Rejected** | considered and decided against; keep the reason |
| **Deferred** | wanted, not scheduled; keep the trigger that would revive it |
| **Blocked / Not implemented / Unknown** | as stated; never upgrade silently |

Never present a modelled capacity as measured, and never write "fixed" for something that is only in the working tree without saying so. Date every statement about what is deployed, undeployed or open.

**Retiring a document.** (1) Search the whole repository (source, config, workflows, alert rules, compose, scripts, every Markdown file) for the file name and path — source and config comments cite many documents by path and may not be edited by a documentation change. (2) Move anything unique into the owning document first (decisions, measurements with method, runbook steps, evidence of fixes); do not carry over executive summaries, change lists, per-run logs or finished "next steps". (3) Repoint every inbound Markdown link and verify none remain. (4) Delete the file and record the old path and recovery command (`git show <commit>:<path>`) in the owning document's *Related documentation*; untracked files have no recovery path — commit or copy them first. (5) Never delete a file another contributor or session created and has not committed — flag it for its owner. When the citing code is next edited for another reason, repoint its comment.

**Documents cited from code.** Some documents are cited from source, alert rules, workflows or tests (comments such as "see docs/…§H"). Their **path and section numbers are an interface**: grep for the file name before renaming, and keep cited sections stable (WebSocket runbook §0–§11 inside `WEBSOCKET_ARCHITECTURE.md` §6, `OPERATIONS.md` §1–§10, `macos/MACOS_LINUX_APP_PACKAGING.md` §9.1, `AUTH_AUTHZ_REMEDIATION_PLAN.md` phases).

**Link maintenance.** Use relative links. A link to a file that is renamed or removed is a defect of the change that renamed it. Verify with a Markdown link check **and** a repository-wide search; the two answer different questions (broken links vs. references from non-Markdown files).

**Time-sensitive statements and secrets.** Prefer a pointer to the check (`docker inspect …`, `git log -1 <path>`) over a recorded answer. Do not state numbers from another document without checking code, config or a live source; if you cannot check, say so in the sentence. Never put secrets, tokens, credentials or customer data in documentation: show variable **names**, never values.

**Proposals vs implemented.** A design that is not built lives in the architecture document under a heading that says **Proposed**, with its evidence and the pending decision; when built, the section is rewritten as implementation and the *Proposed* text deleted. A separate plan document is acceptable only while the work is in flight.

**Temporary agent and analysis reports** are working papers: write them to a scratch location outside the repository or into the owning document as a section. If one must be committed it needs an owner, a retirement trigger at the top and an entry in this index. After consolidation it is removed: unresolved findings move into the owning document first. Cleanup records follow the same rule — one record, updated in place ([cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md](cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md); retire it when the dangling code citations it lists have been repointed).

**Before merging a documentation change:** the owning document was updated rather than a new file added · *Last verified* is today's date and states what was checked · every command exists (Makefile target, script, workflow) · inbound links and this index updated · source-cited sections not renumbered · status words follow the vocabulary.

## Facts carried over from the retired Phase 5 cleanup record (2026-11-05; still useful, dated)

- No script, test, workflow or build step **reads** any Markdown (verified again on 2026-12-04: the single exception is `scripts/check-meeting-lifecycle-contract.py`, whose docstring says it reads `architecture/meeting-lifecycle.md` but which currently fails earlier on a Rust-source regex — see [architecture/meeting-lifecycle.md](architecture/meeting-lifecycle.md)). The path-form `docs/…md` citations in non-Markdown files are comments, echo/help text, error/log text or alert annotations: the path matters operationally only for text shown to operators (alert annotations, error messages).
- Open-finding IDs **S1–S12** from that record (S1 `RedisRejectingWrites` cannot fire on `noeviction` OOM; S2 `.env.prod.example` `TELEMETRY_RAW_RETENTION_DAYS` ignored by the service; S3 stale Makefile "no native workspace" text and a `make demo` target running a removed script; S4 desktop-activity consent / org interval measurement default true (owner decision); S5 no image provenance/signing (owner decision); S6 dangling loadtest/ws-gateway comments; S7 dead leftovers; S8 postgres-exporter pin vs running version; S9 `scripts/preflight-db-roles.sh` not wired into `make prod-deploy`; S10 production verification gaps; S11 graph-gw no end-to-end N+1 test; S12 alerts not reaching a human, since addressed by the Phase 8/9 work recorded in [OBSERVABILITY-ALERTS.md](OBSERVABILITY-ALERTS.md)) were **not re-verified** on 2026-12-04; check each against the tree before restating it as current.
- Section anchors that code or alert text cites and that must survive: `PERFORMANCE_REMEDIATION_STATUS.md` Appendix A ("/auth/me batching experiment", "Gate D (cAdvisor)"); `architecture/WEBSOCKET_ARCHITECTURE.md` §1.7, §1.9 and the runbook (§6 there; alert `WSGatewayRecipientsParked` cites "ARCH 1.7 + RUNBOOK 10"); `macos/MACOS_LINUX_APP_PACKAGING.md` §9.1.
- Stale references to documents that never existed in this form (comment-only): `BRANDING.md` (`apps/desktop/src/main/assets.ts`), `security-review.md` / `batch-2-push-auth-fix.md` (`services/ws-gateway/internal/push/`), `loadtest/README.md` (deleted on purpose 2026-09-10; `loadtest/ci-gate.sh` prints it), `QUICK_START_OPTIMIZATION.md` (`loadtest/k6/blisswork.js`).
- The deployment state recorded in that cleanup (build `99244974` live; owner-governance migrations 0026–0031 not in that build) is a 2026-11-05 snapshot: **current state Unknown**.
