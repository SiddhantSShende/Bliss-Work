# Markdown cleanup — inventory (2026-12-04)

**Purpose:** machine-verifiable counts for the Markdown cleanup. **Audience:** reviewers re-checking the result. Narrative and decisions: [MARKDOWN_CLEANUP_FINAL_REPORT.md](MARKDOWN_CLEANUP_FINAL_REPORT.md). Per-file dispositions: [MARKDOWN_CLEANUP_FILE_MAPPING.md](MARKDOWN_CLEANUP_FILE_MAPPING.md).

## 1. Scope and counting command (identical for the initial and final counts)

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

## 2. Directory-level statistics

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

## 3. Classification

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

## 4. Phase 1 metrics (keyword classification of the initial set)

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

## 5. Final inventory (53 files)

| File | Size (KB) |
|---|---:|
| `Bliss-Work/BLISSWORK_REMEDIATION/WS_TICKET_FINAL_DESIGN.md` | 112.4 |
| `Bliss-Work/INFRASTRUCTURE.md` | 48.6 |
| `Bliss-Work/README.md` | 10.1 |
| `Bliss-Work/apps/mobile/README.md` | 13.5 |
| `Bliss-Work/apps/mobile/src/calls/CALLING.md` | 15.7 |
| `Bliss-Work/docs/AUTH_AUTHZ_REMEDIATION_PLAN.md` | 63.3 |
| `Bliss-Work/docs/BACKUPS.md` | 9.4 |
| `Bliss-Work/docs/CROSS-REGION.md` | 31.3 |
| `Bliss-Work/docs/DEPLOY.md` | 39.1 |
| `Bliss-Work/docs/DESKTOP_RELEASE.md` | 58.0 |
| `Bliss-Work/docs/ENGINEERING_STATUS.md` | 53.0 |
| `Bliss-Work/docs/FEATURE_INVENTORY.md` | 50.1 |
| `Bliss-Work/docs/I18N.md` | 28.4 |
| `Bliss-Work/docs/KEY-ROTATION.md` | 8.1 |
| `Bliss-Work/docs/OBSERVABILITY-ALERTS.md` | 66.8 |
| `Bliss-Work/docs/OPERATIONS.md` | 49.5 |
| `Bliss-Work/docs/PERFORMANCE_REMEDIATION_STATUS.md` | 59.1 |
| `Bliss-Work/docs/README.md` | 16.9 |
| `Bliss-Work/docs/SECURITY.md` | 53.0 |
| `Bliss-Work/docs/TECHNICAL_AUDIT_AND_REMEDIATION.md` | 106.5 |
| `Bliss-Work/docs/TELEMETRY.md` | 85.5 |
| `Bliss-Work/docs/USER_MANUAL.md` | 56.8 |
| `Bliss-Work/docs/architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md` | 13.0 |
| `Bliss-Work/docs/architecture/FRONTEND_LOADING_AND_NAVIGATION.md` | 49.7 |
| `Bliss-Work/docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md` | 48.2 |
| `Bliss-Work/docs/architecture/REDIS_AND_SCALABILITY.md` | 39.5 |
| `Bliss-Work/docs/architecture/SERVICE_ARCHITECTURE.md` | 22.2 |
| `Bliss-Work/docs/architecture/WEBSOCKET_ARCHITECTURE.md` | 54.8 |
| `Bliss-Work/docs/architecture/meeting-lifecycle.md` | 36.6 |
| `Bliss-Work/docs/architecture/rust-target/README.md` | 91.5 |
| `Bliss-Work/docs/architecture/rust-target/mixed_fleet_and_rollback_strategy.md` | 37.9 |
| `Bliss-Work/docs/billing/AEIV_SUBSCRIPTION_INTEGRATION.md` | 46.0 |
| `Bliss-Work/docs/billing/DONATIONS.md` | 77.4 |
| `Bliss-Work/docs/cleanup/MARKDOWN_CLEANUP_FILE_MAPPING.md` | 95.8 |
| `Bliss-Work/docs/cleanup/MARKDOWN_CLEANUP_FINAL_REPORT.md` | 0.0 |
| `Bliss-Work/docs/cleanup/MARKDOWN_CLEANUP_INVENTORY.md` | 0.0 |
| `Bliss-Work/docs/external-mail/ARCHITECTURE.md` | 34.7 |
| `Bliss-Work/docs/external-mail/DEPLOYMENT.md` | 28.1 |
| `Bliss-Work/docs/macos/MACOS_LINUX_APP_PACKAGING.md` | 51.7 |
| `Bliss-Work/docs/migration/rust/MIGRATION_STATUS.md` | 109.7 |
| `Bliss-Work/docs/migration/rust/OWNER_DECISIONS_REGISTER.md` | 87.2 |
| `Bliss-Work/docs/migration/rust/SERVICE_MIGRATIONS.md` | 263.9 |
| `Bliss-Work/docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` | 78.8 |
| `Bliss-Work/docs/operations/DONATIONS_AEIV_DEPLOYMENT.md` | 96.6 |
| `Bliss-Work/docs/operations/INCIDENTS_AND_HARDENING.md` | 43.9 |
| `Bliss-Work/docs/operations/OWNER_GOVERNANCE.md` | 62.2 |
| `Bliss-Work/docs/operations/memory-reservations.md` | 24.8 |
| `Bliss-Work/docs/performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md` | 51.0 |
| `Bliss-Work/infra/systemd/README.md` | 28.0 |
| `Bliss-Work/rust-services/README.md` | 27.1 |
| `Bliss-Work/services/doc-converter/README.md` | 7.2 |
| `Bliss-Work/services/messaging-svc/internal/extmail/NOTICE.md` | 1.5 |
| `README.md` | 1.2 |

## 6. Second pass (2026-12-05)

Sections 1–5 are the 2026-12-04 record and are unchanged (the "53" there was correct then). Narrative: [MARKDOWN_CLEANUP_FINAL_REPORT.md](MARKDOWN_CLEANUP_FINAL_REPORT.md) §13; per-file dispositions: [MARKDOWN_CLEANUP_FILE_MAPPING.md](MARKDOWN_CLEANUP_FILE_MAPPING.md) §3.

### 6.1 Scope and counting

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

### 6.2 Newly introduced files (45) and their fate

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

### 6.3 Directory-level counts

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

### 6.4 Final inventory (54 files, sizes on 2026-12-05)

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
| `Bliss-Work/docs/cleanup/MARKDOWN_CLEANUP_INVENTORY.md` | 8.1 |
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

### 6.5 Verification commands

```bash
# count (run from the git root)
find . \( -name node_modules -o -name .git -o -name target -o -name dist -o -name build -o -name .venv -o -name venv \
   -o -name __pycache__ -o -name .next -o -name coverage -o -name vendor -o -name site-packages \
   -o -name worktrees -o -name .pytest_cache \) -prune -o -type f \( -name '*.md' -o -name '*.mdx' -o -name '*.markdown' \) -print | wc -l   # 54
# recover a deleted untracked file (do not extract into the repository root without checking)
mkdir /tmp/restore && tar -xzf /home/blisswork/markdown-cleanup-backup-20261205-pass2.tar.gz -C /tmp/restore '<path as listed in mapping §3.1>'
```

The first-pass archive (`markdown-cleanup-backup-20261204.tar.gz`, 318 entries) is the recovery source for the 150 untracked files removed on 2026-12-04; neither archive is inside the repository.

