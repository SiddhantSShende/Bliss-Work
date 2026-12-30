# Security Remediation Evidence — 2026-12-29

Anchors referenced by the ledger.

## secrets
- gitleaks full-history scan: 15,085 matches (jwt 14,278; generic-api-key 749; private-key 34; curl-auth-user 24).
- 500 JWTs in history-only `loadtest/tokens.json` plus other loadtest results: latest `exp` 2026-09-10 → all expired, inert. Removing them from history needs a history rewrite (**not done; needs owner approval**).
- No secret-bearing file is tracked (`keys/` is untracked). Jenkinsfile `curl -u` uses a variable.
- All 172 production-path detect-secrets/gitleaks/trufflehog findings were read: placeholders, dev defaults guarded by fail-closed prod config tests, test constants, `__N…` NATS render placeholders → FALSE_POSITIVE_VERIFIED.
- Real secret values are not reproduced anywhere in these reports.

## sql
- 47 distinct non-constant interpolated fragments extracted by AST from the B608 cluster (102 findings in `services/` Python). Definitions checked: cursor/date/scope/status clauses, placeholder lists, `spec['sql']`, `internal_claims` table/id-column literal call-site, tasks_write index placeholders, deletion.py timestamps, admin/routes.py fixed clause list. All are code literals, fixed-key lookups or index-generated placeholders; values bound.
- Real input path found: `telemetry-svc` `rollup_timezone` (used in `jobs/prune.py`, `jobs/rollup.py`). Fix: `_validate_rollup_timezone` in `services/telemetry-svc/app/config.py` (fullmatch `[A-Za-z0-9_+\-/]{1,64}`). Tests: `tests/test_rollup_timezone_validation.py` (5 valid, 8 malformed/injection rejected); full telemetry suite rc=0. The Rust port allow-lists UTC only and binds as a parameter.
- Read in full and found safe: `alerts.py`, `authdata.py`, billing `packages.py`.
- Correction after independent review: telemetry `prune.py:127` interpolates the timezone as a quoted literal, **not** a bound parameter, so it was not safe before the validator. It is now recorded as FIXED_TESTED (same fix as `rollup.py`). The validator checks charset only, not that the zone exists; scanners will keep flagging the interpolation. The validator test file uses `importorskip("pydantic")` and silently skips where pydantic is absent — the passing run was in the Python sandbox container.

## sast-small
- G404 (jitter/worker id), G115 clamav (bounded by a 64 KiB chunk), B701 (plain-text email env) → FP.
- B108: `doc-converter` JOBS_ROOT `/tmp/jobs`, email-worker health file, chaos/ws-load tooling — containers run read-only rootfs with tmpfs, single-tenant paths → FP.
- B310: `urllib.request.urlopen` in auth-svc billing jobs targets `PUSHGATEWAY_URL` (operator env, internal) with `timeout=3`; never request-derived → FP.
- ws-gateway insecure-TLS option: guarded; production test `tls_production_test.go` (Phase 10) → FIXED_TESTED.

## apps-web
See [AXEBOM_PHASE_11_APPS_WEB_DOCKERFILE_VERIFICATION_2026-12-29.md](AXEBOM_PHASE_11_APPS_WEB_DOCKERFILE_VERIFICATION_2026-12-29.md).

## verification commands (all disposable containers)
- Python: `tools/dev/python-svc-sandbox.sh` per service; Go: `golang:1.26` build/vet/test per module; Rust: `bliss-rust-toolchain-lean:1.100.0`; npm: `node:22-alpine` copy of the tree; OSV: `ghcr.io/google/osv-scanner` over all 39 manifests; secrets: `zricethezav/gitleaks`.
