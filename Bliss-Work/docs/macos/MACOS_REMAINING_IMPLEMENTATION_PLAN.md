# macOS Remaining Implementation Plan

Analysis only — nothing in this file has been implemented. This corrects the scope from the prior
`MACOS_RISK_REGISTER.md` / `MACOS_FEATURE_PARITY_MATRIX.md`: one of the two "known gaps" named in
this audit's own task brief is no longer accurate against current source (see
`MACOS_RELEASE_READINESS_AUDIT.md` §7 for the full discrepancy writeup).

## Gap 1: Dock icon not hidden in tray-only mode — CONFIRMED, STILL OPEN

**Current state**: Confirmed by grep — no `app.dock.hide()` or `app.dock.show()` call exists
anywhere under `Bliss-Work/apps/desktop/src/main/`.

**Exact files/functions involved**:
- `apps/desktop/src/main/tray-controller.ts` — owns the `Tray` instance (`new Tray(trayIcon())`
  at line 21) and is the natural place to also own Dock visibility, since both represent the same
  "is the app only reachable via tray right now" concept.
- `apps/desktop/src/main/windows.ts` — the window lifecycle/registry; likely owns the "all windows
  closed, but app stays alive because of the tray" transition that should trigger
  `app.dock.hide()`, and the "window shown again" transition that should trigger
  `app.dock.show()`.
- `apps/desktop/src/main/bootstrap.ts` — if there's a concept of "launched hidden to tray" at
  startup (it already sets `openAsHidden: true` for login items, lines 37-51), the Dock-hide call
  likely belongs alongside that startup path too, not only the close-to-tray path.

**Proposed approach (not implemented)**:
1. Add a small platform-gated helper, e.g. `setDockVisible(visible: boolean)` in
   `tray-controller.ts` or a new tiny module next to it, wrapping:
   ```js
   if (process.platform === "darwin") {
     visible ? app.dock?.show() : app.dock?.hide();
   }
   ```
   (`app.dock` is `undefined` on non-macOS platforms — Electron's own docs note this — so the
   optional chaining/platform guard is required, not defensive-programming noise.)
2. Call `setDockVisible(false)` at whatever point the app currently decides "all windows are
   closed, stay running via tray only" (wherever that decision lives in `windows.ts` /
   `tray-controller.ts` today — this plan does not prescribe the exact call site without reading
   that control-flow in full, which was out of scope for this read-only audit).
3. Call `setDockVisible(true)` when a window is shown again (tray click, dock-click-while-hidden
   doesn't apply since there's no icon to click, deep link arrival, second-instance activation).
4. Consider whether `app.dock.show()` needs to be followed by `app.focus({ steal: true })` or
   similar to actually bring the window forward — hiding/showing the Dock icon and
   focusing/showing a window are separate Electron concerns and both need to happen together for
   this to feel correct to a user.
5. Add a unit test alongside the existing `windows.test.ts` pattern (that file already mocks
   `Tray`/window methods and asserts on call sequences, e.g. the `setVisibleOnAllWorkspaces`
   assertion at line 111) — the same mocking pattern can assert `app.dock.hide`/`show` call order
   without needing real macOS to run the test.

**Risk/complexity**: Low. This is a small, additive, platform-gated change with no interaction
with signing, entitlements, or notarization. It can be implemented and unit-tested entirely on
Linux CI; only the *manual verification* that the real Dock icon disappears needs macOS hardware
(see `MACOS_HARDWARE_VALIDATION_RUNBOOK.md` DESK-01).

## Gap 2: Sticky notes don't float across Spaces — NOT ACTUALLY A GAP (corrected)

**Original claim** (`MACOS_RISK_REGISTER.md` #5, `MACOS_FEATURE_PARITY_MATRIX.md` row 28): no
`setVisibleOnAllWorkspaces` call exists in `sticky-window.ts`/`sticky-manager.ts`.

**Independent re-verification for this audit**: `apps/desktop/src/main/sticky-window.ts:120-123`:
```js
win.setVisibleOnAllWorkspaces(true, {
  visibleOnFullScreen: true,
  skipTransformProcessType: true,
});
```
This sits in the `else` branch of `if (onDesktopLayer) { ... } else { ... }`, where
`onDesktopLayer = process.platform === "win32"` (line 42) — i.e. this branch, and therefore this
call, **runs on macOS** (and Linux non-desktop-layer configs), not just hypothetically. It is also
covered by an existing test: `apps/desktop/src/main/windows.test.ts:32-33` mocks
`setVisibleOnAllWorkspaces` and line 111 asserts it was called with the expected arguments.

**Conclusion**: there is no remaining code gap here. What remains is purely the verification gap
already captured generically in `MACOS_RISK_REGISTER.md` #8 ("no real-world verification has ever
happened") — specifically, has anyone actually dragged a sticky note across a real macOS Space or
into a fullscreen app and watched it follow. That is a hardware test
(`MACOS_HARDWARE_VALIDATION_RUNBOOK.md` DESK-02/DESK-03), not an implementation task. No code
change is proposed for this item.

## Summary

| Gap | Status | Action needed |
|---|---|---|
| Dock icon hidden in tray-only mode | Real, confirmed-absent code gap | Implement `setDockVisible()` per above (small, low-risk, testable on Linux CI) |
| Sticky notes across Spaces/fullscreen | Already implemented in source (`sticky-window.ts:120`), confirmed by existing test | No code change; hardware verification only |

Only one of the two originally-named gaps requires new code. Implementing it is not performed
here per this task's read-only/analysis-only instruction.
