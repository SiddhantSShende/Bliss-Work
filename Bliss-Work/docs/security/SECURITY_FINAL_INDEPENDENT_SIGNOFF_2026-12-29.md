# Security Final Independent Sign-off — 2026-12-29

**Outcome: NOT SIGNED OFF for deployment. Overall status stays PARTIALLY REMEDIATED.**

Two reviewer agents, separate from the implementer, challenged the work read-only (no files modified, no live containers touched). They were given the diffs, ledger and reports, not the implementer's conclusions. This page records what *they* found. It is not an approval: no human owner has reviewed it, and the implementer cannot approve its own critical/high remediation.

## Reviewer A — dependencies, diffs, infrastructure
| Check | Verdict |
|---|---|
| Python, Go, npm, Rust version bumps match the diff; all versions exist on their registries; no downgrades or removals of direct deps | PASS |
| `go mod verify` and `go mod tidy -diff` on all changed Go modules (Go 1.26.12 image) | PASS |
| Independent OSV scan of 39 manifests: exactly the 8 documented package-versions remain | PASS |
| docker-compose.prod.yml diff is only cap_drop + no-new-privileges on the 10 listed services | PASS |
| Nothing weakened (TLS, auth, tenant, ports, read_only) and no secrets in the diff | PASS |
| "Exactly 3 Cargo.lock entries changed" | FAIL — 2 more edge re-resolutions (os_pipe→windows-sys 0.48, tempfile→getrandom 0.3.4); disclosed in the dependency report |
| Report numbers | FAIL — grpc is v1.83.2 not 1.83.1; pyjwt moved from 2.13.0 not 2.14.0; some transitive Go bumps omitted. Corrected |
| Deploy safety | **FAIL (real defect)** — Makefile nginx verify used port 80 after nginx moved to 8080. Fixed. Nginx/Caddy ordering hazard now documented (B16) |
| Unverified by A | observability services starting under cap_drop (verified separately by implementer in a disposable project, not by A); test suites |

## Reviewer B — false positives, SQL, validator, report accuracy
- 25 randomly sampled FALSE_POSITIVE_VERIFIED rows: **agree with all 25**; no injectable SQL found by an independent AST scan across all Python services plus a Go grep; no tenant-influenced interpolation. Not traced by B: `tasks_read` placeholders, `tasks_write` values, shared `prune_events`/`org_purge` targets (judged index/code generated, not followed).
- Telemetry timezone validator: sound (`fullmatch`, ASCII only, quotes/`;`/space excluded). Does not check the zone exists (robustness only). B could not run the tests (no pydantic on host); test file silently skips without pydantic.
- Report accuracy: counts reconcile with the CSV. Overclaims found and **corrected**: prune.py basis, Dockerfile rows citing apps/web evidence for postgres/toolchain, ws-gateway guard inert because `TB_ENV` isn't passed to it.

## Residual disagreements / unresolved
- 17 `tools/donation-archive` B608 rows: unreviewed by anyone.
- The tests behind "full suite pass" were run only by the implementer; neither reviewer re-ran them.
- Corrections after review (ledger regenerated, reports edited, Makefile one-liner) were **not re-reviewed**.

## Conditions before any approval
1. Owner reads the [residual blockers](SECURITY_RESIDUAL_BLOCKERS_2026-12-29.md) and decides on B1–B16.
2. Rebuild/run postgres and toolchain images non-root against copies of real volumes (B15).
3. Staging deploy with nginx+Caddy changed together (B16), TB_ENV passed to ws-gateway (B14).
4. Uncapped re-scan plus real analyzers for Rust/Kotlin/Swift/C (B9) and triage of the OPEN SAST backlog (B10).
5. A human or fresh reviewer re-checks the post-review corrections.
