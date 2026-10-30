# BlissWork scan — Report 1 of 3: BUGS & SECURITY

Scan date 2026-10-27 · scope `Bliss-Work/` (sparse checkout, 88% of tracked files present — **`apps/mobile/` is entirely absent from this checkout and could not be audited at all**, despite being nominally un-excluded in `.git/info/sparse-checkout`).

Method: repo-wide grep sweeps for known-dangerous patterns (hardcoded secrets, `shell=True`/`eval`/`exec`/`pickle`, SQL string-formatting, CORS config, debug flags), `go build`/`go vet` across all 6 Go services (Go toolchain was not installed at session start — installed via `apt install golang-go` mid-session with explicit approval), `npm audit`, targeted spot-reads of flagged sites, and re-verification of specific claims from a prior (now-deleted, per explicit instruction not to rely on it) 2026-10-06 audit against current code.

**This is a targeted evidence-based pass, not an exhaustive line-by-line read of all 15 services.** Severity reflects only what was directly verified.

## Confirmed findings

| # | Severity | Where | Finding |
|---|---|---|---|
| S-1 | **P1** | `packages/app`, `packages/shared`, `services/graph-gw` (`node_modules/zod`) | `zod < 4.6.6` — high-severity memory-exhaustion DoS on oversized constrained-collection validation ([GHSA-mrhx-c7xc-m3w5](https://github.com/advisories/GHSA-mrhx-c7xc-m3w5)). Confirmed via `npm audit`. Fix available (`zod@4.6.7`, breaking per npm but likely safe — needs a changelog check, not a blind `--force`). |
| S-2 | P2 | `apps/desktop/src/main/{chat-sticky-window,meeting-invite-window,meeting-window-manager,main-window-factory,sticky-window}.ts` | All 5 `BrowserWindow`s run with `sandbox: false` (comments say "preload uses ipcRenderer; contextIsolation still on" — contextIsolation mitigates but doesn't replace the OS-level sandbox). No `@electron/fuses` config found in `apps/desktop/package.json` or build scripts (`RunAsNode`/`--inspect`/asar-integrity left at insecure defaults). Re-verified directly against current code (same substance as a now-deleted prior report, confirmed still open under current file names). |
| S-3 | P3 | `boolean-1.0.0.tgz` (repo root) | Confirmed dead file — `grep` across every `package.json` in the tree (excluding `node_modules`) finds zero references to it by name. Safe-to-remove candidate pending owner confirmation it isn't a manual local-install artifact someone is mid-use of. |
| S-4 | Informational | `.git/info/sparse-checkout` | Pattern `!/Bliss-Work/apps/mobile/` appears intended to *include* `apps/mobile/`, but `apps/mobile/` does not exist anywhere under the checkout (`find . -path "*apps/mobile*"` → empty). The pattern is nested one level too deep (repo root is already `Bliss-Work/`) and is a no-op. **This means the entire React Native app — auth storage, deep links, push registration, signing config — is unauditable from this environment**, and any prior report's mobile findings (signing keystore, push registration, deep links, etc.) cannot be re-verified here. |

## Re-verified against the prior (deleted) report — status changed

| Prior claim | Current status | Evidence |
|---|---|---|
| `graph-gw` never built/pushed by Jenkins, registry deploy fails | **Fixed.** `Jenkinsfile:113-118` now explicitly builds `graph-gw` with a comment: *"Compose pulls `${REGISTRY_PREFIX}/graph-gw` in registry mode, so it MUST be [built]"* — this looks like a direct fix of that exact issue. | `Jenkinsfile:113-118` |

No other prior claims were re-verified in this pass (budget-limited) — treat everything else from the old report as **unknown status**, not confirmed-open or confirmed-fixed.

## Checked and found clean (repo-wide)

- No hardcoded secrets/credentials in source (`.env*` all properly `.gitignore`d and untracked).
- No `shell=True`, `os.system`, `eval`/`exec` on untrusted input, or `pickle` usage in any service.
- CORS (`allow_origins`) is bound to a single configured `settings.web_origin` on all 6 FastAPI services checked (auth, task, telemetry, billing, integrations, sticky) — not wildcarded.
- No `DEBUG=true` in any tracked config.
- The 3 SQL f-string sites that looked like injection risk on first grep (`task-svc/app/routes/tasks_write.py:146`, `billing-svc/app/routes/packages.py:118`, `integrations-svc/app/routes/internal_claims.py`) were all read in context: every interpolated identifier is a fixed internal literal (table name, column name, or a loop-index placeholder name like `ch0`), and every value is bound via SQLAlchemy `text()` parameters — not injectable.
- `go build ./...` and `go vet ./...` are clean (no errors, no warnings) on messaging-svc, ws-gateway, notification-svc, sticky-relay, region-bridge.
- Several route-adjacent Python modules initially flagged by grep for "no visible auth dependency" (`members_service.py`, `account_service.py`, `directory_service.py`, `session_events.py`, `cookies.py`) are confirmed to be **helper modules** called from authenticated routers elsewhere, not directly-exposed endpoints — false positives. `jwks.py`'s `/.well-known/jwks.json`, `/healthz`, `/readyz` being unauthenticated is correct/expected.

## Not verified / out of scope this pass

- Full line-by-line read of auth-svc, task-svc, telemetry-svc, integrations-svc, email-worker, billing-svc, sticky-svc business logic (crypto, idempotency, rate-limiting, MFA flows) — only spot-checked.
- `apps/mobile` — entirely inaccessible (see S-4).
- Frontend (`apps/web`, `packages/app/ui/shared`) — not scanned this pass beyond the zod dependency finding.
- `doc-converter` — not scanned.
- Infra/CI/scripts beyond the single Jenkinsfile grep above — not scanned.
- Dead-code/unused-export analysis across TS/Go/Python — not performed (would need `ts-prune`/`deadcode`/`vulture`-equivalent tooling runs, not available/attempted this pass).
