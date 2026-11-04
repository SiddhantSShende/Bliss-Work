# macOS Feature Parity Matrix

Status key: **Done** = implemented and darwin-correct in source today. **Untested** = code path
exists for darwin but has apparently never run on real macOS hardware/CI output. **Gap** = no
darwin-specific handling exists and behavior would be wrong/missing on macOS without it.
**N/A** = feature doesn't apply to macOS.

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
| Dock icon hide when tray-only | N/A (no dock) | N/A | **not implemented** — macOS always shows a Dock icon even when "hidden to tray" | Gap | no `app.dock.hide()` call found anywhere in `src/main` |
| Window state persistence (position/size/maximized) | `window-state-guard.ts` | same | same (no platform branch) | Untested | `window-state-guard.ts` |
| Sticky notes (always-on-top mini windows) | implemented | implemented | should work unmodified — Electron `alwaysOnTop` is cross-platform, but macOS has per-Space/"all desktops" nuances not addressed | Gap (edge case) | `sticky-window.ts`, `sticky-manager.ts` — no macOS `visibleOnAllWorkspaces` call found |
| Build target / packaging | NSIS, MSIX (Store) | AppImage, deb | dmg, zip (both arches) | Done | `package.json build.{win,appx,linux,mac}` |
| CI build matrix | self-hosted Windows runner | `ubuntu-latest` | `macos-latest` | Done | `release.yml:228-233,399` |
| Local/offline build path | `desktop-build-in-container.sh` | same container | **intentionally unsupported** (Apple requires real macOS hardware) | N/A by design | `Makefile:179-180,955-956,993-995` |
| Second-source update-integrity check | generic | generic | generic (platform picked via `process.platform`/`process.arch`) | Done | `update-artifact.ts`, `updater.ts:470` `pickDownloadedFile(..., process.platform, process.arch)` |

## Net assessment

Of the ~22 tracked capabilities, **13 already have a complete darwin code path** (menu, deep
links, single-instance, settings deep-links, fuses, updater artifact mapping, signing/notarize
pipeline, CI matrix). None of those are verified to have actually run successfully on real macOS
hardware — that verification work, not new feature code, is the bulk of
MACOS_IMPLEMENTATION_ROADMAP.md's Phase 1. Only **3 genuine code gaps** exist: Dock icon hiding
for tray-only mode, foreground-app activity tracking (platform-limited by design — acceptable to
leave as Windows-only), and explicit `visibleOnAllWorkspaces` handling for sticky notes across
macOS Spaces.
