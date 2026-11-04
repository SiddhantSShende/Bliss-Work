# macOS Implementation — Master Prompt

Self-contained prompt for a future implementation agent tasked with "add/finish macOS support for
the BlissWork desktop app." Read this entire file before touching anything. Read
MACOS_ARCHITECTURE_AUDIT.md, MACOS_FEATURE_PARITY_MATRIX.md, MACOS_TECHNICAL_FEASIBILITY.md,
MACOS_IMPLEMENTATION_ROADMAP.md, and MACOS_RISK_REGISTER.md in this same directory first — they
contain the full evidence trail (exact file/line citations) this prompt summarizes into action
items.

## 0. The one fact that changes everything about this task

This is **not a greenfield "add macOS" task**. The repo at
`Bliss-Work/apps/desktop` already has substantial, deliberate macOS support in source and in CI:

- `menu.ts` (Cmd+Q, appMenu role), `title-bar.ts` + `main-window-factory.ts` (traffic lights via
  `trafficLightPosition`/`setWindowButtonPosition`), `index.ts` (`open-url` deep-link handling,
  `deep-link-cold-start.ts` for cold-start links), `bootstrap.ts` (login items with
  `openAsHidden`), `startup.ts` (macOS system screen-share picker), `media-settings.ts` /
  `location-settings.ts` (System Settings deep links), `update-artifact.ts` (darwin → `.zip`
  mapping), `build/fuses.cjs` (`.app/Contents/MacOS/<exe>` path resolution), `build/notarize.cjs`
  (full notarization hook), and `package.json`'s `build.mac` block (dmg+zip, hardenedRuntime,
  entitlements, both arches) are **all already written and appear correct**.
- `.github/workflows/release.yml` already runs a real `macos-latest` CI leg with signing env
  wiring and notarization, and already verifies `latest-mac.yml` + the mac dmg/zip artifact names
  exist before considering a release complete.

**Do not re-implement any of the above.** The actual job is almost entirely: (a) verify this
existing machinery actually works end-to-end on real Apple hardware with real credentials, (b)
fix whatever small, specific bugs that verification surfaces in the *existing* files, and (c)
add the small number of genuinely-missing pieces listed in section 3 below. Treat every file
listed in section 2 as working-and-reviewed code under CODING_PRACTICES.md section 31
("Existing Code Preservation") — inspect before touching, smallest change necessary, never
rewrite.

## 1. Before you write any code

1. Confirm with the team/operator (not discoverable from the repo) whether:
   - An Apple Developer Program account exists and who controls it.
   - `MAC_CSC_LINK` (Developer ID Application cert, base64 `.p12`) and its password secret are
     set in the repo's GitHub Actions secrets, consumed by `.github/workflows/release.yml` around
     lines 148-163 and 296-323.
   - Notarization credentials are set: either `APPLE_ID` + `APPLE_APP_SPECIFIC_PASSWORD` +
     `APPLE_TEAM_ID`, or `APPLE_API_KEY` + `APPLE_API_KEY_ID` + `APPLE_API_ISSUER`, consumed by
     `Bliss-Work/apps/desktop/build/notarize.cjs`.
   If any of these are missing, stop and get them provisioned — no amount of code correctness
   fixes a missing signing certificate. `build/notarize.cjs:28-31` and `release.yml`'s warning at
   lines 148-163 degrade gracefully (unsigned build, no hard CI failure) specifically so other
   platforms' CI never breaks — do not mistake "CI went green" for "macOS build is actually
   signed/notarized."
2. Get access to a real Mac (or a `macos-latest` GitHub Actions runner you can dispatch against)
   for manual verification. Apple Silicon (`arm64`) and Intel (`x64`) are both declared build
   targets in `package.json`'s `build.mac.target`; verify both if possible, at minimum verify
   arm64 since that's what `macos-latest` runners are.
3. Do a full read of these existing files before changing any of them (they are short — this is
   fast): `apps/desktop/src/main/menu.ts`, `title-bar.ts`, `main-window-factory.ts`,
   `bootstrap.ts`, `startup.ts`, `index.ts` (just the deep-link/single-instance sections, lines
   ~140-235), `deep-link-cold-start.ts`, `deep-link-forwarder.ts`, `session-token.ts`,
   `src/shared/media-settings.ts`, `location-settings.ts`, `update-artifact.ts`,
   `build/fuses.cjs`, `build/notarize.cjs`, `apps/desktop/package.json`'s `build` block, and
   `.github/workflows/release.yml` in full.

## 2. Files to run end-to-end verification against (expect zero or tiny fixes, not rewrites)

For each, the roadmap's Phase 1 (see MACOS_IMPLEMENTATION_ROADMAP.md) describes the exact manual
test. If a test fails, fix the bug **in that same file**, in the smallest way possible, and
re-test. Do not generalize the fix into a new shared abstraction unless the bug is genuinely
structural (unlikely, given these are already platform-branched).

- `apps/desktop/src/main/menu.ts` — app menu / Cmd+Q
- `apps/desktop/src/main/title-bar.ts` + `main-window-factory.ts` — traffic lights / title bar
  height sync on zoom
- `apps/desktop/src/main/ipc-window-theme.ts` — theme → title-bar-overlay/traffic-light sync
- `apps/desktop/src/main/index.ts`, `deep-link-cold-start.ts`, `deep-link-forwarder.ts` —
  `taskboard://` deep links, cold and warm
- `apps/desktop/src/main/bootstrap.ts` — login item / `--auto-start` / hidden launch
- `apps/desktop/src/main/startup.ts` — `getDisplayMedia` system picker for screen share
- `apps/desktop/src/main/session-token.ts` — `safeStorage` against the real Keychain
- `apps/desktop/src/main/screenshot-guard.ts` — `setContentProtection` actually blocks capture
- `apps/desktop/src/shared/media-settings.ts`, `location-settings.ts` — System Settings deep
  links on denial
- `apps/desktop/src/main/notifier.ts` and friends — Notification Center delivery
- `apps/desktop/src/main/updater.ts`, `update-artifact.ts` — `latest-mac.yml` fetch, `.zip`
  download/install, restart prompt
- `apps/desktop/build/fuses.cjs`, `build/notarize.cjs` — confirm both actually execute (check CI
  logs for the real log lines, not the skip-path log lines) and the fused/signed/notarized `.app`
  passes Gatekeeper on a clean Mac with no developer overrides

## 3. Genuinely new code to write (the actual gaps — see MACOS_FEATURE_PARITY_MATRIX.md)

Only these two are confirmed absent from the codebase:

1. **Dock icon hide/show for tray-only mode.** Find wherever the main window is hidden to the
   tray on close (search `tray-controller.ts` and `main-window-lifecycle.ts` for the
   close/hide-to-tray logic). Add, guarded by `process.platform === "darwin"`:
   `app.dock?.hide()` when the window is hidden to tray-only, `app.dock?.show()` when the main
   window is shown again. `app.dock` is `undefined` on win32/linux — the optional chaining is
   required, not decorative, to avoid a TypeError on other platforms if this is ever hoisted into
   shared code (keep it main-process-only and darwin-gated regardless).
2. **`setVisibleOnAllWorkspaces` for sticky notes.** In `sticky-window.ts` (and/or wherever the
   sticky `BrowserWindow`s are constructed/configured — check `sticky-manager.ts`,
   `chat-sticky-window.ts` too, since there are multiple sticky window types), add, darwin-gated:
   `win.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true })` right after each sticky
   window's creation, matching the existing `alwaysOnTop` setup for that window. Confirm it does
   not fight with the existing `window-state-guard.ts` persistence logic.

Everything else in the parity matrix marked "Done" should NOT get new code — only verification
per section 2. "Foreground-app activity tracking" (koffi/win32-only) is an intentional,
documented gap (`os-activity.ts:16`) — leave it as Windows-only unless explicitly instructed
otherwise; do not attempt a native macOS equivalent as part of this task without separate,
explicit sign-off (it would require a new native binding and is a materially different scope).

## 4. Build, signing, and notarization — exact commands/flow

- Local unsigned dir build (fastest iteration, no cert needed):
  `cd Bliss-Work/apps/desktop && npm run package:dir -- --mac` (electron-builder `--dir` mode
  skips dmg creation; useful for quick chrome/menu checks only, not for Gatekeeper/notarization
  testing).
- Full signed+notarized build requires running on macOS (or `macos-latest` CI) with
  `CSC_LINK`/`CSC_KEY_PASSWORD` (or electron-builder's expected env names — check what
  `release.yml` actually exports at lines 296-323, since it may use `MAC_CSC_LINK` and translate
  it) and the notarization env vars from section 1 present:
  `cd Bliss-Work/apps/desktop && npm run package -- --mac`.
- `build/fuses.cjs` runs automatically via electron-builder's `afterPack` hook — no separate
  invocation needed.
- `build/notarize.cjs` runs automatically via `afterSign` — no separate invocation needed; it
  silently no-ops without credentials (by design), so a successful local build with no Apple
  creds set is **not evidence of notarization working** — check the console output for
  `[notarize] submitting ... to Apple` vs `[notarize] Apple credentials not set — skipping`.
- Prefer driving this through the **existing** `.github/workflows/release.yml` macOS matrix leg
  rather than hand-rolling a new CI job — it already has the right runner, the right env
  plumbing, and the right post-build artifact checks (lines 636-687).

## 5. Explicit do-not-touch list

Do not edit, during this task, unless a Phase-1 verification step above specifically finds a bug
in one of them:

- Any file or config block scoped to `win32` only: `sign-win.cjs`, `sign-win-pfx.sh`,
  `foreground-win32.ts`, `build/build-appx.sh`, `package.json`'s `build.win`/`build.appx`
  sections, `.github/workflows/build-msix.yml`.
- Any file or config block scoped to `linux` only: `package.json`'s `build.linux` section, the
  Linux branch in `screenshot-guard.ts:234`.
- `Bliss-Work/Makefile`'s existing documented stance that macOS builds cannot run through the
  self-hosted/container build path (lines 179-180, 955-956, 993-995) — this is a correct,
  deliberate Apple-imposed constraint (a `.dmg` must be built+signed on real macOS), not a gap to
  "fix" by trying to cross-compile mac builds in the Linux container.
- Shared IPC contracts in `ipc-*.ts` files — none of them need platform branches; if verification
  finds a macOS-specific IPC bug, the fix almost certainly belongs in the *window factory* or
  *preload* file for that surface, not in the IPC handler itself.

## 6. Definition of done

- A signed, notarized `.dmg`/`.zip` for both `arm64` and `x64` builds via the existing
  `release.yml` macOS leg, confirmed to open on a clean Mac without any Gatekeeper override.
- Every item in MACOS_IMPLEMENTATION_ROADMAP.md Phase 1's manual checklist passes on that real
  build.
- The two Phase 2 gaps (Dock icon, sticky-note cross-Space visibility) are implemented, each as a
  small `process.platform === "darwin"` branch in its existing file, with no change to
  win32/linux behavior (confirm by running the existing desktop test suite —
  `cd Bliss-Work/apps/desktop && npm run test` — which must stay green, plus manually re-verifying
  one Windows and one Linux build still behaves unchanged).
- `latest-mac.yml` + `BlissWork-mac-{arch}.zip` are live on
  `https://communication.rnrtechs.com/downloads` and a real auto-update from an older signed build
  to the new one succeeds.
- `git status`/diff for this work touches only macOS-labeled branches/files (plus the two new
  darwin-gated snippets in section 3) — nothing in a win32- or linux-only file changed.
