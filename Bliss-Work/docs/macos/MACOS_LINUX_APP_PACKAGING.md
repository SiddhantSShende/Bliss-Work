# macOS packaging and release — Linux test builds and the release decision record

## Purpose

One reference for how BlissWork desktop gets onto macOS: (§1–§9) the **implemented** Linux-hosted tooling that produces unsigned `.app`/`.zip` test builds and the platform constraints behind it, and (§10) the **release decision record** — what was decided about shipping a signed, notarized macOS app, the options and evidence, the constraints, the status and what is still open.

Section numbers are cited from code: `scripts/desktop-build-macos-linux.sh` cites **§9.1** (the DMG-on-Linux experiment record); the `Makefile` help text and `scripts/desktop-release-macos-local.sh` cite this file by name. Keep §1–§9.1 numbering stable.

## Scope

Desktop (Electron) packaging for macOS only. Windows/Linux packaging, the Windows/Linux release pipeline and the generic signing/release procedure live in `../DESKTOP_RELEASE.md`. Status vocabulary: Implemented / verified · Implemented / unverified · Blocked · Not implemented · Unknown (see `../README.md#documentation-standards`). Everything in §10 is verified at **source/config/CI-script level only** unless stated; no signed macOS build has ever been produced or run on Apple hardware.

## 1. What this is

A way to produce **unsigned** macOS `.app` bundles and `.zip` archives for BlissWork desktop, `x64` and `arm64`, from the Linux VPS, using the existing Electron application (same main/preload/renderer/IPC code as every other platform — nothing mac-specific was duplicated).

This is **dev/smoke-test/inspection tooling only**. It does not sign, does not notarize, and produces nothing that should be distributed as a production release. It does not touch the production release pipeline (`make desktop-release`, `make desktop-release-local`, `.github/workflows/release.yml`). Status: **Implemented / verified** at structure level (§6); runtime behaviour on macOS **Unknown** (§7).

## 2. What this is NOT

- **Not signed.** `codesign` only runs on macOS; on Linux electron-builder logs `skipped macOS application code signing reason=supported only on macOS`.
- **Not notarized.** `build/notarize.cjs` (the `afterSign` hook) is untouched. With no Apple credentials and no `MAC_NOTARIZE_REQUIRED` (the script never sets it) it logs `[notarize] Apple credentials not set — skipping notarization` and exits 0.
- **Not a DMG.** §9.1: DMG creation fails on Linux for two independent reasons — electron-builder's default DMG path (no `background`/`backgroundColor` configured) calls the macOS-only `sips`; and even routed around that, the `dmgbuild-bundle` tool it downloads is a macOS Mach-O binary (confirmed via `od`).
- **Not proof the app runs on macOS.** A successful build proves only the static bundle structure (Info.plist, executable architecture, resources, asar). See §7.

## 3. How it works

`scripts/desktop-build-macos-linux.sh` reuses the pinned build image of the Windows/Linux cross-build (`electronuserland/builder@sha256:41ae5409…37c64`, same as `scripts/desktop-build-in-container.sh` / `make desktop-build-local`, pulled via `scripts/setup-desktop-build-env.sh`) and the cached `desktop_node_modules` / `desktop_electron_cache` / `desktop_builder_cache` Docker volumes. No `npm install`/`npm ci` runs; it reuses what is installed. It refuses to run unless the host is Linux and the pinned image is present (`sudo -n docker`).

For each arch (`x64` first, then `arm64`) inside the container:

```
node /workspace/node_modules/.bin/electron-vite build
node /workspace/node_modules/.bin/electron-builder --mac zip --<arch> --publish never \
  -c.directories.output=/workspace/release-macos-linux-build/mac-<arch> \
  -c.artifactName='BlissWork-mac-<arch>-<LABEL>-${version}.${ext}'
```

`CSC_IDENTITY_AUTO_DISCOVERY=false` is set; no `CSC_LINK` / `MAC_CSC_*` / `APPLE_*` / `MAC_NOTARIZE_REQUIRED` are set. `-c.*` are CLI config overrides, not `package.json` edits: `apps/desktop/package.json`'s `build.mac.target` (`dmg` + `zip`, both arches, used by the real pipeline) is untouched; `--mac zip` restricts only this invocation.

`<LABEL>` is `unsigned` (mode `release`) or `unsigned-smoketest` (mode `smoketest`); the mode changes the label only, not the process.

## 4. Commands

| Command | Effect |
|---|---|
| `make desktop-release-macos` **[WRITE: publishes to the live downloads directory]** | Three stages, any failure stops the rest: (1) build both archs via the script above (mode `release`); (2) `scripts/publish-macos-testing-builds.sh` validates and atomically publishes both zips to the live downloads directory under fixed testing names `BlissWork-mac-arm64-unsigned-test.zip` and `BlissWork-mac-x64-unsigned-test.zip` (both-or-neither; default `DEST=/home/ubuntu/BlissWork/downloads`, overridable; checks zip integrity, `BlissWork.app/Contents/MacOS/BlissWork` present, `CFBundleIdentifier`/`CFBundleShortVersionString` equal `apps/desktop/package.json`'s `build.appId`/`version`); (3) `scripts/verify-macos-testing-publish.sh` fetches both files from each public domain (default `blissworknetwork.com app.blissworknetwork.com communication.rnrtechs.com`) and compares sha256 with the local copy |
| `make desktop-publish-macos-testing` **[WRITE]** | Stages 2+3 only, for retrying a publish without rebuilding |
| `make desktop-release-macos-smoketest` | Build only, no publish; artifacts labelled `unsigned-smoketest` |
| `bash scripts/desktop-build-macos-linux.sh release` (or `smoketest`) | Direct invocation of stage 1 |
| `make desktop-release-macos-local` **[WRITE: real release]** / `make desktop-build-macos-local` | The **real** signed/notarized release on an Apple Silicon Mac (`scripts/desktop-release-macos-local.sh`; `DESKTOP_PUBLISH=0` skips publishing). Not a Linux path; see §10.11 and `../DESKTOP_RELEASE.md` section F |

None of these were added to `desktop-release` / `desktop-release-local`. `make desktop-release-macos` first checks the pinned image exists.

**Stale in the previous version of this document (resolved against the Makefile/scripts, 2026-12-04):** it said `desktop-release-macos` only builds, and that artifact names carry no suffix (`BlissWork-mac-<arch>.zip`). Current source: the target also publishes + verifies, and the build script now passes `-c.artifactName` with the label and version.

**Unresolved (code defect candidate, read from source, not run):** `scripts/publish-macos-testing-builds.sh` looks for `$BUILD_DIR/mac-<arch>/BlissWork-mac-<arch>.zip`, but the build script now writes `BlissWork-mac-<arch>-<LABEL>-<version>.zip`. If both are as read, stage 2 of `make desktop-release-macos` fails with "missing build artifact". Verify on the next run; fix one side.

## 5. Output

Artifacts go to **`release-macos-linux-build/`** at the repo root (gitignored), distinct from `apps/desktop/release/` (real builds) and `apps/desktop/out/` (electron-vite output), so nothing can overwrite a real release. Layout of a 2026-11-04 run (names then were suffix-less; they now carry the label/version, §4):

```
release-macos-linux-build/
  mac-x64/    mac/BlissWork.app/...        BlissWork-mac-x64.zip   (+ .blockmap)
  mac-arm64/  mac-arm64/BlissWork.app/...  BlissWork-mac-arm64.zip (+ .blockmap)
```

The script prints an explicit unsigned/non-production warning and the resolved paths at the end of every run.

## 6. Validated (2026-11-04, real build on this host)

Both arches built (`electron-builder` exit 0) and were inspected directly:

| Check | x64 | arm64 |
|---|---|---|
| `.app` exists | yes | yes |
| `Info.plist` parses, `CFBundleIdentifier=com.blisswork.desktop` | yes | yes |
| `CFBundleShortVersionString` equals `apps/desktop/package.json` version (`0.1.0`) | yes | yes |
| `Contents/MacOS/BlissWork` | Mach-O 64-bit x86_64 | Mach-O 64-bit arm64 |
| `Contents/Resources/` (icons, locales, asar) | yes | yes |
| `.zip` opens, contains `BlissWork.app/...` | yes, 705 files | yes, 705 files |
| Code signing / notarization | skipped (`supported only on macOS` / `Apple credentials not set`) | skipped |
| DMG attempted | no | no |

**koffi note.** `koffi` (Windows-only native module) is bundled unpacked in `Contents/Resources/app.asar.unpacked/node_modules/koffi/` on every platform's build, including mac; its `build/koffi/` subfolders for `darwin_x64`, `darwin_arm64`, `linux_x64`, `linux_arm64`, `win32_x64` are all present. This is pre-existing behaviour of `package.json`'s `files` exclusions (which exclude only `freebsd`/`openbsd`/`musl`/some `linux`/`win32` variants). It is dead weight, not a bug: koffi resolves its binary at require-time from `process.platform`/`arch` and is only loaded on `win32`. (The arm64-only release config `electron-builder.mac-arm64.cjs` §10.11 additionally drops the non-arm64 koffi prebuilds.)

**Regression suite:** `notarize.test.mjs`, `main-window-lifecycle.test.ts`, `windows.test.ts` — 61 passed, 0 failed (`npx vitest run build/notarize.test.mjs src/main/windows.test.ts src/main/main-window-lifecycle.test.ts` from `apps/desktop/`), 2026-11-04. Not re-run for this consolidation.

## 7. What this does NOT validate (real-Mac validation still required)

- The app has never been launched on macOS: no window/IPC/permission-prompt/auto-update/dock/menu runtime check was or can be done on Linux.
- Gatekeeper/quarantine behaviour of a downloaded unsigned `.app` was not exercised.
- Hardened-runtime enforcement: the entitlements file is applied at build time but its effects only matter with signing + Gatekeeper on real macOS.
- Apple Silicon runtime behaviour (Rosetta vs native): only the Mach-O header arch was checked.
- **Linux-cross-built arm64 does not launch** (§9): fuse flipping invalidates the Electron Framework's ad-hoc signature and Apple silicon refuses to run it; x64 has no signature to break.

## 8. Production distribution — unchanged, still real-Mac/CI only

A production macOS release still requires building, signing, notarizing and DMG-packaging on real macOS hardware or macOS CI runners (`release.yml` macOS leg, `release-macos.yml`, or the local-Mac script), with `build/notarize.cjs`'s `MAC_NOTARIZE_REQUIRED` fail-closed gate enforcing that signing/notarization actually happened. The Linux feature adds a side channel for unsigned test builds and does not replace or bypass any of that. The Makefile also documents that macOS builds are intentionally excluded from the local/self-hosted container targets because Apple requires the signed `.dmg` to be produced on macOS.

## 9. Platform constraints (merged from the retired cross-build feasibility study)

The study (2026-11-04, static analysis of electron-builder / dmg-builder / `@electron/notarize` **26.18.0**, no build run) concluded "partially possible on Linux"; the experiment confirmed `.app`/`.zip` and **refuted its optimistic reading of DMG** (§9.1). What remains true:

| Capability on a Linux host | Verdict | Why |
|---|---|---|
| Unsigned `.app` + `.zip`, x64 and arm64 | **Works** (experiment) | Electron darwin binaries are downloaded per architecture, independent of host OS — the mechanism the Windows cross-build already uses |
| `.dmg` | **Does not work** (experiment) | `sips` missing; vendor DMG tool is macOS-only |
| Developer ID code signing | **Blocked** | electron-builder's `macCodeSign.js` returns early when `process.platform !== "darwin"`; signing shells out to `/usr/bin/security` and `/usr/bin/codesign` (macOS only) |
| Notarization and stapling | **Blocked** | `@electron/notarize` drives `xcrun notarytool` / `xcrun stapler` (Xcode CLT; Apple's licence limits them to Apple hardware). Third-party `rcodesign` could call Apple's APIs from Linux but is not in this dependency tree and not what `notarize.cjs` invokes |
| Native dependency `koffi` | **Not an obstacle** | No package-level `os`/`cpu` gate; ships darwin prebuilds; only `import()`ed in Windows-only code paths; nothing compiled at install |
| Universal (fat) binary | **Unverified** | not configured; `@electron/universal` merges in JS so it is not inherently Mac-only, but no evidence from this repo |
| Any signed, notarized, Gatekeeper-clean release | **Requires macOS** | every production release |

`MAC_NOTARIZE_REQUIRED` is a credential-presence gate, orthogonal to the host: it makes a real release hard-fail rather than silently ship unsigned; it cannot make signing work on Linux. Re-verify these against installed tool versions after any electron-builder upgrade (the platform gates are upstream code).

Packaging detail that bit in practice: flipping Electron fuses (`build/fuses.cjs`, `afterPack`) rewrites a page of the Electron Framework and invalidates its ad-hoc signature; Apple silicon refuses to launch such a binary, so a Linux cross-built arm64 zip is not launchable. `fuses.cjs` re-seals with `codesign` only on a darwin host and otherwise prints a warning (`[fuses] WARNING: macOS arm64 package built on a non-macOS host …`).

### 9.1 DMG-on-Linux experiment record (2026-11-04; recover the former experiment file with `git show 8e2fe50a:Bliss-Work/docs/macos/MACOS_LINUX_DMG_EXPERIMENT.md`)

Method: a scratch copy of the repository (≈1.1–1.2 GB, outside the repo, deleted afterwards; no `npm install`) built with `electron-builder --mac` inside the pinned `electronuserland/builder:wine` container, zero source changes, no Apple credentials, `notarize.cjs` on its graceful-skip path. The preceding static study had hypothesised, from reading `dmg-builder@26.18.0` alone, that the macOS requirement for DMG creation had been engineered away. **Verdict: partially confirmed.** `.app` and `.zip` for x64 and arm64 build and are structurally correct; `.dmg` is **rejected** for two independent reasons:

1. **`sips` is missing (`sips process failed ENOENT`).** `dmg: { title: "BlissWork ${version}" }` sets no `background`/`backgroundColor`, so `dmg-builder/out/dmg.js` falls back to its bundled template `background.tiff` and measures it with macOS-only `sips`. No package, fallback or shim for `sips` exists in the dependency tree.
2. **Even routed around (a `backgroundColor` override), the vendor tool is macOS-only.** The downloaded `dmgbuild-bundle` is keyed only by architecture in its release name, but its binary is a macOS Mach-O executable.

Classification: not an explicit electron-builder platform gate (unlike code signing, which logs `process.platform !== "darwin"`); not a `koffi` failure; not a repo config error; not missing host infrastructure.

---

## 10. Release decision record (merged from the former `MACOS_RELEASE_DECISION.md`)

Merged 2026-12-04 from the decision document, its three audit appendices (architecture audit, release-readiness audit, signing/notarization action plan) and three merged records (Apple Silicon runbook, real-hardware validation runbook, release security hardening). Dates inside are the original audit dates; line numbers cited by those audits have drifted, so names are given instead.

### 10.1 The decision and its status

| Item | Content |
|---|---|
| Classification (audit of 2026-11-03) | **Technically ready — operationally unverified.** The source/CI pipeline builds a correctly configured macOS artifact (CI leg, `build.mac` config, signing/notarization hooks, entitlements, fuses, deep links, menu, login items, screen-share picker). It is *not* "ready for controlled hardware testing" or "ready for production": what a release would produce today is an **unsigned, un-notarized** artifact (no mac signing secrets exist; live `gh secret list`, 2026-11-03) and nothing has ever run against real Apple hardware or Apple's notarization service |
| Decision | Production macOS = **signed + notarized + stapled `.dmg`/`.zip`, built on macOS** (hosted `macos-latest` runner, the separate Apple-Silicon workflow, or a real Mac via `make desktop-release-macos-local`), never from Linux. A real release must **fail closed** without credentials (`MAC_NOTARIZE_REQUIRED`, §10.13). Linux produces only unsigned `.zip` testing builds (§1–§9). Auto-update uses the `.zip` + `latest-mac.yml`, never the DMG |
| Status | **Credentials Blocked (operational); hardware validation Not executed.** No release, build, notarization or hardware run has happened. Re-check of the secret list was not possible during consolidation (no network); last check 2026-11-03 and again noted 2026-11-04 in the arm64 runbook: only `VPS_HOST`, `VPS_PATH`, `VPS_SSH_KEY`, `VPS_USER` existed |
| Explicit non-inference | None of signing, notarization, installation or launch is claimed to have succeeded. Every "verified" row below is source/config/CI-script level. The one live check — `gh secret list` (names only; Actions secrets are write-only) — turned "unknown" into "confirmed absent" |

### 10.2 Options considered

| Option | Outcome | Rationale / evidence |
|---|---|---|
| A. Sign + notarize from the Linux VPS | **Rejected / Blocked** | §9: `codesign`, `security`, `notarytool`, `stapler` are macOS-only; no `rcodesign` in the dependency tree. Linux builds of arm64 additionally produce a non-launching package |
| B. Unsigned `.app`/`.zip` from Linux for testing | **Chosen as a testing-only side channel** (§1–§9; publishes fixed `*-unsigned-test.zip` names; never the production feed) | Works for both arches structurally; DMG impossible (§9.1) |
| C. `release.yml` macOS matrix leg on `macos-latest` (both arches, `dmg`+`zip`) | **Exists; unsigned today** | Hosted Apple-silicon runner, standard electron-builder cross-arch packaging (prebuilt Electron per arch, not a source cross-compile). Signs when `MAC_CSC_LINK` is present; notarizes via `afterSign`. Its publish job waits on a self-hosted Windows runner, which when unregistered leaves the whole run queued (`concurrency: release-desktop`, no cancel) — the reason for option D |
| D. Separate arm64 workflow `release-macos.yml` (manual dispatch, nothing publishes) | **Added** (§10.11) | A Mac release must not wait on the Windows runner; shares no job/concurrency/secret/artifact with `release.yml`. `release.yml`'s unsigned mac leg stays until a notarized build here passes hardware validation, then is removed (build → test → verify → migrate → remove) |
| E. Local release on a real Apple Silicon Mac (`make desktop-release-macos-local`) | **Added** | Same sign+notarize+verify sequence, no Actions/VPS build step; shares `notarize.cjs`, `electron-builder.mac-arm64.cjs`, `scripts/verify-macos-release.mjs`; same five env var names. Procedure in `../DESKTOP_RELEASE.md` section F |
| F. Universal (fat) binary | **Not chosen / Unverified** | `build.mac.target` lists `x64` and `arm64` for `dmg` and `zip` = two single-arch builds published together; electron-builder does not lipo an Electron app this way unless configured |
| G. Notarization auth: Apple ID + app-specific password vs App Store Connect API key | **Password flow chosen for CI** | Both supported by `notarize.cjs`; only the password trio is wired into the workflows; the `APPLE_API_*` trio has no secret plumbing (dead in CI, usable locally/manually) |
| H. macOS version of foreground-app activity tracking | **Rejected (accepted gap)** | Windows-only by design (`os-activity.ts` gates `win32`); mac would need an Accessibility/`NSWorkspace` native binding — not planned; mac uses the renderer's own accounting |
| I. Dropping Intel Macs | **Open owner decision** | The arm64 workflow publishes an arm64-only `latest-mac.yml`; an Intel Mac then finds no matching zip and stops updating. Until decided, existing x64 files on the server stay untouched |

### 10.3 Release-readiness matrix (evidence as of 2026-11-03/04)

| Area | Status | Evidence |
|---|---|---|
| Apple Developer Program enrollment; Developer ID Application cert and private key; Team ID | **Unknown / likely absent** | Cannot be seen from a repo; `MAC_CSC_LINK` and `APPLE_TEAM_ID` secrets absent |
| CI secrets | **Blocked** (verified absent) | Only the four `VPS_*` secrets; none of `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` |
| macOS build success (unsigned) | Implemented / verified at config level; run-level unverified | `build.mac` correct, matrix has `macos-latest`; whether a run went green was not checked (no `gh run list`) |
| Both arches published | Implemented / verified (config) | two single-arch builds (F above) |
| Code signing | Wired correctly; **unsigned today** | no creds → `CSC_IDENTITY_AUTO_DISCOVERY=false`; electron-builder derives identity/team from the cert when discovery is `true` (set only when `MAC_CSC_LINK` non-empty and not `build_only`) |
| Hardened runtime | Implemented / verified (config) | `build.mac.hardenedRuntime: true`; the `runtime` flag on a built binary unverified (no artifact) |
| Entitlements | File exists / Apple acceptance unverified | `build/entitlements.mac.plist`: `allow-jit`, `allow-unsigned-executable-memory`, `disable-library-validation`, `allow-dyld-environment-variables`, `device.audio-input`, `device.camera`, `personal-information.location`, `network.client`, `network.server`; never submitted to Apple |
| Notarization / stapling | **Blocked today** (no creds) | `notarize.cjs` delegates submit, polling, timeout and automatic stapling entirely to `@electron/notarize` (no custom retry/timeout; no separate `xcrun stapler`) |
| Gatekeeper acceptance | Would fail today | unsigned, un-notarized app is blocked with default settings |
| Installation / launch | **Unknown** (never attempted) | no logs or evidence |
| Feature parity (menu, deep links, login items, screen share, title bar) | Source-level verified; runtime unverified | §10.5 |
| Auto-update feed correctness | Verified at config/CI-check level | `release.yml` asserts `latest-mac.yml` lists both `.zip` arches and matches the published version; `update-artifact.ts` maps darwin → `.zip`; never exercised on a real installed app |
| Final-signature check in CI | **Not performed** in `release.yml` | no `codesign --verify` / `spctl --assess` step for the mac artifact; only size/magic-bytes/icon (`scripts/check-release-artifacts.mjs`) and manifest presence. (`release-macos.yml` + `scripts/verify-macos-release.mjs` do run codesign/spctl/stapler/hdiutil checks — never executed) |
| Minimum macOS version | Not set in `build.mac` (`minimumSystemVersion` absent) | Electron default floor applies; runbook says macOS 12 (Electron 42; Electron 44 raises it to 13) |

**Path to "ready for controlled hardware testing":** (1) provision the five secrets (§10.10); (2) run a release workflow (a `build_only` dispatch of `release.yml`, or `release-macos.yml` `mode=validate`, reads no secrets and does not sign/publish) and confirm a signed, notarized artifact is actually produced, checked with §10.9 procedures; (3) run the Gatekeeper tests GK-01..06 (§10.12) on a machine that never trusted the app; (4) verify Dock hide/show on hardware (cosmetic, can run in parallel).
**To "ready for production":** (5) complete the full hardware runbook on both `arm64` and `x64` hardware with every result filled in; (6) CI gate that hard-fails a real release when the mac artifact is not signed and notarized — **implemented** (§10.13); (7) a macOS link on the download surfaces (Risk 10; not independently re-verified).

### 10.4 Constraints

| Constraint | Detail |
|---|---|
| Signing | Developer ID Application cert (not "Apple Distribution"/"Mac App Store"); `.p12` + password; electron-builder imports it from `CSC_LINK`/`CSC_KEY_PASSWORD` into a temporary keychain. `CSC_LINK`/`CSC_KEY_PASSWORD` must be genuinely **unset** (not empty) when no cert exists: an empty string counts as "a cert was provided" and crashes with "<projectDir> not a file" — hence `release.yml` exports them from a conditional step via a heredoc into `GITHUB_ENV` (a base64 blob may be multi-line) |
| Notarization | Apple service via `@electron/notarize`; the ticket belongs to the specific uploaded file's hash; staple for offline Gatekeeper |
| Order of operations | `afterPack` (`fuses.cjs`) → Developer ID signing of every nested binary → `afterSign` (`notarize.cjs`, also staples) → zip/dmg. A fuse flip invalidates the Electron Framework signature; Developer ID signing re-seals it; an unsigned build has no such pass so `fuses.cjs` re-applies the ad-hoc signature (macOS hosts only) |
| Build host | Signed/notarized only on macOS (§9); Linux = unsigned zip testing only |
| Hardware | One Apple-silicon and one Intel Mac wanted (`macos-latest` runners are Apple silicon); clean macOS 13, 14, 15 and newest for the arm64 checklist; no Mac was available to the authors — all hardware checks are **Not executed** |
| Apple account | Individual vs Organization enrollment (Organization needs a D-U-N-S number, takes longer); $99/year |
| Architectures | x64 build on Apple silicon runs under Rosetta; native arm64 must be built on macOS/CI; compare both architectures on the same hardware before attributing behaviour to architecture |

### 10.5 Source-level feature parity (statuses updated 2026-11-04)

Key: **Done** = implemented and darwin-correct in source; **Untested** = darwin path exists but never ran on real macOS; **Gap** = no darwin handling; **N/A**.

| Area | macOS behaviour | Status | Where |
|---|---|---|---|
| Window chrome / traffic lights | `trafficLightPosition` (Win/Linux: `titleBarOverlay`) | Untested | `main-window-factory.ts`, `title-bar.ts` |
| App menu / Cmd+Q | `isMac`: `appMenu` role first, Cmd+Q | Done | `menu.ts` |
| Deep link `taskboard://` | `open-url` event + cold-start handling; `setAsDefaultProtocolClient` reads `CFBundleURLTypes` generated from `build.protocols` | Done (most mature mac subsystem; tested) | `index.ts`, `deep-link-cold-start.ts`, `deep-link-forwarder.ts` |
| Auto-start at login | `setLoginItemSettings({openAtLogin, openAsHidden, args:["--auto-start"]})` | Untested (Big Sur+ prompts, LaunchAgent vs login item) | `bootstrap.ts` |
| Single instance | `requestSingleInstanceLock` | Done | `index.ts` |
| Screen-share picker | OS system picker (`useSystemPicker`; macOS 15+ only — macOS 13/14 shares the primary display with no choice) | Untested | `startup.ts` |
| Camera/mic/location prompts | Info.plist `NSCameraUsageDescription`, `NSMicrophoneUsageDescription`, `NSLocationWhenInUseUsageDescription` (`build.mac.extendInfo`) | Untested | `permissions.ts` |
| "Denied" deep link to OS settings | `x-apple.systempreferences:` URIs | Done | `media-settings.ts`, `location-settings.ts` |
| Secure refresh-token storage | `electron.safeStorage` → Keychain (`userData/session.bin`); `isEncryptionAvailable()` must be confirmed on a **signed** build (can differ for unsigned/ad-hoc) | Untested | `session-token.ts` |
| Native notifications | Notification Center (needs signed, trusted bundle; `com.blisswork.desktop`) | Untested | `notifier.ts` and `notification-*.ts` |
| Content/screenshot protection | `setContentProtection` (NSWindowSharingType); not honoured by ScreenCaptureKit capture on current macOS — deterrence only (`SECURITY.md` §8) | Untested | `screenshot-guard.ts` |
| Foreground-app activity tracking | not implemented (koffi + user32 is Windows only) | Gap, accepted | `foreground-win32.ts`, `os-activity.ts` |
| Auto-update feed | `.zip` + `latest-mac.yml` (never the dmg) | Done (CI-verified) | `update-artifact.ts`, `release.yml` |
| Code signing | Developer ID + hardened runtime + notarization | Pipeline exists, **unverified in practice** | `package.json build.mac`, `notarize.cjs` |
| Fuses | `.app/Contents/MacOS/<exe>` path | Done | `build/fuses.cjs` |
| Tray icon | cross-platform Tray API | Untested | `tray-controller.ts` |
| Dock hide when tray-only | `app.dock.hide()` on close-to-tray/hidden start, `show()` on window show | **Done in source, unit-tested** (was a gap); real Dock unverified (DESK-01) | `main-window-lifecycle.ts` |
| Window-state persistence | no platform branch | Untested | `window-state-guard.ts` |
| Sticky notes across Spaces | `setVisibleOnAllWorkspaces(true,{visibleOnFullScreen:true, skipTransformProcessType:true})` in the non-desktop-layer branch (`onDesktopLayer` = win32 only); asserted in `windows.test.ts` | **Done in source** (the earlier "gap" was a mis-read); Spaces/fullscreen unverified | `sticky-window.ts` |
| Build targets / CI matrix | dmg + zip both arches / `macos-latest` | Done | `package.json build.mac`, `release.yml` |
| Local/offline build | unsigned test zips from Linux (§1–§9) | Done (testing only) | `desktop-build-macos-linux.sh` |
| Update integrity second source | platform picked via `process.platform`/`arch` | Done | `update-artifact.ts`, `updater.ts` |

Net: most capabilities have a complete darwin path; none is verified on hardware. Not blockers (feasibility study): `koffi` (win32-only load), the `contextIsolation`/`sandbox` model, `safeStorage`, window chrome/menu/deep links/updater/login items/screen picker, the existing CI leg and hook. Only the team can answer: Apple Developer membership/entity, whether secrets exist, entitlement correctness under hardened runtime (wrong entitlements fail silently, only on macOS, on the core calling feature), and the **first real macOS run** — the biggest unknown.

### 10.6 Risk register (statuses updated 2026-11-04)

| # | Risk | Impact | Status |
|---|---|---|---|
| 1 | Credentials never configured; "release" silently degraded to unsigned | High | **Open (credentials).** Silent-degradation half **fixed** (§10.13) |
| 2 | `safeStorage`/Keychain differs for unsigned vs signed → logout on relaunch | High | Open — needs a signed build on hardware (INS-05) |
| 3 | Hardened-runtime entitlements insufficient for camera/mic/network | High (core feature) | Open — review on hardware (PERM-01..05) |
| 4 | Dock icon persists after close-to-tray | Low–Med | Closed in source |
| 5 | Sticky notes do not follow Spaces/full-screen | Low–Med | Closed in source (mis-read); hardware check only |
| 6 | Future native dependency lacking an arm64/x64 slice | High if it happens | Latent — none today |
| 7 | Update feed serves `.dmg` where electron-updater needs `.zip` | High if regressed | Mitigated — CI asserts `latest-mac.yml` lists the zip |
| 8 | No real-world verification ever happened | High | **Open** — §10.12 |
| 9 | Foreground-app tracking absent on macOS | Low | Accepted (Windows-only) |
| 10 | No macOS link on download surfaces | Medium | In progress — website/web-app download configs reference the unsigned testing zips (`scripts/publish-macos-testing-builds.sh`); a production link needs a real signed artifact (memory note: the app-side downloads feed was empty on this VM; not re-checked) |

### 10.7 Open items and owner decisions

1. **Provision credentials** (§10.10) — **Blocked** on the Apple account owner.
2. Run `release-macos.yml mode=validate`, then `mode=release`, then work §10.12 on hardware; file each failure against the existing file that owns the behaviour and fix the existing darwin branch in place (no new abstractions).
3. **Intel Macs** — drop or keep (10.2 I).
4. **`release.yml` latent bug (re-confirmed in the tree, 2026-12-04):** the "Package installers" step never exports `MAC_CSC_KEY_PASSWORD` (the step before only writes `CSC_LINK`/`CSC_KEY_PASSWORD` to `GITHUB_ENV`), but `notarize.cjs` requires `MAC_CSC_KEY_PASSWORD` when `MAC_NOTARIZE_REQUIRED=true`, and that variable *is* set for real releases. Even with every secret present, that leg would fail. `release-macos.yml` exports it.
5. **`release.yml`'s unsigned mac leg** still builds both arches; remove only after a notarized build from the new workflow passes hardware validation.
6. **Code gaps:** none outstanding apart from the accepted Windows-only activity tracking.
7. **Distribution:** confirm the downloads host serves mac artifacts and `latest-mac.yml` alongside Windows/Linux; add a production macOS link after a real signed artifact exists.
8. **Non-goals:** do not edit the `win32`/`linux` branches or `build.win`/`build.linux`/`build.appx`; do not restructure `menu.ts`, `title-bar.ts`, `main-window-factory.ts`, `startup.ts`, `media-settings.ts`, `location-settings.ts`, `update-artifact.ts` or `build/fuses.cjs`.
9. **Unresolved:** the §4 publish-script/artifact-name mismatch; whether the public `/downloads` feed currently serves macOS files.

### 10.8 Source-level architecture baseline (condensed from the architecture audit)

Scope `apps/desktop` (Electron 42.11.18, electron-vite, electron-builder 26). The repository is substantially macOS-ready in source and CI; the gap is operational/verification.

| Area | Finding |
|---|---|
| Process layout | Main: `index.ts`, `bootstrap.ts`, `main-window-factory.ts`, `windows.ts`. Preload: one bundle per surface (`preload/index.ts` aggregating auth/meeting/realtime/notifications/security/shell/task-pin/window-chrome/navigation/file-transfer/lifecycle/permissions/app-info; plus `sticky`, `sticky-chat`, `meeting-invite`). Renderer: React 19; separate entry HTML for sticky, sticky-chat, meeting-invite. Shared: `src/shared/` (`endpoints`, `deeplink`, `media-settings`, `location-settings`, `os-activity`, `refresh-cookie`, `notification-click-queue`) |
| Security model | All `webPreferences`: `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`; CSP defined once in the window factories — platform-neutral |
| IPC | Split by concern (`ipc-auth/meeting/prefs/sticky-chat/sticky-tasks/system/window-theme/incoming-call.ts`, validated in `ipc-validators.ts`); only `ipc-window-theme.ts` branches on platform (traffic lights vs `setTitleBarOverlay`) |
| Backend/auth | `endpoints.ts` resolves URLs identically on all OSes; `session-token.ts` uses `safeStorage` (Keychain on darwin, never exercised); WS/auth bridge (`token-bridge`, `jwt-claims`, `ws-*`) is OS-agnostic |
| Local storage | Everything under `app.getPath("userData")` = `~/Library/Application Support/BlissWork`; first-run path resolution is the real risk (INS-04) |
| Tray/menu/chrome | Tray is platform-neutral; Dock hide added (§10.13); `menu.ts` complete mac template; `title-bar.ts`/`main-window-factory.ts` complete mac path, never run |
| Calling/media | LiveKit is WebRTC through the renderer — no mac-specific code; screen share uses `useSystemPicker` on macOS/Windows, manual `desktopCapturer` on Linux |
| Native modules | `koffi@2.16.3` used only by `foreground-win32.ts` (gated on `win32`); never loaded on macOS |
| Fuses/CSP | `fuses.cjs` has an explicit darwin executable path; `screenshot-guard.ts` special-cases only Linux (content protection is a documented no-op under X11) |
| Build | `build.mac`: dmg+zip, x64+arm64, `hardenedRuntime: true`, `gatekeeperAssess: false` (disables electron-builder's local `spctl` pre-check that would fail on an un-notarized build), entitlements file, `notarize: false` (the custom `afterSign` hook notarizes; avoids double-running), `artifactName: "BlissWork-mac-${arch}.${ext}"`, `icon: build/icon.icns`, category productivity. `scripts/check-release-artifacts.mjs` has darwin-aware checks |
| Updater | `updater.ts` generic HTTP feed (`provider: generic`, `https://communication.rnrtechs.com/downloads`); `update-artifact.ts` maps `win32→.exe`, `darwin→.zip`, `linux→.appimage`; `update-integrity.ts` second-source check is platform-agnostic; electron-updater always updates from the zip on macOS |

### 10.9 Signing and notarization mechanics, and validation procedures

- **Secrets referenced** (names only): `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD` (signing); `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` (notarization, password flow; Team ID read only by `notarize.cjs`, not by signing); optional `APPLE_API_KEY`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` (supported by the script, **not** wired into any workflow). Non-mac secrets in the same workflow: `VPS_HOST/USER/PATH/SSH_KEY`, `ES_USERNAME/PASSWORD/CREDENTIAL_ID/TOTP_SECRET`, `TB_GOOGLE_API_KEY`.
- **Notarization failure modes (the "bimodal" finding):** missing credentials → in dev, warn-and-return (CI stays green; before the §10.13 fix a real release could ship unsigned with every job green); credentials present but submission fails → the unguarded `await notarize(opts)` throws, the `afterSign` step fails and the whole mac job fails (loud).
- Nested-binary signing order is electron-builder's own, before `afterSign`; unverified (no built `.app`). `release.yml`'s preflight job only emits a `::warning::` and a step-summary table of secret presence.
- **Validation commands** (once a real artifact exists; run 1–2 and 6 on the `.app` extracted from the `.dmg`, 3–5 against the exact file that was submitted):
  1. `codesign --verify --deep --strict --verbose=2 BlissWork.app`
  2. `codesign -dv --verbose=4 BlissWork.app` — expect `Authority=Developer ID Application: <org> (<TEAMID>)` → `Developer ID Certification Authority` → `Apple Root CA`, `TeamIdentifier=`, `flags=` containing `runtime`
  3. `xcrun notarytool submit BlissWork.dmg --apple-id <id> --team-id <team> --password <app-specific-password> --wait` → `Accepted`/`Invalid` **[WRITE: uploads to Apple]**
  4. `xcrun notarytool log <submission-id> …` (on `Invalid`)
  5. `xcrun stapler validate BlissWork.app` (or `.dmg`)
  6. `spctl --assess --type execute --verbose=4 BlissWork.app` — expect `accepted`, `source=Notarized Developer ID`

### 10.10 Apple signing and notarization action plan (account owner checklist; no values here)

1. Enrol / confirm Apple Developer Program membership; decide Individual vs Organization (D-U-N-S; start early).
2. Create a **Developer ID Application** certificate; export as `.p12` with a password; keep both with the release-secrets owner (password manager, not a repo, not chat); record the expiry (≈5 years) and set a renewal reminder.
3. Look up the 10-character Team ID (developer.apple.com → Membership).
4. Notarization credentials, ONE of: **A** app-specific password at appleid.apple.com (not the normal login password; note the Apple ID email); **B** App Store Connect API key (role ≥ Developer; `.p8` downloadable once; record Key ID and Issuer ID) — B needs the three `APPLE_API_*` env lines added to the workflow "Package installers" step first (not done).
5. Add GitHub repository secrets (Settings → Secrets and variables → Actions), exact case-sensitive names: `MAC_CSC_LINK` (base64 of the `.p12`), `MAC_CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`.
6. Verify without spending a release: `workflow_dispatch` with `build_only: true` (builds all platforms, signs/notarizes/publishes nothing, needs no `MAC_NOTARIZE_REQUIRED`); then a real release (push to `Prod-Sid` or a `v*` tag) must log `[notarize] submitting ... to Apple` and `[notarize] done`; then on a Mac download the published `.dmg`/`.zip` from the downloads host and confirm `spctl -a -vvv -t install BlissWork.app` reports `accepted` / `source=Notarized Developer ID`.
7. Ongoing: track certificate expiry and the app-specific password/API key validity; if rotated or revoked, update the secret promptly — a real release now hard-fails by design until fixed.

### 10.11 Apple Silicon release runbook (workflow path)

One Electron codebase; the arm64 Mac build is a separate workflow and a separate electron-builder config; Windows/Linux (`release.yml`, `package.json` `build`) are untouched.

| Piece | File |
|---|---|
| Workflow (manual dispatch `release-macos.yml`, concurrency group `release-macos-desktop`, nothing publishes) | `.github/workflows/release-macos.yml` |
| arm64-only builder config = `package.json` `build` + 2 mac overrides (target arm64 only — an explicit per-target arch beats the `--arm64` CLI flag; drop non-arm64 koffi prebuilds) | `apps/desktop/electron-builder.mac-arm64.cjs` |
| Fuse flip + ad-hoc re-seal on arm64 (macOS hosts only) | `apps/desktop/build/fuses.cjs` |
| Notarization hook (fail-closed with `MAC_NOTARIZE_REQUIRED`) | `apps/desktop/build/notarize.cjs` |
| Release gate (arch, plist, ASAR, fuses, manifest, codesign/spctl/stapler) | `scripts/verify-macos-release.mjs` |

The same sequence runs on a real Mac without Actions via `make desktop-release-macos-local` (shares `notarize.cjs`, the config and the verify script).

Prerequisites (none can be satisfied from the repo): Developer ID Application cert; the five secrets (set in GitHub, never in files); Apple Silicon hardware for the checklist (Linux inspection is not a substitute).

Running: (1) Actions → *Release macOS (Apple Silicon)* → **`mode=validate`** — no secrets read; unsigned but must still pass `codesign --verify --deep --strict` because the app is re-sealed ad hoc after the fuse flip; expect green before spending a notarization. (2) `mode=release` with `version=X.Y.Z` (the version the Windows/Linux release uses); missing credentials fail the run immediately and by name. (3) Read the job summary: every line must be PASS; **BLOCKED** means that check did not run — not a pass. (4) Download `installers-macos-arm64-release`, publish by hand **[WRITE]**: `bash Bliss-Work/scripts/publish-desktop.sh <dir>` (copies `BlissWork-mac-*.zip`, which `latest-mac.yml` points at).

**Hardware checklist** (not executed — no Mac was available): on clean macOS 13, 14, 15 and newest, Apple Silicon, with the quarantined dmg **and** zip — Gatekeeper opens it with no override and `spctl -a -vv` says *Notarized Developer ID*; Activity Monitor Kind = **Apple** (not Intel); camera/mic prompts, deny then re-enable, in-app deep link opens the right pane; **login item** registers once, reboot → starts hidden in tray with no window, remove in System Settings → relaunch → stays removed; **notifications** (signed build) in foreground/minimised/tray-only, click routes, deny shows `[notifier] OS notification failed:` in the log; **auto-update** install N-1 (signed), publish N, confirm update → relaunch on N, repeat with the x64 build under Rosetta (should land on arm64); **screen share** macOS 15+ system picker, 13/14 primary display only, Screen Recording denial/recovery; **sticky notes** above other windows and fullscreen apps, across Spaces/displays, after display changes and reboot (they float above everything; Windows places them on the desktop layer); calls 1:1 and group, device switching, echo/noise suppression (never measured on macOS); files upload/download/open/save/drag-drop; Dock hides on close-to-tray and returns when a window shows; Cmd+Q quits; `taskboard://` cold and warm.

### 10.12 Real-hardware validation runbook

All rows are **To be executed**; nothing has been run and no pass/fail is claimed. Requires a real signed+notarized build (§10.10) and Apple hardware. Run GK-* on a machine that has **never** trusted this app (a clean VM/second machine — the build machine can mask a Gatekeeper failure); capture `sw_vers` and `uname -m` for every row (x64/arm64 and Rosetta-specific failures); file results back in place, not in a parallel document.

| ID | Procedure | Expected |
|---|---|---|
| GK-01 | `codesign --verify --deep --strict --verbose=2 BlissWork.app` on the `.app` from a CI-built `.dmg` | exits 0, no "not signed"/"invalid signature" |
| GK-02 | `codesign -dv --verbose=4 BlissWork.app` | `Authority=Developer ID Application: <org> (<team>)`; `flags=…runtime` |
| GK-03 | `xcrun notarytool submit BlissWork.dmg … --wait` | `status: Accepted` |
| GK-04 | on non-Accepted: `xcrun notarytool log <id> …` | identifies the rejected entitlement/signature issue |
| GK-05 | `xcrun stapler validate BlissWork.app` (and/or `.dmg`) | "The validate action worked!" |
| GK-06 | fresh machine, no network needed: `spctl --assess --type execute --verbose=4 BlissWork.app` | `accepted`, `source=Notarized Developer ID` |
| INS-01 | `.dmg` downloaded from the downloads host; drag to `/Applications` | standard drag-install, no corruption warning |
| INS-02 | first launch from `/Applications` (not the mounted dmg) | no "unidentified developer" block |
| INS-03 | observe first-launch confirm dialog | confirm dialog only (expected even for notarized apps), not a block |
| INS-04 | `~/Library/Application Support/BlissWork` | created, writable, expected subfolders |
| INS-05 | `safeStorage.isEncryptionAvailable()` / session persistence across relaunch | true on a signed Keychain-trusted build; session survives relaunch |
| LC-01 | title bar | traffic lights positioned per `trafficLightPosition`, not overlapping content |
| LC-02 | toggle light/dark | overlay/traffic-light appearance updates (`ipc-window-theme.ts`) |
| LC-03 | `Cmd+Q` | app quits |
| LC-04 | red close button | matches intended close-to-tray/quit design |
| LC-05 | Dock "Quit" vs window close | consistent tray/dock state |
| DL-01 | open `taskboard://…` with app not running | launches and routes (`deep-link-cold-start.ts`) |
| DL-02 | same with app running | existing window focused and routed, no second instance |
| DL-03 | `plutil -p BlissWork.app/Contents/Info.plist \| grep -A5 CFBundleURLTypes` | scheme `taskboard`/`BlissWork` listed |
| PERM-01/02/03 | fresh install, start a call / join / share location | camera / mic / location prompts with the `NS*UsageDescription` strings |
| PERM-04 | camera/mic denied at OS level, attempt a call | app deep-links to `x-apple.systempreferences:` rather than failing silently |
| PERM-05 | screen share during a call | native system picker (`useSystemPicker`), not an in-app one |
| CALL-01/02 | 1:1 call with another platform; screen share from macOS | audio/video both ways; remote sees the screen |
| CALL-03 | mic noise-suppression toggle | applied (needs a real engine/browser measurement; a synthetic check is insufficient) |
| DESK-01 | close main window with tray present | **Dock icon hides** (implemented since the original "known gap" wording, §10.13) — confirm on hardware |
| DESK-02/03 | sticky note: switch Space; another app fullscreened | follows the Space; floats above the fullscreen app |
| DESK-04/05 | open at login, reboot; inspect Login Items / `~/Library/LaunchAgents` | starts hidden, no window flash; entry present and matches app identity |
| UPD-01 | older signed build, newer on feed | detects via `latest-mac.yml`, downloads the `.zip` (never the dmg) |
| UPD-02 | apply update | relaunches on the new version, no manual reinstall |
| UPD-03 | `update-integrity.ts` second-source hash vs live `SHA256SUMS.txt` | passes |

### 10.13 macOS release security hardening — 2026-11-03 (fail-closed notarization; Dock hide)

(This heading is the target of the citations in `apps/desktop/build/notarize.test.mjs` and `apps/desktop/src/main/main-window-lifecycle.test.ts`.)

**Root cause.** `notarize.cjs` (the `afterSign` hook) returned successfully when Apple credentials were absent, with no distinction between a local build and a CI production release, so a real release could ship an unsigned/un-notarized mac artifact with every job green; `release.yml` only emitted a preflight `::warning::`.

**Change.** (1) `notarize.cjs`: new `MAC_NOTARIZE_REQUIRED`. Unset (local/dev) → unchanged graceful skip. Armed → missing credentials `throw`, failing the `afterSign` step, `electron-builder --publish never`, the "Package installers" step and the `build (macos-latest)` job. The `notarize()` call itself was already unguarded so submission/timeout/stapling failures already failed the build. (2) `release.yml`: the "Package installers (mac signed + notarized here)" env sets `MAC_NOTARIZE_REQUIRED: ${{ (runner.os == 'macOS' && inputs.build_only != true) && 'true' || '' }}` — real releases (push to `Prod-Sid`, `v*` tag, non-`build_only` dispatch) arm it; `build_only` leaves it unset and still produces an inspectable unsigned artifact; Windows/Linux untouched. `release-macos.yml` arms it for `mode=release`. (3) Dock: `main-window-lifecycle.ts` calls `app.dock.hide()` when the window closes to tray and when launching hidden, and `app.dock.show()` on the window `show` event (covers `focusMain()`, `activate` with no windows, renderer recovery), strictly behind `process.platform === "darwin"`. `sticky-window.ts`'s `setVisibleOnAllWorkspaces` was already correct and untouched.

| Scenario | Before | After |
|---|---|---|
| Real release, mac secrets absent | "succeeds", ships unsigned `.dmg`/`.zip`; only a preflight warning | `build (macos-latest)` fails at "Package installers"; mac not published; the `release` job's per-platform coverage ships the others and marks mac `❌ build failed` |
| Real release, secrets present and valid | signs + notarizes | unchanged |
| `build_only`, secrets absent | unsigned artifact for inspection | unchanged |

**Follow-up review (2026-11-04), both Medium, resolved in `notarize.cjs`:**
- **M-1** — the gate was a case-sensitive `=== "true"`. Now `isNotarizeRequired()` = `/^true$/i.test(process.env.MAC_NOTARIZE_REQUIRED || "")`: matches any casing of exactly `true`; `"1"`, `"yes"`, `"false"`, empty and unset do not arm it (cannot be inverted into a bypass).
- **M-2** — armed, the hook only threw when it would otherwise skip notarization and never named what was missing. Now a fail-fast check right after the darwin-platform check validates `REQUIRED_RELEASE_VARS` = `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` and throws naming only the missing variable **names**, never values. The `APPLE_API_*` path is intentionally not in the required set (no workflow wiring). The older `hasPassword`/`hasApiKey` throw stays as a defensive, unreachable fallback.
- Tests (`notarize.test.mjs`): `describe("M-1")` (true/TRUE/True arm; false/""/unset/1/yes do not) and `describe("M-2")` (armed with only `APPLE_ID` → names the four missing, never the set value; all five present → `notarize()` called once, via a Node CJS `require.cache` stub because Vitest ESM mocking does not intercept `notarize.cjs`'s own `require`); the pre-existing success test now also sets the two `MAC_CSC_*` vars. `main-window-lifecycle.test.ts` covers Dock hide/show with a platform guard.
- Files touched: `apps/desktop/build/notarize.cjs`, `notarize.test.mjs`, `.github/workflows/release.yml`, `apps/desktop/src/main/main-window-lifecycle.ts`, `main-window-lifecycle.test.ts`. The preflight soft warning was kept; no dependency or lockfile change; no Windows/Linux paths; no real build, release or publish was run.
- Current-tree cross-check (2026-12-04): `notarize.cjs` still contains the `REQUIRED_RELEASE_VARS`/`isNotarizeRequired()` logic; `release.yml` still sets `MAC_NOTARIZE_REQUIRED` as above (and has the §10.7 item 4 latent bug).

## Known limitations

- Linux builds: no DMG, no signing/notarization, arm64 zip does not launch on Apple silicon, runtime unverified (§2, §7, §9).
- No signed macOS build, notarization submission, hardware run or CI run was ever observed; credentials absent as of the last check (§10.1).
- `setContentProtection` is not honoured by ScreenCaptureKit capture on current macOS (deterrence only; `../SECURITY.md` §8). Minimum macOS 12 (Electron 42; Electron 44 raises it to 13). Idle/foreground-app tracking is Windows-only.
- Universal binary unverified; `minimumSystemVersion` not set; `release.yml` has no signature verification step and the `MAC_CSC_KEY_PASSWORD` export bug (§10.7).
- Unresolved: publish-script/artifact-name mismatch (§4).

## Related documentation

- `../DESKTOP_RELEASE.md` — generic desktop release/signing procedure, section F "macOS — local Mac release".
- `../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`, `../architecture/FRONTEND_LOADING_AND_NAVIGATION.md` — mention the mac runbook.
- `../SECURITY.md` §8 — screen-capture limits.
- Merged from `MACOS_RELEASE_DECISION.md` (incl. its Appendices A–C and the merged Apple Silicon runbook, hardware validation runbook and release security hardening records) and the previous version of this file. Documents that still cite sections of `MACOS_RELEASE_DECISION.md` by name (`../DESKTOP_RELEASE.md`, `../architecture/FRONTEND_LOADING_AND_NAVIGATION.md`, `../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`, `../README.md`, and test comments in `apps/desktop`) should be repointed to §10.11, §10.12 and §10.13 here.

## Last verified

2026-12-04 — consolidated from 2 source documents; not re-verified against a live system. Re-checked in the source tree on 2026-12-04 (read only, nothing run): the Makefile targets and help text, `scripts/desktop-build-macos-linux.sh`, `scripts/publish-macos-testing-builds.sh`, `scripts/verify-macos-testing-publish.sh`, `notarize.cjs` header/required-vars, `release.yml` signing and package steps, `release-macos.yml` header and `electron-builder.mac-arm64.cjs`. The §1–§9 build facts (2026-11-04 runs) and all §10 audit evidence (2026-11-03/04) are carried from the sources unchanged.
