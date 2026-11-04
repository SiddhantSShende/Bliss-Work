# macOS Technical Feasibility

## Verdict

Feasible with **low source-code risk and moderate operational risk**. The Electron app, its
build config (`Bliss-Work/apps/desktop/package.json` `build.mac`), its `afterPack`/`afterSign`
hooks, and the release CI (`.github/workflows/release.yml`) already target macOS end-to-end.
Nothing found requires a rewrite or a new abstraction layer — see
MACOS_ARCHITECTURE_AUDIT.md for the itemized evidence. The real unknowns are operational
(Apple Developer Program enrollment, signing certs, notarization credentials, a real macOS test
run) rather than technical/architectural.

## What is NOT a blocker

- **Native modules**: `koffi` is the only native addon in the desktop app and it is gated to
  `process.platform === "win32"` (`foreground-win32.ts:104`, `os-activity.ts:16`). It is never
  loaded on macOS, so there is no native-module build/signing complexity for the mac target.
- **contextIsolation/sandbox security model**: platform-neutral already (`main-window-factory.ts`
  and siblings), nothing to change.
- **Secure token storage**: `electron.safeStorage` is the actual API in use
  (`session-token.ts`) — it transparently uses macOS Keychain; no code change, only a need to
  verify `safeStorage.isEncryptionAvailable()` returns true in practice on a signed mac build
  (unsigned/ad-hoc builds can have different Keychain access behavior worth checking).
- **Window chrome, menu, deep links, updater artifact selection, login items, screen-share
  picker**: all have explicit, reviewed darwin branches already (see parity matrix) — this is not
  greenfield work, it is verification + bugfix work.
- **CI pipeline shape**: `release.yml` already has a `macos-latest` runner leg with signing env
  wiring (`MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD` implied) and the `afterSign` notarize hook. No new
  workflow needs to be authored; at most it needs secrets populated and a dry run.

## Genuine feasibility questions (need an answer from the team, not from the repo)

1. **Apple Developer Program membership** — is there an active paid account, and whose name/entity
   is it under? Required for a Developer ID Application certificate (code signing) and for
   notarization. Cannot be determined from the repository.
2. **CSC_LINK / MAC_CSC_LINK secret** — `release.yml` reads this but whether it currently holds a
   valid, non-expired `.p12` is unknown; `release.yml:148-163` already warns in CI if unset
   ("macOS build will be UNSIGNED"), implying this has plausibly never been set.
3. **Notarization credentials** (`APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID` or the
   API-key trio) — `build/notarize.cjs` no-ops silently if absent (by design, so it never breaks
   non-mac CI), which means an unnotarized build could ship for a long time without anyone
   noticing from CI output alone, unless `release.yml`'s later checks catch it. Gatekeeper would
   then block end users with "cannot be opened because Apple cannot check it."
4. **arm64 vs x64 Apple Silicon reality** — `build.mac.target` already lists both arches for dmg
   and zip. `koffi` publishes darwin builds for both; since it's unused on mac this is moot, but
   any future native dependency must ship both arch slices or `electron-builder`'s mac build will
   fail per-arch.
5. **Entitlements correctness** — `build/entitlements.mac.plist` exists; it needs a line-by-line
   review against actual runtime needs (camera/mic for LiveKit calls, network client, maybe
   JIT if V8 needs it) under `hardenedRuntime: true`. Wrong/missing entitlements under hardened
   runtime commonly manifest as silent camera/mic failures only on macOS — exactly the surface
   this app depends on for calling.
6. **First real macOS run** — no evidence in the repo (logs, release artifacts, test reports) that
   a packaged, signed `.dmg`/`.zip` has ever actually been launched on macOS. Everything under
   "Done" in the parity matrix is "done in source," not "verified at runtime." This is the single
   biggest unknown and should be the first thing a future implementer does (Phase 1 of the
   roadmap), before writing any new code.

## Risk of regressing Windows/Linux

Low, if the implementation follows the existing pattern of `process.platform === "darwin"`
branches alongside the existing `win32`/`linux` branches (as `menu.ts`, `title-bar.ts`,
`media-settings.ts` already do) rather than restructuring shared logic. The CODING_PRACTICES
"smallest change necessary" and "preserve existing behavior" rules apply directly here — every
file that needs a touch already has a clear seam (an existing `if (process.platform === ...)`)
to extend, not a function to redesign.
