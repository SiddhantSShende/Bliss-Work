# Security Final Reassessment Report — 2026-12-29

## Overall status: **PARTIALLY REMEDIATED**
Not "fully remediated" and not approved to deploy. Reasons are material, not procedural:

1. 10,286 AxeBOM findings are unrecoverable and unassessed.
2. 518 Rust/Kotlin/Swift/C/C++ files had no real analyzer coverage; unchanged.
3. 19,684 of 20,244 ledger records (97%) are OPEN (counts as of Phase A correction) and unexamined, albeit largely low-value (test/doc) hits.
4. Nothing is deployed or committed; fixes are untested in production-like environments (no browser/E2E/load/DB-backed Rust tests).

## What was achieved (evidence in the linked reports)
- Vulnerable package versions found by an independent scan: **16 → 8**; the 8 remaining are blocked externally, dev-only, or unreachable.
- 201 FIXED_TESTED, 8 FIXED_NOT_TESTED, 326 FALSE_POSITIVE_VERIFIED, 12 NOT_REPRODUCIBLE, 13 BLOCKED_EXTERNAL, 19,684 OPEN = 20,244 (current CSV; the earlier 68 BLOCKED_EXTERNAL included 55 rows later reclassified as engineering work).
- One real injection-adjacent input fixed (telemetry timezone), one production start-up defect fixed (apps/web non-root), observability tier hardened and run, Go toolchain bumped.
- No security engine, authn/authz, tenant check or TLS verification was weakened; no secret was printed.

## Defects found by the independent reviewers and handled
- Makefile nginx verify used port 80 after the 8080 change — **fixed** (one line).
- Ledger basis for `telemetry-svc/app/jobs/prune.py:127` wrongly said "bound parameter" — **corrected** and re-classified FIXED_TESTED.
- Postgres/toolchain non-root Dockerfile rows over-claimed testing — **downgraded** to FIXED_NOT_TESTED. The ws-gateway TLS row was then wrongly set BLOCKED_EXTERNAL ("TB_ENV not passed"); a second review (continuation Phase A) proved the guard IS live in prod config, so it is FIXED_TESTED. See SECURITY_POST_REVIEW_CORRECTION_REVIEW_2026-12-29.md.
- Report numbers corrected: grpc v1.83.2, pyjwt from 2.13.0, two extra Cargo.lock edge re-resolutions disclosed.

## Newly discovered pre-existing defects
NEW-05 (billing orphaned-renewal row), NEW-06 (stale Rust checksum fixtures), NEW-07 (pytest). See the [ledger](SECURITY_MASTER_REMEDIATION_LEDGER_2026-12-29.md).

## Safety-rule compliance
No deploy, restart, credential change, DB/volume modification, Caddy migration, data deletion, commit, push, force operation, stash/reset/checkout of user changes. Temporary `git worktree` removed. Disposable containers/images only. One pre-existing container (`test-pg`) was left untouched because its provenance is unknown.

Reports: [ledger](SECURITY_MASTER_REMEDIATION_LEDGER_2026-12-29.md) · [phases](SECURITY_PHASE_EXECUTION_REPORT_2026-12-29.md) · [evidence](SECURITY_REMEDIATION_EVIDENCE_2026-12-29.md) · [tests](SECURITY_TEST_AND_REGRESSION_RESULTS_2026-12-29.md) · [deps](SECURITY_DEPENDENCY_RECONCILIATION_2026-12-29.md) · [infra](SECURITY_INFRASTRUCTURE_HARDENING_REPORT_2026-12-29.md) · [FP/risk](SECURITY_FALSE_POSITIVE_AND_RISK_REGISTER_2026-12-29.md) · [blockers](SECURITY_RESIDUAL_BLOCKERS_2026-12-29.md) · [sign-off](SECURITY_FINAL_INDEPENDENT_SIGNOFF_2026-12-29.md)
