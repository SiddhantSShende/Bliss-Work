# macOS Release Hardening — Validation Report — 2026-11-03

## Explicit statement

**No production release, no real build, and no test on real Apple hardware
occurred as part of this work.** Everything below was validated by reading
code and running the repository's existing unit test runner (`vitest`)
against newly added, narrowly-scoped test files. Electron-builder was never
invoked, nothing was signed, nothing was notarized, nothing was published,
and nothing was committed — all changes remain uncommitted in the working
tree for review.

## What was tested, and how

### 1. `apps/desktop/build/notarize.cjs` (new test: `apps/desktop/build/notarize.test.mjs`)

Node's `require()` cache for `@electron/notarize` was stubbed directly
(`vi.mock` does not intercept a plain CJS `require()` call the way it
intercepts an ESM `import`, so the cache was stubbed explicitly instead — see
the comment in the test file). Four cases were run:

1. `MAC_NOTARIZE_REQUIRED` unset, no Apple credentials → hook resolves
   (unchanged local/dev skip behavior). **Passed.**
2. `MAC_NOTARIZE_REQUIRED=true`, no Apple credentials → hook rejects with an
   error mentioning `MAC_NOTARIZE_REQUIRED`. **Passed.**
3. `MAC_NOTARIZE_REQUIRED=true`, valid `APPLE_ID`/`APPLE_APP_SPECIFIC_
   PASSWORD`/`APPLE_TEAM_ID` → hook resolves and calls the (stubbed)
   `notarize()` exactly once. **Passed.**
4. `electronPlatformName !== "darwin"` (e.g. `win32`), `MAC_NOTARIZE_
   REQUIRED=true` → hook resolves without calling `notarize()`, confirming
   the var has no effect off darwin. **Passed.**

Command run: `npx vitest run build/notarize.test.mjs` from
`Bliss-Work/apps/desktop` — `4 passed (4)`.

### 2. `apps/desktop/src/main/main-window-lifecycle.ts` Dock hide/show (new test: `main-window-lifecycle.test.ts`)

`electron`'s `app.dock` was mocked (`hide`/`show` spies), mirroring the
existing mocking style in `windows.test.ts` (which already covers the
sibling `setVisibleOnAllWorkspaces` sticky-note behavior and was not
modified). Four cases were run, each on a fresh module instance with
`process.platform` overridden:

1. Closing the main window to the tray on `darwin` calls `app.dock.hide()`
   exactly once. **Passed.**
2. The window's `show` event (as fired by `focusMain()`/tray click/`activate`)
   on `darwin` calls `app.dock.show()` exactly once. **Passed.**
3. A hidden auto-start launch (`createAndWireMainWindow(true)`) on `darwin`
   calls `app.dock.hide()` exactly once. **Passed.**
4. The identical sequence (close + show) on `win32` calls neither
   `app.dock.hide()` nor `app.dock.show()` — confirming the platform gate.
   **Passed.**

Command run: `npx vitest run src/main/main-window-lifecycle.test.ts` from
`Bliss-Work/apps/desktop` — `4 passed (4)`.

### 3. Regression check on an adjacent, unmodified file

`npx vitest run src/main/windows.test.ts` was re-run (43 pre-existing tests,
covering the main window and the sticky-popup window factories that sit next
to the files touched here) to confirm nothing in this change set broke an
adjacent suite. **43 passed (43)**, unchanged from before this work.

## What was NOT tested / remains externally dependent

- **Real Apple credentials.** No Apple Developer account, Developer ID
  certificate, Apple ID app-specific password, or App Store Connect API key
  was available in this environment, and none was created, requested, or
  invoked. The "production release mode with valid creds" test case (test
  #3 above) only proves the code *calls* `notarize()` with a stubbed
  implementation — it does not and cannot prove a real submission to Apple's
  notarization service succeeds.
- **Real GitHub Actions run.** The `.github/workflows/release.yml` change
  (adding `MAC_NOTARIZE_REQUIRED` to the mac "Package installers" step's
  `env:`) was reviewed by reading the YAML and reasoning about GitHub
  Actions' expression evaluation; it was not exercised by an actual
  workflow run (hosted or self-hosted runner), since that would require
  pushing to `Prod-Sid` or a tag, which this task explicitly forbids.
- **Real macOS hardware / Gatekeeper.** Whether a notarized `.dmg`/`.zip`
  actually opens cleanly on a real Mac (`spctl -a -vvv -t install`, double-
  click launch without a Gatekeeper warning) was not and cannot be verified
  in this (Linux) environment. This is called out explicitly in
  `MACOS_SIGNING_CREDENTIALS_ACTION_PLAN.md` step 6 as a required manual
  check once real credentials exist.
- **Dock behavior on a real macOS desktop.** The Dock hide/show logic was
  verified only at the unit level (mocked `app.dock`, as above). Real visual
  confirmation — that the Dock icon truly disappears/reappears, and that
  this doesn't interact badly with Mission Control, Stage Manager, or
  multiple displays — requires running the packaged app on an actual Mac,
  which was out of scope here (no macOS hardware available in this
  environment, and no build was run).
- **electron-builder / notarization timing, rate limits, or Apple-side
  failure modes** (e.g. notarization service outages, stapling failures
  beyond what the existing unguarded `await notarize(...)` already
  propagates) were not exercised — they would require a real submission.

## Confirmation of scope boundaries honored

- No Windows- or Linux-specific file was modified.
- No `package.json` dependency or lockfile was changed; no `npm install` /
  `yarn install` was run.
- No real build (`electron-builder`, `npm run build`, `npm run package`) was
  run.
- No release, publish, or deploy command was run.
- No secret value was printed, logged, or embedded anywhere.
- Nothing was committed, stashed, reset, checked out, or cleaned; all
  changes remain in the working tree, uncommitted, for review.
