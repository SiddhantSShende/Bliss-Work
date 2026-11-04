# macOS Release Readiness Audit

Date: 2026-11-03. Scope: can a macOS build of BlissWork actually be built, signed, notarized,
installed, and run on real hardware today — not whether config exists for it. This independently
re-verifies the 6 prior docs in this directory against source; discrepancies are called out
explicitly (see §7).

## 1. Signing (code-level verification)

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

## 2. Notarization (code-level verification)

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
  - This matches Risk #1 already identified in `MACOS_RISK_REGISTER.md`; this audit confirms it at
    the exact line numbers above rather than taking the prior claim on faith.

## 3. Secrets / env vars referenced (grepped, names only)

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

## 4. `build.mac` audit (`apps/desktop/package.json`)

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
  hooks wired correctly; `notarize: false` is intentional (comment, `MACOS_ARCHITECTURE_AUDIT.md`
  §12) so electron-builder's own built-in notarizer doesn't double-run against the custom hook.

## 5. CI workflow structure relevant to macOS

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

## 6. Procedural validation methods (documentation only — not executed; no built artifact exists)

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

## 7. Discrepancies found vs. the 6 prior docs (independent re-verification)

- **The "sticky notes don't float across Spaces" gap claimed in `MACOS_RISK_REGISTER.md` (#5) and
  `MACOS_FEATURE_PARITY_MATRIX.md` (row 28) is FACTUALLY INCORRECT as of current source.**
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
  hardware** — not an open implementation gap. See `MACOS_REMAINING_IMPLEMENTATION_PLAN.md` for
  the corrected scope (only the Dock-hide gap remains as real implementation work).
- The Dock-icon-hide gap (`app.dock.hide()`/`show()` absent from `tray-controller.ts` and all of
  `src/main`) is CONFIRMED accurate by this audit's own grep — this one prior claim holds.
- The claim that CI secret status is "unknown from repo inspection alone" (prior
  `MACOS_ARCHITECTURE_AUDIT.md` §12) is now VERIFIED, not merely assumed: a live `gh secret list`
  shows none of the mac signing/notarization secrets exist. This sharpens the prior docs' honest
  "unknown" into a confirmed "absent."
- No other factual discrepancies were found in this pass; the remaining claims in the 6 prior docs
  (menu, deep links, login items, screen-share picker, fuses, build.mac shape, workflow structure)
  were spot-checked against the cited files/lines and matched.
