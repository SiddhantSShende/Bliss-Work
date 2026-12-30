# Security Final Coverage Report — 2026-12-29 (r2)

## Historical limitations (unchanged, not remediated)
- AxeBOM's report capped output: **10,286 findings were dropped by the scanner** and cannot be recovered from the report. They are not in any total here. A re-scan with an uncapped configuration is the only way to see them. The final re-scan in this round (below) is an *independent* scan with different tools, not a recovery of those findings.
- The original scan had no real analyzer for 520 files (496 Rust, 19 Kotlin, 2 Swift, 2 Objective-C, 1 C header — the brief's "518" does not equal the sum of its components).

## What now exists for those 520 files (Phase F report)
| Language | Tooling that actually ran | Not covered |
|---|---|---|
| Rust (496) | clippy 0.1.100 `--workspace --all-targets` (31 crates), Semgrep 1.189.0 p/rust + p/security-audit + p/owasp-top-ten + p/secrets, own RustSec-snapshot matcher, OSV 2.8.1, manual review of unsafe/process/TLS/SQL/secrets/routes | `cargo audit`/`cargo deny`/`cargo geiger` (not installed); clippy arithmetic/cast lints counted (957/300) but not triaged; per-route business-logic authorisation not audited line by line |
| Kotlin (19) | Semgrep p/kotlin + p/mobsfscan; manual review incl. manifest exports | detekt, Android Lint, device testing |
| Swift (2) | Semgrep p/swift; manual | Xcode analyzer |
| Objective-C (2) + header | manual review only (no parser/pack) | everything automated |
Findings: 13 rows in the ledger (kind `NEW`, F-1…F-19) (F-1, F-2, F-5, F-11, F-12, F-13 fixed — F-1/F-2/F-5 tested; Android untested; F-4, F-9, F-14–F-19 open/blocked). See ledger kind `NEW`.

## Final re-scan of the working tree (this round)
OSV-Scanner 2.8.1, gitleaks 8.30.1, trivy 0.77.0 (vuln+misconfig+secret), kics (latest), hadolint, shellcheck, bandit, ruff (S rules), gosec (latest, all 11 Go modules). Reconciled in `SECURITY_FINAL_SCAN_RECONCILIATION_2026-12-29-r2.md`: 668 unmatched groups → 651 false positives, 5 fixed (incl. two real shell heredoc bugs and a Dockerfile chown), 11 blocked on the known upstream dependencies, 1 open.
**Original-scan engines NOT re-run:** detect-secrets, graudit, opengrep, checkov, trufflehog, AxeBOM SCA. Their ledger rows carry the earlier dispositions.

## Not covered at all
Dynamic testing (DAST, fuzzing, API security checks, load, browser E2E); mobile builds and devices; production configuration and data (no production access was used); git history beyond the earlier gitleaks scan (15,085 matches reviewed by class, not row by row); Gradle/CocoaPods native dependencies.
