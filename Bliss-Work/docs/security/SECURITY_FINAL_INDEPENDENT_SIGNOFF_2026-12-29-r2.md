# Security Final Independent Sign-off — 2026-12-29 (r2)

**Outcome: final independent review COMPLETED (2 reviewers, both "AGREE WITH CORRECTIONS"); corrections applied by the implementer and not re-reviewed. Status stays PARTIALLY REMEDIATED. Not approved for deployment — no approver exists, and nothing is signed off for production.**

## What independent review did happen in this continuation
| Review | By | Result |
|---|---|---|
| Phase A: re-check of the post-review corrections | 2 separate agents | found and corrected: B14 "inert" claim (wrong), 604 undated evidence names, non-unique ids, over-claims, Makefile/Caddy ordering hazard, stale numbers |
| Phase E audit of ~19.6k SAST dispositions | 1 separate agent | 0 disagreements in ~1,300 independently re-derived rows (secrets 641, test code 250, prod 446); 74 prod fixes read and found correct; **14 kics rows downgraded** to FIXED_NOT_TESTED; no real credential found |
| Phase H re-scan reconciliation | 1 agent (triage, not an adversarial review) | 668 groups; 4 real low-severity items → 3 fixed by the coordinator and tested, 1 open |
| Coordinator audit of the stopped hardening/Rust/Android agents' unfinished work | coordinator (not independent) | Rust fixes tested; one overlay regression found and fixed; Dockerfile and web changes rebuilt and started |

## Final review round (completed after the earlier stop)
| Review | Reviewer | Verdict | Report |
|---|---|---|---|
| A: report/ledger integrity | independent agent | AGREE WITH CORRECTIONS (counts, ids, evidence files, secrets scan and disclosures all verified) | SECURITY_FINAL_REVIEW_A_2026-12-29-r2.md |
| B: code diffs (Android, compose, Dockerfiles, Rust, shell, tests) | independent agent | AGREE WITH CORRECTIONS (no disabled control, no widened access; read-only review — Rust/Kotlin/Python tests were read, not run) | SECURITY_FINAL_REVIEW_B_2026-12-29-r2.md |

### How each finding was handled
| Finding | Handling |
|---|---|
| A-1 severity table omitted critical/moderate | fixed in `render_final_tables.py` and the report tables regenerated |
| A-2 "nothing pushed" false (`ca59f85c` on origin/Prod-Sid) | verified true; corrected in the report, infrastructure status, residual blockers and risk register; deploy status of that push NOT checked (operator) |
| A-3 region-bridge had no no-new-privileges (row 6885 over-claimed) | `security_opt: [no-new-privileges:true]` added to region-bridge in `docker-compose.prod.yml`; YAML parse only; row → FIXED_NOT_TESTED |
| A-4 stale scan reconciliation numbers | superseded-numbers note added; ledger is authoritative |
| A-5 FIXED_TESTED rows without a test | 12 lint-only shellcheck rows, 7 pip-pin rows and the region-bridge row downgraded to FIXED_NOT_TESTED; evidence pointers fixed for 3 rescan rows; "1414" → 1421 |
| A-6 ejs row FP on a disputed-advisory argument | → BLOCKED_EXTERNAL pending owner decision (still not accepted risk) |
| A-7/8/9 duplicate ids, R2 numbers, presentation | duplicate ids already disclosed (`row` is the unique key); R2 relabelled; contradictory SAST sentence reworded; grouped line values and ~55 unmatched anchors in the Phase E test-code report are NOT fixed |
| B-F1 nginx/Caddy ordering hazard (web-release, restart ordering) | documented as residual B16; not changed (operator-gated) |
| B-F2 auth-svc `redisx.rs` bypassed the TB_ENV Redis guard | fixed: `bliss_redis::refuse_insecure_url_in_production` used in `Rx::open`; new unit test; bliss-redis 5/5 pass and auth-svc compiles (lib tests 178 filtered, 0 run for this path — no test exercises `Rx::open` with an insecure URL) |
| B-F3..F7 (umask, live-call drop, untracked files, https-only side effects, Jenkinsfile comment removal) | documented as residual B17-B21; not changed |
| B-F8 nginx redirect port leak | `absolute_redirect off; port_in_redirect off;` added; `nginx -t` OK in the pinned image; behaviour not otherwise tested |

Ledger after corrections (20,930 rows): FALSE_POSITIVE_VERIFIED 20,330; FIXED_TESTED 284; FIXED_NOT_TESTED 163; BLOCKED_EXTERNAL 133; NOT_REPRODUCIBLE 12; OPEN 8; ACCEPTED_RISK_APPROVED 0.

## What is still not independently reviewed
The corrections above (region-bridge key, redisx guard, nginx redirect directives, ledger downgrades) were made by the implementer after the reviews and were not re-reviewed. The reviewers did not execute the Rust, Kotlin or Python tests, and the `go.mod`/`go.sum`/`requirements*`/lockfile bumps were not examined in depth.
An implementer cannot approve its own critical/high remediation; no such approval is claimed.

## Conditions before any approval
1. Re-review the post-review corrections listed above (small).
2. Device test of Android F-11/F-12/F-13; staging run of nginx+Caddy 8080 and of the stateful-tier hardening on recreate; operator check B5 (messaging-svc migration checksums) before any messaging-svc deploy.
3. Owner decisions in `SECURITY_RESIDUAL_BLOCKERS_2026-12-29-r2.md`.
