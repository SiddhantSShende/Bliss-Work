# macOS Release Decision

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/macos/MACOS_RELEASE_SECURITY_HARDENING.md` | [macOS Release Security Hardening — 2026-11-03](#merged-record-macos-release-security-hardening--2026-11-03) | `7e72d7e7e66af5a4` |


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/macos/MACOS_ARM64_RELEASE_RUNBOOK.md` | [macOS Apple Silicon release runbook](#merged-record-macos-apple-silicon-release-runbook) | `2ffe300b018dcbbc` |


## Classification: **Technically ready — operationally unverified**

Not "Not ready" because the source/CI pipeline genuinely builds a correctly-configured macOS
artifact today (real `macos-latest` CI leg, correct `build.mac` config, working signing/
notarization hooks, entitlements, fuses, deep links, menu, login items, screen-share picker — see
Appendix B §B.1-5 and the underlying Appendix A).

Not "Ready for controlled hardware testing" or "Ready for production" because the thing that would
actually get produced by a release *today* is an **unsigned, un-notarized** artifact (zero mac
signing/notarization secrets exist in this repository per a live `gh secret list` — see below),
and because literally nothing in this pipeline has ever been run against real Apple hardware or
Apple's notarization service, which is a hard precondition for either of those higher tiers.

## Release-readiness matrix

| Area | Status | Evidence |
|---|---|---|
| Apple Developer Program enrollment | UNVERIFIED | Not a fact that can exist in a git repo; no out-of-band confirmation obtained. |
| Developer ID Application certificate | UNVERIFIED / likely absent | `MAC_CSC_LINK` secret, which would carry it, does not exist in this repo (`gh secret list`, 2026-11-03). |
| Private key for that cert | UNVERIFIED / likely absent | Same reasoning — no `.p12` secret present. |
| Apple Developer Team ID | UNVERIFIED / likely absent | `APPLE_TEAM_ID` secret absent. |
| CI secrets configured | **FAILED** | VERIFIED absent, not merely unknown: `gh secret list` returns only `VPS_HOST`, `VPS_PATH`, `VPS_SSH_KEY`, `VPS_USER`. None of `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` exist. |
| macOS build success (unsigned) | VERIFIED (config-level) / UNVERIFIED (run-level) | `build.mac` config is correct and the CI matrix includes `macos-latest`; whether a run has actually gone green was not checked (no `gh run list` executed — out of this audit's read-only scope as specified). |
| Universal binary (both arches published) | VERIFIED (config-level) | `build.mac.target` lists `arch: ["x64","arm64"]` for both `dmg` and `zip` — this is two single-arch builds published together, not one fat binary; electron-builder's standard model for Electron apps. |
| Code signing | **FAILED today, correctly wired for when creds exist** | No creds present → `CSC_IDENTITY_AUTO_DISCOVERY=false` → build is unsigned by design (`release.yml:323`). Mechanism is correct; current outcome is unsigned. |
| Hardened runtime | VERIFIED (config-level) | `build.mac.hardenedRuntime: true`. Whether the packaged binary actually carries the `runtime` codesign flag is UNVERIFIED (no artifact to inspect). |
| Entitlements | VERIFIED (file exists, content plausible) / UNVERIFIED (Apple acceptance) | `build/entitlements.mac.plist` declares camera/mic/location/network/JIT entitlements consistent with the app's calling feature; never actually submitted to Apple's notarization service, so "Apple accepts these as sufficient" is unverified. |
| Notarization | **FAILED today** (no creds) | `notarize.cjs` no-ops without `APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID` (or API-key trio), all absent. Mechanism correct for when creds exist; see the warn-vs-fail asymmetry in Appendix B §B.2. |
| Stapling | NOT APPLICABLE today | Only relevant after a successful notarization, which cannot happen without credentials. |
| Gatekeeper acceptance | **FAILED (would fail) today** | An unsigned, un-notarized app triggers Gatekeeper's "cannot be opened" block on any real macOS machine with default security settings. |
| Installation | UNVERIFIED | Never attempted on real hardware per this audit's scope and per the absence of any test logs/evidence in-repo. |
| Launch | UNVERIFIED | Same. |
| Feature parity (menu, deep links, login items, screen share, title bar) | VERIFIED (source-level) / UNVERIFIED (runtime) | All confirmed present and platform-correct in source per Appendix A and this audit's independent spot-checks; none has been exercised on real macOS hardware. |
| Feature parity — Dock hide in tray mode | IMPLEMENTED (source, unit-tested) / UNVERIFIED (runtime) | Was a genuine gap at audit time; fixed in `main-window-lifecycle.ts` (`hideDockIfDarwin`/`showDockIfDarwin`) — see `MACOS_RELEASE_DECISION.md` (section below) §4. Real-Dock behaviour needs hardware (runbook DESK-01). |
| Feature parity — sticky notes across Spaces | VERIFIED (source-level), UNVERIFIED (runtime) | Corrected finding: code exists (`sticky-window.ts:120`) and is unit-tested; only hardware verification is outstanding — see Appendix B §B.7. |
| Auto-update (feed correctness) | VERIFIED (config/CI-check level) | `release.yml` asserts `latest-mac.yml` lists both `.zip` arches and matches the published version; `update-artifact.ts` correctly maps darwin→`.zip`. Never verified against a real installed app checking for and applying an update. |

## What would move this to "Ready for controlled hardware testing"

1. Provision the 5 Apple signing/notarization secrets (Appendix C).
2. Run the release workflow (a `build_only` dispatch first is safe — it explicitly skips signing/
   publishing per `release.yml:77`/`124`/`170` and is meant for exactly this kind of check) and
   confirm a signed, notarized `.dmg`/`.zip` is actually produced — not inferred from config, but
   checked with the procedures in Appendix B §B.6.
3. Run the full `MACOS_RELEASE_DECISION.md` (section below) (section "Merged record: macOS Real-Hardware Validation Runbook") Gatekeeper section (GK-01..06) on a machine
   that has never trusted this app before.
4. Verify the Dock hide/show behaviour on hardware (implemented — `MACOS_RELEASE_DECISION.md` (section below) §4; runbook
   DESK-01). It is cosmetic, not blocking, so this can run in parallel rather than gating steps 1-3.

## What would move this further to "Ready for production"

5. Complete the full hardware validation runbook (install/lifecycle/deep-links/permissions/
   calling/desktop-behavior/updates), with every row's "Actual" filled in and passing, on both
   `arm64` and `x64` real hardware.
6. (Implemented since — see `MACOS_RELEASE_DECISION.md` (section below).) Close Risk #1 (below) properly: add a CI gate that hard-fails a "real"
   release (push to `Prod-Sid` / `v*` tag) if the resulting mac artifact is not actually signed
   and notarized — today a missing credential degrades silently to a green, shippable-looking,
   broken release, which is not an acceptable production posture even after credentials are
   initially provisioned (a credential could later expire/rotate-fail and the same silent
   degradation would recur).
7. Surface a macOS download link on the actual download surfaces (per
   Risk #10 below — not independently re-verified in this audit, carried forward as
   still-open).


## Source-level feature parity (merged from the retired `MACOS_FEATURE_PARITY_MATRIX.md`, statuses updated 2026-11-04)

Key: **Done** = implemented and darwin-correct *in source*; **Untested** = a darwin code path exists but has never run on real macOS hardware or CI output; **Gap** = no darwin handling exists; **N/A**.

| Area | Windows | Linux | macOS | Status | Evidence |
|---|---|---|---|---|---|
| Window chrome / traffic lights | titleBarOverlay | titleBarOverlay | trafficLightPosition | Untested | `main-window-factory.ts:53-55`, `title-bar.ts:28-31` |
| App menu (Cmd+Q, appMenu role) | Ctrl+Q, no appMenu | Ctrl+Q, no appMenu | Cmd+Q, appMenu first | Done | `menu.ts:11,29-31,37` |
| Deep link `taskboard://` | second-instance args | second-instance args | `open-url` event + cold-start | Done | `index.ts:218-219,234`, `deep-link-cold-start.ts`, `deep-link-forwarder.ts` |
| Auto-start at login | setLoginItemSettings + tray-hide | not implemented (see Gap row below) | setLoginItemSettings openAsHidden | Untested | `bootstrap.ts:37-51` |
| Single-instance lock | requestSingleInstanceLock | requestSingleInstanceLock | requestSingleInstanceLock | Done | `index.ts:141` |
| Screen share picker | OS system picker | manual desktopCapturer (primary screen only) | OS system picker | Untested | `startup.ts:46-60` |
| Camera/Mic permission prompts | Electron permission API | Electron permission API | Electron + Info.plist usage strings | Untested | `permissions.ts`, `package.json build.mac.extendInfo` |
| Camera/Mic/Location "denied" deep link to OS settings | ms-settings: URIs | none (no Linux settings URI scheme) | x-apple.systempreferences: URIs | Done | `media-settings.ts:25-30`, `location-settings.ts:39-40` |
| Secure refresh-token storage | DPAPI via safeStorage | libsecret via safeStorage | Keychain via safeStorage | Untested | `session-token.ts` (uses `electron.safeStorage` generically) |
| Native notifications | Windows Action Center | libnotify/portal | Notification Center (requires signed+trusted bundle) | Untested | `notifier.ts`, `notification-popup.ts` |
| Content/screenshot protection | `setContentProtection` works | documented no-op on X11 | `setContentProtection` (NSWindowSharingType) | Untested | `screenshot-guard.ts:234` (only excludes linux) |
| Foreground-app activity tracking | koffi + user32/kernel32 | not implemented | **not implemented** | Gap | `foreground-win32.ts`, `os-activity.ts:16` hard-gates `win32` only |
| Auto-update feed | NSIS `.exe`, latest.yml | AppImage, latest-linux.yml | zip (not dmg), latest-mac.yml | Done (CI-verified) | `update-artifact.ts:18-20`, `release.yml:351,636-687` |
| Code signing | Authenticode via `sign-win.cjs`/PFX | unsigned (AppImage/deb) | Developer ID + hardened runtime + notarization | Done (pipeline exists), **Unverified in practice** | `package.json build.mac`, `build/notarize.cjs`, `release.yml:148-163,296-323` |
| Fuses hardening (afterPack) | `.exe` path | ELF path | `.app/Contents/MacOS/<exe>` path | Done | `build/fuses.cjs:27-30` |
| Tray icon | implemented | implemented | implemented (Tray API is cross-platform) | Untested | `tray-controller.ts` (no platform branch found) |
| Dock icon hide when tray-only | N/A (no dock) | N/A | `app.dock.hide()` on close-to-tray / hidden start, `show()` on window show | **Done in source, unit-tested** (was a Gap) | `main-window-lifecycle.ts` `hideDockIfDarwin`/`showDockIfDarwin`; `MACOS_RELEASE_DECISION.md` (section below) §4. Real-Dock behaviour unverified (runbook DESK-01) |
| Window state persistence (position/size/maximized) | `window-state-guard.ts` | same | same (no platform branch) | Untested | `window-state-guard.ts` |
| Sticky notes (always-on-top mini windows) | implemented | implemented | `setVisibleOnAllWorkspaces(true, {visibleOnFullScreen:true})` in the non-desktop-layer branch | **Done in source, unit-tested** (the "gap" was a mis-read); Spaces/full-screen behaviour unverified | `sticky-window.ts` (~l.120), `windows.test.ts`; Appendix B §B.7 |
| Build target / packaging | NSIS, MSIX (Store) | AppImage, deb | dmg, zip (both arches) | Done | `package.json build.{win,appx,linux,mac}` |
| CI build matrix | self-hosted Windows runner | `ubuntu-latest` | `macos-latest` | Done | `release.yml:228-233,399` |
| Local/offline build path | `desktop-build-in-container.sh` | same container | **unsigned test `.app`/`.zip` buildable from Linux** (x64 launches; a Linux-built **arm64** zip has a stale Electron Framework signature and will not launch on Apple silicon). Signed/notarized release still needs macOS/CI | Done (testing only) | `scripts/desktop-build-macos-linux.sh`, `MACOS_LINUX_APP_PACKAGING.md` (DMG cannot be built on Linux — §9.1) |
| Second-source update-integrity check | generic | generic | generic (platform picked via `process.platform`/`process.arch`) | Done | `update-artifact.ts`, `updater.ts:470` `pickDownloadedFile(..., process.platform, process.arch)` |

Net: the large majority of capabilities already have a complete darwin code path; none is verified on real macOS hardware, which is what the hardware runbook is for. Remaining genuine gaps: **foreground-app activity tracking is Windows-only by design** (`os-activity.ts` gates `win32`; a macOS version would need an Accessibility/`NSWorkspace` native binding — not planned).

## Feasibility: what is *not* a blocker (merged from the retired `MACOS_TECHNICAL_FEASIBILITY.md`)

Feasible with low source-code risk and moderate operational risk; the unknowns are operational, not architectural. Not blockers: `koffi` (the only native module) is loaded only on `win32` and ships darwin prebuilds for both arches; the `contextIsolation`/`sandbox` model is platform-neutral;
secure token storage is `electron.safeStorage` (Keychain on macOS — confirm `isEncryptionAvailable()` on a *signed* build, behaviour can differ for unsigned/ad-hoc builds); window chrome, menu, deep links, updater artifact selection, login items and the screen-share picker all have explicit darwin branches; the CI leg and `afterSign` hook already exist.
Questions only the team can answer: Apple Developer Program membership and entity; whether `MAC_CSC_LINK` and the notarization credentials exist (Appendix C); entitlements correctness under hardened runtime (camera/mic/network/JIT — wrong entitlements fail silently, only on macOS, on the core calling feature); and the **first real macOS run** — the single biggest unknown. Risk to Windows/Linux is low if changes stay inside existing `process.platform` seams.

## Risk register (merged from the retired `MACOS_RISK_REGISTER.md`, statuses updated 2026-11-04)

| # | Risk | Impact | Status now |
|---|---|---|---|
| 1 | Signing/notarization credentials never configured; a "release" silently degrades to an unsigned build | High — Gatekeeper blocks all users | **Open (credentials).** The silent-degradation half is fixed: a real release now hard-fails without notarization (`MAC_NOTARIZE_REQUIRED`, `notarize.cjs`; `MACOS_RELEASE_DECISION.md` (section below)) |
| 2 | `safeStorage`/Keychain behaves differently for unsigned vs signed builds → logout on relaunch | High | Open — needs a signed build on hardware |
| 3 | Hardened-runtime entitlements insufficient for camera/mic/network | High (core feature) | Open — review `build/entitlements.mac.plist` on hardware |
| 4 | Dock icon persists after close-to-tray | Low–Medium | **Closed in source** (see parity table) |
| 5 | Sticky notes do not follow across Spaces/full-screen | Low–Medium | **Closed in source** (mis-read); hardware check only |
| 6 | Future native dependency missing an `arm64`/`x64` slice | High if it happens | Latent — none today |
| 7 | Update feed serves `.dmg` where electron-updater needs `.zip` | High if regressed | Mitigated — `release.yml` asserts `latest-mac.yml` lists the zip; `update-artifact.ts` maps darwin→`.zip` |
| 8 | No real-world verification has ever happened | High | **Open** — runbooks: `MACOS_RELEASE_DECISION.md` (section below) (section "Merged record: macOS Real-Hardware Validation Runbook"), `MACOS_RELEASE_DECISION.md` (section below) |
| 9 | Foreground-app activity tracking absent on macOS | Low | Accepted, by design (Windows-only) |
| 10 | No macOS link on the download surfaces | Medium | In progress — the website/web-app download configs reference the unsigned testing zips (`scripts/publish-macos-testing-builds.sh`); a production link needs a real signed artifact |

## Remaining plan (merged from the retired `MACOS_IMPLEMENTATION_ROADMAP.md`, updated)

1. **Prerequisites (operational, no code).** Apple Developer membership; Developer ID Application certificate (`.p12`); notarization credentials (`APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID` or the API-key trio — both read by `build/notarize.cjs`); add `MAC_CSC_LINK` + key password + notarization secrets to the repository secrets (Appendix C); access to one Apple-silicon and one Intel Mac (`macos-latest` runners are Apple silicon).
2. **Verify what exists, before writing new code.** Run the macOS leg (`release.yml` mac job via `build_only`, or `release-macos.yml`) and confirm both arch zips/dmgs build, the notarize hook actually submits (not the skip message), and `fuses.cjs` resolves `.app/Contents/MacOS/<name>`. Then launch on real Macs and work through `MACOS_RELEASE_DECISION.md` (section below) (section "Merged record: macOS Real-Hardware Validation Runbook")
   (Gatekeeper, Keychain/`safeStorage`, traffic lights and title bar, app menu/Cmd+Q, `taskboard://` deep links cold and warm, camera/mic prompts and "Open System Settings" links, LiveKit call with the system screen-share picker, Notification Center, screenshot protection, login item as hidden, sticky restore, auto-update fetching `latest-mac.yml` and the `.zip`). **File each failure against the existing file that owns the behaviour; fix the existing darwin branch in place, do not add abstractions.**
3. **Code gaps:** none outstanding apart from the accepted Windows-only activity tracking.
4. **Distribution.** Confirm the downloads host serves the mac artifacts and `latest-mac.yml` alongside Windows/Linux; add a production macOS link once a real signed artifact exists.
5. **Non-goals.** Do not edit the `win32`/`linux` branches or `build.win`/`build.linux`/`build.appx`; do not restructure `menu.ts`, `title-bar.ts`, `main-window-factory.ts`, `startup.ts`, `media-settings.ts`, `location-settings.ts`, `update-artifact.ts` or `build/fuses.cjs` — fix bugs in place.
6. **Apple silicon vs Intel.** `build.mac.target` lists both `x64` and `arm64` (two single-arch builds, not a universal binary — a universal build is unverified). An x64 build on Apple silicon runs under Rosetta. **Native arm64 must be built on macOS/CI** (a Linux cross-built arm64 package has a stale signature after the fuse flip). Compare both architectures on the same hardware before attributing any behaviour to architecture.

## Explicit non-inferences

This document does not claim or imply that signing, notarization, installation, or launch have
succeeded, because no step in this audit executed a release, built a real mac artifact, or
touched real Apple hardware — by this task's own read-only/no-build/no-deploy constraints. Every
"VERIFIED" row above is verified at the **source/config/CI-script** level only, explicitly labeled
as such; it is not evidence of a working end-to-end release. The one live, non-source check
performed — `gh secret list` — is called out individually wherever it changes a prior "unknown" to
a confirmed "absent."

---

## Appendices

Merged on 2026-11-05 from the former `MACOS_ARCHITECTURE_AUDIT.md` (A), `MACOS_RELEASE_READINESS_AUDIT.md` (B) and `MACOS_SIGNING_CREDENTIALS_ACTION_PLAN.md` (C). Recoverable with `git show 8e2fe50a:Bliss-Work/docs/macos/<FILE>` (the committed versions predate this round's small edits). Section numbers inside each appendix are prefixed with its letter.

## Appendix A — Architecture audit — how macOS is represented in source, build and CI

Scope: `Bliss-Work/apps/desktop` (Electron 42.11.18, electron-vite, electron-builder 26). This
audits how macOS is *already* represented in source/build/CI, as the baseline for closing
remaining gaps (see MACOS_RELEASE_DECISION.md for feasibility, risks and the remaining plan).

### A.1 Process layout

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

### A.2 IPC surface

IPC channels are split by concern across `ipc-auth.ts`, `ipc-meeting.ts`, `ipc-prefs.ts`,
`ipc-sticky-chat.ts`, `ipc-sticky-tasks.ts`, `ipc-system.ts`, `ipc-window-theme.ts`,
`ipc-incoming-call.ts`, validated centrally in `ipc-validators.ts`. None of these files branch on
`process.platform` except `ipc-window-theme.ts` (see below) — the IPC contract itself is already
platform-neutral; only the *native window chrome* side of it differs on macOS.

### A.3 Backend communication / auth / session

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

### A.4 Local storage

`cache.ts`, `sticky-state-io.ts`, `sticky-state.ts`, `notification-prefs.ts`,
`screenshot-protection-prefs.ts`, `locale-pref.ts`, `window-state-guard.ts` all write under
`app.getPath("userData")`, which Electron maps to `~/Library/Application Support/BlissWork` on
macOS automatically. No platform branch needed; the real risk is first-run path resolution
(covered in RISK_REGISTER).

### A.5 Tray, menu, window chrome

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

### A.6 Notifications

`notifier.ts`, `notification-popup.ts`, `notification-raise.ts`, `notification-route.ts`,
`notification-window-state.ts`, `notification-open.ts`, `notification-read-state.ts` use
Electron's cross-platform `Notification` API. macOS requires a signed, Keychain-trusted app and a
registered bundle identifier (`com.blisswork.desktop`, already set in `package.json` `build.appId`)
for native notifications to show reliably — no code gap, but unverified on real macOS.

### A.7 Deep links (`taskboard://`)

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

### A.8 Startup-at-login / single instance

- `bootstrap.ts:37-51`: `app.setLoginItemSettings({ openAtLogin: true, openAsHidden: true, args:
  ["--auto-start"] })`. The comment at line 37-40 explicitly documents macOS behavior
  (`openAsHidden` suppresses the window on macOS; Windows needs the tray-hide workaround instead).
  Already correct for macOS; unverified in practice (LaunchAgent vs login item differences,
  Big Sur+ permission prompts for "Open at Login").
- `index.ts:141`: `app.requestSingleInstanceLock()` — generic Electron API, works identically on
  macOS, no change needed.

### A.9 Calling / media (LiveKit)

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

### A.10 Native modules — koffi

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

### A.11 Security / CSP

- Fuses (`build/fuses.cjs`): computes the packaged executable path per platform at
  lines 27-30, with an explicit darwin branch (`appOutDir/<name>.app/Contents/MacOS/<name>`). Fully
  implemented and already platform-correct.
- `harden.ts`, `screenshot-guard.ts`: `screenshot-guard.ts:234` only special-cases `linux` (content
  protection is a documented no-op under X11); the default `setContentProtection` path is used on
  macOS unmodified — on macOS this API works via `NSWindowSharingType`, so no gap, only unverified.
- CSP/webPreferences are defined once in `main-window-factory.ts` and the other window factories,
  platform-neutral.

### A.12 Build / packaging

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

### A.13 Updater

`updater.ts` is fully platform-generic: generic HTTP feed (`provider: generic`,
`https://communication.rnrtechs.com/downloads`), `update-artifact.ts:18-20` maps
`win32→.exe, darwin→.zip, linux→.appimage` for picking the right manifest entry, and
`update-integrity.ts`'s second-source check is platform-agnostic. CI (release.yml lines 660-687)
already verifies `latest-mac.yml` lists `BlissWork-mac-{arch}.zip` (electron-updater always
auto-updates from the zip on macOS, never the dmg — correctly documented at line 669-670).

### A. Summary

The repository is **substantially macOS-ready already** at the source and CI-workflow level:
menu, title bar, deep links, login items, screen-share picker, updater artifact mapping, fuses,
notarization hook, and CI matrix all have explicit, tested darwin branches. The gap is almost
entirely **operational/verification**, not missing code: no evidence a real signed/notarized
macOS build has ever been produced and run end-to-end, Apple Developer Program enrollment /
signing certs / notarization credentials status is unknown, and a handful of small parity items
(Dock icon hide, foreground-app tracking) are genuinely absent. See
MACOS_RELEASE_DECISION.md (parity table and risk register) for the itemized list.

## Appendix B — Release readiness audit (2026-11-03)

Date: 2026-11-03. Scope: can a macOS build of BlissWork actually be built, signed, notarized,
installed, and run on real hardware today — not whether config exists for it. This independently
re-verifies the 6 prior docs in this directory against source; discrepancies are called out
explicitly (see §7).

### B.1 Signing (code-level verification)

- Identity selection: **implicit/automatic**, not an explicit identity string. `apps/desktop/package.json`'s
  `build.mac` block sets no `identity`; `.github/workflows/release.yml:323`
  (`CSC_IDENTITY_AUTO_DISCOVERY`) is set `true` only when `MAC_CSC_LINK` is non-empty and the run
  is not `build_only`, else `false`. electron-builder resolves the identity from the imported
  keychain cert automatically when auto-discovery is `true`.
- Cert import in CI: yes, via env vars, not a keychain-import step you'd see on a typical
  macOS workflow. `release.yml:296-311` ("Configure macOS signing credentials") writes
  `CSC_LINK` / `CSC_KEY_PASSWORD` into `GITHUB_ENV` from `secrets.MAC_CSC_LINK` /
  `secrets.MAC_CSC_KEY_PASSWORD`, heredoc-style (comment at 301-303 explains why: a multi-line
  base64 blob). electron-builder's own CSC_LINK handling then imports the `.p12` into a
  temporary keychain at build time — this is standard electron-builder behavior, not custom code
  in this repo.
- Team ID: `APPLE_TEAM_ID` is read only by `build/notarize.cjs:11,26,48` (notarization), not by
  the signing step itself — signing derives identity/team from the certificate, notarization
  needs the team ID separately for the `notarytool`/`@electron/notarize` API call.
- Nested binaries/frameworks: not independently verified in this audit. electron-builder signs
  nested frameworks/helpers as part of its own packaging step before `afterSign` runs; no
  BlissWork-specific code intervenes in that signing order. **UNVERIFIED** — no built `.app` exists
  to inspect with `codesign --verify --deep`.
- Final bundle signature verification in the workflow: **not performed**. `release.yml` has no
  `codesign --verify` / `spctl --assess` step for the mac artifact anywhere in the `build` or
  `release` jobs. The workflow verifies file size, magic bytes/icon stamping
  (`scripts/check-release-artifacts.mjs`, `release.yml:342`) and update-manifest presence
  (`release.yml:345-361`), but never asserts the `.dmg`/`.zip` is actually signed, let alone
  notarized. This is a real CI gap, not just an "operational unknown."

### B.2 Notarization (code-level verification)

- Auth methods supported: both. `build/notarize.cjs:26-27` checks
  `APPLE_ID && APPLE_APP_SPECIFIC_PASSWORD && APPLE_TEAM_ID` (password flow) OR
  `APPLE_API_KEY && APPLE_API_KEY_ID && APPLE_API_ISSUER` (ASC API-key flow). Only the
  password-flow vars (`APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`) are wired into
  `release.yml:324-326` as CI secrets — the API-key trio is supported by the script but **has no
  corresponding secret plumbing in the workflow**, so that path is currently dead in CI even
  though the code supports it.
- Submission/polling/timeout: delegated entirely to `@electron/notarize`'s `notarize()` call
  (`notarize.cjs:51`) — this repo has no custom polling, retry, or timeout logic. Whatever
  default timeout/retry behavior ships in the `@electron/notarize` package version pinned in
  `package.json` applies as-is; not independently re-verified against that package's source here.
- Stapling: also delegated to `@electron/notarize`'s `notarize()`, which staples automatically
  after a successful submission (standard `@electron/notarize` behavior since v1+). No separate
  `xcrun stapler staple` call exists in this repo's scripts.
- **Critical finding — failure handling is bimodal, and the two modes are easy to conflate:**
  - **Missing credentials → warn-and-continue, CI stays green.** `notarize.cjs:28-31`:
    ```js
    if (!hasPassword && !hasApiKey) {
      console.log("[notarize] Apple credentials not set — skipping notarization (build stays ad-hoc/unsigned).");
      return;
    }
    ```
    This returns successfully. The `afterSign` hook reports success to electron-builder, electron-builder
    reports success to the `npx electron-builder --publish never` step, and the job proceeds to
    "Verify release artifacts," which checks the update feed/magic-bytes/icon — **not** signature
    or notarization status. `release.yml:148-150,163` only emits a `::warning::` annotation at the
    *preflight* stage, days/weeks before this would bite; a reader skimming the final job's green
    checkmark would not see it. The net result: a release can ship a fully unsigned,
    un-notarized `.dmg`/`.zip` to the public download host while every CI job is green.
  - **Credentials present but the submission itself fails → hard-fail.** `notarize.cjs:51`
    (`await notarize(opts)`) is unguarded by a try/catch; a thrown rejection (bad credentials, Apple
    service error, invalid binary) propagates out of the `afterSign` hook, which electron-builder
    treats as a fatal packaging error, which fails the "Package installers" step
    (`release.yml:313-331`), which fails the whole `build (macos-latest)` job. So once credentials
    are *supplied*, failure is loud; the dangerous state is specifically the *absent-credential*
    state, which is silent by design (documented intent per the comment at `notarize.cjs:6-8`, but
    the downstream consequence — a shippable-looking broken release — is not caught anywhere else
    in the pipeline).
  - This matches Risk #1 already identified (now in `MACOS_RELEASE_DECISION.md`, risk register); this audit confirms it at
    the exact line numbers above rather than taking the prior claim on faith.

### B.3 Secrets / env vars referenced (grepped, names only)

From `.github/workflows/release.yml` (`secrets.*` and mac-relevant `env.*`) and
`build/notarize.cjs`:

- `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD` — Developer ID Application `.p12`, base64 + password.
- `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` — notarization (password flow).
- `APPLE_API_KEY`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` — notarization (ASC API-key flow;
  supported by `notarize.cjs` but **not plumbed into `release.yml`** — see §2).
- Non-mac secrets also referenced in the same workflow (for completeness, not macOS-specific):
  `VPS_HOST`, `VPS_USER`, `VPS_PATH`, `VPS_SSH_KEY`, `ES_USERNAME`, `ES_PASSWORD`,
  `ES_CREDENTIAL_ID`, `ES_TOTP_SECRET`, `TB_GOOGLE_API_KEY`.

`gh secret list` (names only, run read-only, no values fetched or printed) currently returns:

```
VPS_HOST
VPS_PATH
VPS_SSH_KEY
VPS_USER
```

**None of the macOS signing/notarization secrets (`MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD`,
`APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`, or the API-key trio) currently exist in
this repository's secrets.** This is VERIFIED (not inferred) via a live, authenticated `gh secret
list` call — not merely "unknown from repo inspection" as the prior docs phrased it. Given this, a
push to `Prod-Sid` today would build a macOS artifact that is **unsigned and un-notarized**, and
the pipeline would still report green end-to-end per the §2 finding.

### B.4 `build.mac` audit (`apps/desktop/package.json`)

```json
"mac": {
  "target": [{ "target": "dmg", "arch": ["x64","arm64"] }, { "target": "zip", "arch": ["x64","arm64"] }],
  "icon": "build/icon.icns",
  "category": "public.app-category.productivity",
  "hardenedRuntime": true,
  "gatekeeperAssess": false,
  "entitlements": "build/entitlements.mac.plist",
  "entitlementsInherit": "build/entitlements.mac.plist",
  "notarize": false,
  "artifactName": "BlissWork-mac-${arch}.${ext}"
}
```

- Architectures: both `x64` and `arm64` for both targets — a true universal release pair (two
  single-arch builds, not a lipo'd universal binary; electron-builder does not produce a single
  fat `.app` for Electron apps this way, so "universal binary" in the matrix below means "both
  arches published," not one fat binary).
- `hardenedRuntime: true`, `gatekeeperAssess: false` (the latter correctly disables
  electron-builder's own local `spctl` pre-check, which would otherwise fail on an unnotarized
  local build — appropriate for CI where notarization happens in `afterSign` instead).
- `entitlements`/`entitlementsInherit` both point at `build/entitlements.mac.plist`, which exists
  and declares: `allow-jit`, `allow-unsigned-executable-memory`, `disable-library-validation`,
  `allow-dyld-environment-variables`, `device.audio-input`, `device.camera`,
  `personal-information.location`, `network.client`, `network.server`. These look correct for an
  Electron + WebRTC (LiveKit) app per the file's own header comment, but have never been
  exercised against a real notarization submission (`@electron/notarize` would reject missing
  required entitlements, but that rejection path has never fired here, so "Apple accepts these" is
  still unverified in practice, not just in theory).
- Minimum macOS version: **not set** anywhere in `build.mac` (`minimumSystemVersion` is absent).
  electron-builder/Electron's own default floor applies implicitly; no explicit minimum is
  asserted or tested.
- `notarize: false` + `afterSign: "build/notarize.cjs"` + `afterPack: "build/fuses.cjs"` — both
  hooks wired correctly; `notarize: false` is intentional (comment, Appendix A
  §12) so electron-builder's own built-in notarizer doesn't double-run against the custom hook.

### B.5 CI workflow structure relevant to macOS

- `build` job matrix includes `macos-latest` (`release.yml:233`) — a real hosted Apple-silicon
  runner (GitHub's `macos-latest` has been arm64 since 2024), so both `x64` and `arm64` dmg/zip
  targets are cross/native-built from one runner via electron-builder's standard Electron
  cross-arch packaging (Electron ships prebuilt binaries per arch; this is not a from-source
  cross-compile).
  Confirmed to actually run: VERIFIED only in the sense that the trigger and matrix are correctly
  registered at the repo root with no path problem (per this file's own header comment,
  `release.yml:3-11`, documenting a prior root-vs-subdirectory discovery bug and its fix). Whether
  this exact job has produced a successful green run historically was **not checked here** (no
  `gh run list` was executed); this audit is source-only per the read-only scope.
- No signature or notarization status is surfaced in the job summary; only the "Preflight" job's
  `GITHUB_STEP_SUMMARY` table (`release.yml:139-151`) reports secret presence, and only at
  preflight time, not per-job.

### B.6 Procedural validation methods (documentation only — not executed; no built artifact exists)

Run only once a real `.dmg`/`.zip`/`.app` exists from an actual CI or local macOS build:

1. **Signature depth check**: `codesign --verify --deep --strict --verbose=2 BlissWork.app`
   — fails loudly if any nested helper/framework/binary is unsigned or the signature is broken.
2. **Signature detail dump**: `codesign -dv --verbose=4 BlissWork.app` — inspect `Authority=`
   chain (expect `Developer ID Application: <org> (<TEAMID>)` → `Developer ID Certification
   Authority` → `Apple Root CA`), `TeamIdentifier=`, and the `flags=` field (expect
   `runtime` present, confirming hardened runtime was actually applied, not just configured).
3. **Notarization submission (manual re-check)**: `xcrun notarytool submit BlissWork.dmg
   --apple-id <id> --team-id <team> --password <app-specific-password> --wait` — returns `Accepted`
   or `Invalid`; `Invalid` requires pulling the log.
4. **Notarization log on rejection**: `xcrun notarytool log <submission-id> --apple-id <id>
   --team-id <team> --password <password>` — lists the specific entitlement/signing issues Apple's
   service found; essential if §4's entitlements guess turns out wrong in practice.
5. **Staple check**: `xcrun stapler validate BlissWork.app` (or `.dmg`) — confirms the notarization
   ticket is embedded so Gatekeeper can verify offline (no network needed on the end-user machine).
6. **Gatekeeper assessment**: `spctl --assess --type execute --verbose=4 BlissWork.app` — expect
   `accepted` and `source=Notarized Developer ID`; any other `source=` value (e.g. `Unnotarized
   Developer ID`, `no usable signature`) means an end user will see the Gatekeeper block dialog.
7. Run 1–2 and 6 on the `.app` extracted from the `.dmg`, not the `.dmg` wrapper itself, for the
   most accurate signature/runtime read; run 3–5 against the `.dmg` (or `.zip`) that was actually
   submitted for notarization, since notarization tickets are associated with that specific
   uploaded file's hash.

### B.7 Discrepancies found vs. the 6 prior docs (independent re-verification)

- **The "sticky notes don't float across Spaces" gap claimed in the early risk register (#5) and
  parity matrix (row 28) — both now merged into `MACOS_RELEASE_DECISION.md` with the corrected status — is FACTUALLY INCORRECT as of current source.**
  `apps/desktop/src/main/sticky-window.ts:120-123` already calls:
  ```js
  win.setVisibleOnAllWorkspaces(true, {
    visibleOnFullScreen: true,
    skipTransformProcessType: true,
  });
  ```
  in the non-`onDesktopLayer` branch (i.e. the branch macOS takes — `onDesktopLayer` is
  `process.platform === "win32"` only, `sticky-window.ts:42`). It is also asserted by
  `apps/desktop/src/main/windows.test.ts:32-33,111`. The prior docs' own stated method ("no
  `setVisibleOnAllWorkspaces` call found") does not match a direct grep of current `src/main/`.
  This audit treats the sticky-notes gap as **already resolved in source, unverified on real
  hardware** — not an open implementation gap. (At audit time only the Dock-hide gap remained as real
  implementation work; it has since been implemented — `MACOS_RELEASE_DECISION.md` (section below) §4.)
- The Dock-icon-hide gap (`app.dock.hide()`/`show()` absent from `tray-controller.ts` and all of
  `src/main`) was CONFIRMED accurate by this audit's own grep — this one prior claim held (since fixed: `MACOS_RELEASE_DECISION.md` (section below) §4).
- The claim that CI secret status is "unknown from repo inspection alone" (prior
  Appendix A §A.12) is now VERIFIED, not merely assumed: a live `gh secret list`
  shows none of the mac signing/notarization secrets exist. This sharpens the prior docs' honest
  "unknown" into a confirmed "absent."
- No other factual discrepancies were found in this pass; the remaining claims in the 6 prior docs
  (menu, deep links, login items, screen-share picker, fuses, build.mac shape, workflow structure)
  were spot-checked against the cited files/lines and matched.

## Appendix C — Signing and notarization action plan for the Apple Developer account owner

This is an actionable checklist for whoever holds (or will hold) the Apple
Developer account for BlissWork. It does not contain any real credential
values. The point-in-time audit it builds on is merged into the reference section at the end; `MACOS_RELEASE_DECISION.md` (section below) describes the code
change that now makes these credentials *mandatory* for a real release (a
release without them will fail the build instead of shipping unsigned).

### C.1 Apple Developer Program enrollment

- [ ] Confirm (or create) an Apple Developer Program membership ($99/year)
      for the account that will own the BlissWork Developer ID.
- [ ] Decide whether this is an individual or an Organization enrollment —
      an Organization enrollment requires a D-U-N-S number and takes longer;
      start this early if not already done.

### C.2 Developer ID Application certificate

- [ ] In Xcode or the Apple Developer portal (Certificates, Identifiers &
      Profiles → Certificates), create a **Developer ID Application**
      certificate (NOT "Apple Distribution" or "Mac App Store" — those are
      for the App Store, not a direct-download `.dmg`).
- [ ] Export it as a `.p12` file with a password, from the keychain where it
      was generated. Keep the exported `.p12` and its password somewhere
      only the release-secrets owner controls (a password manager, not a
      repo, not Slack).
- [ ] Record the certificate's expiry date and set a renewal reminder —
      Developer ID certs are typically valid 5 years, but letting one lapse
      silently breaks every future signed release.

### C.3 Team ID

- [ ] Look up the 10-character Team ID at the Apple Developer portal
      (Membership details page, or `developer.apple.com/account` →
      Membership).

### C.4 Notarization credentials (pick ONE of these two methods)

#### Option A — Apple ID + app-specific password (what the code already defaults to)

- [ ] Generate an app-specific password at https://appleid.apple.com/
      (Sign-In and Security → App-Specific Passwords). This is NOT the
      Apple ID's normal login password.
- [ ] Note which Apple ID email this belongs to.

#### Option B — App Store Connect API key

- [ ] In App Store Connect (Users and Access → Integrations → Keys), create
      an API key with at least the "Developer" role.
- [ ] Download the `.p8` key file ONCE (Apple only allows this once) and
      store it securely.
- [ ] Record the Key ID and Issuer ID shown next to it.
- [ ] `apps/desktop/build/notarize.cjs` already supports this path
      (`APPLE_API_KEY` / `APPLE_API_KEY_ID` / `APPLE_API_ISSUER`), but as of
      this writing no GitHub secrets or workflow env wiring exist for it —
      if Option B is chosen over Option A, the workflow's `build` job env
      block (the "Package installers" step) needs the three `APPLE_API_*`
      vars added alongside the existing `APPLE_ID`/`APPLE_APP_SPECIFIC_
      PASSWORD`/`APPLE_TEAM_ID` ones. That wiring is NOT part of this task
      and was intentionally left out to keep this change minimal — flag it
      back to engineering if Option B is the chosen path.

### C.5 Add the GitHub repository secrets

Go to the repository's **Settings → Secrets and variables → Actions** and
add exactly these names (case-sensitive; these are the names the code and
workflow already reference — do not invent alternatives):

| Secret name | Value |
|---|---|
| `MAC_CSC_LINK` | base64 of the Developer ID Application `.p12` from step 2 (`base64 -i cert.p12 \| pbcopy` on macOS) |
| `MAC_CSC_KEY_PASSWORD` | the `.p12` export password from step 2 |
| `APPLE_ID` | the Apple ID email from step 4A |
| `APPLE_APP_SPECIFIC_PASSWORD` | the app-specific password from step 4A |
| `APPLE_TEAM_ID` | the Team ID from step 3 |

(If Option B was chosen instead, see the note in step 4 — those three
secrets plus the workflow wiring are additional work outside this plan.)

### C.6 Verify without spending a real release

- [ ] Trigger the workflow manually via `workflow_dispatch` with
      `build_only: true`. This builds all platforms, including mac, and
      uploads them as inspectable workflow artifacts — it does NOT sign,
      notarize, or publish (and, per the hardening in this change set, does
      NOT require `MAC_NOTARIZE_REQUIRED`, so it still works even before
      these secrets are added).
- [ ] Once the secrets above are added, trigger a real release (push to
      `Prod-Sid`, or a `v*` tag) and confirm the `build (macos-latest)` job's
      "Package installers" step logs `[notarize] submitting ... to Apple`
      and `[notarize] done`.
- [ ] On an actual Mac, download the published `.dmg`/`.zip` from
      `https://communication.rnrtechs.com/downloads/` and confirm Gatekeeper
      opens it without the "cannot be opened because it is from an
      unidentified developer" warning (`spctl -a -vvv -t install
      BlissWork.app` should report `accepted` and `source=Notarized
      Developer ID`).

### C.7 Ongoing

- [ ] Track the Developer ID certificate's expiry (step 2) and the
      app-specific password / API key's validity; rotate before they lapse.
- [ ] If the app-specific password or API key is ever rotated or revoked,
      update the corresponding GitHub secret promptly — a real release will
      now hard-fail (by design, see `MACOS_RELEASE_DECISION.md` (section below))
      rather than silently ship unsigned, which is the intended outcome but
      will block releases until fixed.

No real secret values appear anywhere in this file.

### C. Reference: the secrets the workflow reads (merged from the retired credentials checklist)

Current state per live `gh secret list` (names only):

```
VPS_HOST       (present — unrelated to macOS)
VPS_PATH       (present — unrelated to macOS)
VPS_SSH_KEY    (present — unrelated to macOS)
VPS_USER       (present — unrelated to macOS)
```

Required for macOS signing + notarization — **all currently ABSENT**:

| Secret | Purpose | Referenced at |
|---|---|---|
| `MAC_CSC_LINK` | Base64 of the Developer ID Application `.p12` | `release.yml:131,148,163,248,297-311,323` |
| `MAC_CSC_KEY_PASSWORD` | Password protecting that `.p12` | `release.yml:300,308-310` |
| `APPLE_ID` | Apple ID email for notarization (password flow) | `release.yml:132,149,324`, `notarize.cjs:9,26,46` |
| `APPLE_APP_SPECIFIC_PASSWORD` | App-specific password generated at appleid.apple.com | `release.yml:325`, `notarize.cjs:10,26,47` |
| `APPLE_TEAM_ID` | 10-char Apple Developer Team ID | `release.yml:326`, `notarize.cjs:11,26,48` |

Optional alternative (ASC API key flow) — supported in code, **not wired into the workflow at all**
(would need new `env:`/`secrets.` lines added to `release.yml`'s "Package installers" step before
it can be used in CI):

| Env var (code-level only, no matching GH secret today) | Purpose |
|---|---|
| `APPLE_API_KEY` | ASC API key contents |
| `APPLE_API_KEY_ID` | ASC API key ID |
| `APPLE_API_ISSUER` | ASC API issuer ID |

**Last live check (2026-11-03, `gh secret list`, names only):** the repository held `VPS_HOST`, `VPS_PATH`, `VPS_SSH_KEY`, `VPS_USER` and **none** of the five macOS secrets above. Account-level facts (Developer Program enrolment, Developer ID certificate and
its private key, Team ID, an App Store Connect API key) are **UNVERIFIED** — they cannot be seen from a repository. `gh secret list` shows names and update times only; Actions secrets are write-only, so presence is all that can ever be checked.
Line numbers above were accurate on 2026-11-03 and have drifted; search `release.yml` / `notarize.cjs` for the names.


---

## Merged record: macOS Apple Silicon release runbook

> **Former file:** `docs/macos/MACOS_ARM64_RELEASE_RUNBOOK.md` (last modified 2026-11-26, SHA-256 `2ffe300b018dcbbc…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/macos/MACOS_HARDWARE_VALIDATION_RUNBOOK.md` | [macOS Real-Hardware Validation Runbook](#merged-record-macos-real-hardware-validation-runbook) | `a152636645c88448` |


One Electron codebase; the arm64 Mac build is a separate workflow and a separate
electron-builder config. Windows/Linux (`release.yml`, `package.json` `build`) are not
touched by any of it.

This is the GitHub Actions path. For running the identical sign+notarize+publish sequence
locally on a real Mac — no Actions, no VPS build step — see `docs/DESKTOP_RELEASE.md` section
F ("macOS — local Mac release", `make desktop-release-macos-local`). Both paths share
`apps/desktop/build/notarize.cjs`, `electron-builder.mac-arm64.cjs` and
`scripts/verify-macos-release.mjs`, so a fix to one applies to both.

| Piece | File |
|---|---|
| Workflow (manual dispatch, nothing publishes) | `.github/workflows/release-macos.yml` |
| arm64-only builder config (= `package.json` `build` + 2 mac overrides) | `apps/desktop/electron-builder.mac-arm64.cjs` |
| Fuse flip + ad-hoc re-seal on arm64 | `apps/desktop/build/fuses.cjs` |
| Notarization hook (fail-closed with `MAC_NOTARIZE_REQUIRED`) | `apps/desktop/build/notarize.cjs` |
| Release gate (arch, plist, ASAR, fuses, manifest, codesign/spctl/stapler) | `scripts/verify-macos-release.mjs` |

### Prerequisites (none can be satisfied from the repo)

1. Apple Developer Program membership and a **Developer ID Application** certificate.
2. Five repository secrets, set in GitHub (never in files):
   `MAC_CSC_LINK` (base64 `.p12`), `MAC_CSC_KEY_PASSWORD`, `APPLE_ID`,
   `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`. `gh secret list` showed only the four
   `VPS_*` secrets on 2026-11-04.
3. Apple Silicon hardware for the checklist below. Linux inspection is not a substitute for
   Gatekeeper, notarization or runtime testing.

### Running it

1. **Actions → Release macOS (Apple Silicon) → Run workflow, `mode=validate`.** No secrets are
   read. The build is unsigned but must still pass `codesign --verify --deep --strict`,
   because the app is re-sealed ad hoc after the fuse flip. Expect a green run before
   spending a notarization.
2. `mode=release` with `version=X.Y.Z` (the version the Windows/Linux release uses).
   Missing credentials fail the run immediately and by name.
3. Read the job summary. Every line must be PASS. A **BLOCKED** line means that check did not
   run; it is not a pass.
4. Download `installers-macos-arm64-release`, then publish by hand:
   `bash Bliss-Work/scripts/publish-desktop.sh <dir>` (it now also copies `BlissWork-mac-*.zip`,
   which is what `latest-mac.yml` points at).

### Why the order is what it is

`afterPack` (fuses.cjs) → Developer ID signing of every nested binary → `afterSign`
(notarize.cjs, which also staples) → zip/dmg. Flipping a fuse rewrites a page of the
Electron Framework and invalidates its signature; Apple Silicon kills a binary whose
signature no longer matches. Developer ID signing re-seals it. An unsigned build has no such
pass, so fuses.cjs re-applies the ad-hoc signature (macOS hosts only — a Linux build of the
arm64 target prints a warning and **will not launch**).

### Decisions that are yours

- **Intel Macs.** The arm64 workflow publishes an arm64-only `latest-mac.yml`. An Intel Mac
  asks the feed for a non-arm64 zip, finds none, and stops updating. Dropping Intel is a
  product decision; until it is made, the existing x64 files on the server stay untouched.
- **release.yml's unsigned mac leg** still builds both arches. Remove it only after a
  notarized build here has passed hardware validation.
- **release.yml latent bug:** its packaging step never exports `MAC_CSC_KEY_PASSWORD`, but
  `notarize.cjs` requires it when `MAC_NOTARIZE_REQUIRED=true`; once that variable is
  committed the mac leg would fail even with every secret set. `release-macos.yml` exports it.

### Hardware checklist (not executed — no Mac was available)

Run on a clean macOS 13, 14, 15 and the newest release, Apple Silicon, with the downloaded
(quarantined) dmg **and** zip.

- Gatekeeper opens it with no override; `spctl -a -vv` says *Notarized Developer ID*.
- Activity Monitor → Kind = **Apple** (not Intel).
- First launch: camera/mic prompts; deny, then re-enable from System Settings; the in-app
  deep link opens the right pane.
- **Login item (new behaviour):** first launch registers once; reboot → app starts hidden in
  the tray with no window; remove it in System Settings → relaunch the app → it stays removed.
- **Notifications (needs the signed build):** message and call notifications appear in the
  foreground, minimised and tray-only; clicking routes correctly; deny in System Settings and
  confirm `[notifier] OS notification failed:` in the log.
- **Auto-update:** install N-1 (signed), publish N, confirm update → relaunch lands on N. Repeat
  with the **x64** build under Rosetta: it should land on the arm64 build.
- **Screen share:** macOS 15+ shows the system picker; macOS 13/14 shares the primary display
  with no choice (Electron's `useSystemPicker` is 15+ only); Screen Recording denial and recovery.
- **Sticky notes:** above other windows and fullscreen apps, across Spaces and displays, after
  display changes and reboot. They float above everything; Windows places them on the desktop layer.
- Calls: 1:1 and group, device switching, echo/noise suppression (never measured on macOS).
- Files: upload, download, open, save dialog, drag-and-drop.
- Dock hides on close-to-tray and returns when a window shows; Cmd+Q quits; `taskboard://` cold and warm.

### Known limitations

- `setContentProtection` is not honoured by ScreenCaptureKit-based capture on current macOS
  (Electron documents this): deterrence only. See `docs/SECURITY.md` §8.
- Minimum macOS is 12 (Electron 42; Electron 44 raises it to 13).
- Idle/foreground-app tracking is Windows-only; Mac uses the renderer's own accounting.


---

### Merged record: macOS Real-Hardware Validation Runbook

> **Former file:** `docs/macos/MACOS_HARDWARE_VALIDATION_RUNBOOK.md` (last modified 2026-11-12, SHA-256 `a152636645c88448…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

All rows are **TO BE EXECUTED**. Nothing in this document has been run; no claim of pass/fail is
made anywhere below. This requires a real signed+notarized build (see
`MACOS_RELEASE_DECISION.md` Appendix C) and real Apple hardware — it cannot be executed from
this Linux environment.

#### Gatekeeper / notarization procedural checks (run once a real artifact exists)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| GK-01 | Signed `.app` extracted from a CI-built `.dmg` | `codesign --verify --deep --strict --verbose=2 BlissWork.app` | Exits 0, no "code object is not signed" / "invalid signature" | TBD | TBD | attach terminal output |
| GK-02 | Same | `codesign -dv --verbose=4 BlissWork.app` | `Authority=Developer ID Application: <org> (<team>)`; `flags=...runtime` present | TBD | TBD | attach terminal output |
| GK-03 | Notarization creds configured, build produced via CI | `xcrun notarytool submit BlissWork.dmg --apple-id <id> --team-id <team> --password <pwd> --wait` | `status: Accepted` | TBD | TBD | attach submission ID + status |
| GK-04 | GK-03 ran | If not Accepted: `xcrun notarytool log <submission-id> ...` | Log identifies the specific rejected entitlement/signature issue | TBD | TBD | attach log |
| GK-05 | GK-03 Accepted | `xcrun stapler validate BlissWork.app` (and/or the `.dmg`) | "The validate action worked!" | TBD | TBD | attach output |
| GK-06 | Fresh macOS VM/machine, never opened this app, no network required | `spctl --assess --type execute --verbose=4 BlissWork.app` | `accepted`, `source=Notarized Developer ID` | TBD | TBD | attach output |

#### Install & first-run

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| INS-01 | `.dmg` downloaded from `https://communication.rnrtechs.com/downloads` on real hardware | Double-click `.dmg`, drag `.app` to `/Applications` | Standard Finder drag-install UI, no corruption warning | TBD | TBD | screenshot |
| INS-02 | Installed from INS-01, first launch | Open from `/Applications` (not from the mounted dmg) | App opens without a Gatekeeper "cannot be opened because it is from an unidentified developer" dialog | TBD | TBD | screenshot |
| INS-03 | Same | Observe whether macOS shows the one-time "first launch of a downloaded app" confirm dialog (expected even for notarized apps per Apple's current policy) vs. the Gatekeeper block | Confirm dialog only, not a block | TBD | TBD | screenshot |
| INS-04 | Same | Check `~/Library/Application Support/BlissWork` is created and writable | Directory exists with expected subfolders (`userData`) | TBD | TBD | `ls -la` output |
| INS-05 | Same | Check `safeStorage.isEncryptionAvailable()` behavior (via app log / session persistence across relaunch) | Returns true on a real signed, Keychain-trusted build; session survives relaunch | TBD | TBD | app log excerpt |

#### Lifecycle / window chrome

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| LC-01 | App running | Check title bar: traffic lights positioned per `main-window-factory.ts` `trafficLightPosition` | Traffic lights sit correctly, not overlapping app content | TBD | TBD | screenshot |
| LC-02 | App running | Toggle app theme (light/dark) | Overlay/traffic-light appearance updates via `ipc-window-theme.ts` | TBD | TBD | screenshot before/after |
| LC-03 | App running | `Cmd+Q` | App quits (menu.ts `isMac` Cmd+Q binding) | TBD | TBD | — |
| LC-04 | App running | Click the red close button | Per current close-to-tray/quit design — confirm actual behavior matches intended default | TBD | TBD | — |
| LC-05 | App quit via Dock "Quit" vs. window close | Compare both | Behavior and tray/dock state consistent with design intent | TBD | TBD | screenshot |

#### Deep links

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| DL-01 | App installed, NOT running | Open a `taskboard://...` link from Safari/Mail while app is cold | App launches and routes to the correct view (`deep-link-cold-start.ts`) | TBD | TBD | screenshot |
| DL-02 | App already running | Open a `taskboard://...` link | Existing window is focused and routed, no second instance | TBD | TBD | screenshot |
| DL-03 | — | Verify registration: `Info.plist` inside the packaged `.app` lists `CFBundleURLTypes` for scheme `taskboard`/`BlissWork` | `plutil -p BlissWork.app/Contents/Info.plist \| grep -A5 CFBundleURLTypes` shows the scheme | TBD | TBD | plutil output |

#### Permissions (TCC)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| PERM-01 | Fresh install, camera never granted | Start/join a call | macOS camera permission prompt appears with the `NSCameraUsageDescription` string from `package.json` | TBD | TBD | screenshot of prompt text |
| PERM-02 | Same for mic | Start/join a call | Mic prompt appears with `NSMicrophoneUsageDescription` text | TBD | TBD | screenshot |
| PERM-03 | Share location in chat | Trigger location share | Location prompt appears with `NSLocationWhenInUseUsageDescription` text | TBD | TBD | screenshot |
| PERM-04 | Camera/mic denied at OS level (System Settings → Privacy) | Attempt a call | App detects denial and deep-links to `x-apple.systempreferences:` per `media-settings.ts`/`location-settings.ts` rather than silently failing | TBD | TBD | screenshot |
| PERM-05 | Screen share | Trigger screen share during a call | macOS native picker (`useSystemPicker: true` path, `startup.ts`) appears, not a custom in-app picker | TBD | TBD | screenshot |

#### Calling / media (LiveKit)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| CALL-01 | Two parties, one on real macOS hardware, one on another platform | Place a 1:1 call | Audio/video connects both directions | TBD | TBD | — |
| CALL-02 | Same | Screen share from the macOS side | Remote party sees the shared screen | TBD | TBD | — |
| CALL-03 | macOS party | Mic noise suppression toggle | Verify setting is applied (per memory note, real browser/engine testing is needed to measure NS meaningfully — a synthetic check is not sufficient) | TBD | TBD | — |

#### Desktop-specific behavior (Dock / Tray / Spaces / fullscreen)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| DESK-01 | App running, tray icon present | Close main window | **Known gap**: Dock icon remains visible even in tray-only mode (no `app.dock.hide()` in source) — confirm this is actually what happens on hardware | Matches known gap: Dock icon stays | TBD | TBD | screenshot |
| DESK-02 | A sticky note open | Switch to a different Space (Mission Control) | Sticky note follows — `setVisibleOnAllWorkspaces(true, {visibleOnFullScreen:true, skipTransformProcessType:true})` is present in source (`sticky-window.ts:120`); this test confirms it actually works on real macOS, since it has never been run on hardware | Sticky note visible on the new Space | TBD | TBD | screenshot on both spaces |
| DESK-03 | A sticky note open, another app fullscreened | Enter fullscreen on another app | Sticky note still floats above the fullscreen app (`visibleOnFullScreen: true`) | TBD | TBD | screenshot |
| DESK-04 | App set to "open at login" | Reboot | App launches hidden (`openAsHidden: true`, `bootstrap.ts`), no visible window flash, Dock icon behavior per DESK-01 | TBD | TBD | screenshot/video |
| DESK-05 | App running | Check `~/Library/LaunchAgents` or System Settings → Login Items for the entry macOS creates for `setLoginItemSettings` | Entry present and matches app identity | TBD | TBD | screenshot |

#### Updates

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| UPD-01 | Older signed mac build installed, newer version published to the feed | Launch app, wait for update check | App detects update via `latest-mac.yml`, downloads the `.zip` (never the `.dmg` — confirmed by code at `update-artifact.ts:19`) | TBD | TBD | app log |
| UPD-02 | Update downloaded | Apply update | App relaunches on new version without manual reinstall | TBD | TBD | version string before/after |
| UPD-03 | — | Confirm `update-integrity.ts`'s second-source hash check passes against the live `SHA256SUMS.txt` | Passes | TBD | TBD | app log |

#### Notes for whoever executes this runbook

- Run the Gatekeeper section (GK-01..06) on a machine that has **never** had this app's identity
  manually trusted (e.g. a clean VM or a second machine) — testing on the build machine itself can
  mask a Gatekeeper failure because local dev trust/exceptions may already be in place.
- Capture `sw_vers` (macOS version) and `uname -m` (arch) for every row — this app ships both
  `x64` and `arm64`, and some failures may be arch-specific (e.g. Rosetta-related).
- File results back into this table in place (replace "TBD" per cell) rather than creating a
  parallel results document, so the procedure and the evidence stay next to each other.


---

## Merged record: macOS Release Security Hardening — 2026-11-03

> **Former file:** `docs/macos/MACOS_RELEASE_SECURITY_HARDENING.md` (last modified 2026-11-12, SHA-256 `7e72d7e7e66af5a4…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

This records a focused fix for one confirmed finding from
`MACOS_RELEASE_DECISION.md` Appendix B: the mac release path could report success
while shipping an unsigned/unnotarized artifact. It also adds the one
confirmed functional gap from that audit (no Dock hide/show for tray-only
mode). No other findings in the prior audits were touched.

### Root cause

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

### What changed

#### 1. `apps/desktop/build/notarize.cjs`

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

#### 2. `.github/workflows/release.yml`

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

#### 3. Before / after CI behavior

| Scenario | Before | After |
|---|---|---|
| Real release, mac secrets absent | Build "succeeds", ships unsigned/unnotarized `.dmg`/`.zip`; only a `::warning::` at preflight | `build (macos-latest)` job fails at "Package installers"; nothing is published for mac (the `release` job's existing per-platform coverage logic ships the other platforms and marks mac `❌ build failed`) |
| Real release, mac secrets present and valid | Signs + notarizes, succeeds | Unchanged — signs + notarizes, succeeds |
| `build_only` dispatch, mac secrets absent | Unsigned artifact produced for inspection | Unchanged — unsigned artifact produced for inspection |

#### 4. Dock visibility for tray-only mode (`apps/desktop/src/main/main-window-lifecycle.ts`)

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

### Files touched

- `Bliss-Work/apps/desktop/build/notarize.cjs` — hard-fail gate
- `.github/workflows/release.yml` — sets the gate on the mac package step
- `Bliss-Work/apps/desktop/src/main/main-window-lifecycle.ts` — Dock hide/show
- `Bliss-Work/apps/desktop/src/main/main-window-lifecycle.test.ts` — new test
- `Bliss-Work/apps/desktop/build/notarize.test.mjs` — new test

### What was NOT changed

- The `preflight` job's soft `::warning::` was left in place as an early,
  human-readable heads-up; the hard enforcement now happens at package time
  per the task's instruction ("the real failure needs to happen at build/
  package time, not just a soft warning"), so duplicating a hard fail at
  preflight was avoided to keep the diff minimal.
- No dependency or lockfile changes.
- No Windows/Linux code paths.
- No real build, release, or publish was run.

### Follow-up review findings (2026-11-04): M-1 and M-2

A subsequent read-only review of the gate above raised two Medium findings,
both now resolved in `Bliss-Work/apps/desktop/build/notarize.cjs`.

#### M-1 — case-sensitive exact-string match on `MAC_NOTARIZE_REQUIRED`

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

#### M-2 — no fail-fast, name-the-missing-variable validation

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

#### Files touched (this follow-up)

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
