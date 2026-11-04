# macOS Implementation Roadmap

Ordered by dependency, not effort. Phase 1 must happen before Phase 2+ is meaningful, because
most of the codebase's macOS support is unverified, not unwritten (see
MACOS_ARCHITECTURE_AUDIT.md / MACOS_FEATURE_PARITY_MATRIX.md).

## Phase 0 — Prerequisites (operational, no code)

1. Confirm Apple Developer Program membership and obtain a **Developer ID Application**
   certificate (`.p12`) and, separately, notarization credentials (either
   `APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID`, or an App Store Connect API key:
   `APPLE_API_KEY`/`APPLE_API_KEY_ID`/`APPLE_API_ISSUER` — both forms are already read by
   `build/notarize.cjs`).
2. Add `MAC_CSC_LINK` (and its key password, name per `release.yml`'s existing read at
   lines 148-163, 296-323) plus the notarization secrets to the repo's GitHub Actions secrets.
3. Get at least one real Apple Silicon and one Intel Mac (or macOS CI runner with both arches)
   available for manual verification — `macos-latest` GitHub runners are Apple Silicon; x64
   needs either Rosetta verification or a second runner.

## Phase 1 — Verify what already exists (highest priority, lowest risk)

Do this entirely with `release.yml`'s existing `build_only` input / a manual workflow dispatch —
no new code should be written until these are confirmed:

1. Run the existing `macos-latest` leg of `release.yml` (lines 228-233) and confirm:
   - `BlissWork-mac-arm64.dmg`, `BlissWork-mac-x64.dmg`, `*.zip` for both arches actually produce
     (lines 378, 686-687).
   - The afterSign notarize hook runs (not silently skipped) once Phase 0 secrets exist —
     check CI logs for `[notarize] submitting ... to Apple` (`build/notarize.cjs:35`), not the
     skip message at line 29.
   - Fuses hook (`build/fuses.cjs`) resolves the darwin executable path
     (`appOutDir/<name>.app/Contents/MacOS/<name>`) and completes without error.
2. Launch the built `.app` on a real Mac and manually verify, in order:
   - App opens without Gatekeeper's "cannot be opened" block (proves signing+notarization).
   - Login/auth flow completes — this exercises `session-token.ts`'s safeStorage path against
     the real macOS Keychain; confirm `safeStorage.isEncryptionAvailable()` is true and a
     `userData/session.bin` is actually written under `~/Library/Application Support/BlissWork`.
   - Window chrome: traffic lights sit correctly inside the custom title bar
     (`main-window-factory.ts:53-55`, `title-bar.ts:28-31`); resize/zoom still aligns
     (`syncMainTitleBarZoom`).
   - App menu shows `BlissWork` as the first (app) menu per `menu.ts:29-31`, Cmd+Q quits.
   - `taskboard://` deep link opens the app correctly both cold (app not running — exercises
     `deep-link-cold-start.ts`) and warm (`open-url` while running).
   - Camera/mic permission prompts appear correctly and, on denial, "Open System Settings" links
     via `media-settings.ts`/`location-settings.ts` actually land on the right privacy pane.
   - Join a real LiveKit call: confirm screen-share brings up the macOS system picker (per
     `startup.ts:46-60`'s `useSystemPicker: true`) and that camera/mic actually stream.
   - Native notifications appear in Notification Center.
   - `setContentProtection` (screenshot guard) actually blocks capture when toggled on
     (`screenshot-guard.ts`).
   - Quit, relaunch, confirm sticky notes restore (`sticky-state-io.ts`) and auto-start-at-login
     works as `openAsHidden` (toggle macOS System Settings → General → Login Items to confirm).
   - Auto-update: confirm `latest-mac.yml` is fetched and a background update downloads the
     `.zip` (never the `.dmg`, per `update-artifact.ts:19`), and the restart-prompt dialog appears.
3. File every failure found above as a bug against the *specific existing file* that owns that
   behavior — do not write new abstractions to work around a verification failure; fix the
   existing darwin branch in place.

## Phase 2 — Close the genuine code gaps

Only start once Phase 1 has a working signed/notarized build to test against.

1. **Dock icon hide for tray-only mode.** Add `app.dock?.hide()` / `app.dock?.show()` calls
   alongside the existing tray-visibility logic in `tray-controller.ts` (and/or
   `main-window-lifecycle.ts`, wherever "hide to tray" is currently implemented for Windows), so
   closing the main window to the tray on macOS doesn't leave an orphan Dock icon with no window.
   Guard with `process.platform === "darwin"` — `app.dock` is `undefined` on other platforms.
2. **`visibleOnAllWorkspaces` for sticky notes.** In `sticky-window.ts`/`sticky-manager.ts`, add a
   darwin-only `win.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true })` call so pinned
   sticky notes behave like "always on top" across macOS Spaces/full-screen apps the way they do
   on a single Windows/Linux desktop. Follow the existing pattern of feature-detecting via
   `process.platform === "darwin"` rather than a new abstraction.
3. (Optional, explicitly out of scope unless requested) Foreground-app activity tracking on
   macOS — would require a new native binding (Accessibility API or `NSWorkspace` via a
   mac-only native module), which is a materially bigger and riskier addition than everything
   else here. Leave as a Windows-only feature (already documented as such in
   `os-activity.ts:16`) unless the business explicitly asks for mac parity on this one feature.

## Phase 3 — Distribution

1. Confirm the download host (`https://communication.rnrtechs.com/downloads`, referenced in
   `updater.ts:37`) serves the mac artifacts and `latest-mac.yml` alongside the existing Windows/
   Linux ones — `release.yml`'s publish step already pushes these (lines 518, 636-687); this is a
   verification step, not new code.
2. If there is a human-facing downloads page elsewhere in the website (none found under
   `apps/web/src` during this audit — the memory note "Installers live outside dist/" suggests
   installers are served from a separate static host, not the web app build), add a macOS
   download link/button there once Phase 1 produces a real artifact URL to link to.

## Explicit non-goals

- Do not touch Windows (`win32`) or Linux (`linux`) branches anywhere in `src/main`, `src/shared`,
  `src/preload`, or `package.json`'s `build.win`/`build.linux`/`build.appx` sections while doing
  this work — every file needing a change already isolates its platform logic behind a
  `process.platform` check or a platform-specific build block, so a macOS-only change should never
  require editing those other branches.
- Do not restructure `menu.ts`, `title-bar.ts`, `main-window-factory.ts`, `startup.ts`,
  `media-settings.ts`, `location-settings.ts`, `update-artifact.ts`, or `build/fuses.cjs` — all
  already contain correct darwin branches; Phase 1 may reveal bugs in them, but the fix should be
  a small in-place correction, not a rewrite.
