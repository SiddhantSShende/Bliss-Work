# macOS Apple Silicon release runbook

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

## Prerequisites (none can be satisfied from the repo)

1. Apple Developer Program membership and a **Developer ID Application** certificate.
2. Five repository secrets, set in GitHub (never in files):
   `MAC_CSC_LINK` (base64 `.p12`), `MAC_CSC_KEY_PASSWORD`, `APPLE_ID`,
   `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`. `gh secret list` showed only the four
   `VPS_*` secrets on 2026-11-04.
3. Apple Silicon hardware for the checklist below. Linux inspection is not a substitute for
   Gatekeeper, notarization or runtime testing.

## Running it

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

## Why the order is what it is

`afterPack` (fuses.cjs) → Developer ID signing of every nested binary → `afterSign`
(notarize.cjs, which also staples) → zip/dmg. Flipping a fuse rewrites a page of the
Electron Framework and invalidates its signature; Apple Silicon kills a binary whose
signature no longer matches. Developer ID signing re-seals it. An unsigned build has no such
pass, so fuses.cjs re-applies the ad-hoc signature (macOS hosts only — a Linux build of the
arm64 target prints a warning and **will not launch**).

## Decisions that are yours

- **Intel Macs.** The arm64 workflow publishes an arm64-only `latest-mac.yml`. An Intel Mac
  asks the feed for a non-arm64 zip, finds none, and stops updating. Dropping Intel is a
  product decision; until it is made, the existing x64 files on the server stay untouched.
- **release.yml's unsigned mac leg** still builds both arches. Remove it only after a
  notarized build here has passed hardware validation.
- **release.yml latent bug:** its packaging step never exports `MAC_CSC_KEY_PASSWORD`, but
  `notarize.cjs` requires it when `MAC_NOTARIZE_REQUIRED=true`; once that variable is
  committed the mac leg would fail even with every secret set. `release-macos.yml` exports it.

## Hardware checklist (not executed — no Mac was available)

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

## Known limitations

- `setContentProtection` is not honoured by ScreenCaptureKit-based capture on current macOS
  (Electron documents this): deterrence only. See `docs/SECURITY.md` §8.
- Minimum macOS is 12 (Electron 42; Electron 44 raises it to 13).
- Idle/foreground-app tracking is Windows-only; Mac uses the renderer's own accounting.
