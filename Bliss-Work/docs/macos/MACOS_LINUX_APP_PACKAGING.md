# macOS App Packaging From Linux (Unsigned, Dev/Smoke-Test Only)

This documents the **implemented** feature, following up on a read-only feasibility study (retired; its still-valid constraints are in §9) and the
proof-of-concept build recorded in §9.1 below. This is the user-facing "how to run it" reference.

## 1. What this is

A way to produce **unsigned** macOS `.app` bundles and `.zip` archives for
BlissWork desktop, for both `x64` and `arm64`, from this Linux VPS, using the
existing Electron application (same main/preload/renderer/IPC code as every
other platform — nothing mac-specific was duplicated or rebuilt).

This is **dev/smoke-test/inspection tooling only**. It does not sign, does
not notarize, and does not produce anything that should ever be distributed
to a real user. It does not touch the production release pipeline
(`make desktop-release`, `make desktop-release-local`, `.github/workflows/release.yml`)
at all.

## 2. What this is NOT

- **Not signed.** Code signing (`codesign`) only runs on macOS; Linux
  unconditionally skips it (`skipped macOS application code signing
  reason=supported only on macOS`, confirmed in real build logs).
- **Not notarized.** `build/notarize.cjs`'s existing `afterSign` hook is
  unmodified and untouched by this feature. With no Apple credentials and no
  `MAC_NOTARIZE_REQUIRED` set (this script never sets it), it logs
  `[notarize] Apple credentials not set — skipping notarization` and exits
  0, exactly as it already does for any other local/dev build.
- **Not a DMG.** DMG creation is not attempted. The experiment in §9.1
  proved it fails for two independent, unfixable-on-Linux reasons:
  1. electron-builder's default DMG path (no custom
     `background`/`backgroundColor` configured) calls the macOS-only `sips`
     binary to measure the background image, which does not exist on Linux.
  2. Even bypassing that, the `dmgbuild-bundle` tool electron-builder
     downloads to actually write the `.dmg` is itself a macOS Mach-O binary
     (confirmed via `od`), not a Linux-executable tool despite its
     architecture-only release naming.
- **Not proof the app runs on macOS.** A successful package build only
  proves the bundle's static structure (Info.plist, executable architecture,
  resources, asar) is well-formed. It does not exercise app startup, IPC,
  windowing, or any runtime behavior — see section 6.

## 3. How it works

A new script, `scripts/desktop-build-macos-linux.sh`, reuses the exact same
pinned build image the proven Windows/Linux cross-build already uses
(`electronuserland/builder@sha256:41ae540902461b6cbc988987db79547fcc10cda04d2a6c6367504f59d4b37c64`,
same image `scripts/desktop-build-in-container.sh` / `make desktop-build-local`
pull via `scripts/setup-desktop-build-env.sh`), and the same cached
`desktop_node_modules` / `desktop_electron_cache` / `desktop_builder_cache`
Docker volumes — no `npm install`/`npm ci` is run by this script; it reuses
whatever is already installed, exactly like the existing Linux/Windows path.

For each arch (`x64`, `arm64`) it runs, inside the container:

```
node node_modules/.bin/electron-vite build
node node_modules/.bin/electron-builder --mac zip --<arch> --publish never \
  -c.directories.output=/workspace/release-macos-linux-build/mac-<arch>
```

with `CSC_IDENTITY_AUTO_DISCOVERY=false` set in the container environment (no
code-signing identity lookup attempted) and no `CSC_LINK` / `MAC_CSC_*` /
`APPLE_*` / `MAC_NOTARIZE_REQUIRED` variables set at all.

`-c.directories.output` is a **CLI config override**, not a `package.json`
edit — `apps/desktop/package.json`'s `build.mac.target` array (still `dmg` +
`zip`, both arches, used by the real release pipeline) is untouched. `--mac
zip` on the CLI restricts *this invocation* to the zip target only; it does
not change what `make desktop-release`/`desktop-release-local` or CI builds.

## 4. Commands

```
make desktop-release-macos             # labels output as a normal (non-smoketest) unsigned build
make desktop-release-macos-smoketest   # same process, smoke-test-labeled artifacts
```

Both targets only check that the pinned build image is present (prompting to
run `scripts/setup-desktop-build-env.sh` if not) and then call
`scripts/desktop-build-macos-linux.sh`. Neither target was added to
`desktop-release` / `desktop-release-local`, and neither modifies any
existing Makefile target.

Equivalent direct invocation:
```
bash scripts/desktop-build-macos-linux.sh release      # or: smoketest
```

## 5. Output

Artifacts are written to **`release-macos-linux-build/`** at the repo root
(gitignored — see `.gitignore`'s `release-macos-linux-build/` line). This
directory is new and distinct from every existing build output directory
(`apps/desktop/release/`, used by Windows/Linux/real-mac-release builds, and
`apps/desktop/out/`, the electron-vite build output) — nothing here can
collide with or overwrite a real release.

Layout produced by a real run on this host:
```
release-macos-linux-build/
  mac-x64/
    mac/BlissWork.app/...
    BlissWork-mac-x64.zip
    BlissWork-mac-x64.zip.blockmap
  mac-arm64/
    mac-arm64/BlissWork.app/...
    BlissWork-mac-arm64.zip
    BlissWork-mac-arm64.zip.blockmap
```

The script prints an explicit unsigned/non-production warning and the
resolved artifact paths at the end of every run. Note: the artifact filenames
themselves (`BlissWork-mac-<arch>.zip`) follow the repo's existing
`artifactName` convention from `package.json` (`BlissWork-mac-${arch}.${ext}`)
rather than an extra filename suffix — the unsigned/smoke-test status is
communicated via the script's printed warning and this document, not a
filename change, since editing the shared `artifactName` template would have
required touching `package.json`'s `build.mac` block, which is explicitly
off-limits for this feature.

## 6. Validated (2026-11-04, real build on this host)

Both arches built successfully (`electron-builder` exit 0) and were
inspected directly:

| Check | x64 | arm64 |
|---|---|---|
| `.app` directory exists | yes | yes |
| `Info.plist` parses, `CFBundleIdentifier=com.blisswork.desktop` | yes | yes |
| `CFBundleShortVersionString` matches `apps/desktop/package.json` version (`0.1.0`) | yes | yes |
| `Contents/MacOS/BlissWork` is Mach-O, correct arch | `Mach-O 64-bit x86_64 executable` | `Mach-O 64-bit arm64 executable` |
| `Contents/Resources/` present (icons, locales, asar) | yes | yes |
| `.zip` opens and contains `BlissWork.app/...` with structure preserved | yes, 705 files | yes, 705 files |
| Code signing | skipped (`reason=supported only on macOS`) | skipped |
| Notarization | skipped (`[notarize] Apple credentials not set`) | skipped |
| DMG attempted | no | no |

### Native dependency note (koffi)

`koffi` (the Windows-only native module used elsewhere in the app) is
bundled unpacked at `Contents/Resources/app.asar.unpacked/node_modules/koffi/`
in **every** platform's build, including this mac build — its own
`build/koffi/<platform>_<arch>/` subfolders for `darwin_x64`, `darwin_arm64`,
`linux_x64`, `linux_arm64`, and `win32_x64` are all present inside the `.app`.
This is pre-existing behavior of `apps/desktop/package.json`'s `files`
exclusion list (which only excludes `freebsd`/`openbsd`/`musl`/a few
`linux`/`win32` variants, not `linux_x64`/`linux_arm64`/`win32_x64`), not
something introduced by this feature — it was not changed here, since
`package.json` is out of scope. It is extra bundle weight, not a functional
bug: koffi resolves its own platform/arch binary at require-time from
`process.platform`/`process.arch`, so the mac `.app` only ever loads
`darwin_<arch>/koffi.node` at runtime; the Linux and Windows `.node`/`.exe`
binaries inside it are simply unused dead weight. No Linux-specific
*Electron* binaries were found elsewhere in either bundle.

### Existing regression suite

`notarize.test.mjs`, `main-window-lifecycle.test.ts`, `windows.test.ts`: **61
passed, 0 failed** (`npx vitest run build/notarize.test.mjs
src/main/windows.test.ts src/main/main-window-lifecycle.test.ts` from
`apps/desktop/`), matching the last known-good count. These tests were not
modified.

## 7. What this does NOT validate (real-Mac validation still required)

- The app has not been launched on macOS. No runtime check (window opens,
  IPC round-trips, calling/mic/camera permission prompts actually fire,
  auto-update feed behavior, dock integration, native menu, etc.) was or can
  be performed on Linux.
- Gatekeeper/quarantine behavior on a real downloaded, unsigned `.app` was
  not exercised.
- No verification was done of behavior under macOS's actual hardened runtime
  enforcement (the entitlements file is applied at build time but its
  *effects* only matter once code signing + Gatekeeper are in play on real
  macOS).
- Apple Silicon-specific runtime behavior (Rosetta vs. native) was not
  exercised — only that the arm64 binary's Mach-O header reports the
  correct architecture.

## 8. Production distribution — unchanged, still real-Mac/CI only

Nothing here changes how BlissWork actually ships to macOS users. Per
§9 and §9.1,
and confirmed again here: a production macOS release still requires
building, signing, notarizing, and DMG-packaging on real macOS hardware or
macOS CI runners (as `.github/workflows/release.yml`'s existing macOS
release leg already does, with `build/notarize.cjs`'s `MAC_NOTARIZE_REQUIRED`
fail-closed gate enforcing that signing/notarization actually happened). This
feature does not add, replace, or bypass any part of that pipeline — it adds
a Linux-only side channel for building/inspecting unsigned `.app`/`.zip`
output for development and smoke-testing purposes, nothing more.

## 9. Platform constraints (merged from the retired `MACOS_LINUX_CROSS_BUILD_FEASIBILITY.md`)

That study (2026-11-04, static analysis of electron-builder / dmg-builder / `@electron/notarize` **26.18.0**, no build run) concluded "partially possible on Linux". The experiment then confirmed `.app`/`.zip` and **refuted its optimistic reading of DMG** (§9.1: `sips` is absent on Linux, and the downloaded `dmgbuild-bundle` is a macOS Mach-O). What remains true and still matters:

| Capability on a Linux host | Verdict | Why |
|---|---|---|
| Unsigned `.app` + `.zip`, x64 and arm64 | **Works** (experiment) | Electron darwin binaries are downloaded by architecture, independent of the host OS — the same mechanism the existing Windows cross-build uses |
| `.dmg` | **Does not work** (experiment) | `sips` missing; vendor DMG tool is macOS-only |
| Developer ID code signing | **Blocked** | electron-builder's `macCodeSign.js` returns early when `process.platform !== "darwin"` ("skipped macOS application code signing"), and signing shells out to `/usr/bin/security` and `/usr/bin/codesign`, which exist only on macOS |
| Notarization and stapling | **Blocked** | `@electron/notarize` drives `xcrun notarytool` / `xcrun stapler` (Xcode CLT, macOS only; Apple's licence limits them to Apple hardware). Third-party `rcodesign` could call Apple's APIs from Linux but is not in this dependency tree and is not what `notarize.cjs` invokes |
| Native dependency `koffi` | **Not an obstacle** | It has no package-level `os`/`cpu` gate and ships darwin prebuilds in the asar, but is only `import()`ed in Windows-only code paths; nothing is compiled at install |
| Universal (fat) binary | **Unverified** | not configured; `@electron/universal` merges in JS so it is not inherently Mac-only, but there is no evidence from this repo |
| Any signed, notarized, Gatekeeper-clean release | **Requires macOS** | every production release |

`build/notarize.cjs`'s `MAC_NOTARIZE_REQUIRED` gate is a credential-presence gate, orthogonal to the host: it makes a real release hard-fail rather than silently ship unsigned; it cannot make signing work on Linux. Re-verify these against the installed tool versions after any electron-builder upgrade: the platform gates are upstream code and can change.
A packaging detail that bit in practice: flipping Electron fuses (`build/fuses.cjs`, `afterPack`) rewrites a page of the Electron Framework and invalidates its ad-hoc signature; Apple silicon refuses to launch such a binary, so a **Linux cross-built arm64 zip is not launchable** (x64 has no signature to break). `fuses.cjs` re-seals with `codesign` only on a darwin host.

### 9.1 DMG-on-Linux experiment record (2026-11-04; the former `MACOS_LINUX_DMG_EXPERIMENT.md`, recover with `git show 8e2fe50a:Bliss-Work/docs/macos/MACOS_LINUX_DMG_EXPERIMENT.md`)

Method: a scratch copy of the repository (about 1.1–1.2 GB, outside the repo, deleted afterwards; no `npm install` was run) built with `electron-builder --mac` inside the pinned `electronuserland/builder:wine` container, with zero source changes, no Apple credentials, and `notarize.cjs` taking its existing graceful-skip path. The static study that preceded it had hypothesised, from reading `dmg-builder@26.18.0` alone, that the macOS requirement for DMG creation had been engineered away. **Verdict: partially confirmed.** `.app` and `.zip` for x64 and arm64 build and are structurally correct; `.dmg` is **rejected**, for two independent reasons:

1. **`sips` is missing (`sips process failed ENOENT`).** The repo's `dmg: { title: "BlissWork ${version}" }` sets no `background` or `backgroundColor`, so `dmg-builder/out/dmg.js` falls back to its bundled template `background.tiff` and measures it with macOS-only `sips`. No package, bundled fallback or shim for `sips` exists in the dependency tree.
2. **Even routed around (a `backgroundColor` override), the vendor tool is macOS-only.** The downloaded `dmgbuild-bundle` is keyed only by architecture in its release name, but its binary is a macOS Mach-O executable, not runnable on Linux.

Classification: not an explicit electron-builder platform gate (unlike code signing, which logs `process.platform !== "darwin"`); not a `koffi` failure; not a repo config error (the DMG config is ordinary); not missing infrastructure on the host. Remaining limitations are those in the table above.

