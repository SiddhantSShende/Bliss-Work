# Security Final Remediation Report — 2026-12-29 (r2: continuation after Phase 13)

## Final programme status: **PARTIALLY REMEDIATED**
Not "fully remediated", and no residual risk has been *approved* by an owner (0 ACCEPTED_RISK_APPROVED). Reasons, in order of weight:
1. **None of the security changes is committed, pushed or deployed** (the unrelated domain-retirement commit `ca59f85c` is on origin/Prod-Sid — see the correction in the residual-blockers file). Every fix is a working-tree change; 163 rows are FIXED_NOT_TESTED (Android, Rust images, dev compose, …); the production nginx/Caddy/stateful hardening needs owner windows (see residual blockers).
2. **10,286 AxeBOM findings were dropped by the scanner and are unrecoverable**; Objective-C has no analyzer; no DAST/E2E/load/device testing exists.
3. **133 rows are BLOCKED_EXTERNAL** (owner/operator/upstream) and 8 remain OPEN.
4. ~20.3k rows are FALSE_POSITIVE_VERIFIED on scripted per-row proofs with independent sampling (~1,300 rows re-derived by a separate reviewer: 0 disagreements; 14 rows were downgraded) — defensible, not exhaustively hand-read.

## Where each change stands
| Stage | Content |
|---|---|
| Implemented in the working tree | everything in the phase reports (dependency bumps, compose hardening, Dockerfile changes, Rust/Kotlin fixes, tests, scripts, docs) |
| Verified in a disposable environment | Python/Go/Rust/npm suites, 13 service images, stateful-tier least privilege, nginx/Caddy 8080 pair, Caddy non-root rehearsal, postgres/toolchain non-root, web image, healthchecks (see test results) |
| Verified in CI / staging | **none** (no CI run, no staging exists) |
| Approved for deployment | **none** |
| Deployed | **none of this work** — production containers were restarted by the host (VM restart), not by this work, and run the pre-existing images/config |

## Corrections made to earlier claims in this continuation
Phase A re-review (2 agents) found: ws-gateway TB_ENV was wrongly called "inert" (it is passed via `env_file`); evidence names undated/non-existent (604 rows); duplicate ids (row number added); kafka-exporter/postgres/toolchain over-claims; the Makefile nginx probe on port 80; stale numbers (grpc 1.83.2, pyjwt from 2.13.0, Cargo.lock edges). Phase E audit downgraded 14 kics rows. A hardening agent's overlay regression (duplicate `security_opt` made `docker compose config` fail) was found and fixed. The B14 correction, the `noOfficeReaders` real violation, the silently-skipped shared-package tests and two real shell heredoc bugs are new findings of this round (ledger kind `NEW`/`RESCAN`).

## Phase summary
| Phase | Result | Report |
|---|---|---|
| A re-review of corrections | done; incorrect claims corrected | SECURITY_POST_REVIEW_CORRECTION_REVIEW_2026-12-29.md |
| B B14/B15/B16 | B14 resolved (guard live, hermetic compose check); B15 postgres/toolchain tested on disposable volumes; B16 nginx/Caddy tested, cut-over still operator-gated | SECURITY_PHASE_B_VALIDATION_2026-12-29.md |
| C B2/B3/B4/B13 | least privilege applied+tested per service; no-new-privileges everywhere; Caddy rehearsal; pinning+healthchecks | SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md, …C2… |
| D B5/B6/B7 | pytest fixed; css-what/domutils/pillow/chrono/ttf-parser blocked upstream with evidence | SECURITY_PHASE_D_DEPENDENCIES_2026-12-29.md |
| E SAST triage | all 20,000 SAST rows have a non-OPEN disposition; 0 OPEN | SECURITY_PHASE_E_*_2026-12-29.md |
| F language coverage | real analyzers run; 13 findings; 6 fixed | SECURITY_PHASE_F_*, F2 |
| G B8/B11/B12 | plan only for B8; NEW-05/06/14 blocked on owner/operator; real guard violation fixed | SECURITY_PHASE_G_HISTORY_AND_TESTS_2026-12-29.md |
| H final re-scan | 9 scanners; 668 unmatched groups reconciled | SECURITY_FINAL_SCAN_RECONCILIATION_2026-12-29-r2.md |
| I independent review | see sign-off | SECURITY_FINAL_INDEPENDENT_SIGNOFF_2026-12-29-r2.md |

## Ledger reconciliation (generated from `ledger/SECURITY_MASTER_LEDGER_2026-12-29-r2.csv`)
Original findings: 20,000 SAST (the scanner additionally dropped 10,286 findings that are not in the report and cannot be recovered) + 183 AxeBOM SCA. Additional: 52 OSV-only SCA, 27 programme findings (`NEW`), 668 re-scan groups (`RESCAN`). Total rows: 20,930. Counts below are exact CSV counts; "Verified duplicates" = 0, "Approved risks" = 0, "Reopened" = 0.

### Totals by record kind

| Kind | Records | FIXED_TESTED | FIXED_NOT_TESTED | FALSE_POSITIVE_VERIFIED | NOT_REPRODUCIBLE | BLOCKED_EXTERNAL | OPEN |
|---|---|---|---|---|---|---|---|
| NEW | 27 | 9 | 5 | 1 | 0 | 5 | 7 |
| RESCAN | 668 | 5 | 0 | 651 | 0 | 11 | 1 |
| SAST | 20000 | 93 | 158 | 19655 | 0 | 94 | 0 |
| SCA | 183 | 140 | 0 | 20 | 12 | 11 | 0 |
| SCA-OSV | 52 | 37 | 0 | 3 | 0 | 12 | 0 |
| **All** | 20930 | 284 | 163 | 20330 | 12 | 133 | 8 |

### Per severity (all kinds)

| Severity | Records | FIXED_TESTED | FIXED_NOT_TESTED | FALSE_POSITIVE_VERIFIED | NOT_REPRODUCIBLE | BLOCKED_EXTERNAL | OPEN |
|---|---|---|---|---|---|---|---|
| critical | 28 | 24 | 0 | 3 | 0 | 1 | 0 |
| high | 6914 | 75 | 0 | 6815 | 10 | 14 | 0 |
| medium | 712 | 103 | 125 | 376 | 2 | 106 | 0 |
| moderate | 16 | 7 | 0 | 1 | 0 | 8 | 0 |
| low | 9493 | 36 | 37 | 9411 | 0 | 1 | 8 |
| unknown | 3767 | 39 | 1 | 3724 | 0 | 3 | 0 |

### Per service / area

| Area | Records | FIXED_TESTED | FIXED_NOT_TESTED | FALSE_POSITIVE_VERIFIED | NOT_REPRODUCIBLE | BLOCKED_EXTERNAL | OPEN |
|---|---|---|---|---|---|---|---|
| py/go auth-svc | 7501 | 67 | 3 | 7426 | 0 | 5 | 0 |
| rust crates | 3647 | 1 | 0 | 3645 | 0 | 1 | 0 |
| docs | 2446 | 0 | 0 | 2446 | 0 | 0 | 0 |
| py/go task-svc | 1922 | 0 | 3 | 1919 | 0 | 0 | 0 |
| py/go telemetry-svc | 937 | 6 | 3 | 927 | 0 | 0 | 1 |
| py/go email-worker | 552 | 0 | 3 | 549 | 0 | 0 | 0 |
| py/go billing-svc | 551 | 0 | 3 | 546 | 0 | 2 | 0 |
| py/go integrations-svc | 470 | 0 | 3 | 467 | 0 | 0 | 0 |
| py/go shared | 468 | 2 | 0 | 465 | 0 | 0 | 1 |
| repo root / other | 347 | 100 | 81 | 96 | 12 | 57 | 1 |
| scripts | 345 | 13 | 9 | 323 | 0 | 0 | 0 |
| py/go sticky-svc | 224 | 1 | 3 | 220 | 0 | 0 | 0 |
| rust doc-converter | 210 | 0 | 0 | 208 | 0 | 2 | 0 |
| packages/app | 203 | 0 | 0 | 203 | 0 | 0 | 0 |
| py/go messaging-svc | 160 | 34 | 0 | 123 | 0 | 3 | 0 |
| tools | 138 | 0 | 2 | 136 | 0 | 0 | 0 |
| rust integrations-svc | 126 | 0 | 2 | 120 | 0 | 4 | 0 |
| infra | 73 | 4 | 8 | 56 | 0 | 5 | 0 |
| py/go doc-converter | 64 | 0 | 0 | 62 | 0 | 2 | 0 |
| rust tools | 56 | 0 | 1 | 54 | 0 | 0 | 1 |
| rust sticky-svc | 47 | 0 | 2 | 41 | 0 | 4 | 0 |
| apps/mobile | 45 | 0 | 3 | 37 | 0 | 2 | 3 |
| rust messaging-svc | 44 | 0 | 6 | 34 | 0 | 4 | 0 |
| py/go ws-gateway | 42 | 18 | 1 | 21 | 0 | 2 | 0 |
| rust sticky-relay | 39 | 0 | 1 | 34 | 0 | 4 | 0 |
| rust auth-svc | 36 | 1 | 2 | 29 | 0 | 4 | 0 |
| rust ws-gateway | 27 | 0 | 11 | 11 | 0 | 4 | 1 |
| py/go region-bridge | 25 | 21 | 0 | 2 | 0 | 2 | 0 |
| loadtest | 21 | 0 | 0 | 21 | 0 | 0 | 0 |
| rust task-svc | 18 | 0 | 2 | 12 | 0 | 4 | 0 |
| rust billing-svc | 17 | 1 | 2 | 10 | 0 | 4 | 0 |
| rust email-worker | 17 | 0 | 2 | 11 | 0 | 4 | 0 |
| apps/desktop | 16 | 0 | 0 | 16 | 0 | 0 | 0 |
| rust telemetry-svc | 16 | 0 | 2 | 10 | 0 | 4 | 0 |
| rust notification-svc | 14 | 0 | 3 | 7 | 0 | 4 | 0 |
| py/go notification-svc | 14 | 2 | 0 | 10 | 0 | 2 | 0 |
| packages/shared | 13 | 0 | 0 | 13 | 0 | 0 | 0 |
| apps/web | 9 | 5 | 0 | 4 | 0 | 0 | 0 |
| .github | 8 | 0 | 1 | 7 | 0 | 0 | 0 |
| rust docker | 7 | 2 | 0 | 3 | 0 | 2 | 0 |
| py/go graph-gw | 6 | 4 | 0 | 2 | 0 | 0 | 0 |
| py/go sticky-relay | 5 | 1 | 0 | 2 | 0 | 2 | 0 |
| rust Cargo.lock | 2 | 0 | 0 | 2 | 0 | 0 | 0 |
| py/go * | 1 | 1 | 0 | 0 | 0 | 0 | 0 |
| apps/app | 1 | 0 | 1 | 0 | 0 | 0 | 0 |
