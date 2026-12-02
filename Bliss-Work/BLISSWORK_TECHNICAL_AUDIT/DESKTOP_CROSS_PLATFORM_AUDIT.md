# Desktop and cross-platform audit

## Findings

| ID | Severity | Status | Evidence / verification |
|---|---|---|---|
| DESK-01 | Medium | CONFIRMED | Electron 42 packaging defines separate main, preload, renderer outputs, ASAR, protocol `taskboard`, Windows/macOS/Linux targets and updater dependency (`apps/desktop/package.json:1-150`). Test packaged artifacts, not only dev mode. |
| DESK-02 | Medium | NOT VERIFIED | IPC preload exposure, navigation restrictions, context isolation/node integration, and window-open policy require inspecting/running every window and preload. Static grep found these controls but no completed runtime security test. |
| DESK-03 | Medium | CONFIRMED | Desktop and web share `@taskboard/app`; platform behavior is selected through `PlatformConfig`. Shared browser assumptions can regress desktop windows; exercise deep links, protocol activation, offline startup and WebSocket reconnect. |
| DESK-04 | Low | CONFIRMED | Mobile Expo app is present with native calls, keychain, notifications, location, camera/media and LiveKit. Android/iOS builds and permission flows were not run. |
| DESK-05 | Medium | NOT VERIFIED | Auto-update signatures, release channels, notarization/signing, and rollback require packaged artifact and platform validation. |
