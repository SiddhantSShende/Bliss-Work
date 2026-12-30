# Security False-Positive and Risk Register — 2026-12-29

No finding was suppressed to reach a number. Each FP below was established by reading code or running a check; they are listed so a reviewer can challenge them.

## False positives (FALSE_POSITIVE_VERIFIED)
| Cluster | Reason | Reviewer should check |
|---|---|---|
| 172 production-path secret detections | placeholders, guarded dev defaults, test constants | sample 10 at random from the CSV |
| B608 production Python (102) | fragments are code literals/index placeholders; values bound | re-run AST extraction; confirm no fragment derives from request data |
| B108/B310 production | container-private tmp; internal operator-configured URL | confirm containers use read-only rootfs/tmpfs |
| G404 / G115 / B701 | non-security randomness; bounded conversion; plain-text mail env | — |
| checkov CKV_DOCKER_7 doc-converter | digest-pinned via stage alias | — |
| AxeBOM SCA, 21 + OSV 3 | version not present / vulnerable code path unused | table D/E basis column |
| actions/download-artifact | pinned SHA = v4.3.0; advisory range <4.1.3 | verified against GitHub API |

## Accepted/standing risks (no owner approval recorded — these are **not** ACCEPTED_RISK_APPROVED)
| Risk | Rating | Note |
|---|---|---|
| ~19.6k un-reviewed SAST records (test/docs secret entropy, low bandit in tests, graudit) | unknown | Low expected prod impact; needs triage or rule tuning approved by owner |
| 10,286 findings dropped by AxeBOM cap | unknown | Needs uncapped re-scan |
| Kotlin/Swift/C/C++/Rust coverage gap (518 files) | unknown | Needs real analyzers (clippy/cargo-audit/detekt/etc.) |
| Expired JWTs in git history | negligible | Expired 2026-09-10; history rewrite needs approval |
| pillow/chrono/ttf-parser advisories w/o fix | low | Unreachable/unused code path argued, not proven by test |
| css-what/domutils ReDoS | low | Only local QR SVG parsed |
| Pre-existing failing tests NEW-05/06 | medium | NEW-05 means an orphaned renewal after org deletion is not recorded in `subscription_payments` (event still alerted) — a billing-data-integrity gap |
