# macOS Real-Hardware Validation Runbook

All rows are **TO BE EXECUTED**. Nothing in this document has been run; no claim of pass/fail is
made anywhere below. This requires a real signed+notarized build (see
`MACOS_SIGNING_CREDENTIALS_CHECKLIST.md`) and real Apple hardware — it cannot be executed from
this Linux environment.

## Gatekeeper / notarization procedural checks (run once a real artifact exists)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| GK-01 | Signed `.app` extracted from a CI-built `.dmg` | `codesign --verify --deep --strict --verbose=2 BlissWork.app` | Exits 0, no "code object is not signed" / "invalid signature" | TBD | TBD | attach terminal output |
| GK-02 | Same | `codesign -dv --verbose=4 BlissWork.app` | `Authority=Developer ID Application: <org> (<team>)`; `flags=...runtime` present | TBD | TBD | attach terminal output |
| GK-03 | Notarization creds configured, build produced via CI | `xcrun notarytool submit BlissWork.dmg --apple-id <id> --team-id <team> --password <pwd> --wait` | `status: Accepted` | TBD | TBD | attach submission ID + status |
| GK-04 | GK-03 ran | If not Accepted: `xcrun notarytool log <submission-id> ...` | Log identifies the specific rejected entitlement/signature issue | TBD | TBD | attach log |
| GK-05 | GK-03 Accepted | `xcrun stapler validate BlissWork.app` (and/or the `.dmg`) | "The validate action worked!" | TBD | TBD | attach output |
| GK-06 | Fresh macOS VM/machine, never opened this app, no network required | `spctl --assess --type execute --verbose=4 BlissWork.app` | `accepted`, `source=Notarized Developer ID` | TBD | TBD | attach output |

## Install & first-run

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| INS-01 | `.dmg` downloaded from `https://communication.rnrtechs.com/downloads` on real hardware | Double-click `.dmg`, drag `.app` to `/Applications` | Standard Finder drag-install UI, no corruption warning | TBD | TBD | screenshot |
| INS-02 | Installed from INS-01, first launch | Open from `/Applications` (not from the mounted dmg) | App opens without a Gatekeeper "cannot be opened because it is from an unidentified developer" dialog | TBD | TBD | screenshot |
| INS-03 | Same | Observe whether macOS shows the one-time "first launch of a downloaded app" confirm dialog (expected even for notarized apps per Apple's current policy) vs. the Gatekeeper block | Confirm dialog only, not a block | TBD | TBD | screenshot |
| INS-04 | Same | Check `~/Library/Application Support/BlissWork` is created and writable | Directory exists with expected subfolders (`userData`) | TBD | TBD | `ls -la` output |
| INS-05 | Same | Check `safeStorage.isEncryptionAvailable()` behavior (via app log / session persistence across relaunch) | Returns true on a real signed, Keychain-trusted build; session survives relaunch | TBD | TBD | app log excerpt |

## Lifecycle / window chrome

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| LC-01 | App running | Check title bar: traffic lights positioned per `main-window-factory.ts` `trafficLightPosition` | Traffic lights sit correctly, not overlapping app content | TBD | TBD | screenshot |
| LC-02 | App running | Toggle app theme (light/dark) | Overlay/traffic-light appearance updates via `ipc-window-theme.ts` | TBD | TBD | screenshot before/after |
| LC-03 | App running | `Cmd+Q` | App quits (menu.ts `isMac` Cmd+Q binding) | TBD | TBD | — |
| LC-04 | App running | Click the red close button | Per current close-to-tray/quit design — confirm actual behavior matches intended default | TBD | TBD | — |
| LC-05 | App quit via Dock "Quit" vs. window close | Compare both | Behavior and tray/dock state consistent with design intent | TBD | TBD | screenshot |

## Deep links

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| DL-01 | App installed, NOT running | Open a `taskboard://...` link from Safari/Mail while app is cold | App launches and routes to the correct view (`deep-link-cold-start.ts`) | TBD | TBD | screenshot |
| DL-02 | App already running | Open a `taskboard://...` link | Existing window is focused and routed, no second instance | TBD | TBD | screenshot |
| DL-03 | — | Verify registration: `Info.plist` inside the packaged `.app` lists `CFBundleURLTypes` for scheme `taskboard`/`BlissWork` | `plutil -p BlissWork.app/Contents/Info.plist \| grep -A5 CFBundleURLTypes` shows the scheme | TBD | TBD | plutil output |

## Permissions (TCC)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| PERM-01 | Fresh install, camera never granted | Start/join a call | macOS camera permission prompt appears with the `NSCameraUsageDescription` string from `package.json` | TBD | TBD | screenshot of prompt text |
| PERM-02 | Same for mic | Start/join a call | Mic prompt appears with `NSMicrophoneUsageDescription` text | TBD | TBD | screenshot |
| PERM-03 | Share location in chat | Trigger location share | Location prompt appears with `NSLocationWhenInUseUsageDescription` text | TBD | TBD | screenshot |
| PERM-04 | Camera/mic denied at OS level (System Settings → Privacy) | Attempt a call | App detects denial and deep-links to `x-apple.systempreferences:` per `media-settings.ts`/`location-settings.ts` rather than silently failing | TBD | TBD | screenshot |
| PERM-05 | Screen share | Trigger screen share during a call | macOS native picker (`useSystemPicker: true` path, `startup.ts`) appears, not a custom in-app picker | TBD | TBD | screenshot |

## Calling / media (LiveKit)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| CALL-01 | Two parties, one on real macOS hardware, one on another platform | Place a 1:1 call | Audio/video connects both directions | TBD | TBD | — |
| CALL-02 | Same | Screen share from the macOS side | Remote party sees the shared screen | TBD | TBD | — |
| CALL-03 | macOS party | Mic noise suppression toggle | Verify setting is applied (per memory note, real browser/engine testing is needed to measure NS meaningfully — a synthetic check is not sufficient) | TBD | TBD | — |

## Desktop-specific behavior (Dock / Tray / Spaces / fullscreen)

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| DESK-01 | App running, tray icon present | Close main window | **Known gap**: Dock icon remains visible even in tray-only mode (no `app.dock.hide()` in source) — confirm this is actually what happens on hardware | Matches known gap: Dock icon stays | TBD | TBD | screenshot |
| DESK-02 | A sticky note open | Switch to a different Space (Mission Control) | Sticky note follows — `setVisibleOnAllWorkspaces(true, {visibleOnFullScreen:true, skipTransformProcessType:true})` is present in source (`sticky-window.ts:120`); this test confirms it actually works on real macOS, since it has never been run on hardware | Sticky note visible on the new Space | TBD | TBD | screenshot on both spaces |
| DESK-03 | A sticky note open, another app fullscreened | Enter fullscreen on another app | Sticky note still floats above the fullscreen app (`visibleOnFullScreen: true`) | TBD | TBD | screenshot |
| DESK-04 | App set to "open at login" | Reboot | App launches hidden (`openAsHidden: true`, `bootstrap.ts`), no visible window flash, Dock icon behavior per DESK-01 | TBD | TBD | screenshot/video |
| DESK-05 | App running | Check `~/Library/LaunchAgents` or System Settings → Login Items for the entry macOS creates for `setLoginItemSettings` | Entry present and matches app identity | TBD | TBD | screenshot |

## Updates

| Test ID | Preconditions | Procedure | Expected | Actual | Pass/Fail | Evidence |
|---|---|---|---|---|---|---|
| UPD-01 | Older signed mac build installed, newer version published to the feed | Launch app, wait for update check | App detects update via `latest-mac.yml`, downloads the `.zip` (never the `.dmg` — confirmed by code at `update-artifact.ts:19`) | TBD | TBD | app log |
| UPD-02 | Update downloaded | Apply update | App relaunches on new version without manual reinstall | TBD | TBD | version string before/after |
| UPD-03 | — | Confirm `update-integrity.ts`'s second-source hash check passes against the live `SHA256SUMS.txt` | Passes | TBD | TBD | app log |

## Notes for whoever executes this runbook

- Run the Gatekeeper section (GK-01..06) on a machine that has **never** had this app's identity
  manually trusted (e.g. a clean VM or a second machine) — testing on the build machine itself can
  mask a Gatekeeper failure because local dev trust/exceptions may already be in place.
- Capture `sw_vers` (macOS version) and `uname -m` (arch) for every row — this app ships both
  `x64` and `arm64`, and some failures may be arch-specific (e.g. Rosetta-related).
- File results back into this table in place (replace "TBD" per cell) rather than creating a
  parallel results document, so the procedure and the evidence stay next to each other.
