# macOS DMG Cross-Build Experiment — Actual Build Results

Experiment date: 2026-11-04. This is a controlled build experiment that
follows up on the read-only static analysis in
`MACOS_LINUX_CROSS_BUILD_FEASIBILITY.md`, which hypothesized — from source
reading alone, UNVERIFIED — that `dmg-builder@26.18.0` no longer needs
macOS's `hdiutil` to create a `.dmg` because it downloads an
architecture-keyed `dmgbuild-bundle` tool instead. This document reports
what actually happened when that hypothesis was tested with a real
`electron-builder --mac` invocation on Linux.

**This experiment corrects the prior document's optimistic reading on the
DMG question.** `.app`/`.zip` packaging is confirmed to work. DMG creation
is confirmed to fail, for two independent reasons, one of which directly
contradicts the "arch-keyed, not OS-keyed" interpretation of the downloaded
`dmgbuild-bundle` tool.

## 1. Environment

- Host OS: Ubuntu 25.04 (Plucky Puffin), kernel `6.14.0-37-generic`
- Host arch: `x86_64`
- Docker: `29.8.0` (invoked via `sudo -n docker`, as required on this host)
- Pinned build image: `electronuserland/builder@sha256:41ae540902461b6cbc988987db79547fcc10cda04d2a6c6367504f59d4b37c64`
  (the same image `scripts/setup-desktop-build-env.sh` / `make desktop-release-local`
  use today for the proven Windows/Linux cross-build; tagged locally as
  `electronuserland/builder:wine`, already present on this host)
- Node inside the container: `v22.23.1`
- `electron-builder` version confirmed in the scratch copy's
  `node_modules/electron-builder/package.json`: exactly `26.18.0` (matches
  the version the prior feasibility doc read statically)
- Disk space: host filesystem was at **96% full, 8.9G free** before the
  experiment started (193G total, 184G used) — this bounded how much could
  safely be copied/built; see section 2.

## 2. Scratch copy setup

Built at `/home/ubuntu/scratch-macos-dmg-experiment/Bliss-Work/` (outside
the git repo, disposable, since removed — see section 7). Given the tight
disk budget, the copy was scoped to the minimum needed for npm workspace
resolution rather than the whole monorepo:

- `package.json`, `package-lock.json` (workspace root)
- root `node_modules/` (1.1G — copied as-is from the real tree rather than
  re-installed, preserving its pinned versions; this is where
  `electron-builder`/`dmg-builder`/`@electron/notarize` actually live via
  npm workspace hoisting)
- `apps/desktop/` (source only — `node_modules`, `release`, `out` excluded
  via rsync, then `apps/desktop/node_modules` — 4.7M, the few packages not
  hoisted — copied back in separately)
- `packages/app/`, `packages/shared/`, `packages/ui/` (the three
  `@taskboard/*` workspace deps `apps/desktop/package.json` declares)
- `node_modules/@taskboard/*` symlinks were preserved verbatim (relative
  symlinks `../../packages/app`, `../../apps/desktop`, etc.), so they
  resolved correctly even though `services/graph-gw`, `apps/mobile`,
  `apps/web` were never copied (those symlinks were left dangling —
  harmless, nothing in the mac packaging path touches them)

No `npm install`/`npm ci` was run anywhere, in the scratch copy or the real
tree — the existing installed `node_modules` was reused directly. Total
scratch copy size: ~1.1–1.2G. No new npm install was needed, and disk never
dropped below ~7.0G free at the lowest point (during the arm64 zip build,
which downloads its own ~90MB darwin-arm64 Electron zip into the
container's cache). The scratch directory was removed in full after the
experiment; final disk state returned to the pre-experiment baseline
(8.9G free).

## 3. Build config inspected (read-only, unchanged)

From `apps/desktop/package.json`'s `build.mac` block:
- Targets: `dmg` and `zip`, both `arch: ["x64", "arm64"]`
- `hardenedRuntime: true`, `gatekeeperAssess: false`, entitlements set
- `notarize: false` (misleading name — real notarization logic lives in
  `build/notarize.cjs`'s `afterSign` hook, confirmed unchanged)
- `dmg: { title: "BlissWork ${version}" }` — **no `background` or
  `backgroundColor` override configured**, which turned out to matter (see
  section 6.1)

`build/notarize.cjs` was read and confirmed to do exactly what the prior
doc said: it is a no-op when Apple credentials
(`APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID`, or
`APPLE_API_KEY*`) are absent from the environment, and only becomes a hard
failure when `MAC_NOTARIZE_REQUIRED=true` is explicitly set (which only
happens in the real mac release leg of `.github/workflows/release.yml`).
Neither that variable nor any Apple credential was set in this experiment.
The actual run logs confirm the graceful skip fired as expected (section 5).

## 4. Exact commands used

Renderer/main build (required before packaging — `out/main/index.js` is
`package.json`'s `main`):
```
docker run --rm -v <scratch>/Bliss-Work:/project -w /project/apps/desktop \
  -e ELECTRON_MAJOR_VER=42 electronuserland/builder:wine \
  /project/node_modules/.bin/electron-vite build
```
Succeeded (`✓ built in 16.70s`).

Packaging — electron-builder v26's CLI accepts `-m/--mac` with a target
list, and separate `--x64`/`--arm64` boolean flags (confirmed via
`electron-builder --help` inside the container; no `=` syntax needed):
```
docker run --rm -v <scratch>/Bliss-Work:/project -w /project/apps/desktop \
  -e CSC_IDENTITY_AUTO_DISCOVERY=false electronuserland/builder:wine \
  /project/node_modules/.bin/electron-builder --mac zip --x64 --publish never

docker run --rm -v <scratch>/Bliss-Work:/project -w /project/apps/desktop \
  -e CSC_IDENTITY_AUTO_DISCOVERY=false electronuserland/builder:wine \
  /project/node_modules/.bin/electron-builder --mac zip --arm64 --publish never

docker run --rm -v <scratch>/Bliss-Work:/project -w /project/apps/desktop \
  -e CSC_IDENTITY_AUTO_DISCOVERY=false electronuserland/builder:wine \
  /project/node_modules/.bin/electron-builder --mac dmg --x64 --publish never

docker run --rm -v <scratch>/Bliss-Work:/project -w /project/apps/desktop \
  -e CSC_IDENTITY_AUTO_DISCOVERY=false electronuserland/builder:wine \
  /project/node_modules/.bin/electron-builder --mac dmg --x64 --publish never \
  -c.dmg.backgroundColor='#ffffff'
```
No `MAC_NOTARIZE_REQUIRED`, `CSC_LINK`, or any `APPLE_*` variable was ever
set. `electron-builder` was invoked via its resolved absolute path inside
`node_modules/.bin` rather than `npx` to avoid `npx`'s own package-missing
interactive prompt (the container's `npx` defaults to asking to install a
mismatched version, which fails non-interactively).

## 5. Results: `.app` and `.zip` — CONFIRMED working

Both x64 and arm64 zip builds completed with exit code 0. Decisive log
lines (x64 run; arm64 was identical modulo arch):

```
• packaging       platform=darwin arch=x64 electron=42.11.18 appOutDir=release/mac
• downloaded      label=electron progress=100%
• downloaded electron zip extracted successfully  output=/project/apps/desktop/release/mac
• skipped macOS application code signing  reason=supported only on macOS
[notarize] Apple credentials not set — skipping notarization (build stays ad-hoc/unsigned).
• building        target=macOS zip arch=x64 file=release/BlissWork-mac-x64.zip
• downloaded      label=7zip-linux-x64.tar.gz progress=100%
• building block map  blockMapFile=release/BlissWork-mac-x64.zip.blockmap
```
Exit code: `0` for both architectures.

This confirms, with an actual build rather than static analysis:
- Signing is skipped gracefully (`isSignAllowed()`'s Linux gate, as the
  prior doc predicted from source)
- Notarization is skipped gracefully (no credentials set, no
  `MAC_NOTARIZE_REQUIRED` — exactly `notarize.cjs`'s documented dev-build
  behavior, unmodified)
- Darwin x64 and arm64 Electron prebuilts download and assemble into a
  working `.app` bundle structure on a Linux host with no emulation layer
  (no Wine-equivalent was needed, unlike the Windows NSIS leg)
- The resulting `.zip` is a plain ZIP archive, created via a downloaded
  Linux-native `7zip-linux-x64` tool — no macOS tool involved at all for
  this target

## 6. Results: DMG — REJECTED (fails for two independent reasons)

### 6.1 First failure: `sips` ENOENT

The default build config (`dmg: { title: "..." }`, no `background` or
`backgroundColor`) triggered `dmg-builder/out/dmg.js`'s fallback: when
neither option is set, it calls `computeBackground(packager)`, which
resolves to the **bundled template `background.tiff`** shipped inside
`dmg-builder` itself (since this repo's `apps/desktop/build/` has no
custom `background.png`/`.tiff`). Because that resolved path is non-null,
`dmgUtil.js`'s `customizeDmg()` takes the branch that calls
`getImageSizeUsingSips(settings.background)` to measure the background
image's pixel dimensions for the DMG window layout — and `sips`
(Scriptable Image Processing System) is a macOS-only system binary with no
Linux build, present in no npm package, bundled nowhere in this dependency
tree:

```
• building        target=DMG arch=x64 file=release/BlissWork-mac-x64.dmg
⨯ sips process failed ENOENT
  failedTask=build stackTrace=Error: sips process failed ENOENT
  spawn sips ENOENT
    at /project/node_modules/builder-util/src/util.ts:192:18
```
Exit code: `1`.

This is a real, reproducible blocker, independent of the `dmgbuild-bundle`
question the prior doc focused on — and one the static read missed because
it only inspected `customizeDmg()`'s tail (the `dmgbuild` exec), not the
background-image sizing step that runs first whenever no explicit
`backgroundColor` is configured. **Any DMG build using this repo's current,
unmodified config hits this failure on Linux, every time** — it is not
config-dependent bad luck, it is the default path.

### 6.2 Second failure (after routing around #1): bundled `dmgbuild` binary is a macOS Mach-O executable, not Linux-executable

To see what lies beyond the `sips` blocker — and to directly test the prior
doc's central hypothesis about the `dmgbuild-bundle` tool itself — the same
command was re-run with `-c.dmg.backgroundColor='#ffffff'` (a CLI config
override, not a file edit; `backgroundColor != null` short-circuits the
background-image path entirely, per section 6.1's code read). This got
past `sips` and reached the actual `dmgbuild` exec:

```
• building        target=DMG arch=x64 file=release/BlissWork-mac-x64.dmg
• downloaded      label=dmgbuild-bundle-x86_64-75c8a6c.tar.gz progress=100%
⨯ .../dmgbuild-bundle-x86_64-75c8a6c-c07gq/dmgbuild process failed 1
Command failed: .../dmgbuild-bundle-x86_64-75c8a6c-c07gq/dmgbuild -s /tmp/t-WiU8GZ/1.json BlissWork 0.1.0 .../release/BlissWork-mac-x64.dmg
.../dmgbuild-bundle-x86_64-75c8a6c-c07gq/python/bin/python3: cannot execute binary file: Exec format error
```
Exit code: `1`.

Inspecting the downloaded tool's embedded Python interpreter directly
confirmed why:

```
$ od -An -tx1 -N8 .../dmgbuild-bundle-x86_64-75c8a6c-c07gq/python/bin/python3
 cf fa ed fe 07 00 00 01
```

`cf fa ed fe` (little-endian) is the **Mach-O 64-bit magic number**
(`0xfeedfacf`), not an ELF header (`7f 45 4c 46`). The downloaded
`dmgbuild-bundle-x86_64-75c8a6c.tar.gz` ships a real macOS binary. The
release naming scheme (`dmgbuild-bundle-<arch>` rather than
`dmgbuild-bundle-<os>-<arch>`) is **not, in fact, evidence of cross-platform
intent** — it names the target CPU architecture of the *macOS* build the
tool produces (x86_64 vs arm64 Macs), not a statement that the tool itself
runs on any host OS. The prior feasibility doc explicitly flagged this exact
ambiguity as unverified ("suggestive but not conclusive... unconfirmed
whether the downloaded binary is itself Linux-executable") — the build
experiment resolves it: **it is not.**

### 6.3 Classification

Per the task's failure taxonomy:
- Not "electron-builder refusing Linux cross-packaging" — no explicit
  platform gate rejected the DMG attempt (unlike code signing, which does
  have an explicit, logged `process.platform !== "darwin"` gate); the code
  runs and tries, then fails on tool availability/compatibility.
- **DMG tool incompatibility** — this is the dominant finding, in two
  layers: (a) `sips` is simply absent on Linux (no package, no bundled
  fallback, no cross-platform shim shipped anywhere in this dependency
  tree) and is reached by the default/unconfigured DMG path; (b) even
  routing around that, the vendor-downloaded `dmgbuild-bundle` tool itself
  is a macOS-only Mach-O binary bundle, not portable to Linux despite its
  architecture-only release naming.
- Not a native-dependency (koffi) failure — koffi was never implicated;
  the `.app`/`.zip` builds that exercise the same Electron+koffi packaging
  path succeeded cleanly.
- Not a config failure in the sense of "this repo's config is wrong" — the
  repo's `dmg: { title: ... }` config is ordinary and unremarkable; it is
  electron-builder's own default background-image behavior, combined with
  the vendor tool's actual (not advertised) platform restriction, that
  blocks it.
- Not missing infra on this host — the pinned container, Docker, and
  network access to download the vendor tool all worked exactly as
  expected; nothing was unavailable in this environment that would be
  available in a "properly set up" one.

## 7. Artifact inspection

- `release/BlissWork-mac-x64.zip`: real ZIP archive (`store` compression,
  confirmed via `unzip -l`), **125,725,322 bytes**, containing
  `BlissWork.app/Contents/...` — produced entirely by Linux-native tooling
  (7zip-linux-x64), no DMG/`hdiutil`/`sips` involvement at all for this
  target.
- `release/mac/BlissWork.app/Contents/MacOS/BlissWork` (the unpacked x64
  app's main executable): first 8 bytes `cf fa ed fe 07 00 00 01` —
  genuine Mach-O 64-bit (x86_64) format. This is the real, unmodified
  darwin-x64 Electron binary electron-builder downloaded and assembled —
  not a Linux stand-in.
- `release/mac` unpacked tree: 318M, structurally complete (helper `.app`
  bundles for renderer/plugin processes, `Mantle.framework`, `PkgInfo`,
  `Info.plist` all present — electron-builder's `.app` assembly logic ran
  to completion, it is not a partial/truncated output).
- No DMG artifact exists to inspect — both attempts (section 6.1, 6.2)
  failed before `release/BlissWork-mac-x64.dmg` was ever written.
- No Linux-side tool was available in the pinned container to mount or
  statically inspect an actual DMG (no `7z`, `dmg2img`, or `hdiutil`
  equivalent was tested since none was ever produced) — this is a
  documented limitation but moot here since there is no DMG to inspect.
- Per the task's explicit scope: **no claim is made that this `.app`/`.zip`
  would launch on real macOS** — Gatekeeper behavior on an unsigned,
  unnotarized artifact was not tested and is out of scope here (the prior
  feasibility doc's section 10 already covers why an unsigned mac artifact
  is far more user-hostile than the Windows unsigned-exe case).

## 8. Final verdict

**PARTIALLY CONFIRMED.**

- `.app` bundle assembly and `.zip` packaging for both macOS x64 and arm64:
  **CONFIRMED working** on this Linux host, using the existing pinned
  `electronuserland/builder:wine` container, with zero source changes,
  zero Apple credentials, and the existing `notarize.cjs` graceful-skip
  path firing exactly as designed.
- `.dmg` packaging: **REJECTED.** It fails on Linux for two independent,
  reproducible reasons — a missing `sips` binary on the default
  (no-custom-background) code path, and, even working around that, a
  genuinely macOS-only Mach-O binary inside electron-builder's own
  downloaded `dmgbuild-bundle` vendor tool. The prior feasibility
  document's central technical finding — that `dmg-builder@26.18.0`
  "appears to have engineered away" the macOS requirement for DMG creation
  — **does not hold up under an actual build.** The architecture-only
  (not OS-keyed) naming of the vendor tool, which that document correctly
  flagged as "suggestive but not conclusive," is now shown to be
  non-conclusive in the negative direction: the tool is macOS-only.

## 9. Reproducibility

Every command in section 4 is copy-pasteable and was run against a disposable
scratch copy with no modification to electron-builder, dmg-builder, or any
repo source file. Re-running them against a fresh scratch copy of this
exact commit, with the same pinned image digest, should reproduce identical
results: `.app`/`.zip` succeed, `.dmg` fails at `sips` (or, with
`-c.dmg.backgroundColor` override, fails at the Mach-O `dmgbuild` exec).
Both failures are structural (missing macOS binary; macOS-only vendor
binary), not transient/environmental, so they are expected to reproduce on
any Linux host, not just this one.

## 10. Remaining limitations (unchanged from the prior feasibility doc)

- Signing (Developer ID `codesign`) and notarization (`xcrun notarytool`)
  remain **categorically impossible on Linux** regardless of this
  experiment's DMG result — both are gated by hardcoded
  `process.platform === "darwin"` checks and macOS-only Xcode CLT binaries
  that this experiment did not attempt to work around (per the task's hard
  constraints, no Apple credentials exist here and none were sought).
- This experiment does not change the prior document's Gatekeeper-asymmetry
  finding (section 10 of the feasibility doc): even the `.zip`/`.app`
  artifacts this experiment did produce would be aggressively blocked by
  Gatekeeper on a real Mac with no code signature, more so than the
  Windows SmartScreen case.
- With DMG now rejected rather than merely unverified, **Strategy A (pure
  Linux cross-packaging) is weaker than the feasibility doc's section 11
  suggested** — it can produce an unsigned `.app`/`.zip` for internal
  testing/CI smoke checks, but not even an unsigned `.dmg`, narrowing its
  usefulness further. Strategies B/C (external signing on real macOS, or a
  fully remote/rented Mac) remain the only paths to a DMG at all, let alone
  a signed/notarized/Gatekeeper-clean one.

## Scratch directory / artifact disposition

The scratch copy at `/home/ubuntu/scratch-macos-dmg-experiment/` and all
artifacts it produced (`.app`, `.zip`, cached vendor tool downloads) were
deleted after this experiment concluded. Nothing from this experiment
persists on disk outside this document and the real repository's unchanged
`node_modules`/source. The host's free disk space returned to its
pre-experiment baseline (8.9G free / 96% used) after cleanup.
