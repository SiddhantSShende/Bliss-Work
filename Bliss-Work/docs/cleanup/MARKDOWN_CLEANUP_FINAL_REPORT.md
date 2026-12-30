# Markdown cleanup — final report (2026-12-04)

> **Second pass 2026-12-05:** 45 Markdown files created after this cleanup were folded into their owning documents; the repository now has **54** Markdown files (82.97 % below the original 317). See §13; §§1–12 below are the unchanged first-pass record.

> **Update 2026-12-05.** BlissWork's donation feature was removed afterwards. `docs/billing/DONATIONS.md` and `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md` are now short removal notices (their former full text is archived under `BLISSWORK_REMEDIATION/DONATION/HISTORICAL_*.md`), so section anchors cited for them below no longer exist. This file is a historical record of the 2026-12-04 cleanup and is otherwise unchanged.

**Audience:** the repository owner and reviewers. **Purpose:** what was done to the repository's Markdown, the exact numbers, what was preserved, what is still wrong, and what to do next. **Retirement trigger:** delete this file and its sibling ([MARKDOWN_CLEANUP_FILE_MAPPING.md](MARKDOWN_CLEANUP_FILE_MAPPING.md)) once the dangling source citations listed in the mapping have been repointed and the change is committed.

## 1. Executive summary

| | |
|---|---|
| Markdown files in scope, before | **317** |
| Markdown files in scope, after | **53** (50 documentation files + these 3 cleanup records) |
| Reduction | **83.28 %** (target was > 80 %; 85–90 % was preferred and was **not** reached — see §12) |
| Files removed | 275 (125 tracked in git, 150 untracked) |
| Files rewritten in place / created | 29 tracked files modified; 8 new consolidation documents; 3 cleanup records |
| Text volume | 4.68 MB → 2.59 MB (−45 %). File count fell much more than volume because unique facts, numbers, commands, identifiers and open items were kept rather than cut. |
| Broken Markdown links after cleanup | 0 (625 relative links, anchors included, over 53 files; 25 were broken before) |
| Application source / config / tests / manifests changed by this cleanup | **none** (§10; three source files and some benchmark output changed during the run, made by other concurrent sessions) |
| Committed or pushed | **nothing** |

**Safety net.** Untracked files cannot be recovered from git, so before any deletion all 318 Markdown files were archived to `/home/blisswork/markdown-cleanup-backup-20261204.tar.gz` (1.7 MB, outside the repository). Tracked files are also in git history (`git show HEAD:<path>`). Do not delete that archive until the change is committed and reviewed.

## 2. Initial inventory

Scope command and exclusions are in [Appendix A.1](#a1-scope-and-counting-command-identical-for-the-initial-and-final-counts) and were applied identically before and after. Excluded up front (and untouched): dependency/build/cache directories, `.claude/worktrees/` (six agent git worktrees = 704 Markdown copies of other branches, gitignored), and one generated `.pytest_cache/README.md`.

| Metric (keyword classification; the mapping is authoritative) | Initial |
|---|---:|
| Markdown files | 317 |
| README files | 25 |
| Architecture documents | 14 |
| Implementation / development reports | 105 |
| Audit / verification reports | 57 |
| Performance reports | 36 |
| Deployment / infrastructure / operations documents | 49 |
| Testing documents | 9 |
| Other reference/guide/notice | 22 |
| Historical (dated/one-off) · temporary (phase/progress/hand-off) · superseded drafts · obsolete | 15 · 64 · 3 · 1 |
| Exact duplicates (SHA-256) | **0** — overlap was by topic, not byte-identical |
| Unique documentation retained as authoritative targets | 42 original paths kept (untouched or rewritten) |
| Untracked at the start | 152 (the 87 root `BLISSWORK_*`/`AEIV_*` reports, 61 under `BLISSWORK_REMEDIATION/`, `BLISSWORK_SEO/` and others) |

Where the files were: git root 88 (86 `BLISSWORK_*` reports + `AEIV_SUBSCRIPTION_INTEGRATION_CONTRACT_SPEC.md` + `README.md`), `Bliss-Work/docs` 122, `Bliss-Work/BLISSWORK_REMEDIATION` 61, `rust-services` 15, `BLISSWORK_TECHNICAL_AUDIT` 15, `BLISSWORK_SEO` 6, `services` 4, `apps` 2, `infra` 1, app root 3.

## 3. Final inventory and reduction

| Metric | Initial | Final | Reduction |
|---|---:|---:|---:|
| Total Markdown files | 317 | 53 | **83.3 %** |
| Root-level (git root) | 88 | 1 | 98.9 % |
| `Bliss-Work/docs` documentation files | 122 | 43 (incl. 3 cleanup records) | 64.8 % (the `docs/` content is where the consolidated documents live; 195 files outside it went to 10) |
| Reports (implementation/report + audit categories) | 162 | 12 | 92.6 % |
| Architecture documents | 14 | 9 | 35.7 % |
| Performance documents | 36 | 3 | 91.7 % |
| Historical / temporary / superseded / obsolete files | 83 | 0 as separate files (folded into dated sections of their owning documents) | 100 % |

Directory-level table and the final list with sizes: [Appendix A](#appendix-a-counting-method-directory-counts-and-final-inventories-folded-2026-12-30-from-the-former-markdown_cleanup_inventorymd).

Disposition totals: retained 42 (rewritten or touched for links) · merged-and-deleted 274 · deleted as noise 1 · superseded drafts (3) and historical/temporary (79) are inside the merged count. Moved: none (documents were consolidated, not relocated).

## 4. Methodology

1. **Inventory and reference scan.** Counted and classified every file; scanned all non-Markdown files for references. Result: no script, test, workflow or build step *reads* a Markdown file at run time, with one exception (`scripts/check-meeting-lifecycle-contract.py`, see §11). About 200 references are comments, help/error text or alert annotations that name a document **path**. Build systems (`Cargo.toml`, `pyproject`, Dockerfiles) do not depend on any Markdown (`.dockerignore` excludes `*.md`).
2. **Backup**, then **consolidation by cluster** — 20 worker agents, each owning disjoint destination files, each required to read every assigned source completely, drop narrative noise, keep facts/numbers/commands/IDs/open items, resolve contradictions against the working tree, never copy secrets, never describe anything as deployed or verified unless a source proved it, and write one mapping line per source. Wave order respected file ownership (the Rust documents were written in sequence).
3. **Lead review** (me): mapping completeness and uniqueness (317/317, no duplicates), destination existence, secret-pattern scan of all destination documents (none found), cross-checks of the claims the workers marked as second-hand (Phase 6B state in the performance document agrees with the Phase 6B completion report: "partially complete — Phase 7 blocked", 8 of 13 criteria verified), correction of one worker claim that did not reproduce (a "committed credential in `INFRASTRUCTURE.md`" — see §11), explicit-path deletion (no wildcards), link repair, and git verification.
4. **Rules honoured.** Facts first, no rewriting of accurate retained documents for style; consolidated documents use the repository's status vocabulary (Implemented/verified, Implemented/unverified, Deployed, Proposed, Rejected, Deferred, Blocked, Not implemented, Unknown).

## 5. Consolidation summary

| Destination (under `Bliss-Work/` unless noted) | Absorbed |
|---|---|
| `docs/performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md` (new) | 32 root performance / profiling / benchmark / bottleneck / resource reports |
| `docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md` (new) | 19 root outbox, Kafka-outbox, Phase 5 PostgreSQL, Phase 6 / 6B reports |
| `docs/ENGINEERING_STATUS.md` (new) | 32 root audit, remediation, verification-matrix, readiness, blocker, cleanup, autonomous-programme reports |
| `docs/TECHNICAL_AUDIT_AND_REMEDIATION.md` (new) + additions to `docs/FEATURE_INVENTORY.md` | `BLISSWORK_TECHNICAL_AUDIT/` (15), `BLISSWORK_SEO/` (6), remediation-programme files, `docs/blisswork/` (11), `REMediation_Report.md`, `SEARCH-DECISION.md` |
| `docs/billing/DONATIONS.md` (new) | 26 donation design/API/security/test/webhook documents |
| `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md` (rewritten) | 27 phase 3/4/5 dark-deploy, release-control and runbook documents |
| `docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md` (new) | AEIV contract spec + payment audit + remediation + continuation reports |
| `docs/architecture/WS_TICKET_FINAL_DESIGN.md` (rewritten) | 10 WebSocket-ticket (SEC-01) design, decision, review and implementation documents |
| `docs/migration/rust/MIGRATION_STATUS.md` (rewritten) | programme status, blockers, parity/test/security reports, final remediation report, independent audit (2026-11-24) |
| `docs/migration/rust/SERVICE_MIGRATIONS.md` (new) | 13 per-service migration documents, 2 `REQUESTS.md`, the per-service audit findings |
| `docs/architecture/rust-target/README.md` + `mixed_fleet_and_rollback_strategy.md` (rewritten) | the six rust-target design documents |
| `rust-services/README.md` (rewritten) | 10 shared-crate READMEs + doc-converter + sticky-relay READMEs |
| `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` (extended), `docs/architecture/meeting-lifecycle.md` (extended) | `docs/deployment/` (9), meeting validation/reconciliation, LiveKit fixture README |
| `docs/operations/INCIDENTS_AND_HARDENING.md` (new), `docs/operations/memory-reservations.md` (rewritten) | 2 incident records, 5 hardening/audit notes, 4 VM/memory policy documents |
| `docs/operations/OWNER_GOVERNANCE.md` (rewritten) | owner governance, owner recovery, Phase 3 report, analytics/meeting governance |
| `docs/OBSERVABILITY-ALERTS.md` (rewritten) | Phase 8 and Phase 9 alerting reports, `WORKER_METRICS.md` |
| `docs/macos/MACOS_LINUX_APP_PACKAGING.md`, `docs/external-mail/ARCHITECTURE.md`, `docs/external-mail/DEPLOYMENT.md` (rewritten) | macOS release decision (83 KB), external-mail provider requirements and testing |
| `docs/SECURITY.md`, `docs/OPERATIONS.md`, and three architecture documents (rewritten) | `THREAT_MODEL`, `COMPLIANCE`, `RECORDING`, `WEBSOCKET_DEPLOYMENT_RUNBOOK`, `API-LAZY-LOADING-AUDIT`, `REDIS-REPLAY-RECORD-OPTIMIZATION` |
| `docs/CROSS-REGION.md`, `docs/README.md`, `README.md`, `Bliss-Work/README.md` | region-bridge README; the documentation standards (condensed into the index); root and app READMEs updated |

## 6. Deleted document categories

Root `BLISSWORK_*` progress/phase/readiness/verification reports (86), repeated executive summaries and per-iteration narrative, duplicate benchmark and root-cause reports, superseded design drafts (`WS_TICKET_FINAL_DESIGN_v1/v2.0`, `WEBSOCKET_TICKET_DESIGN`), per-phase donation reports, per-service migration documents after consolidation, the earlier cleanup's dependency-retirement report (its still-useful facts are in `docs/README.md`), single-file sub-READMEs, redundant indexes, and the small product-doc stubs under `docs/blisswork/` (folded into `FEATURE_INVENTORY.md`). Not deleted: licence notice (`NOTICE.md`), user manual, runbooks, current contracts, decision register, every document cited by path from source in a way operators see. Per-file reasons: the mapping.

## 7. Preserved technical knowledge

Architecture and service responsibilities; API contracts (donations, AEIV, ws-ticket, external mail); security controls, threat model, compliance matrices; deployment, rollback and recovery procedures with `[WRITE]`/`[AUTH]` markers; the decision registers (WS ticket D-series, donation D-1…D-6, Rust owner decisions); verification evidence with counts and dates; known limitations and unresolved items; the Rust migration status per service with an evidence class; outbox lease protocol and Phase 6B findings (including which earlier metrics were invalid). Not preserved verbatim, by design: per-binary SHA tables, files-changed lists, per-pass narratives, per-test inventories, verbatim SQL fact sheets for owner decisions D-01/D-02 (recoverable from git history; the register still records the decisions), duplicated executive summaries.

Status integrity: nothing is described as deployed that the sources did not prove. Conflicting facts were resolved against the working tree and the losing claim noted. Examples recorded in the documents: Rust-by-default services are **6** (Makefile), not 10; R7 refresh-token race fix is *implemented / unverified*, not closed; `RAZORPAY_ENABLED` coupling to INR purchases; a Phase 4 "D-1 open" vs Phase 5 "keep the AEIV relay" decision; owner-and-admin equal authority (code) vs the Phase 3/4 reports' "owner-only" (superseded).

## 8. Reference repair results

| | |
|---|---|
| Markdown links broken before (in-scope files) | 25 (files already gone, such as `../../donations.md`, `VM_DOCUMENTATION_REVIEW_REQUIRED.md`) |
| Markdown links broken after | **0** (625 links, 53 files, anchors checked) |
| Links repointed in retained documents | `DEPLOY.md` (2), `TELEMETRY.md` (2), `AUTHENTICATION_AND_SESSION_MANAGEMENT.md`, `FRONTEND_LOADING_AND_NAVIGATION.md`, `DEPLOYMENT_AND_INFRASTRUCTURE.md`, `OWNER_DECISIONS_REGISTER.md` (4), `docs/README.md` |
| Prose references repointed | `infra/systemd/README.md` (2), `AUTH_AUTHZ_REMEDIATION_PLAN.md`, `OUTBOX_AND_EVENT_PUBLISHING.md`, `DEPLOYMENT_AND_INFRASTRUCTURE.md`, `OPERATIONS.md`, `MACOS_LINUX_APP_PACKAGING.md`, `TECHNICAL_AUDIT_AND_REMEDIATION.md`, `FEATURE_INVENTORY.md` (stale "manual was retired" statement corrected) |
| Entry points | one documentation index (`docs/README.md`, which now also holds the standards); `README.md` (git root) and `Bliss-Work/README.md` rewritten/updated and point to it |
| Citations the cleanup **could not** repair | 83 comment/annotation citations in non-Markdown files to 38 removed documents — listed with the new location in the mapping §1 |

## 9. What the cleanup surfaced that you may want to act on

These are findings from the workers' checks against the tree; each is recorded in the owning document.

- **Owner-decision conflict (needs the owner).** The owner decided to *keep the AEIV relay* (donation Phase 5). The uncommitted main working tree, edited by another session, **deletes** the relay files and adds a separate BlissWork donation webhook (`routes/donation_webhook.py`, migration 0014, Caddy route). Documented as open decision D-1 in `DONATIONS_AEIV_DEPLOYMENT.md` and `DONATIONS.md`; not resolved here. The auth-svc working tree was also reported un-importable (`drain_lock` from `outbox_dlq`).
- **Messaging migrations `0046` and `0047`** are modified compared with HEAD; the `0047` SHA-256 matches neither HEAD nor the Rust checksum registry — which version production applied is Unknown. Check before any messaging release.
- Rust messaging-svc outbox poller has no advisory lock / per-key live-lease skip; publish size limit 1 MiB (Python) vs 900,000 bytes (Rust); `_drain_once_legacy` still defined in four Python pollers with no caller; `services/messaging-svc/internal/extmail/syncer/worker.go.bak2` still exists.
- Stale/incorrect code comments: `docker-compose.prod.yml` cites OPERATIONS §6/§7 for Kafka/Redis TLS (they are §5/§6) and claims Kafka clients do not wire SASL/TLS; `services/messaging-svc/internal/store/hydrate.go` header says `orgId`/`clientMsgId` are "deliberately absent" (the client schema requires them).
- Likely defects found by reading, not run: `publish-macos-testing-builds.sh` expects an old zip name (stage 2 would fail); `release.yml` never exports `MAC_CSC_KEY_PASSWORD` that `notarize.cjs` requires; `infra/deploy/targets.conf` still treats `communication.rnrtechs.com` as the local gate with a `/home/ubuntu/...` path; billing-sync unit files hard-code `/home/ubuntu`; the Caddy ACME proposal procedure would drop the donation-webhook route if applied as written (the doc warns).
- Observability: 125 alert rules are tracked (129 at HEAD); 32 were observed loaded in production on 2026-11-05 and none of the 44 added since is known to be loaded. The donation alert rule files exist in two variants (relay design vs independent receiver).
- Missing files that documents cited: `infra/postgres/PGBACKREST-SETUP.md`, `scripts/edge-probe.sh` (only in the backups dir), `docker-compose.crossregion-gateway.yml`; spec contract tests `test_aeiv_*` do not exist.
- **Credential check.** A worker reported a committed credential in `INFRASTRUCTURE.md` (audit finding R7). A masked scan of the current file found no credential pattern or high-entropy token; the documentation now says "not reproduced — confirm against git history". Nothing was printed or copied.

## 10. Verification results

| Check | Result |
|---|---|
| Every initial file has exactly one disposition | 317/317, no duplicates, every destination exists |
| Link integrity (Markdown) | 0 broken of 625 |
| Secret-pattern scan of all retained/created documents (AWS/GitHub/Slack/Razorpay keys, private-key blocks, JWTs, `password|secret|token = <value>`) | no hits (only key *prefixes* and variable names appear) |
| Deletions | explicit path list from the audited mapping, no wildcards; 275 removed, 7 emptied directories removed |
| Non-Markdown git state vs the snapshot taken before work began | **Not identical** — three source files and benchmark output changed during the run, all after my backup and none written by this cleanup: `services/billing-svc/app/donation_service.py`, `services/billing-svc/tests/integration/test_donation_reconciliation.py` (modified 09:25), `rust-services/sticky-svc/tests/postgres.rs` (09:48), and `rust-services/tmp/*benchmark*.txt` (09:39). The workers were read-only for code and report no edits; the working tree is shared with other sessions that do donation and Rust work (several worker reports observed concurrent edits). Verify with `git diff` before committing. All other differences are Markdown. |
| Manifests, lockfiles, migrations, CI workflows, Dockerfiles, env files, tests | no change attributable to this cleanup |
| Commits / pushes | none |
| Run of formatting/linters | only the in-house link checker (relative links and heading anchors); no `markdownlint`/`lychee` is configured in the repository |
| Technical accuracy of consolidated content | **not independently re-verified by me**. Workers checked claims against the tree (grep/ls) and labelled the rest Unknown; I cross-checked the Phase 6B state and the credential claim only. Test counts and verification figures in the documents are the sources' figures, not re-runs (no builds, tests or production access were run). |
| Retained documents that were only link-repaired, not re-read for accuracy | `DEPLOY.md`, `BACKUPS.md`, `KEY-ROTATION.md`, `DESKTOP_RELEASE.md`, `I18N.md`, `TELEMETRY.md`, `USER_MANUAL.md`, `SERVICE_ARCHITECTURE.md`, `AUTHENTICATION_AND_SESSION_MANAGEMENT.md`, `AUTH_AUTHZ_REMEDIATION_PLAN.md`, `INFRASTRUCTURE.md`, `infra/systemd/README.md`, mobile README/`CALLING.md`, `OWNER_DECISIONS_REGISTER.md` |

## 11. Remaining issues

1. **83 dangling citations in source/config comments** (mapping §1). Highest impact: text shown to operators — alert annotations citing the WebSocket runbook §8/§10 and the memory-policy documents, `errors.go` and the LiveKit recording script citing `docs/RECORDING.md`, and Go files citing `WS_TICKET_FINAL_DESIGN.md` by **v1 section numbers** (current equivalents are mapped in that document's §23.4). `messaging-svc/src/config.rs` embeds a removed document path in an error string. Fix when those files are next edited; a pre-written replacement table is in the mapping.
2. **Three auth-svc comments** (`migrations/0026`, `0027`, `test_ownership_transfer.py`) cite removed owner-governance documents; migration comments are left alone because editing a migration changes its checksum.
3. **CSV anchors.** The three CSVs in `docs/architecture/rust-target/` contain anchors such as `README.md#merged-record-…` that no longer resolve (non-Markdown; left untouched as required).
4. **`scripts/check-meeting-lifecycle-contract.py` fails** with an `AttributeError` (its regex does not match the current `metrics.rs` formatting) and, despite its docstring, does not parse `meeting-lifecycle.md`. Pre-existing; the script was not run by CI as far as the workflow files show; not changed.
5. **Over-long documents** (size caps were exceeded to avoid dropping facts): `SERVICE_MIGRATIONS.md` 264 KB, `WS_TICKET_FINAL_DESIGN.md` 112 KB, `MIGRATION_STATUS.md` 110 KB, `TECHNICAL_AUDIT_AND_REMEDIATION.md` 106 KB, `DONATIONS_AEIV_DEPLOYMENT.md` 97 KB, `rust-target/README.md` 92 KB. Candidate cuts named by the workers: audit §3 domain tables/§4.4/§8; ws-ticket §9.3/§9.8/§12.2/§17/§23.3; deployment §13/§14.3 (duplicates of the billing documents).
6. **Unresolved items recorded in the documents** (not decided by this cleanup): D-1 above; Go `-race` matrix passed vs not re-run; Kafka broker suite 9/9 vs 8/9; contract spec domains and ref formats; AEIV `/billing/blisswork` page state; whether production runs the Rust or Python image of auth/billing; deployment state of everything since 2026-11-05 (Unknown); whether `chmod 600` on env files, `TELEMETRY_DB_PASSWORD` rotation and backup timers were done since 2026-11-26.
7. **Pushing the Markdown change** to the production branch may trigger the `deploy-prod` workflow (an earlier finding in this repository's records); check the workflow's path filters before pushing.
8. **Untracked deliverables.** The new consolidation documents and the deletion of 150 untracked files are not in git yet. Commit (or archive) them before the next cleanup; the backup tarball is the only copy of the removed untracked files.

## 12. Final assessment

The > 80 % target is met (83.3 %) with no meaningful loss of recorded technical knowledge: every removed file has an auditable disposition, and the content that mattered — contracts, decisions, procedures, evidence with dates, open items — lives in 50 authoritative documents with a single index. The preferred 85–90 % was **not** reached. What stands in the way is evidence, not effort: each of the remaining 50 documents is either cited by path from source, config, alert rules or tests (several dozen to ~50 citations each) or carries unique, current content (contracts, runbooks, decision registers); merging them further would add to the 83 dangling citations without removing real redundancy. The cheapest remaining gains are mechanical and low-risk: fold `CALLING.md` into the mobile README and `KEY-ROTATION.md`/`BACKUPS.md` into `OPERATIONS.md` after repointing their citing comments (≈ 3 files), and cut the six over-long documents (§11.5) — which would improve maintainability more than the file count.

The honest limits: figures inside the consolidated documents are the sources' own and were not re-run; concurrent sessions were editing the same tree, so the donation/relay state described is a snapshot of 2026-12-04; and the 83 code comments that cite removed documents need a follow-up code-side edit, which this documentation-only task was not allowed to make.

## 13. Second pass (2026-12-05): incremental rationalisation

**Audience:** the repository owner. **Purpose:** what changed after the first cleanup, what the second pass did, the exact numbers, and what is still open. §§1–12 are the 2026-12-04 record and were not rewritten (the tables there that say "53" were true at that time). Per-file detail: [MARKDOWN_CLEANUP_FILE_MAPPING.md](MARKDOWN_CLEANUP_FILE_MAPPING.md) §3; counts and the final list: [Appendix A.6](#a6-second-pass-2026-12-05).

### 13.1 Baseline and result

| Metric | First pass (2026-12-04) | Second pass (2026-12-05) |
|---|---:|---:|
| Markdown files in scope (same command and exclusions) | 53 | **54** |
| Documentation files | 50 | 51 |
| Cleanup records | 3 | 3 |
| Files that appeared since the first pass (all untracked) | – | 45 |
| Retained documents modified by this pass | – | 14 (list: mapping §3.1.8) |
| Merged and deleted | – | 43 new files + 1 first-pass document (`docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`) = **44** |
| New files retained | – | 2 |
| Cumulative reduction from the original 317 | 83.28 % | **82.97 %** ((317 − 54) / 317) |
| Same, excluding the 3 cleanup records | 84.23 % | 83.91 % (317 → 51) |
| Incremental change against the 53-file result | – | +1 file (−1.89 %): 53 + 45 − 44 |
| Reduction from the 98 files present when this pass began | – | 44.9 % (98 → 54) |
| Text volume of in-scope Markdown | 2.59 MB (reported) | 3.34 MB at start → 2.80 MB (−16.4 %) |

**Targets.** Mandatory (> 80 %): **met**. Primary target ("53 or fewer where safely possible"): **not met by one file**, deliberately (§13.5). Preferred 85 % (≤ 47) and stretch 90 % (≤ 31): not reached, for the same reason as in §12: the remaining documents are either cited by path from source, config, alert rules or tests, or hold unique contracts and runbooks.

### 13.2 What had accumulated

Counting methodology unchanged (§1 of the inventory). All 53 first-pass files still existed; 45 new untracked files had been added by later sessions (16 at the git root: the Phase 6B / autonomous-programme reports, the telemetry-heatmap reports and the AEIV `contract.md` / `handoff.md` / `remediation.md`; 24 in `BLISSWORK_REMEDIATION/AEIV/`: AEIV contract reconciliation, subscription lifecycle, backup/restore verification, organisation recovery and donation removal/archival reports; 3 in `BLISSWORK_REMEDIATION/DONATION/`, two of them 80–99 KB "historical" copies of the removed donation design and runbook; 1 `docs/migration/rust/RUST_AUTH_SVC_GUARD.md`; 1 `tools/donation-archive/README.md`). The same documentation-pollution pattern as before: a durable report per phase or session. No new `.mdx`/`.markdown` files. No exact duplicates among the new files, except that `contract.md` is byte-identical to the first-pass-merged AEIV contract spec (sha256 `233454d3…`).

### 13.3 Classification and work done

By the classes in the mapping (A essential-new 33, F root-level 5, E service-specific 3, D obsolete 3, B duplicate 2 over 46 rows including the one first-pass document folded):

* **Folded by subject into the existing authoritative documents** (no new document was created, no parallel hierarchy): AEIV contract, hand-off, reconciliation, lifecycle state machine, deletion safety, readiness and gap register → `docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md`; backup/restore verification, backup evidence and organisation-level recovery → `docs/BACKUPS.md`; donation removal, archival, schema removal, historical designs and the deployment notice → `docs/billing/DONATIONS.md`; Phase 6B and autonomous-programme reports → `docs/ENGINEERING_STATUS.md`, `docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md`, `docs/performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md`, `docs/OBSERVABILITY-ALERTS.md`; heatmap investigation → `docs/TELEMETRY.md` §6a.
* **Kept (not merged):** `tools/donation-archive/README.md` (the archive tool's own runbook, beside the code, cited by migrations billing 0014 / auth 0043) and `docs/migration/rust/RUST_AUTH_SVC_GUARD.md` (independent operational control, cited three times from the `Makefile` including a runtime `$(error)` message and from `scripts/ci/check-rust-first.sh`; verified against the `Makefile` on 2026-12-05).
* **Corrections made where a source and the working tree disagreed** (the tree won; each is stated in the owning document): `subscription.deleted` does not immediately end access (it only records AEIV's state); payment-reference rule `^pay_[A-Za-z0-9]{1,60}$`, BlissWork-calculated expiry with a 3-day tolerance and "a seat increase needs a new payment reference" were missing from the contract; the suspension/deletion timeline (expiry + 6 d / + 7 d); backup manifest schema 2 with 20 block reasons (the sources said 1 and 13); 11 deletion alert rules (sources said 10); auth migrations 0041–0043 exist ("no migration required" was stale); billing migration `0014` is `0014_remove_donation_schema` (the unreleased `0014_donation_webhook_events` was deleted); Go messaging and notification pollers do have a claim-only advisory lock; Phase 6B status is now "BLOCKED — criterion 10 not fully verified (12 verified / 0 partial / 1 not asserted)" instead of "partially complete, 8 of 13"; the "production host runs the nightly dump timer" statement is qualified (this VM lists only `blisswork-vm-memory.timer`); `PGBACKREST-SETUP.md` statements corrected (merged into `BACKUPS.md` on 2026-11-26).
* **Deliberately not trimmed:** nothing from the six first-pass oversized documents (§13.6).

### 13.4 Architecture guardrails

* **Subscriptions via AEIV: preserved.** The ownership table in `AEIV_SUBSCRIPTION_INTEGRATION.md` is unchanged in substance: AEIV owns checkout, pricing, Razorpay processing and the single Razorpay webhook; BlissWork receives authenticated signed notifications and owns subscription state and entitlements. The new reconciliation material records, as **unresolved**, that AEIV's own `contract.md` and `test-vectors.json` were never supplied, 0 of 11 hand-off tests have run against AEIV, and owner decisions U-1, U-3…U-7 are open; AEIV-side behaviour is AEIV-reported only.
* **Donations: DISCREPANCY, unresolved, for the owner.** The brief for this pass says donations are "independent of AEIV and handled by BlissWork". The working tree and `docs/billing/DONATIONS.md` say the donation feature was **removed on 2026-12-05** (code, routes, webhook receiver, timers, alerts; tables and migration history kept pending an archive run; production archive not made because production DB read access was denied; the reason for the removal is not recorded anywhere I could find). I did not reinstate any donation instruction and did not change application behaviour; `DONATIONS.md` carries an "UNRESOLVED for the owner" section stating the conflict.

### 13.5 Why 54 and not 53

53 + 45 new − 44 removed = 54. The two retained new files (§13.3) are each cited by path from non-Markdown files in a way the repository's own standard calls an interface (`docs/README.md`, "Documents cited from code"); folding them would trade one file of count for a dangling runtime message (the `Makefile` guard error) or for dangling migration comments. `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md` (cited by nothing outside Markdown) was folded into `DONATIONS.md`, which is why the net is +1 rather than +2. Other pairs that could still be folded (the first pass's list: `CALLING.md` into the mobile README; `KEY-ROTATION.md` into `OPERATIONS.md`/`SECURITY.md`; the two performance documents; `ENGINEERING_STATUS.md` with `TECHNICAL_AUDIT_AND_REMEDIATION.md`) each have source citations or anchors that must be repointed first; not done.

### 13.6 Oversized documents (sizes on 2026-12-05)

`SERVICE_MIGRATIONS.md` 265 KB · `AEIV_SUBSCRIPTION_INTEGRATION.md` **118 KB (was 46; now the second largest)** · `WS_TICKET_FINAL_DESIGN.md` 112 KB · `MIGRATION_STATUS.md` 110 KB · `TECHNICAL_AUDIT_AND_REMEDIATION.md` 107 KB · `TELEMETRY.md` **100 KB (was 88)** · `rust-target/README.md` 91 KB · `OWNER_DECISIONS_REGISTER.md` 87 KB · `ENGINEERING_STATUS.md` 81 KB (was 58) · `DEPLOYMENT_AND_INFRASTRUCTURE.md` 79 KB. This pass added about 204 KB across eight documents while deleting about 741 KB of reports (the 44 files; net −535 KB over all 54 documents); it cut none of the six first-pass oversized documents, because trimming them safely needs a per-section check against code citations that was out of proportion for this pass. The owners of the new growth should trim next: `DONATIONS.md` (45 KB for a removed feature: the archive procedure and decisions are worth keeping, the evidence tables are not) and the AEIV document's lifecycle test-evidence sections. Do not split them; fold the duplicated verification tables.

### 13.7 Reference integrity

| | |
|---|---|
| Markdown links, relative + heading anchors, in-house checker (saved outside the repository at `/home/blisswork/markdown-cleanup-tools-20261205/linkcheck.py`; same rules as the first pass) | **0 broken of 656 links over 54 files** (648 before the cleanup records were extended) (631 links over the 98-file start state had 22 broken, all inside the two `HISTORICAL_*` files now deleted) |
| Markdown prose references to deleted files in retained documents | none broken; mentions that remain are intentional history ("merged from …", "AEIV's own `contract.md` is absent") |
| Non-Markdown citations of removed documents | 218 lines / 94 files / 121 removed documents in total: 90 comments + 11 alert annotations + 117 inside frozen evidence. **18 of them (13 files) are new this pass**; exact list with destinations in the mapping §3.2. **None repointed** (source/config files are out of scope). |
| Duplicate indexes | none; `docs/README.md` remains the only index and was updated (second-pass note, backup archives, rows for backups, telemetry, donations, AEIV, engineering status, Rust guard, donation tool) |

### 13.8 Safety and integrity checks

| Check | Result |
|---|---|
| First-pass backup `/home/blisswork/markdown-cleanup-backup-20261204.tar.gz` | present, `gzip -t` OK, sha256 `00421a5d…e3993` identical at the start and at the end; not modified |
| Second-pass backup `/home/blisswork/markdown-cleanup-backup-20261205-pass2.tar.gz` | 98 files (all Markdown present when the pass began, including the documents later edited), 1.2 MB, sha256 `fe5a7df9…c205783`; every one of the 44 deleted files was extracted and compared byte-for-byte with the working copy immediately before deletion: 0 differences |
| Deletion method | explicit path list (no wildcards, no recursive deletion); one emptied directory (`BLISSWORK_REMEDIATION/AEIV/`) removed with `rmdir` |
| Secret-pattern scan of the 54 retained files (AWS, GitHub, Slack, Razorpay, Stripe, Google keys, private-key blocks, JWT, URL credentials, long high-entropy `password|secret|token = …`; scanner `/home/blisswork/markdown-cleanup-tools-20261205/secretscan.py`, self-tested on synthetic strings first) | 0 hits |
| Application source, tests, SQL, configs, manifests, workflows changed **by this pass** | none; agents were restricted to their destination Markdown and wrote only those |
| Non-Markdown files that changed on disk during the run | 5, **not by this pass**: `.env.prod` (06:32:51), and at 06:31:30 `.env.prod.example`, `docker-compose.prod.yml`, `scripts/check-resource-policy.py`, `services/ws-gateway/internal/config/config.go`. They changed in a batch a few minutes after my backup and before a second Claude process started (06:35); they belong to a concurrent resource-limits / config session. Not inspected, not touched. `docker-compose.prod.yml` line 846 (uncommitted) cites the backup-verification runbook by its old path — listed in mapping §3.2. |
| Commits, pushes, deployments, container operations, database or network access | none |
| Technical accuracy of the merged content | **not independently re-verified by me.** Each agent checked its claims against the tree by `grep`/`ls`/reading and labelled the rest Unknown/"documented only"; I verified the Rust auth-svc guard against `Makefile` and `scripts/ci/check-rust-first.sh`, and confirmed the donation discrepancy and the AEIV ownership table are present. All test counts and measurements in the merged sections are the sources' own, dated, and **not re-run** (no builds, tests, containers or production access were used). |

### 13.9 Remaining issues and findings surfaced

1. **Everything is untracked or uncommitted.** The 44 deleted files existed only on disk; the two backup archives are the only recovery path. Commit (or archive) the retained documents before the next cleanup. Also keep `/home/blisswork/projects/bliss-donation-removal-snapshot-20261205.tar.gz` (per `DONATIONS.md`, the only copy of the pre-removal donation-bearing source).
2. **18 new + 83 older dangling citations** in source/config/alert rules (mapping §3.2 and §1). Highest value: the 11 alert annotations and the `Makefile` / `config.rs` / `vm-memory-monitor.sh` operator-visible text.
3. **Owner decisions recorded, still open:** donation brief vs removal (above); donation archive retention, encryption/key custody, signing, location and second copy, and whether to ask AEIV to stop sending `donation.*` events; subscription contract items U-1, U-3…U-7 and the A8 proposal; ownership of backups on this VM (no backup timers are installed on this host).
4. **Unexplained test-count drops** recorded in `ENGINEERING_STATUS.md` (Rust auth-svc PG tests 146 → 126 and app total 2830 → 2755 between 2026-12-04 and 2026-12-05; billing Rust PG 14 → 9 attributed by the report to deleted donation tests). Not investigated here.
5. **Source-side discrepancies found while merging, not fixed (out of scope):** the restore-test sample is deterministic (first N organisations by id), not random as designed; with one organisation the merge rehearsal is skipped yet the organisation can still be marked recovered; a missing signing key makes `backup-db.sh` exit 3 so the off-host copy is skipped that day; `install-backup-timers.sh` checks only the encryption key; `infra/systemd/README.md` says six/seven databases where the scripts cover nine; `scripts/billing-deletion.sh` header contradicts its code; the migration-checksum fixture lacks other sessions' files (auth 0041/0042, telemetry 0015, messaging 0051); `apps/web/dist` (built 2026-11-25) still contains Donate strings, so whether the deployed bundle shows a Donate card is Unknown; Rust messaging-svc `outbox_poller.rs` still has no per-key live-lease skip.
6. **Standing rule (from `docs/README.md`), restated because it was broken again:** do not write a new Markdown report per phase or session; put findings in the owning document. Of the 45 files, 43 were such reports. The documentation standards allow a temporary report only with an owner, a retirement trigger and an index entry.
7. **Non-Markdown evidence left in place deliberately:** `docs/production-readiness-audit/BLISSWORK_AUDIT_COVERAGE.json`, `docs/telemetry/BLISSWORK_PHASE6B_TELEMETRY_PROPOSED_FIX.diff` (evaluated, not applied, superseded — owner may delete), `docs/telemetry/BLISSWORK_TELEMETRY_HEATMAP_EVIDENCE/` (its `superseded/uncommitted-before-remediation.diff` is the only copy of discarded edits), `docs/billing/DONATION/{phase3,phase4,phase5,tools}` (never to be applied; label now lives in `DONATIONS.md`), `docs/.worktree-snapshot-2026-12-04.txt`.
8. **Retirement of these records:** unchanged from §1 — delete the three cleanup records once the dangling citations are repointed and the change is committed.

## 14. Third pass (2026-12-09)

**Scope (owner choice: whole repository).** 53 reports written by sessions since the second pass were consolidated into five documents and deleted: 4 AEIV root reports → `billing/AEIV_SUBSCRIPTION_INTEGRATION.md` (new section); 12 task/auth root reports (5 tracked, 7 untracked) → `performance/TASK_AUTH_CAPACITY.md`; 17 bug-audit files → `BUG_AUDIT_2026-12.md` + `BUG_AUDIT_2026-12_REGISTER.md`; 20 optimisation reports → `performance/OPTIMISATION_2026-12.md` + `OPTIMISATION_2026-12_FINDINGS.md`. Per-file mapping: `FILE_MAPPING §4`.

**Result.** Markdown files in the repository (tracked + untracked, excluding `node_modules`, `.claude`, build output): **117**. Deleted 53, created 6 (net −47). The consolidated documents are not much smaller than their sources (≈ 0.7×: findings, numbers, commands and IDs were kept deliberately).

**Checks.** Backup `…pass3.tar.gz` (55 files) made first; each deleted file was byte-identical to its backup copy; all 137 optimisation finding IDs present in the register (cross-checked against `bench/findings-index.json`); every source file appears in its mapping table; secret-pattern scan of the new/edited documents found nothing; source citations of the removed files: one (a comment in `.env.example`, repointed). Technical accuracy of the merged text was **not independently re-verified** beyond the agents' own checks.

**Not done, on purpose.** The committed doc sets `production-readiness-audit/` (14), `mobile-ota/` (10), `desktop-ota/` (8), `performance-remediation/` (7) and `AUTH_REMEDIATION/` (5) were left alone: they are tracked (recoverable from git), listed in the index, and **cited by path from source comments** (e.g. `auth-svc/app/routes/auth.py`, `packages/app/src/lib/refresh.ts`, `apps/mobile/.../gates.tsx`), several in other sessions' uncommitted files. Consolidating them needs a source-side citation task first.

**Recovery.** `/home/blisswork/markdown-cleanup-backup-20261209-pass3.tar.gz` is the **only** copy of the 48 deleted files that were never committed (the 5 tracked root `TASK_AUTH_*` files are also in git history). Commit or archive the retained documents.

## 15. Fourth pass (2026-12-30): consolidation, accuracy validation and governance

**Audience:** engineers, auditors and the owner. **Purpose:** the before/after record of the 2026-12-30 documentation consolidation. Scope: every documentation file in the repository outside dependency/build/cache directories and the git-ignored `.claude/worktrees/` scratch copies (710 files, not documentation of this repository). No application source, migration, schema, environment, Docker/compose, workflow or production configuration was modified; nothing was deployed or restarted.

### 15.1 Executive summary

| Measure | Before | After |
|---|---:|---:|
| Documentation files (`.md` + the 3 `.docx` test fixtures; no `.rst/.mdx/.adoc/.pdf` exist) | 189 | **130** (−59, −31%) |
| Markdown files | 186 | **127** |
| Documentation bytes | 6,113,312 | 5,901,531 including this §15 and the index additions (−3.5%) |
| Documents deleted (content merged) | | 63 |
| Documents created | | 4 (`security/AXEBOM_SCAN_REMEDIATION.md`, `security/CADDY_MIGRATION_PACKAGE.md`, `security/SECURITY_REMEDIATION_PROGRAMME.md`, `security/SECURITY_RISK_REGISTER.md`) |
| Exact-duplicate files (SHA-256) | 0 | 0 |
| Broken relative Markdown links / anchors | 1 / 0 | **0 / 0** (1,009 links checked) |
| Documents missing from `docs/README.md` | ~50 | 0 |
| Retired-domain guard (`check-retired-domains.py --strict-allowlist`) | failing (2 security docs) | clean (15 allowlisted historical files) |

The reduction is in **file count**, not bytes, by design: the clusters were dominated by dated per-phase reports whose findings, IDs, measurements, rollback steps and "not verified" statements were all retained; only repeated summaries, duplicate ledgers and per-session narrative were dropped. Several destinations are larger than any single source (they now hold what 3–18 files held). Cluster results: security 46 → 20 Markdown files in `docs/security/` (the 16 AxeBOM reports plus 18 `SECURITY_*` reports became 4 documents; 15 `SECURITY_*` records kept because ledger data, compose files, Dockerfiles or CI cite them); AEIV seat 8 → 5; billing 6 → 3 documents (AEIV integration gained two dated production-state sections); performance-remediation 7 → 2; desktop-ota 8 → 5; mobile-ota 10 → 5; auth remediation 6 → 2 (the incident and navigation analysis went into the authentication and frontend architecture documents); production-readiness 14 → 12; operations/misc and Store/legal 2 further merges.

### 15.2 Method and safety

1. Inventory of 189 files with size, last git commit date, citing files and overlap; classification by subject. Prior governance (`docs/README.md`, "Documentation standards") applied unchanged.
2. Backup before any change: `~/markdown-cleanup-backup-20261230-pass4.tar.gz` (189 files). **It is the only recovery path for the 16 AxeBOM reports** (they were staged-but-never-committed and were removed with `git rm -f`, which also removed their index entries). Everything else deleted was tracked and is recoverable with `git show 275ae9a5:<path>` (outer-repo-relative path).
3. Eleven workers each owned one disjoint cluster, read every file they merged completely, carried unique facts forward, grep-verified concrete references against the tree, and wrote a per-file report (kept outside the repository). The coordinator then repaired inbound links, rebuilt the index and ran the repository-wide checks.
4. **Path is an interface.** Any document cited by a non-Markdown file (code comment, compose file, Dockerfile, workflow, test, systemd unit, alert rule, `retired-domains.allow`, or the security ledger CSV/JSONL data) kept its path even where it was a consolidation source. 61 documents are cited that way; none of the 63 deleted documents is cited by any non-Markdown file (re-verified by grep over every tracked and untracked non-Markdown file).
5. CI runs the retired-domain guard with `--strict-allowlist`: allowlisted files were neither deleted nor stripped of the retired names (e.g. `desktop-ota/DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md` was kept for that reason), and consolidated documents outside the allowlist reword the retired hostnames.
6. The only git index state touched: removal of the 16 staged AxeBOM files. The pre-existing staged change to `.github/workflows/codeql.yml` was not touched. No commit, stash, reset, clean or checkout was run.

### 15.3 Files removed and where their content went (old path → new location; recovery as in §15.2)

| Removed | Merged into |
|---|---|
| 16 × `docs/security/AXEBOM_PHASE_{5B,6,7,7B,7C,9,10}_*_2026-12-28.md`, `AXEBOM_READINESS_ASSESSMENT_2026-12-28.md` (git-root `docs/security/`, now removed) | `Bliss-Work/docs/security/AXEBOM_SCAN_REMEDIATION.md`; `AXEBOM_PHASE_10_CADDY_MIGRATION_PACKAGE_2026-12-28.md` → `security/CADDY_MIGRATION_PACKAGE.md` |
| 18 × `security/SECURITY_{FALSE_POSITIVE_AND_RISK_REGISTER, FINAL_COVERAGE_REPORT-r2, FINAL_DEPENDENCY_STATUS-r2, FINAL_INDEPENDENT_SIGNOFF (+r2), FINAL_INFRASTRUCTURE_STATUS-r2, FINAL_REASSESSMENT_REPORT, FINAL_REMEDIATION_REPORT-r2, FINAL_REVIEW_B-r2, FINAL_RISK_REGISTER-r2, FINAL_TEST_RESULTS-r2, MASTER_REMEDIATION_LEDGER, PHASE_EXECUTION_REPORT, PHASE_E_{INDEPENDENT_AUDIT,PROD_TRIAGE,SECRETS_TRIAGE}, RESIDUAL_BLOCKERS (+r2)}_2026-12-29.md` | `security/SECURITY_REMEDIATION_PROGRAMME.md` and `security/SECURITY_RISK_REGISTER.md` (section-level map in each document's *Former documents*) |
| `aeiv-seat-contract-reconciliation.md` | `aeiv-seat-contract-reconciliation-final.md` |
| `aeiv-seat-final-verification.md`, `aeiv-seat-remediation-baseline.md` | `aeiv-seat-final-remediation.md` |
| `billing/BILLING_SVC_DEPLOYMENT_ISOLATION_PLAN.md`, `billing/BILLING_SVC_FINAL_RELEASE_READINESS.md` | `billing/BILLING_SVC_DECOMMISSIONING_REPORT.md` §15–§17 |
| `billing/SUBSCRIPTION_OPERATIONAL_AUDIT_2026-12-07.md`, `billing/AEIV_FRIDAY_CONFIGURATION_RECONCILIATION_2026-12-07.md` | `billing/AEIV_SUBSCRIPTION_INTEGRATION.md` (two dated "Production-state record, 2026-12-07" sections) |
| `performance-remediation/BLISSWORK_{API_OPTIMIZATION,KAFKA_OPTIMIZATION,MICROSERVICE_EFFICIENCY,PRODUCTION_READINESS_ASSESSMENT,REGRESSION_TEST}_REPORT.md` | `…/BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md` (§4–§10); Kafka measurement tables in `…/BLISSWORK_BEFORE_AFTER_BENCHMARK.md` §4 |
| `desktop-ota/DESKTOP_OTA_{ARCHITECTURE_INVENTORY,TEST_REPORT,RELEASE_CHECKLIST}.md` | `DESKTOP_OTA_IMPLEMENTATION.md` §7–§8 · `…_COMPLETION_REPORT.md` §6 · `…_OPERATIONS_RUNBOOK.md` §8 |
| `mobile-ota/MOBILE_OTA_{ARCHITECTURE_INVENTORY,COMPLETION_REPORT,TEST_REPORT,RUNTIME_COMPATIBILITY,RELEASE_CHECKLIST}.md` | `MOBILE_OTA_IMPLEMENTATION.md` §5–§8 · `MOBILE_OTA_EAS_CONFIGURATION.md` §4–§7 · `MOBILE_OTA_OPERATIONS_RUNBOOK.md` §9 |
| `AUTH_REMEDIATION/{STAGING_BROWSER_TEST_PLAN,REGRESSION_TEST_REPORT}.md` | `AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md` §8–§9 |
| `AUTH_REMEDIATION/SETTINGS_NAVIGATION_PERFORMANCE_REPORT.md` | `architecture/FRONTEND_LOADING_AND_NAVIGATION.md` §8 |
| `AUTH_REMEDIATION/INVITE_MFA_ORG_SWITCH_INCIDENT_2026-12-23.md` | `architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md` §1.7, §5 |
| `production-readiness-audit/10_PRODUCTION_RELEASE_CHECKLIST.md`, `11_REMEDIATION_ROADMAP.md` | `01_MASTER_PRODUCTION_READINESS_REPORT.md` (verbatim; script-checked line by line) |
| `operations/COMPOSE_CONSOLIDATION_REPORT.md` | `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §11 |
| `UI_GEOMETRY_REFINEMENT.md` | `ACCESSIBILITY_REMEDIATION.md` (UI geometry section) |
| `cleanup/MARKDOWN_CLEANUP_INVENTORY.md` | Appendix A of this report |

### 15.4 Files retained although they were consolidation candidates, and why

- **Cited by non-Markdown files (path interface):** all other documents listed in the code-cited table of `docs/README.md`, plus the 15 `SECURITY_*` phase records, `AXEBOM_PHASE_11_APPS_WEB_DOCKERFILE_VERIFICATION_2026-12-29.md`, the three AEIV seat documents, `BILLING_SVC_DECOMMISSIONING_REPORT.md`, both performance-remediation reports, `COOKIE_AND_SESSION_AUDIT.md`, `REFRESH_TRANSACTION_SAFETY.md`, `RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md`, `ACCOUNT_DELETION_BEHAVIOUR.md`, `LEGAL_IDENTITY_AND_STORE_BLOCKERS.md`, `ACCESSIBILITY_REMEDIATION.md`.
- **Cited by the security ledger data (CSV/JSONL with `path:line`):** `aeiv-seat-upgrade-audit.md` (unchanged; its unique content is also carried elsewhere, so it can be deleted once the ledger is repointed) and `billing/BILLING_SVC_ARCHITECTURE_REVIEW.md` (superseded note appended). Production-readiness reports 02, 06 and 08 keep their line counts for the same reason.
- **Different subject, not duplicates:** `external-mail/ARCHITECTURE.md` vs `DEPLOYMENT.md` vs `DEFERRED_EXTERNAL_MAIL_V2.md`; `BUG_AUDIT_2026-12.md` (narrative) vs `BUG_AUDIT_2026-12_REGISTER.md` (per-finding status); production-readiness 13 (per-finding status) vs 14 (validation) vs `ENGINEERING_STATUS.md`; 12 (Kafka topic map, Redis key map, failure matrix absent elsewhere); `ORGANISATION_DELETION_COVERAGE.md` vs `ACCOUNT_DELETION_BEHAVIOUR.md`; `aeiv-seat-aeiv-handoff.md` (a specification for another repository).
- **Large registers and measurement sets** (`production-readiness-audit/02`, `performance/OPTIMISATION_2026-12*.md`, `migration/rust/*`, `TELEMETRY.md`, `WS_TICKET_FINAL_DESIGN.md`): summarising them would lose finding IDs and evidence; not touched beyond banners and corrections.

### 15.5 Accuracy validation

Workers grep/ls-verified every carried-forward path, Makefile target, script, env-var name, migration number, service/port and workflow name; the 12 core documents (outer and inner `README.md`, `SERVICE_ARCHITECTURE.md`, `INFRASTRUCTURE.md`, `rust-services/README.md`, `infra/systemd/README.md`, `doc-converter/README.md`, `apps/mobile/README.md`, `DEPLOY.md`, `OPERATIONS.md` header, `I18N.md`, `KEY-ROTATION.md`) were checked claim by claim (several dozen corrections, each in the document with a dated note). Highlights of discrepancies between documents and the tree, corrected in place:

- Stale "uncommitted / not deployed" statements: the AEIV seat work is in `d8386099`; the performance remediation and billing-svc decommission in `b99459f9`; the security fixes in `275ae9a5`. **Deployment state of each is marked Unknown** — no Docker/production query was made.
- `SERVICE_ARCHITECTURE.md`: region-bridge *is* in `docker-compose.prod.yml` (opt-in `crossregion` profile); prod mounts `Caddyfile.internal`, not `Caddyfile.waf`; resource caps were removed 2026-11-26; no Helm chart exists in the tree; billing-svc is decommissioned.
- `systemd/README.md`: backups cover nine databases (not six); five undocumented units added; billing reconciliation unit is history only and must not be enabled.
- `apps/mobile/README.md`: iOS server push is **Not implemented** (notification-svc sends only to `platform='android'` FCM tokens); device endpoint is `POST /api/v1/devices`.
- `DEPLOY.md`: image retention keeps 2 tags (1 current + 1 previous), ten workflows (not four), five patches, the `routed` profile, `TB_GOOGLE_API_KEY`; the "Windows build VM at 192.168.30.200" address is this production VM's own private address (`docker-compose.prod.yml:371`) and was withdrawn — the real build-host address is **Unverified**.
- Node requirement is `>=22.13.0` (not 20+); Rust toolchain 1.100.0, Go 1.26.0 verified.
- `DESKTOP_OTA_IMPLEMENTATION.md §6` was cited by `controller.ts` but did not exist; added as the fallback-policy table. Migration `0043` is now `remove_donation_schema`, so the old "0043 blocker" is marked re-assess/Unverified.
- Public legal pages: now served from `apps/web/public`; live state Unverified. Retirement record: `ca59f85c` is in the `origin/Prod-Sid` tracking ref.

### 15.6 Link and reference validation

Relative Markdown links and anchors checked repository-wide with a script that follows GitHub slug rules (kept in the session scratch area, not committed): 785 links before (1 broken: `FEATURE_INVENTORY.md` → `../BILLING_SVC_DECOMMISSIONING_REPORT.md`), 1,009 after, **0 broken, 0 bad anchors**. Repaired: `FEATURE_INVENTORY.md`, `docs/README.md` (2 rows plus 50 newly indexed documents), `DEPLOY.md`, `performance/OPTIMISATION_2026-12_FINDINGS.md`, `performance-remediation/BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md`, `services/billing-svc/DECOMMISSIONED.md`, `rust-services/billing-svc/DECOMMISSIONED.md`, three notes in `security/SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md` / `SECURITY_POST_REVIEW_CORRECTION_REVIEW_2026-12-29.md`. Remaining plain-text mentions of deleted file names are deliberate *Former documents* provenance entries (with recovery commands), the historical rows of this report and `MARKDOWN_CLEANUP_FILE_MAPPING.md`, and dated records that describe the old state.

### 15.7 Remaining work and open items

1. **Dangling citations from source that cannot be fixed by a documentation change** (path never existed or unrecoverable): `EmojiPickerImpl.tsx` cites `docs/BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md` (the file is under `performance-remediation/`); two mobile comments cite `docs/mobile-ota/SECURITY.md` and `RELEASE_CHECKLIST.md` (never existed; the content is in `MOBILE_OTA_SECURITY.md` and `MOBILE_OTA_OPERATIONS_RUNBOOK.md` §9); two auth-svc test comments and the merged auth documents cite `FINAL_RELEASE_READINESS.md` and `API_503_ROOT_CAUSE_REPORT.md`, which are in no commit and no backup (**unrecoverable**). Repoint when that code is next edited.
2. **Decisions needing the owner:** deleting `aeiv-seat-upgrade-audit.md` and `BILLING_SVC_ARCHITECTURE_REVIEW.md` requires repointing the security ledger data first; removing the `DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md` retired-domain allowlist entry would allow that report to be reworded and folded.
3. **Source/config comments that are now stale** (not edited by design): the header of `infra/policy/retired-domains.allow` names a workflow file that does not exist (the guard job is in `ci.yml`); `docker-compose.prod.yml` comments cite "Helm securityContext" though no chart exists; the outer `ci.yml` still lists billing-svc in four matrices.
4. **Technical verification still required:** the body of `docs/OPERATIONS.md` §2 and §5 (`max_connections=200`, Helm mentions, `Caddyfile.waf` default, `BILLING_INTERNAL_TOKEN` row) is stale and is flagged in its header; production state of every item marked "Deployment: Unknown"; the host-level facts (installed timers, observability stack, runner address); historical performance/capacity figures and test counts were not re-run; whether the Settings `DeleteAccountSection` preflight runs on mount; `OTEL_EXPORTER_OTLP_ENDPOINT` in production.
5. The large point-in-time sets above remain by design; a further 100 KB of the security ledger evidence could be merged if the ledger is regenerated.

**Recovery summary.** Tracked deletions: `git show 275ae9a5:<outer-repo-relative path>`. The 16 AxeBOM reports: `~/markdown-cleanup-backup-20261230-pass4.tar.gz` only (verify with `tar tzf`; extract into an empty directory).

## Appendix A. Counting method, directory counts and final inventories (folded 2026-12-30 from the former `MARKDOWN_CLEANUP_INVENTORY.md`)

**Audience:** reviewers re-checking the counts. **Purpose:** the machine-verifiable counting record for the first two passes (2026-12-04 and 2026-12-05). It is the 2026-12-04 / 2026-12-05 inventory text unchanged except that headings are renumbered under this appendix, the first-pass final file list (former §5, 53 files, sizes of 2026-12-04) is dropped because the second-pass list in A.6.4 is the same set plus three paths (see the note there), and links to the removed sibling are removed. Third-pass counts are in §14. Counts are historical: the repository has changed since.

### A.1 Scope and counting command (identical for the initial and final counts)

From the git root `/home/blisswork/projects/Bliss-Work`:
```bash
find . \( -name node_modules -o -name .git -o -name target -o -name dist -o -name build -o -name .venv -o -name venv \
   -o -name __pycache__ -o -name .next -o -name coverage -o -name vendor -o -name site-packages \
   -o -name worktrees -o -name .pytest_cache \) -prune -o -type f \( -name '*.md' -o -name '*.mdx' \) -print | wc -l
```
Excluded by design, **before** counting and applied identically to both counts: dependency/build/cache directories; `.claude/worktrees/` (six agent git worktrees and their copies of the repository — 704 Markdown files that are checkouts of other branches, gitignored, not part of this working tree; not touched); `services/task-svc/.pytest_cache/README.md` (a generated pytest cache file, 1 file, not touched). `.mdx` / `.markdown` files: none exist in scope.

| | Count |
|---|---:|
| Initial Markdown files in scope | **317** |
| Final Markdown files in scope | **53** (50 documentation files + the 3 cleanup deliverables) |
| Reduction | **83.28 %** ((317 − 53) / 317 × 100) |
| Same, if the generated pytest-cache README is counted on both sides (it is left in place) | 83.02 % (318 → 54) |
| Reduction excluding the 3 cleanup deliverables | 84.23 % (317 → 50) |

Of the 53 final files, 8 are consolidation documents that did not exist before (outbox, performance profiling, engineering status, technical audit, two billing documents, incidents, service migrations) and 3 are these cleanup records; 42 are the original paths (rewritten or untouched). Initial listing: `tar tzf /home/blisswork/markdown-cleanup-backup-20261204.tar.gz` (318 entries, which includes the excluded pytest-cache file).

### A.2 Directory-level statistics

| Directory | Initial | Final | Reduction |
|---|---:|---:|---:|
| `(git root)` | 88 | 1 | 99 % |
| `Bliss-Work/ (app root)` | 3 | 2 | 33 % |
| `Bliss-Work/BLISSWORK_REMEDIATION` | 61 | 1 | 98 % |
| `Bliss-Work/BLISSWORK_SEO` | 6 | 0 | 100 % |
| `Bliss-Work/BLISSWORK_TECHNICAL_AUDIT` | 15 | 0 | 100 % |
| `Bliss-Work/apps` | 2 | 2 | 0 % |
| `Bliss-Work/docs/(top level)` | 29 | 17 | 41 % |
| `Bliss-Work/docs/architecture` | 12 | 9 | 25 % |
| `Bliss-Work/docs/billing` | 0 | 2 | n/a (new) |
| `Bliss-Work/docs/blisswork` | 11 | 0 | 100 % |
| `Bliss-Work/docs/cleanup` | 0 | 3 | n/a (new) |
| `Bliss-Work/docs/deployment` | 9 | 0 | 100 % |
| `Bliss-Work/docs/external-mail` | 4 | 2 | 50 % |
| `Bliss-Work/docs/incidents` | 2 | 0 | 100 % |
| `Bliss-Work/docs/macos` | 2 | 1 | 50 % |
| `Bliss-Work/docs/migration` | 29 | 3 | 90 % |
| `Bliss-Work/docs/operations` | 24 | 5 | 79 % |
| `Bliss-Work/docs/performance` | 0 | 1 | n/a (new) |
| `Bliss-Work/infra` | 1 | 1 | 0 % |
| `Bliss-Work/rust-services` | 15 | 1 | 93 % |
| `Bliss-Work/services` | 4 | 2 | 50 % |
| **Total** | **317** | **53** | **83.3 %** |

### A.3 Classification

Phase 2 class of each initial file (see the mapping for the per-file value). A file counts once.

| Class | Files | Meaning |
|---|---:|---|
| KEEP | 42 | retained at its path (untouched, link-repaired, or rewritten as the authoritative consolidation target) |
| MERGE | 192 | unique content merged into a destination, file removed |
| TEMPORARY | 64 | phase/progress/readiness/blocker/hand-off/working papers; still-open facts merged, file removed |
| HISTORICAL | 15 | dated or one-off records; operationally relevant history merged, file removed |
| SUPERSEDED | 3 | earlier drafts replaced by a later design; unique content merged |
| OBSOLETE | 1 | removed with no unique content to preserve |

Class was assigned by reading (workers) and by filename rules for the TEMPORARY / HISTORICAL / SUPERSEDED labels. **Duplicates:** no two files were byte-identical (SHA-256 over all 318 files); overlap was by topic — e.g. three `PERFORMANCE_ROOT_CAUSE*`/`PERFORMANCE_OPTIMIZATION*` reports, eight `OUTBOX_*` reports, three `CODE_CLEANUP_*` reports, two `WS_TICKET_FINAL_DESIGN_v*` drafts, five `dual-domain-*` documents — and was resolved by merging, not by deleting.

### A.4 Phase 1 metrics (keyword classification of the initial set)

Heuristic, by path/name keywords (a file belongs to the first matching category). Counts are indicative; the mapping is authoritative.

| Category | Initial | Final |
|---|---:|---:|
| README | 25 | 8 |
| Architecture | 14 | 9 |
| Implementation/report | 105 | 9 |
| Audit | 57 | 3 |
| Performance | 36 | 3 |
| Deployment/ops | 49 | 14 |
| Testing | 9 | 0 |
| Other (reference/guide/notice) | 22 | 7 |
| **Total** | **317** | **53** |

README files (`README.md`): 25 initially → 8 final (git root, app root, docs index, mobile, systemd, doc-converter, rust-services, rust-target).

### A.5 First-pass final inventory (2026-12-04)

Not reproduced. The 53 files of the first pass are the 54 files in A.6.4 minus `Bliss-Work/docs/migration/rust/RUST_AUTH_SVC_GUARD.md` and `Bliss-Work/tools/donation-archive/README.md` (new in pass 2), plus `Bliss-Work/docs/operations/DONATIONS_AEIV_DEPLOYMENT.md` (folded in pass 2). First-pass sizes differ from the pass-2 sizes below; the 2026-12-04 archive listing (`tar tzf markdown-cleanup-backup-20261204.tar.gz`, 318 entries) is the original record.

### A.6 Second pass (2026-12-05)

Sections A.1–A.5 are the 2026-12-04 record and are unchanged (the "53" there was correct then). Narrative: §13 of this report; per-file dispositions: [MARKDOWN_CLEANUP_FILE_MAPPING.md](MARKDOWN_CLEANUP_FILE_MAPPING.md) §3.

#### A.6.1 Scope and counting

Same command, same exclusions, run from the git root `/home/blisswork/projects/Bliss-Work`; only difference in practice is that `.markdown` was also searched (none exist). Exclusions unchanged: `.git`, `node_modules`, `target`, `dist`, `build`, `.venv`, `venv`, `__pycache__`, `.next`, `coverage`, `vendor`, `site-packages`, `worktrees` (`.claude/worktrees/`), `.pytest_cache`. No new exclusion was needed and none was added to improve the figure.

| | Count |
|---|---:|
| Markdown files after the first pass | 53 (50 documentation + 3 cleanup records) |
| Files present when the second pass began | 98 |
| Newly introduced (all untracked; no `.mdx`) | 45 |
| First-pass files still present | 53 of 53 |
| Retained first-pass files modified by this pass | 14 (mapping §3.1.8) |
| Merged and deleted | 44 (43 new + `docs/operations/DONATIONS_AEIV_DEPLOYMENT.md`) |
| **Final Markdown files** | **54** (51 documentation + 3 cleanup records) |
| Cumulative reduction ((317 − 54) / 317) | **82.97 %** (83.91 % excluding the 3 records) |
| Incremental reduction ((53 − 54) / 53) | −1.89 % (one file more than after the first pass) |
| Reduction from the 98 files at the start of the pass | 44.9 % |
| Same, if the generated pytest-cache README is counted on both sides | 82.70 % (318 → 55) |

#### A.6.2 Newly introduced files (45) and their fate

| Location | New | Deleted (merged) | Retained |
|---|---:|---:|---:|
| git root (`BLISSWORK_AUTONOMOUS_*` 5, `BLISSWORK_PHASE6B_*` 6, `BLISSWORK_TELEMETRY_HEATMAP_*` 2, `contract.md`, `handoff.md`, `remediation.md`) | 16 | 16 | 0 |
| `Bliss-Work/BLISSWORK_REMEDIATION/AEIV/` (subscription/AEIV 17, backup and recovery 3, donation removal/archival 7) | 24 | 24 | 0 |
| `Bliss-Work/BLISSWORK_REMEDIATION/DONATION/` (`README.md`, two `HISTORICAL_*`) | 3 | 3 | 0 |
| `Bliss-Work/docs/migration/rust/RUST_AUTH_SVC_GUARD.md` | 1 | 0 | 1 |
| `Bliss-Work/tools/donation-archive/README.md` | 1 | 0 | 1 |
| **Total** | **45** | **43** | **2** |

Plus one first-pass document deleted by folding: `Bliss-Work/docs/operations/DONATIONS_AEIV_DEPLOYMENT.md` (a removal notice). Full paths and reasons: mapping §3.1. Non-Markdown files in the same directories were not touched.

Retained new files: `Bliss-Work/docs/migration/rust/RUST_AUTH_SVC_GUARD.md`, `Bliss-Work/tools/donation-archive/README.md`.

#### A.6.3 Directory-level counts

| Directory | Pass-1 final | Pass-2 start | Pass-2 final |
|---|---:|---:|---:|
| `(git root)` | 1 | 17 | 1 |
| `Bliss-Work/ (app root)` | 2 | 2 | 2 |
| `Bliss-Work/BLISSWORK_REMEDIATION` | 1 | 1 | 1 |
| `Bliss-Work/BLISSWORK_REMEDIATION/AEIV` | 0 | 24 | 0 |
| `Bliss-Work/BLISSWORK_REMEDIATION/DONATION` | 0 | 3 | 0 |
| `Bliss-Work/apps` | 2 | 2 | 2 |
| `Bliss-Work/docs/(top level)` | 17 | 17 | 17 |
| `Bliss-Work/docs/architecture` | 9 | 9 | 9 |
| `Bliss-Work/docs/billing` | 2 | 2 | 2 |
| `Bliss-Work/docs/cleanup` | 3 | 3 | 3 |
| `Bliss-Work/docs/external-mail` | 2 | 2 | 2 |
| `Bliss-Work/docs/macos` | 1 | 1 | 1 |
| `Bliss-Work/docs/migration` | 3 | 4 | 4 |
| `Bliss-Work/docs/operations` | 5 | 5 | 4 |
| `Bliss-Work/docs/performance` | 1 | 1 | 1 |
| `Bliss-Work/infra` | 1 | 1 | 1 |
| `Bliss-Work/rust-services` | 1 | 1 | 1 |
| `Bliss-Work/services` | 2 | 2 | 2 |
| `Bliss-Work/tools` | 0 | 1 | 1 |
| **Total** | **53** | **98** | **54** |

`Bliss-Work/docs/operations` fell from 5 to 4 (the donation deployment notice was folded into `docs/billing/DONATIONS.md`); `Bliss-Work/docs/migration` is now 4 (+ the guard); the git root is back to 1 (`README.md`); `BLISSWORK_REMEDIATION/` keeps only `WS_TICKET_FINAL_DESIGN.md` as Markdown (the `AEIV/` directory was emptied and removed; `DONATION/` keeps only non-Markdown patch/tool history).

#### A.6.4 Final inventory (54 files, sizes on 2026-12-05)

| File | Size (KB) |
|---|---:|
| `Bliss-Work/BLISSWORK_REMEDIATION/WS_TICKET_FINAL_DESIGN.md` | 112.4 |
| `Bliss-Work/INFRASTRUCTURE.md` | 48.6 |
| `Bliss-Work/README.md` | 10.1 |
| `Bliss-Work/apps/mobile/README.md` | 13.5 |
| `Bliss-Work/apps/mobile/src/calls/CALLING.md` | 15.7 |
| `Bliss-Work/docs/AUTH_AUTHZ_REMEDIATION_PLAN.md` | 63.3 |
| `Bliss-Work/docs/BACKUPS.md` | 42.3 |
| `Bliss-Work/docs/CROSS-REGION.md` | 31.3 |
| `Bliss-Work/docs/DEPLOY.md` | 39.1 |
| `Bliss-Work/docs/DESKTOP_RELEASE.md` | 58.0 |
| `Bliss-Work/docs/ENGINEERING_STATUS.md` | 81.3 |
| `Bliss-Work/docs/FEATURE_INVENTORY.md` | 50.0 |
| `Bliss-Work/docs/I18N.md` | 28.4 |
| `Bliss-Work/docs/KEY-ROTATION.md` | 8.1 |
| `Bliss-Work/docs/OBSERVABILITY-ALERTS.md` | 65.3 |
| `Bliss-Work/docs/OPERATIONS.md` | 49.5 |
| `Bliss-Work/docs/PERFORMANCE_REMEDIATION_STATUS.md` | 59.1 |
| `Bliss-Work/docs/README.md` | 17.7 |
| `Bliss-Work/docs/SECURITY.md` | 53.0 |
| `Bliss-Work/docs/TECHNICAL_AUDIT_AND_REMEDIATION.md` | 106.6 |
| `Bliss-Work/docs/TELEMETRY.md` | 99.6 |
| `Bliss-Work/docs/USER_MANUAL.md` | 56.5 |
| `Bliss-Work/docs/architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md` | 13.0 |
| `Bliss-Work/docs/architecture/FRONTEND_LOADING_AND_NAVIGATION.md` | 49.7 |
| `Bliss-Work/docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md` | 66.9 |
| `Bliss-Work/docs/architecture/REDIS_AND_SCALABILITY.md` | 39.5 |
| `Bliss-Work/docs/architecture/SERVICE_ARCHITECTURE.md` | 22.2 |
| `Bliss-Work/docs/architecture/WEBSOCKET_ARCHITECTURE.md` | 54.8 |
| `Bliss-Work/docs/architecture/meeting-lifecycle.md` | 36.6 |
| `Bliss-Work/docs/architecture/rust-target/README.md` | 91.5 |
| `Bliss-Work/docs/architecture/rust-target/mixed_fleet_and_rollback_strategy.md` | 37.9 |
| `Bliss-Work/docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md` | 117.7 |
| `Bliss-Work/docs/billing/DONATIONS.md` | 43.9 |
| `Bliss-Work/docs/cleanup/MARKDOWN_CLEANUP_FILE_MAPPING.md` | 96.2 |
| `Bliss-Work/docs/cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md` | 22.1 |
| `Bliss-Work/docs/cleanup/MARKDOWN_CLEANUP_INVENTORY.md` | 8.1 (removed 2026-12-30; folded into this appendix) |
| `Bliss-Work/docs/external-mail/ARCHITECTURE.md` | 34.7 |
| `Bliss-Work/docs/external-mail/DEPLOYMENT.md` | 28.1 |
| `Bliss-Work/docs/macos/MACOS_LINUX_APP_PACKAGING.md` | 51.7 |
| `Bliss-Work/docs/migration/rust/MIGRATION_STATUS.md` | 110.4 |
| `Bliss-Work/docs/migration/rust/OWNER_DECISIONS_REGISTER.md` | 87.2 |
| `Bliss-Work/docs/migration/rust/RUST_AUTH_SVC_GUARD.md` | 3.1 |
| `Bliss-Work/docs/migration/rust/SERVICE_MIGRATIONS.md` | 265.2 |
| `Bliss-Work/docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` | 79.0 |
| `Bliss-Work/docs/operations/INCIDENTS_AND_HARDENING.md` | 44.1 |
| `Bliss-Work/docs/operations/OWNER_GOVERNANCE.md` | 62.2 |
| `Bliss-Work/docs/operations/memory-reservations.md` | 24.8 |
| `Bliss-Work/docs/performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md` | 57.2 |
| `Bliss-Work/infra/systemd/README.md` | 27.6 |
| `Bliss-Work/rust-services/README.md` | 27.1 |
| `Bliss-Work/services/doc-converter/README.md` | 7.2 |
| `Bliss-Work/services/messaging-svc/internal/extmail/NOTICE.md` | 1.5 |
| `Bliss-Work/tools/donation-archive/README.md` | 9.0 |
| `README.md` | 1.2 |


Total size of the 54 files: 2.80 MB (2,796,466 bytes); at the start of the pass the 98 files were 3.34 MB.

#### A.6.5 Verification commands

```bash
# count (run from the git root)
find . \( -name node_modules -o -name .git -o -name target -o -name dist -o -name build -o -name .venv -o -name venv \
   -o -name __pycache__ -o -name .next -o -name coverage -o -name vendor -o -name site-packages \
   -o -name worktrees -o -name .pytest_cache \) -prune -o -type f \( -name '*.md' -o -name '*.mdx' -o -name '*.markdown' \) -print | wc -l   # 54
# recover a deleted untracked file (do not extract into the repository root without checking)
mkdir /tmp/restore && tar -xzf /home/blisswork/markdown-cleanup-backup-20261205-pass2.tar.gz -C /tmp/restore '<path as listed in mapping §3.1>'
```

The first-pass archive (`markdown-cleanup-backup-20261204.tar.gz`, 318 entries) is the recovery source for the 150 untracked files removed on 2026-12-04; neither archive is inside the repository.
