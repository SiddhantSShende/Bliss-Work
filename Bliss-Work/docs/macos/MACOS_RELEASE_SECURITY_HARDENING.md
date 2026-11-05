# macOS Release Security Hardening — 2026-11-03

This records a focused fix for one confirmed finding from
`MACOS_RELEASE_DECISION.md` Appendix B: the mac release path could report success
while shipping an unsigned/unnotarized artifact. It also adds the one
confirmed functional gap from that audit (no Dock hide/show for tray-only
mode). No other findings in the prior audits were touched.

## Root cause

`apps/desktop/build/notarize.cjs` is electron-builder's `afterSign` hook. When
Apple credentials (`APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID`, or
the API-key trio) were absent, it logged a message and returned successfully
— unconditionally, with no distinction between a developer's local build and
a CI production release. electron-builder, and then the GitHub Actions job,
saw a clean exit and reported the run as green, even though the mac artifact
it just built was unsigned and unnotarized. `.github/workflows/release.yml`
already warned about this in its `preflight` job (`::warning::MAC_CSC_LINK
unset...`), but that is an easy-to-miss annotation on an otherwise-green run,
not a build failure — nothing actually stopped the release from completing.

## What changed

### 1. `apps/desktop/build/notarize.cjs`

Added a `MAC_NOTARIZE_REQUIRED` environment variable that distinguishes a CI
production release build from a local/dev `electron-builder` run:

- **Unset (default, local/dev):** behavior is unchanged — missing credentials
  log a message and the hook returns, exactly as before. Developers never
  need Apple credentials to build locally.
- **`"true"` (CI production release only):** missing credentials now make the
  hook `throw`, which fails the `afterSign` step, which fails `electron-
  builder --publish never`, which fails the "Package installers" step and the
  whole `build` job for the macOS runner.

The actual `notarize()` call and its error propagation were already correct
(an unguarded `await` — a submission failure, timeout, or stapling failure
already threw and already failed the build) and were left untouched.

### 2. `.github/workflows/release.yml`

Added `MAC_NOTARIZE_REQUIRED: ${{ (runner.os == 'macOS' && inputs.build_only
!= true) && 'true' || '' }}` to the `env:` of the "Package installers (mac
signed + notarized here)" step in the `build` job. This is the only change to
that file:

- A **real release** (push to `Prod-Sid`, a `v*` tag, or a manual dispatch
  without `build_only`) now sets the var to `"true"` on the macOS runner, so
  missing Apple credentials hard-fail that platform's build at package time
  — not just a soft warning at preflight.
- A **`build_only` validation dispatch** leaves the var unset, so it keeps
  producing an inspectable unsigned artifact without requiring Apple
  credentials, exactly as documented in the workflow's own header comment.
- Windows and Linux steps, jobs, and env blocks were not touched.

No secret names were invented; `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD`,
`APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, and `APPLE_TEAM_ID` are exactly the
names already referenced in the file before this change.

### 3. Before / after CI behavior

| Scenario | Before | After |
|---|---|---|
| Real release, mac secrets absent | Build "succeeds", ships unsigned/unnotarized `.dmg`/`.zip`; only a `::warning::` at preflight | `build (macos-latest)` job fails at "Package installers"; nothing is published for mac (the `release` job's existing per-platform coverage logic ships the other platforms and marks mac `❌ build failed`) |
| Real release, mac secrets present and valid | Signs + notarizes, succeeds | Unchanged — signs + notarizes, succeeds |
| `build_only` dispatch, mac secrets absent | Unsigned artifact produced for inspection | Unchanged — unsigned artifact produced for inspection |

### 4. Dock visibility for tray-only mode (`apps/desktop/src/main/main-window-lifecycle.ts`)

The only other confirmed gap in the prior audits: closing the main window to
the tray left the Dock icon (and Cmd+Tab entry) visible on macOS even though
no window was showing. Added two darwin-gated calls, both strictly behind
`process.platform === "darwin"` so win32/linux behavior is byte-for-byte
unchanged:

- `app.dock.hide()` when the window closes to the tray (the existing
  `close` handler that calls `win.hide()` instead of actually closing), and
  when the app launches hidden (auto-start login item / recovered-while-
  hidden renderer).
- `app.dock.show()` on the window's `show` event — covers `focusMain()`
  (tray icon click, dock icon click), `activate` with no windows
  (`bootstrap.ts`), and the renderer-recovery path.

`apps/desktop/src/main/sticky-window.ts`'s `setVisibleOnAllWorkspaces` was
confirmed already correct in the prior audit and was not touched.

## Files touched

- `Bliss-Work/apps/desktop/build/notarize.cjs` — hard-fail gate
- `.github/workflows/release.yml` — sets the gate on the mac package step
- `Bliss-Work/apps/desktop/src/main/main-window-lifecycle.ts` — Dock hide/show
- `Bliss-Work/apps/desktop/src/main/main-window-lifecycle.test.ts` — new test
- `Bliss-Work/apps/desktop/build/notarize.test.mjs` — new test

## What was NOT changed

- The `preflight` job's soft `::warning::` was left in place as an early,
  human-readable heads-up; the hard enforcement now happens at package time
  per the task's instruction ("the real failure needs to happen at build/
  package time, not just a soft warning"), so duplicating a hard fail at
  preflight was avoided to keep the diff minimal.
- No dependency or lockfile changes.
- No Windows/Linux code paths.
- No real build, release, or publish was run.

## Follow-up review findings (2026-11-04): M-1 and M-2

A subsequent read-only review of the gate above raised two Medium findings,
both now resolved in `Bliss-Work/apps/desktop/build/notarize.cjs`.

### M-1 — case-sensitive exact-string match on `MAC_NOTARIZE_REQUIRED`

**Finding:** the gate used `process.env.MAC_NOTARIZE_REQUIRED === "true"`,
a case-sensitive exact match. Any other casing (`"TRUE"`, `"True"`) would
silently fail to arm the gate, which is surprising given CI config is often
copy/edited by hand.

**Resolution:** replaced the check with a dedicated
`isNotarizeRequired()` helper (`notarize.cjs` lines ~43-47) using
`/^true$/i.test(process.env.MAC_NOTARIZE_REQUIRED || "")`. This:

- matches `"true"`, `"TRUE"`, `"True"`, etc. (any casing of exactly `true`);
- does **not** match `"1"`, `"yes"`, or any other truthy-ish string;
- treats unset/empty the same as before — not armed, preserving the
  original graceful dev-mode skip;
- is a pure read (case-insensitive exact match only), so it cannot be
  inverted into a bypass (e.g. `"false"` can never arm it).

The two call sites that previously compared
`process.env.MAC_NOTARIZE_REQUIRED === "true"` directly (the up-front
credential check and the already-existing "no creds at all" throw) both now
call `isNotarizeRequired()` / use the `notarizeRequired` local instead.

Tests added in `notarize.test.mjs` (`describe("M-1: ...")`): `"true"`,
`"TRUE"`, `"True"` all arm the gate (throw without creds); `"false"`,
`""`, and unset all do not arm it (graceful skip); `"1"` and `"yes"` do not
arm it either, confirming no truthy-ish bypass was introduced.

### M-2 — no fail-fast, name-the-missing-variable validation

**Finding:** when the gate was armed, the hook only threw at the point it
would otherwise have skipped notarization (i.e. when neither the
password-based nor API-key-based Apple credential set was present). It
never validated the full credential set a CI release actually needs — in
particular `MAC_CSC_LINK`/`MAC_CSC_KEY_PASSWORD` (signing) were not
checked by this hook at all — and it never reported which specific
variable(s) were missing, only a generic message.

Investigation of the authoritative required set:

- `MAC_CSC_LINK` / `MAC_CSC_KEY_PASSWORD` are consumed by electron-builder
  itself (via the plain `CSC_LINK` / `CSC_KEY_PASSWORD` env vars, exported
  from the job-level `MAC_CSC_LINK` / `MAC_CSC_KEY_PASSWORD` secrets by the
  "Configure macOS signing credentials" step in
  `.github/workflows/release.yml`) for Developer ID signing, *before* this
  `afterSign` hook runs. `notarize.cjs` previously did not validate them at
  all — signing failing first (e.g. electron-builder erroring on a missing
  cert) was the only existing guard, not this hook.
- `APPLE_ID` / `APPLE_APP_SPECIFIC_PASSWORD` / `APPLE_TEAM_ID` are the
  password-based notarization credentials, already checked (just not
  fail-fast/by-name) by the existing `hasPassword` logic.
- `APPLE_API_KEY` / `APPLE_API_KEY_ID` / `APPLE_API_ISSUER` (the
  alternate API-key notarization path) are **not** referenced anywhere in
  `.github/workflows/release.yml` — no secrets are wired to them — so this
  path is dead for CI releases. Per the review's scoping instruction, it is
  intentionally **not** added to the required set; it remains supported in
  the hook only as a local/manual alternative when the gate is unarmed.

**Resolution:** added a `REQUIRED_RELEASE_VARS` list (`MAC_CSC_LINK`,
`MAC_CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`,
`APPLE_TEAM_ID`) and a fail-fast check at the very top of the hook
(`notarize.cjs` lines ~56-64), run immediately after the darwin-platform
check and before any other logic (including the `appPath` computation and
the `notarize()` call): when `isNotarizeRequired()` is true, every var in
the list is checked for presence (non-empty), and if any are missing the
hook throws immediately with an error naming only the missing variable
*names* (e.g. `MAC_CSC_LINK, MAC_CSC_KEY_PASSWORD`), never any value. The
original `hasPassword`/`hasApiKey` throw was kept as a defensive,
now-unreachable fallback (the up-front check already guarantees
`hasPassword` is true whenever armed and past that point).

Tests added in `notarize.test.mjs` (`describe("M-2: ...")`):

- armed with `APPLE_ID` set but `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD`,
  `APPLE_APP_SPECIFIC_PASSWORD`, and `APPLE_TEAM_ID` missing → throws, and
  the error message contains each missing variable's name but never the
  value of the one variable that *was* set (`dev@example.com`);
- armed with all 5 required vars present → resolves and calls
  `@electron/notarize`'s `notarize()` exactly once, matching the
  pre-existing success-path stubbing pattern in the file (Node CJS
  `require.cache` substitution, since Vitest's ESM mocking does not
  intercept `notarize.cjs`'s own `require("@electron/notarize")`).

### Files touched (this follow-up)

- `Bliss-Work/apps/desktop/build/notarize.cjs` — M-1 case-insensitive gate
  helper; M-2 fail-fast, name-only missing-variable validation.
- `Bliss-Work/apps/desktop/build/notarize.test.mjs` — new tests for both
  findings; existing env-save/restore list extended with `MAC_CSC_LINK` /
  `MAC_CSC_KEY_PASSWORD`; the pre-existing "valid creds" success test was
  updated to also set those two vars (now required for that path to still
  succeed).
- `Bliss-Work/docs/macos/MACOS_RELEASE_SECURITY_HARDENING.md` — this
  section.

`.github/workflows/release.yml` was **not** touched for this follow-up: it
already sets `MAC_NOTARIZE_REQUIRED` to the literal string `'true'` only
for real (non `build_only`) macOS release runs, which matches the fixed
M-1 check, and it already supplies `MAC_CSC_LINK`/`MAC_CSC_KEY_PASSWORD`
(job-level env, mirrored into `CSC_LINK`/`CSC_KEY_PASSWORD` for
electron-builder) alongside the three `APPLE_*` vars for real releases —
so all five vars M-2 validates are genuinely present in that job whenever
the gate is armed, and no workflow change was necessary.
