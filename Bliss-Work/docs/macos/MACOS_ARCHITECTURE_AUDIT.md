# macOS Architecture Audit

Scope: `Bliss-Work/apps/desktop` (Electron 42.11.18, electron-vite, electron-builder 26). This
audits how macOS is *already* represented in source/build/CI, as the baseline for closing
remaining gaps (see MACOS_TECHNICAL_FEASIBILITY.md / MACOS_IMPLEMENTATION_ROADMAP.md).

## 1. Process layout

- Main: `src/main/index.ts` (entry), `bootstrap.ts` (startup sequencing), `main-window-factory.ts`
  (BrowserWindow creation), `windows.ts` (lifecycle/registry).
- Preload: one bundle per surface — `src/preload/index.ts` (main window, aggregates
  `preload-auth.ts`, `preload-meeting.ts`, `preload-realtime.ts`, `preload-notifications.ts`,
  `preload-security.ts`, `preload-shell.ts`, `preload-task-pin.ts`, `preload-window-chrome.ts`,
  `preload-navigation.ts`, `preload-file-transfer.ts`, `preload-lifecycle.ts`,
  `preload-permissions.ts`, `preload-app-info.ts`), plus dedicated preloads for the sticky-note
  windows (`sticky.ts`, `sticky-chat.ts`) and `meeting-invite.ts`.
- Renderer: React 19, `src/renderer/main.tsx` for the main window; separate HTML/entry points for
  `sticky.html`, `sticky-chat.html`, `meeting-invite.html` (each its own BrowserWindow, see
  `sticky-window.ts`, `chat-sticky-window.ts`, `meeting-invite-window.ts`).
- Shared code (platform-agnostic logic usable from main or tests): `src/shared/` — `endpoints.ts`,
  `deeplink.ts`, `media-settings.ts`, `location-settings.ts`, `os-activity.ts`,
  `refresh-cookie.ts`, `notification-click-queue.ts`.

All `webPreferences` use `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`
(`main-window-factory.ts:56-59` and the sticky/meeting-invite window factories) — this is
platform-independent and needs no macOS-specific change.

## 2. IPC surface

IPC channels are split by concern across `ipc-auth.ts`, `ipc-meeting.ts`, `ipc-prefs.ts`,
`ipc-sticky-chat.ts`, `ipc-sticky-tasks.ts`, `ipc-system.ts`, `ipc-window-theme.ts`,
`ipc-incoming-call.ts`, validated centrally in `ipc-validators.ts`. None of these files branch on
`process.platform` except `ipc-window-theme.ts` (see below) — the IPC contract itself is already
platform-neutral; only the *native window chrome* side of it differs on macOS.

## 3. Backend communication / auth / session

- `src/shared/endpoints.ts` resolves API/WS base URLs the same way on every OS (env override →
  baked constant), so no macOS change is needed.
- `src/main/session-token.ts`: refresh-token mirror using `electron.safeStorage`
  (`userData/session.bin`). `safeStorage` already uses macOS Keychain under the hood when
  `safeStorage.isEncryptionAvailable()` is true on darwin — **no code change required**, but it
  has never been exercised on a real macOS Keychain; verification is a feasibility item, not a
  code gap.
- `token-bridge.ts`, `jwt-claims.ts`, `ws-bridge.ts`, `ws-process.ts`, `ws-supervisor.ts`,
  `ws-origin.ts`, `ws-api-config.ts` — the WS/auth bridge to task-svc/sticky-svc is OS-agnostic
  Node/WS code; no platform branches found.

## 4. Local storage

`cache.ts`, `sticky-state-io.ts`, `sticky-state.ts`, `notification-prefs.ts`,
`screenshot-protection-prefs.ts`, `locale-pref.ts`, `window-state-guard.ts` all write under
`app.getPath("userData")`, which Electron maps to `~/Library/Application Support/BlissWork` on
macOS automatically. No platform branch needed; the real risk is first-run path resolution
(covered in RISK_REGISTER).

## 5. Tray, menu, window chrome

- `tray-controller.ts`: Tray icon lifecycle — platform-neutral Electron Tray API, no
  `process.platform` branch found. macOS note: a Tray-only app with no Dock icon needs
  `app.dock.hide()` if "hide on close, live in the tray" parity with Windows is wanted; not
  currently present (see RISK_REGISTER, "Dock icon persistence").
- `menu.ts:11,29-31,37`: already branches `isMac = process.platform === "darwin"` to prepend
  `{ role: "appMenu" }` and pick `Cmd+Q` vs `Ctrl+Q`. This is a complete, working macOS menu
  template already.
- `title-bar.ts`: `MAIN_TITLE_BAR_HEIGHT` shared constant; `syncMainTitleBarZoom` branches at
  line 28 — macOS uses `setWindowButtonPosition` (traffic lights), Windows/Linux use
  `setTitleBarOverlay`. `main-window-factory.ts:53-55` sets `trafficLightPosition` on darwin vs
  `titleBarOverlay` elsewhere. **This is a fully implemented macOS code path already**, just never
  run on real macOS hardware.
- `ipc-window-theme.ts`: forwards theme → overlay colors; branches by platform to decide whether
  to call `setWindowButtonPosition` or `setTitleBarOverlay`.

## 6. Notifications

`notifier.ts`, `notification-popup.ts`, `notification-raise.ts`, `notification-route.ts`,
`notification-window-state.ts`, `notification-open.ts`, `notification-read-state.ts` use
Electron's cross-platform `Notification` API. macOS requires a signed, Keychain-trusted app and a
registered bundle identifier (`com.blisswork.desktop`, already set in `package.json` `build.appId`)
for native notifications to show reliably — no code gap, but unverified on real macOS.

## 7. Deep links (`taskboard://`)

- `index.ts:218-219`: registers the `taskboard` protocol — `setAsDefaultProtocolClient` is called
  unconditionally; on macOS this reads `Info.plist`'s `CFBundleURLTypes`, which electron-builder
  generates from `build.protocols` in `package.json` (already declared, scheme `BlissWork`/
  `taskboard`).
- `index.ts:234`: `app.on("open-url", ...)` — this is the macOS-specific entry point (Windows/Linux
  get the link via `second-instance` args instead).
- `deep-link-cold-start.ts`: explicitly macOS-aware — handles the case where `open-url` fires
  *before* `app.whenReady()` when a link cold-starts the app (comment at line 4-6).
  `deep-link-forwarder.ts` explicitly documents the open-url-vs-second-instance split (line 8).
- `src/shared/deeplink.ts`: pure URL-parsing logic, OS-agnostic.

This is the **most mature** macOS-specific subsystem in the codebase — fully implemented, with a
dedicated test (`deep-link-cold-start.test.ts`), and should not be touched beyond verification.

## 8. Startup-at-login / single instance

- `bootstrap.ts:37-51`: `app.setLoginItemSettings({ openAtLogin: true, openAsHidden: true, args:
  ["--auto-start"] })`. The comment at line 37-40 explicitly documents macOS behavior
  (`openAsHidden` suppresses the window on macOS; Windows needs the tray-hide workaround instead).
  Already correct for macOS; unverified in practice (LaunchAgent vs login item differences,
  Big Sur+ permission prompts for "Open at Login").
- `index.ts:141`: `app.requestSingleInstanceLock()` — generic Electron API, works identically on
  macOS, no change needed.

## 9. Calling / media (LiveKit)

- `startup.ts:41-60`: `installDisplayMediaHandler()` wires `setDisplayMediaRequestHandler` for
  screen share. Comment at line 46-52 explicitly says `useSystemPicker: true` is used on
  macOS/Windows (the OS's own screen-picker dialog) and Linux falls back to a manual
  `desktopCapturer` callback. **macOS already takes the systemPicker path.**
- Camera/mic permissions: `package.json` `build.mac.extendInfo` already sets
  `NSCameraUsageDescription`, `NSMicrophoneUsageDescription`, `NSLocationWhenInUseUsageDescription`
  — required Info.plist strings for macOS's TCC privacy prompts. `permissions.ts` handles the
  Electron-side permission-request flow generically.
- `src/shared/media-settings.ts:25-30` and `location-settings.ts:39-40`: deep-link to
  `x-apple.systempreferences:...` panes when camera/mic/location are denied at the OS level —
  already implemented for darwin.
- LiveKit SFU connectivity itself (ws-bridge, call signalling) is browser/WebRTC-based through the
  renderer and is platform-agnostic; no macOS-specific LiveKit code exists or is needed.

## 10. Native modules — koffi

- `koffi@2.16.3` (pinned; `package.json` deps) is used in exactly one file:
  `foreground-win32.ts`, loaded dynamically and gated by `process.platform !== "win32"` returning
  `null` immediately (`foreground-win32.ts:104`) — this is Windows-only "which app is in front"
  activity tracking (`hasOsActivityTracking` in `os-activity.ts:16` also hard-gates to `win32`).
  **koffi is never loaded on macOS** — no native-module risk for a mac build; macOS simply has no
  foreground-app tracking feature (parity gap, not a technical risk — see FEATURE_PARITY_MATRIX).
- `package.json`'s `build.files` excludes koffi's non-relevant platform binaries
  (`freebsd/openbsd/musl`, several linux arches, `win32_{arm64,ia32}`) but **does not exclude any
  darwin koffi binaries** — low-risk bloat only (koffi ships darwin builds too, just unused), not a
  correctness issue.

## 11. Security / CSP

- Fuses (`build/fuses.cjs`): computes the packaged executable path per platform at
  lines 27-30, with an explicit darwin branch (`appOutDir/<name>.app/Contents/MacOS/<name>`). Fully
  implemented and already platform-correct.
- `harden.ts`, `screenshot-guard.ts`: `screenshot-guard.ts:234` only special-cases `linux` (content
  protection is a documented no-op under X11); the default `setContentProtection` path is used on
  macOS unmodified — on macOS this API works via `NSWindowSharingType`, so no gap, only unverified.
- CSP/webPreferences are defined once in `main-window-factory.ts` and the other window factories,
  platform-neutral.

## 12. Build / packaging

- `package.json` `build.mac`: dmg + zip targets for x64 and arm64, `hardenedRuntime: true`,
  `gatekeeperAssess: false`, entitlements file `build/entitlements.mac.plist`,
  `notarize: false` (notarization is done by the custom `afterSign` hook, not electron-builder's
  built-in flag — intentional, see `build/notarize.cjs`).
- `build/entitlements.mac.plist`, `build/notarize.cjs` already exist and are mac-complete:
  `notarize.cjs` no-ops unless `APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID` (or API-key
  trio) are set, so it's safe on Windows/Linux CI and on unsigned local mac builds.
- `.github/workflows/release.yml`: already runs a real macOS matrix leg
  (`matrix.os: [macos-latest, ubuntu-latest]`, line 233) with signing (`MAC_CSC_LINK`, lines
  148-163, 296-323), notarization via `afterSign`, and update-feed verification for
  `latest-mac.yml` + `BlissWork-mac-{arch}.{dmg,zip}` (lines 351, 518, 636-687). This is a
  **working CI pipeline today** for macOS artifacts, gated only by whether `MAC_CSC_LINK` /
  Apple notarization secrets are actually populated in the repo's CI secrets (unknown from repo
  inspection alone — operational, not code).
- `Bliss-Work/Makefile`: explicitly documents (lines 179-180, 955-956, 993-995) that macOS builds
  are **intentionally excluded from local/self-hosted make targets** because Apple requires the
  signed `.dmg` to be produced on real macOS hardware — `desktop-build-in-container.sh` and
  `scripts/build-desktop-container.sh` only target Linux/Windows cross-builds in a container.
- `scripts/check-release-artifacts.mjs` already has darwin-aware checks (artifact naming,
  per-platform expectations).

## 13. Updater

`updater.ts` is fully platform-generic: generic HTTP feed (`provider: generic`,
`https://communication.rnrtechs.com/downloads`), `update-artifact.ts:18-20` maps
`win32→.exe, darwin→.zip, linux→.appimage` for picking the right manifest entry, and
`update-integrity.ts`'s second-source check is platform-agnostic. CI (release.yml lines 660-687)
already verifies `latest-mac.yml` lists `BlissWork-mac-{arch}.zip` (electron-updater always
auto-updates from the zip on macOS, never the dmg — correctly documented at line 669-670).

## Summary

The repository is **substantially macOS-ready already** at the source and CI-workflow level:
menu, title bar, deep links, login items, screen-share picker, updater artifact mapping, fuses,
notarization hook, and CI matrix all have explicit, tested darwin branches. The gap is almost
entirely **operational/verification**, not missing code: no evidence a real signed/notarized
macOS build has ever been produced and run end-to-end, Apple Developer Program enrollment /
signing certs / notarization credentials status is unknown, and a handful of small parity items
(Dock icon hide, foreground-app tracking) are genuinely absent. See
MACOS_FEATURE_PARITY_MATRIX.md and MACOS_RISK_REGISTER.md for the itemized list.
