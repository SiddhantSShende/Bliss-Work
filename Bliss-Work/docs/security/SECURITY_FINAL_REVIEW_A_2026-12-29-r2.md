# Security Final Review A (report/ledger integrity) - 2026-12-29 r2

> **Document names in this review:** on 2026-12-30 the reports it cites were merged. `SECURITY_FINAL_REMEDIATION_REPORT`, `SECURITY_FINAL_INFRASTRUCTURE_STATUS`, `SECURITY_FINAL_RISK_REGISTER`, `SECURITY_FINAL_COVERAGE_REPORT`, `SECURITY_FINAL_INDEPENDENT_SIGNOFF` and `SECURITY_RESIDUAL_BLOCKERS` (r1 and r2) now live in [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) and [SECURITY_RISK_REGISTER.md](SECURITY_RISK_REGISTER.md). The review's findings and how each was resolved are in the programme document, section 7.3.

Reviewer: independent (did not write the package). Method: `python3 -I` recomputation from `ledger/SECURITY_MASTER_LEDGER_2026-12-29-r2.csv`, file-existence checks, source/config spot checks, secret-shape grep. Read-only; no docker, no builds, production containers not queried or touched, nothing committed.

## Verdict: AGREE WITH CORRECTIONS

The headline numbers are exact and the package is honest about its limits. Four things must be corrected before it is relied on: a missing severity tier in the quoted table, a false "nothing is pushed" statement, one over-claimed FIXED_TESTED row, and a stale reconciliation report.

## What was verified and holds
- CSV has 20,930 rows, `row` column unique. Status totals match every quoted figure: FALSE_POSITIVE_VERIFIED 20,331; FIXED_TESTED 304; FIXED_NOT_TESTED 143; BLOCKED_EXTERNAL 132; NOT_REPRODUCIBLE 12; OPEN 8; ACCEPTED_RISK_APPROVED 0. Per-kind table and the per-area table (sums to 20,930) are identical to my recomputation, and `summary.json` agrees with the CSV.
- No SAST row is OPEN (the 8 OPEN rows are 7 NEW/F-* items and 1 RESCAN `media_blobs`), matching "all 20,000 SAST rows have a non-OPEN disposition".
- All `.md` evidence files named in ledger `evidence`/`basis` and in the r2 reports exist. Every file-path token in the `evidence` column resolves (4 bare basenames `templates_env.py`, `store.go`, `chaos_tcp_proxy.py`, `captcha_service.py` resolve to same-directory files).
- Secrets: no PEM body, JWT, AKIA/sk_live/rzp_live/ghp_/AIza token, or high-entropy value in the r2 reports, ledger or summary. The only hits are labelled PEM format-string templates (rows 20881-20883, 20905-20906) and the throwaway `minioadmin` CI value (named, not a credential).
- Disclosure present: 10,286 unrecoverable AxeBOM findings (REMEDIATION_REPORT:6, COVERAGE_REPORT:3, RESIDUAL_BLOCKERS B14, RISK_REGISTER R1); Objective-C has no analyzer (COVERAGE_REPORT, "Objective-C (2) + header | manual review only"); final status PARTIALLY REMEDIATED (REMEDIATION_REPORT:3); "final independent review ... was not completed" (SIGNOFF:12-14) and NOT SIGNED OFF.
- Source spot checks that held: pyjwt 2.15.0 in all 6 services; pytest 9.0.3/pytest-asyncio 1.5.0; Cargo.lock lettre 0.11.26, serde_json 1.0.157; vite 6.4.6, parse5 8.1.1, node-forge 1.6.0 in `package-lock.json`; Go x/crypto 0.59/0.60, klauspost 1.20.2; telemetry `rollup_timezone` validator (`config.py:191-197`) and its test file exist; `rewrap-crypto-keys.py` `_require` replaced asserts (0 `assert` left) and its gate test exists; auth-svc `overload.py:_reject` sanitises request id; ws-gateway `store.go:79-82` refuses `REDIS_TLS_SKIP_VERIFY` in production and `.env.prod` has `TB_ENV=production`; SC2006 heredoc fixes present in `infra/host/nats-gateway-allowlist.sh` and `scripts/gen-nats-certs.sh` (`bash -n` ok); no `COPY --chown` remains in any Dockerfile; the 14 downgraded kics rows (02d9c71f 7 + f2f903fb 7) are FIXED_NOT_TESTED; all 57 FIXED_TESTED rows on `docker-compose.prod.yml` match the parsed compose except the one in finding 3.
- ~80 sampled FALSE_POSITIVE_VERIFIED / FIXED_TESTED rows (all 157 critical/high/moderate non-SAST rows listed and checked by version; 40 stratified FP rows incl. prod secrets, SQL-builder, hadolint, kics; 40 FIXED_TESTED SAST/NEW/RESCAN rows) supported their status except the items below.

## Findings

### 1. MEDIUM - "Per severity (all kinds)" table omits critical and moderate rows (44 rows)
`SECURITY_FINAL_REMEDIATION_REPORT_2026-12-29-r2.md:49-56` lists only high/medium/low/unknown. Records sum to 20,886, not 20,930, and FIXED_TESTED sums to 273, not 304. Missing from the CSV: critical 28 (FIXED_TESTED 24, FALSE_POSITIVE_VERIFIED 4) and moderate 16 (FIXED_TESTED 7, FALSE_POSITIVE_VERIFIED 1, BLOCKED_EXTERNAL 8). Cause: hard-coded `sev = ['high','medium','low','unknown']` at `ledger/render_final_tables.py:13`. The report calls the table "(all kinds)" and the section "exact CSV counts", so the most severe tier is invisible. Fix: derive severities from the data, regenerate, and state that critical rows are 28 (4 FP, 24 fixed).

### 2. HIGH (accuracy of a deployment claim) - "Nothing is committed, pushed or deployed" is false for commit ca59f85c
`git reflog show origin/Prod-Sid`: `ca59f85c ... update by push` at 2026-12-29 10:02:54, about an hour before the r2 reports (11:04). `git status -sb` shows `Prod-Sid...origin/Prod-Sid` (not ahead). The commit (44 files) touches files these reports treat as working-tree-only: `infra/caddy/Caddyfile*` (4), `docker-compose.prod.yml`, `apps/web/Dockerfile`, `Jenkinsfile`, `.github/workflows/ci.yml`, `scripts/ops/region-bridge-dependency-check.sh`. The package's own B1 says pushing to Prod-Sid auto-deploys.
Statements affected: `SECURITY_RESIDUAL_BLOCKERS_...r2.md:7` (B1 "Nothing is committed, pushed or deployed"), `SECURITY_FINAL_REMEDIATION_REPORT...r2.md:5,15-16` ("Nothing is deployed", "Deployed: none"), `SECURITY_FINAL_INFRASTRUCTURE_STATUS...r2.md:3`, `SECURITY_FINAL_RISK_REGISTER...r2.md:9`.
The committed hunks are the separate rnrtechs domain retirement, not the security hunks (HEAD Caddyfile still proxies `nginx:80`; the 8080 change is uncommitted), so the security-state claims probably still hold. But "pushed" is untrue, whether that push triggered a deploy was not established (I did not query the host or CI), and ledger line numbers drifted because of it (ci.yml 447 -> 465; release.yml cited as `:467`, now `:474`). Recommended wording: "Security changes are uncommitted; `Prod-Sid` HEAD ca59f85c (domain retirement, unrelated hunks of shared files) was pushed at 10:02 and may have auto-deployed; deployment status of that push not verified."

### 3. MEDIUM - ledger row 6885 (FIXED_TESTED) is not true in the tree
Row 6885 (`kics.610e266e`, `docker-compose.prod.yml:1996`) says "service region-bridge: no-new-privileges now set (compose x-svc-defaults / doc-converter)". `region-bridge` (`docker-compose.prod.yml:2098-2143`, profile `crossregion`) does not use `x-svc-defaults`, has `cap_drop: [ALL]` but no `security_opt`; HEAD has none either. Line 1996 is a comment. It is also absent from the "Not hardened / still open" list (`INFRASTRUCTURE_STATUS:16`), and `:7` says nnp is on the whole app tier. Recommend: row 6885 -> OPEN (or FIXED_NOT_TESTED after adding `security_opt: ["no-new-privileges:true"]`), add region-bridge to the not-hardened list, and re-derive the FIXED_TESTED total (304 -> 303).

### 4. MEDIUM - `SECURITY_FINAL_SCAN_RECONCILIATION_2026-12-29-r2.md` is stale against the ledger and the other reports
- `:5,8-17,46` say 655 groups / 638 FP / 2 FIXED_TESTED / 4 OPEN; the CSV has 668 / 651 / 5 / 1 (+11 BLOCKED). The 13-row difference is the 13 gosec RESCAN rows (20918-20930).
- `:124` ("gosec produced 3 issues ... none of the newer rule ids appeared") and `:139-140` ("gosec is incomplete ... 6 of 11 modules ... not re-run") are contradicted by `scan-output-2026-12-29/gosec.json` (re-run 11:01, 11 `##MODULE` markers, rules G115 x11, G703 x2, G704 x2, G705, G118, G124 x2, G117) and by `COVERAGE_REPORT:17` and ledger bases ("gosec latest, all 11 Go modules").
- `:144-150` ("Real new issues (all OPEN ... nothing edited)" and `:155` "the 4 OPEN items") disagree with SIGNOFF:10 and the ledger (3 fixed, 1 open). Rows 20832/20833/20871/20813/20814 therefore cite an evidence file that says the opposite or "not re-run".
- The 13 gosec rows were dispositioned by "the coordinator" reading lines (basis text), not by the triage agent the sign-off credits; their `line` is `x?`.
Recommend regenerating this report from the CSV or adding a dated addendum.

### 5. LOW-MEDIUM - FIXED_TESTED evidence that does not itself show a test
- Row 20871 (apps/web chown) cites the stale reconciliation doc (says OPEN); `PHASE_C2...md` says apps/web "Not touched". Real support exists only in FINAL_TEST_RESULTS ("web image ... as uid 101"). Re-point the evidence.
- Rows 20813/20814 (telemetry B608) cite a doc stating "Not re-run"; support is NEW-02 (13 tests, `test_rollup_timezone_validation.py`). Re-point evidence to NEW-02.
- Rows 7020, 7023, 7132, 7151-7157, 7160, 7382, 7648 (shellcheck SC2155/SC2034) evidence is the one-line string "shellcheck rerun clean". Row 7020's basis admits "script not executed (root iptables tool)". Lint-clean is proof the diagnostic is gone, not that behaviour is unchanged; suggest FIXED_NOT_TESTED for behaviour-affecting ones (7020, 7160) or an explicit "lint-verified" label.
- Row 7166 and its six siblings (hadolint DL3013) say `pip==26.1.2` equals the pip already in the base image "so no behaviour change"; `PHASE_C2...md` says whether it changes the bundled pip "was not examined". The two statements conflict.
- Rows 20208-20212/20232-20234 say "workspace tests 1414 pass"; FINAL_TEST_RESULTS says 1421 passed, 2 failed (NEW-06). Stale figure, no status impact.

### 6. LOW - critical/high non-SAST rows resting on judgement
- Row 20005 (CVE-2023-29827 ejs, **critical**, FALSE_POSITIVE_VERIFIED): basis is "advisory is disputed ... dev tooling only" (ejs 3.1.10, `dev: true`, pulled by app-builder-lib). "Disputed + dev-only" is a reachability argument, not a proof of false positive. Recommend NOT_REPRODUCIBLE or BLOCKED_EXTERNAL until an owner accepts it; no ACCEPTED_RISK_APPROVED exists to carry it.
- Row 20178: cites `release.yml:467` pinned to "v4.3.0"; the line is now 474 and the pin comment says `# v4`.
- All other critical/high non-SAST rows I checked against `package-lock.json`, requirements, `go.mod` and `Cargo.lock` are consistent with their status (y18n 5.0.8, postcss 8.5.32, plist, ws 7.5.14, minimatch 11.0.11, lettre, serde_json).

### 7. LOW - id column not unique
`id` repeats for 29 values (70 rows, all SCA/SCA-OSV: same CVE on several packages/manifests; e.g. CVE-2021-3807, CVE-2026-26996). `row` is unique and is the key the reports use; any consumer joining on `id` will collide. State it, or make id `kind:id:path`.

### 8. LOW - RISK_REGISTER R2 numbers do not reconcile with the ledger
`SECURITY_FINAL_RISK_REGISTER...r2.md:8`: "secrets 6,600; test code 11,471; prod 1,516; re-scan 651" sum to 20,238, not 20,331, and are triage-agent population sizes (they include rows that ended FIXED/BLOCKED). Ledger FP by origin: detect-secrets 6,715 + gitleaks 31 + trufflehog 24 = 6,770 secret-engine rows; SAST prod-category FP 1,586, test 16,074, docs 1,872, i18n 123. Also 172 rows carry basis "all 172 production-path secret hits individually reviewed" while R2 and the Phase E triage call per-row checks "scripted" and say "I did not eyeball all". Harmonise the wording.

### 9. LOW - presentation/precision
- `REMEDIATION_REPORT:36`: "20,000 SAST (of which 10,286 more were dropped by the scanner)" is self-contradictory; the 10,286 are not in the 20,000.
- 426 ledger rows carry grouped line values (`x2`, `x4`, `x?`), so "file:line" is not exact for them.
- ~55 of ~23,200 anchor references (`#rule-axebom-python-sql-string-building`, `#rule-ruff-security-s603/s607/s311/s310/s608`, three kics rule anchors, ...) in `SECURITY_PHASE_E_TEST_CODE_TRIAGE_2026-12-29.md` have no matching heading/anchor text; the file exists and the rule family is covered.
- RESCAN rows 2 (`ci.yml:447`) and 20865 (`ci.yml:465`) are the same kics finding counted twice after the line drift.

## Recommended status changes
| Row | Now | Recommended |
|---|---|---|
| 6885 | FIXED_TESTED | OPEN (add `security_opt`), then FIXED_NOT_TESTED |
| 20005 | FALSE_POSITIVE_VERIFIED (critical) | NOT_REPRODUCIBLE / BLOCKED_EXTERNAL pending owner |
| 7020, 7160 (and other SC2155 with behaviour edits) | FIXED_TESTED | FIXED_NOT_TESTED or "lint-verified" |
| 20871, 20813, 20814 | FIXED_TESTED | keep, re-point evidence |

If row 6885 is downgraded, the totals become FIXED_TESTED 303 / OPEN 9 (or FIXED_NOT_TESTED 144) and every table that quotes them must be regenerated.

## Not verified (limits of this review)
Test pass counts, container runs, image builds and the "disposable environment" claims were not re-executed (no docker allowed). Production state was not inspected, so whether the 10:02 push deployed is unknown. Android/Rust uncompiled code was not reviewed.
