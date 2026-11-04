# macOS Cross-Build Feasibility from the Linux VPS

Investigation date: 2026-11-04. Read-only static analysis of the repository
and the exact `electron-builder@26.18.0` / `dmg-builder@26.18.0` /
`@electron/notarize` packages installed under `Bliss-Work/node_modules`. No
build, install, or packaging command was executed. Findings are sourced from
installed package source, `package.json`, the root `Makefile`,
`scripts/desktop-build-in-container.sh`, `apps/desktop/build/notarize.cjs`,
`apps/desktop/build/fuses.cjs`, `apps/desktop/build/entitlements.mac.plist`,
and `.github/workflows/release.yml`.

## 1. Executive verdict

**OPTION B — Partially possible on Linux.** The boundary is precise and
narrower than "DMG always needs a Mac," but still real:

- Building an **unsigned** macOS `.app`, `.zip`, and (as of the exact
  electron-builder version installed here) even a `.dmg`, for both x64 and
  arm64, is now technically crossable from Linux — the installed
  `dmg-builder` no longer shells out to macOS's `hdiutil`/hybrid image tools
  to *create* the DMG; it downloads a prebuilt, architecture-keyed
  `dmgbuild-bundle` tool and invokes that instead (see section 9).
- **Developer ID code signing** is explicitly blocked on Linux by
  electron-builder's own source — not a missing tool, a hardcoded platform
  gate (section 7).
- **Notarization and stapling** are blocked on Linux by `@electron/notarize`
  itself, which shells out to `xcrun notarytool` / `xcrun stapler` — both
  parts of Apple's Xcode Command Line Tools, macOS-only and (per Apple's
  license) only permitted to run on Apple hardware (section 8).

So: unsigned artifacts — plausible on Linux, UNVERIFIED by an actual build
in this investigation. Signed, notarized, Gatekeeper-clean artifacts — not
possible on Linux under any configuration; genuinely requires macOS. BlissWork
ships a hardened-runtime, notarized app (`mac.notarize: false` in
`package.json` is misleading naming — actual notarization happens in
`build/notarize.cjs`'s `afterSign` hook, which is real and required in CI),
so a *useful, installable, non-scary* macOS artifact for BlissWork's own
users still requires real macOS for every production release.

## 2. Existing Windows/Linux build architecture

`make desktop-release` (root `Bliss-Work/Makefile`, lines ~957-984) does not
itself build anything — it dispatches `.github/workflows/release.yml` via
`gh workflow run`, after checking `gh auth status` and that the workflow is
registered. The actual platform builds run in CI:

- **Linux and macOS**: `build` job, matrix `[macos-latest, ubuntu-latest]`,
  native GitHub-hosted runners — i.e. the macOS artifacts BlissWork ships
  today are built on real Apple hardware in CI, not cross-built.
- **Windows**: a separate self-hosted Windows VM job (`runs-on: [self-hosted,
  Windows, X64, blisswork-release]`), signed via SSL.com eSigner (cloud
  signing service, cross-platform by design — not a Windows-vs-Linux signing
  story at all).

`make desktop-release-local` (Makefile ~1006-1035) is the **actual Linux
cross-build path that exists today**, used as a fallback when CI/the runner
is unavailable. It runs `scripts/desktop-build-in-container.sh` inside the
pinned `electronuserland/builder@sha256:41ae...` Docker image on the VPS,
and explicitly only builds Linux (AppImage + deb, native) and Windows (nsis
via Wine, **unsigned** — SSL.com eSigner credentials "only ever live in
CI"). The script's own header comment states macOS is impossible there:
"Apple requires a .dmg be produced and signed on macOS... macOS is skipped."
That comment predates this investigation and reflects the then-current
belief that DMG creation itself needs macOS — section 9 below revisits that
specific claim against the exact installed electron-builder version.

`make desktop-build` (`npm run package -w @taskboard/desktop`) is a thin
host-tooling wrapper, explicitly marked "NOT the release path."

## 3. Electron Builder cross-platform capabilities (installed version)

Installed: `electron-builder@26.18.0` (`apps/desktop/package.json` pins
`^26.15.3`; `node_modules/electron-builder/package.json` resolves to
`26.18.0`; `node_modules/dmg-builder/package.json` is also `26.18.0`).

Evaluated independently, per the task brief's checklist:

| Capability | Cross-buildable from Linux? | Basis |
|---|---|---|
| `.app` bundle (unpacked) | Likely yes | Pure file copy/packaging of Electron's prebuilt darwin framework; no macOS-only step in the packaging path itself. UNVERIFIED by an actual build here. |
| ZIP of the `.app` | Likely yes | Same packaging path; `zip` target has no platform-specific code in `app-builder-lib`'s target dispatch beyond what `.app` assembly needs. |
| DMG | Conditionally yes, for *unsigned* images | `dmg-builder/out/dmg.js`'s `DmgTarget.build()` → `customizeDmg()` writes a `dmgbuild` settings JSON and execs a downloaded `dmgbuild-bundle-<arch>` tool (section 9) — no `hdiutil` call in that path for a normal (non-test) run. |
| Intel x64 | Yes, for packaging | `package.json` `build.mac.target[].arch` already lists `x64`; Electron ships prebuilt darwin-x64 binaries electron-builder downloads regardless of host OS. |
| Apple Silicon arm64 | Yes, for packaging | Same — `arch: [x64, arm64]` already configured; darwin-arm64 Electron prebuilt is likewise just a download. |
| Universal binary | Not configured here, separately feasible | electron-builder supports a `universal` target that merges x64+arm64 app bundles (`lipo`-equivalent via `@electron/universal`, a JS reimplementation of `lipo` for Mach-O merging — does not require Apple's `lipo` binary). Not used in this repo's config (it ships x64 and arm64 separately), so no repo evidence either way; treat as UNVERIFIED — REQUIRES CONTROLLED BUILD EXPERIMENT. |
| Developer-ID-signed app | **No** | `codeSign/macCodeSign.js`'s `isSignAllowed()` returns `false` unconditionally when `process.platform !== "darwin"`, logging "skipped macOS application code signing" / reason "supported only on macOS." This is a hard, intentional gate in electron-builder's own source, not a missing dependency. |
| Notarized app | **No** | `@electron/notarize` (`lib/notarytool.js`) always shells out to `xcrun notarytool` (or a caller-supplied `notarytoolPath`, still an Xcode CLT binary); `isNotaryToolAvailable()` requires it to exist. `xcrun` and the Xcode Command Line Tools are macOS-only and licensed for Apple hardware only. |
| Gatekeeper-approved distribution | **No** | Downstream of both signing and notarization — neither is possible on Linux, so a Gatekeeper-clean artifact cannot be produced there. |

## 4. macOS artifact feasibility matrix

| Artifact | Format only (unsigned) | Signed (Developer ID) | Notarized + stapled | Gatekeeper-clean |
|---|---|---|---|---|
| `.app` (x64) | Plausible on Linux (unverified) | macOS only | macOS only | macOS only |
| `.app` (arm64) | Plausible on Linux (unverified) | macOS only | macOS only | macOS only |
| `.zip` | Plausible on Linux (unverified) | macOS only | macOS only | macOS only |
| `.dmg` | Plausible on Linux (unverified) — see section 9 | macOS only | macOS only | macOS only |
| universal `.app`/`.dmg`/`.zip` | Not configured in this repo; separately plausible (unverified) | macOS only | macOS only | macOS only |

## 5. Native dependency compatibility

Only one native/arch-specific dependency exists in the desktop app: `koffi`
(`apps/desktop/package.json`: `"koffi": "2.16.3"`, pinned per
`koffi-pinned-to-2x-for-prebuilt-win32` prior-task memory).

Verified independently in this investigation:

- `node_modules/koffi/package.json` has **no** `os` or `cpu` field — it is
  *not* package-level gated to `win32`. The prior claim that koffi is
  "gated to win32 only" refers to a **source-level runtime gate**, not a
  package.json platform restriction: `apps/desktop/src/main/desktop-layer.ts`
  and `apps/desktop/src/main/foreground-win32.ts` dynamically `import("koffi")`
  only inside Windows-specific code paths (`foreground-win32.ts`'s own
  comment: "Null off Windows, or when koffi or a binding is unavailable").
  On macOS, that code path is simply never reached; it is not a packaging
  obstacle at all.
- `apps/desktop/package.json`'s `build.files` excludes
  `freebsd/openbsd/musl`, `linux_{armhf,ia32,loong64,riscv64d}`, and
  `win32_{arm64,ia32}` koffi prebuilds from the packaged app, but does
  **not** exclude `darwin_arm64`/`darwin_x64` — both darwin koffi prebuilds
  (confirmed present under `node_modules/koffi/build/koffi/darwin_{arm64,x64}/`)
  ship in the asar as-is today, even though koffi is never invoked on macOS.
  This is config-correct (nothing to fix) but confirms koffi is not a
  macOS-packaging blocker.
- No `postinstall`/`node-gyp`/`electron-rebuild` step rebuilds koffi from
  source — it is 100% prebuilt binaries for every platform/arch, downloaded
  via its own install step, which is itself architecture-keyed rather than
  host-OS-keyed (same download-by-arch pattern electron-builder's own
  `dmgbuild-bundle` toolset uses, per section 3/9). This means macOS
  (x64 and arm64) native-dependency resolution needs no compilation and no
  macOS host — prebuilt binaries are fetched the same way regardless of the
  build host's OS.
- No other native modules, no arch-specific `optionalDependencies`, and no
  build-time compilation step exist in `apps/desktop` beyond `electron-vite
  build` (pure JS/TS bundling) followed by `electron-builder` packaging.

**Conclusion: native dependencies do not block Linux-hosted macOS packaging
for either x64 or arm64.** The blocker, where one exists, is entirely in
electron-builder's own signing/notarization code (sections 7-8), not in
BlissWork's dependency tree.

## 6. Architecture compatibility

Both `x64` and `arm64` are configured in `package.json`'s `build.mac.target`
already (`arch: ["x64", "arm64"]` on both the `dmg` and `zip` targets).
Electron ships prebuilt darwin-x64 and darwin-arm64 framework binaries that
electron-builder downloads by architecture, independent of the build host's
OS/arch (the same mechanism that lets this repo's `electronuserland/builder`
container cross-build the Windows x64 `.exe` on a Linux x64 host today — see
section 10's direct comparison). No universal binary is currently configured;
if desired, `@electron/universal` (bundled inside `app-builder-lib`'s
`universalMacBuilder` logic for the `universal` target) performs the Mach-O
merge itself in JS, so it is not inherently Mac-only — but this repo doesn't
use that target, so no direct evidence from this codebase either way. Treat
universal-binary cross-build as UNVERIFIED — REQUIRES CONTROLLED BUILD
EXPERIMENT (see section 14).

## 7. Signing restrictions

Read directly from `node_modules/app-builder-lib/out/codeSign/macCodeSign.js`:

```js
function isSignAllowed(isPrintWarn = true) {
    if (process.platform !== "darwin") {
        if (isPrintWarn) {
            builder_util_1.log.warn({ reason: "supported only on macOS" }, "skipped macOS application code signing");
        }
        return false;
    }
    ...
```

and the keychain-import path used when signing *is* allowed:

```js
await exec("/usr/bin/security", ["import", paths[i], "-k", keychainFile,
  "-T", "/usr/bin/codesign", "-T", "/usr/bin/productbuild", "-P", password]);
```

This is doubly-enforced: (a) an explicit `process.platform !== "darwin"`
early-return disables signing outright on Linux regardless of credentials
present, and (b) even if that gate were bypassed, the actual signing
mechanism shells out to **hardcoded absolute paths** `/usr/bin/security` and
`/usr/bin/codesign` — binaries that exist only on macOS (they are part of
the OS, not installable packages) and have no functional Linux equivalent.
Tools like `osslsigncode` exist for **Authenticode** (Windows) signing but
there is no open-source equivalent capable of producing an Apple-trusted
Developer ID signature — Apple's code-signing format and root-of-trust chain
are proprietary to `codesign`/Security.framework. `rcodesign` (part of the
third-party `apple-codesign` Rust project) can produce valid Apple code
signatures from Linux using an exported certificate, but it is not present
anywhere in this repo's dependency tree, is not what electron-builder
invokes, and adopting it would be a build-tooling change outside this
investigation's read-only scope — noted here only as a fact for future
planning, not a recommendation.

`notarize.cjs`'s `MAC_NOTARIZE_REQUIRED` gate (verified read-only, unchanged
by this investigation) is orthogonal to the above: it hard-fails a *real
release build* if Apple credentials are missing, so it does not and cannot
make signing work on Linux — it only prevents a release from silently
shipping unsigned when it was supposed to be signed. That invariant remains
accurately described and was not touched.

## 8. Notarization restrictions

Read directly from `node_modules/@electron/notarize/lib/notarytool.js` and
`lib/staple.js`:

```js
function runNotaryTool(args, notarytoolPath) {
    const useXcrun = notarytoolPath === undefined;
    const cmd = useXcrun ? 'xcrun' : notarytoolPath;
    return spawn(cmd, useXcrun ? ['notarytool', ...args] : args);
}
```
```js
const result = yield spawn('xcrun', ['stapler', 'staple', '-v', path.basename(opts.appPath)], ...);
```

`isNotaryToolAvailable()` explicitly throws `"notarytool is not available,
you must be on at least Xcode 13"` if the tool can't be found. `xcrun` and
`notarytool`/`stapler` ship only as part of Xcode / the Xcode Command Line
Tools, which Apple's license restricts to running on Apple-branded hardware.
There is no cross-platform reimplementation of Apple's notarization *client*
bundled anywhere in this dependency tree (the notarization *protocol* is an
HTTP API Apple exposes, and third-party tools like `rcodesign` can call it
from Linux, but `@electron/notarize` — what this repo's `notarize.cjs`
actually calls — only drives it through `xcrun notarytool`). Stapling
(`xcrun stapler staple`) is even more narrowly macOS-only; there is no known
non-Apple-tooling way to staple a notarization ticket onto an app bundle.

`build/notarize.cjs` itself is read-only-confirmed unchanged and accurately
documented: it is a no-op unless Apple credentials are present (dev-skip),
and `MAC_NOTARIZE_REQUIRED=true` (set only by the mac leg of
`release.yml`'s non-`build_only` job) makes missing-credential a hard
failure rather than a silent skip. Nothing about that gate is affected by
whether the *host* is Linux or macOS — it is a credential-presence gate, and
on Linux `isSignAllowed()` would already have skipped signing before
`notarize.cjs` ever got a signed `.app` to submit, so attempting this flow on
Linux today would simply never reach a state where notarization has
anything valid to notarize.

## 9. DMG and ZIP generation feasibility — the DMG claim, verified precisely

This is the central technical correction this investigation makes to the
prior assumption ("Apple requires a .dmg be produced and signed on macOS,"
per `scripts/desktop-build-in-container.sh`'s header comment).

Reading `node_modules/dmg-builder/out/dmg.js` and `dmgUtil.js` for the
**exact installed version** (26.18.0):

- `DmgTarget.build()` calls `customizeDmg({ appPath, artifactPath,
  volumeName, specification, packager, licenseData })`.
- `customizeDmg()` builds a JSON settings file describing the DMG's icon
  layout/background/contents, then does:
  ```js
  const dmgbuild = await getDmgVendorPath();
  await withToolsetLock(() => exec(dmgbuild, ["-s", settingsFile, path.basename(volumePath), artifactPath], { env: { ...process.env, PYTHONIOENCODING: "utf8" } }));
  ```
- `getDmgVendorPath()` downloads (via `downloadBuilderToolset`, from
  `electron-userland/electron-builder-binaries`) a release named
  `dmg-builder@1.2.5`, filename `dmgbuild-bundle-<arch>-75c8a6c.tar.gz` where
  `<arch>` is `arm64` or `x86_64` — **keyed by CPU architecture, not by host
  OS**. This is a bundled bootstrap of the `dmgbuild` Python tool (a
  cross-platform DMG writer that constructs the HFS+/APFS image format
  directly rather than shelling out to macOS's `hdiutil`/Disk Utility).
- Critically, `customizeDmg()`'s **only** use of `hdiutil` (via
  `attachAndExecute()` → `hdiUtilWithStdin()`/`hdiUtil()` in `hdiuil.js`) is
  gated behind `packager.packagerOptions.effectiveOptionComputed`, which the
  code comments mark as "purely for verifying result during test execution."
  In a normal (non-test) `electron-builder --mac` invocation, that callback
  is `undefined`, so `customizeDmg()` returns immediately after the
  `dmgbuild` exec — **`hdiutil` is never invoked at all** in the artifact-
  creation path exercised by a real release build.

**What this means precisely:** the long-standing "DMG creation needs real
macOS / hdiutil" constraint was true for older electron-builder versions
(and for the `appdmg` native-module approach some older majors used), but
appears to have been engineered away in the version pinned by this repo
(`^26.15.3`, resolved `26.18.0`) via the bundled, arch-keyed `dmgbuild`
tool. Nothing in the inspected source gates `getDmgVendorPath()` or the
`dmgbuild` exec call behind `process.platform === "darwin"` — it is
invoked unconditionally by `DmgTarget.build()` regardless of host OS.

This is a **static-analysis finding from source, not a build result** — it
has not been exercised. It is labeled:

> UNVERIFIED — REQUIRES CONTROLLED BUILD EXPERIMENT. The `dmgbuild-bundle-*`
> tarball itself was not downloaded, inspected, or run in this
> investigation (doing so would require a real network fetch and process
> execution, both out of scope for a strict read-only investigation). It is
> unconfirmed whether the downloaded binary is itself Linux-executable
> (e.g. a statically-linked PyInstaller build) or whether it silently
> requires macOS-specific syscalls/frameworks despite being arch- rather
> than OS-keyed in its release filename. The architecture-only (not OS)
> naming convention is suggestive but not conclusive of cross-platform
> intent.

ZIP generation has no DMG-style native dependency at all — it is a plain
archive of the already-assembled `.app` bundle, so it carries no additional
risk beyond whatever assembled the `.app` bundle itself (section 5's
koffi analysis, which found no blocker).

## 10. Comparison with Windows `.exe` generation

The existing, *proven* Linux cross-build (`desktop-release-local`,
`scripts/desktop-build-in-container.sh`) is the closest real analogue:

| | Windows `.exe` (proven, running today) | macOS `.dmg`/`.zip` (theoretical, per section 9) |
|---|---|---|
| Electron binaries | Prebuilt win32 Electron downloaded by electron-builder regardless of host OS | Same mechanism — prebuilt darwin Electron downloaded by arch |
| Compilation step | None — pure packaging; `nsis` installer built via Wine running Windows-native NSIS tooling (not a Linux reimplementation of NSIS) | None expected — pure packaging; DMG built via the arch-keyed `dmgbuild` tool, which (unlike NSIS-via-Wine) is *not* a Windows/macOS-native tool run under an emulation layer, but a reimplementation that runs directly on the host |
| Wine or equivalent needed | **Yes** — NSIS itself is run under Wine inside `electronuserland/builder:wine` | **No Wine-equivalent needed** for DMG assembly per source (section 9); nothing in `app-builder-lib` runs an emulated macOS binary |
| Native modules | koffi's win32 prebuild is used at runtime on Windows only; no compilation | koffi's darwin prebuilds ship but are never invoked (section 5) |
| Signed? | **No** — `desktop-build-in-container.sh`'s own comment: "Unsigned: signing needs the SSL.com eSigner credentials that only ever live in CI" | Would be unsigned for the same structural reason (section 7), but additionally: SSL.com eSigner is a *cloud* signing API reachable from any host, while Apple's code-signing has no cloud-API equivalent reachable without `codesign`/Xcode — a materially harder restriction than the Windows case |
| Result is "real" packaging or just packaging | Pure packaging (no platform compilation) | Pure packaging (no platform compilation), per source read |

**The direct equivalence the task brief warns against checking carefully —
".exe-works-on-Linux implies macOS-works-on-Linux" — does NOT fully hold**,
specifically because of signing: Windows unsigned `.exe` still *installs and
runs* with only a SmartScreen warning. An unsigned, unnotarized macOS `.app`
is **far more aggressively blocked** by Gatekeeper: by default, macOS
refuses to open it at all ("app is damaged and can't be opened" / requires
the user to right-click → Open, or run `xattr -cr`/`spctl` overrides, or
disable Gatekeeper). So even where DMG/ZIP *packaging* is crossable, the
*usefulness* of that unsigned artifact to an ordinary end user is much lower
than the Windows case — this is the key asymmetry to carry into any
decision, independent of whether packaging itself succeeds.

## 11. Three build strategy comparisons

**A. Pure Linux cross-packaging (no macOS anywhere).**
Possible artifacts: unsigned `.app`, `.zip`, and — per section 9's source
reading, UNVERIFIED by an actual build — unsigned `.dmg`, for x64 and arm64
separately (universal binary unconfigured/unverified). Not possible:
anything signed, notarized, or Gatekeeper-clean. Given section 10's
Gatekeeper asymmetry, this strategy alone would not produce a release
BlissWork could point ordinary mac users at without them fighting Gatekeeper
warnings far worse than Windows SmartScreen — it would be useful mainly for
internal testing/CI smoke checks of packaging correctness, not end-user
distribution.

**B. Linux packaging + external signing.**
VPS produces the unsigned `.app`/`.zip`/`.dmg` (strategy A), then a separate
macOS process signs (`codesign`), applies hardened runtime + entitlements,
notarizes (`xcrun notarytool`), and staples (`xcrun stapler`). This is
architecturally sound — electron-builder's `afterSign` hook
(`build/notarize.cjs`) already assumes signing happens as a distinct step
from `.app` assembly — but the *assembly* and *signing* machinery in this
exact dependency (`app-builder-lib`/`dmg-builder`) are fused into one
`electron-builder --mac` invocation; splitting them into "Linux builds →
transfers unsigned `.app` → Mac signs it in place" is not how
electron-builder's CLI is designed to be invoked (it expects to drive
assembly, signing, and `afterSign` notarization as one pipeline against a
single host's packager state) and would require either (i) running
`electron-builder --mac` on Linux with signing disabled, extracting just the
`.app`, and running `codesign`/`notarize`/`stapler` by hand on a Mac outside
electron-builder entirely, or (ii) a custom script reimplementing what
`macPackager.js`'s `sign()`/`afterSign()` steps do. Either is buildable but
is new tooling, not a drop-in config change. Secure transfer (rsync/scp over
SSH, or an S3-style bucket) is straightforward and can be automated without
GitHub Actions (e.g. a cron/Makefile target on the VPS that pushes to a
small persistent Mac via SSH) — but doing so re-introduces a dedicated Mac
machine, just not GitHub-Actions-hosted. The task brief's framing ("without
a dedicated Mac build machine") is not satisfied by Strategy B; Strategy B
specifically *requires* a Mac, just not one orchestrated by GitHub Actions.

**C. Fully remote Mac build (VPS orchestrates over SSH).**
Conceptually: the VPS's `make desktop-release-local`-equivalent target would
SSH to a persistent Mac (self-owned or rented: MacStadium, GitHub-hosted-
runner-equivalent, AWS EC2 Mac instances, etc.), `rsync` the working tree
(or just pull from git there), run the existing, unmodified
`npx electron-builder --mac` with secrets injected over the SSH session (or
via a local `.env` on that Mac), and `rsync` the signed+notarized artifacts
back to `apps/desktop/release/`. This is the lowest-new-code-risk option
because it reuses electron-builder's existing, working, single-host pipeline
unmodified — no splitting of assembly/signing is needed. It integrates
cleanly with the existing Makefile pattern (a `desktop-release-macos` target
analogous to `desktop-release-local`, replacing the Docker `docker run` with
an `ssh`/`rsync` round-trip) but, per the task brief's scope, is not to be
implemented here — noted as the most directly comparable existing pattern
only. It necessarily still requires a Mac (rented or owned); it removes the
GitHub Actions dependency, not the macOS-hardware dependency, which section
7-8's findings show cannot be removed for signing/notarization regardless of
who orchestrates it.

## 12. Recommended architecture

Given sections 7-10 (signing/notarization are categorically Linux-
impossible; even DMG/ZIP assembly on Linux is plausible-but-unverified and
would ship a Gatekeeper-hostile artifact if used alone):

- Keep macOS releases on **real macOS** for anything shipped to users — this
  is unavoidable regardless of which of Strategy B or C is chosen, because
  signing/notarization need real Apple tooling. Strategy C (remote/rented
  Mac orchestrated from the VPS, replacing GitHub Actions' macOS runner but
  not replacing the Mac itself) is the lowest-risk way to remove the GitHub
  Actions dependency specifically, since it reuses the existing,
  already-working single-host electron-builder pipeline unmodified.
- Section 9's finding (unsigned DMG assembly without `hdiutil` in this exact
  electron-builder version) is useful for a **non-release** purpose: a fast
  Linux-only CI/dev smoke check that `.app`/`.dmg`/`.zip` packaging
  configuration (icons, entitlements references, `extendInfo`, file
  exclusions) is structurally valid, without needing any macOS runner at
  all — catching config mistakes (e.g. the kind of "latest-mac.yml missing"
  or "wrong icon" bugs referenced elsewhere in this repo's release tooling)
  earlier and more cheaply. It should not be mistaken for, or substituted
  for, an actual release artifact.
- Do not attempt Strategy A/B as the primary release path: the Gatekeeper
  asymmetry in section 10 means an unsigned mac artifact is a much worse
  user experience than BlissWork's unsigned Windows `.exe`, and Strategy B's
  "split assembly from signing" plumbing does not exist in electron-builder
  today and would be new, unproven tooling to build and maintain.

## 13. Proposed Makefile integration (proposal only — not implemented)

No changes were made to the Makefile. A future design, for discussion only:

```
desktop-release-macos-smoketest:   # NEW — Linux-only, non-release
    # Runs `electron-builder --mac --dir` (or similar) inside the existing
    # pinned desktop-build image, producing unsigned .app/.zip/.dmg for CI
    # config validation only. Must NEVER write into apps/desktop/release in
    # a way desktop-check/publish-desktop.sh could mistake for a real
    # release, and must be clearly labeled unsigned/untested in its output.

desktop-release-macos-remote:      # NEW — Strategy C, requires a reachable Mac
    # Analogous to desktop-release-local's docker run, but ssh+rsync to a
    # configured $MAC_BUILD_HOST, running the existing unmodified
    # `electron-builder --mac` pipeline there with Apple/CSC secrets
    # supplied on that Mac (never transiting the VPS in plaintext), then
    # rsync-ing back apps/desktop/release/*.dmg/*.zip and the checksums.
    # Would need its own confirm-gate like desktop-release-local's "Type
    # RELEASE" prompt, and its own preflight check (is $MAC_BUILD_HOST
    # reachable, is the Mac's electron-builder/node toolchain pinned the
    # same way desktop-build-in-container.sh pins the Linux/Windows one).
```

`desktop-release` (the CI-dispatch target) and `desktop-release-local` (the
existing Linux Windows+Linux fallback) would be unchanged; macOS stays
explicitly out of `desktop-release-local`'s scope exactly as its current
comment says, with the smoke-test and remote-Mac targets added alongside it
rather than folded in, so an operator cannot accidentally believe
`desktop-release-local` now covers macOS.

## 14. Required future experiments (static analysis only — none executed)

1. **Does the downloaded `dmgbuild-bundle-x86_64`/`arm64` tool actually run
   on Linux?**
   - Command: inside the pinned `electronuserland/builder` container (or
     any Linux x64 host with network access),
     `npx electron-builder --mac --dir` first (to assemble `.app` without
     signing/dmg), then `npx electron-builder --mac dmg` with
     `CSC_IDENTITY_AUTO_DISCOVERY=false` to skip signing attempts entirely.
   - Required environment: Linux x64 (matches this VPS), network access to
     `github.com/electron-userland/electron-builder-binaries` (or its
     mirror), no Apple credentials set.
   - Expected output: either a valid `.dmg`/`.zip` file in
     `apps/desktop/release/`, or a clear execution error from the
     `dmgbuild` exec step (e.g. "exec format error" if the binary is
     macOS-only despite its arch-only filename).
   - Success criteria: `.dmg` file produced, openable (even just via `7z l`
     or `file` to confirm valid HFS+/UDIF signature) without errors referencing
     `hdiutil`, `/usr/bin`, or any Mach-O/macOS-only call.
   - Failure indicators: `ENOENT`/"exec format error" on the downloaded
     binary; any step shelling to `hdiutil`.
   - Mac required: **No** for this specific experiment.

2. **Does the resulting unsigned `.app`/`.dmg` actually launch on a real
   Mac, and how bad is the Gatekeeper experience in practice?**
   - Command: transfer the Linux-produced artifact to a real Mac, attempt
     to open normally, then via right-click → Open, then via
     `xattr -cr BlissWork.app`.
   - Required environment: one real Mac (any availability — even a
     personal/test machine, not CI).
   - Success criteria: app opens and runs via at least the `xattr -cr`
     workaround, confirming the Linux-built bundle is structurally valid
     even though signing didn't happen.
   - Failure indicators: app fails to launch even after Gatekeeper
     overrides, indicating the Linux-assembled bundle itself is structurally
     broken (not just unsigned).
   - Mac required: **Yes**, but only to *validate* a Linux-built artifact,
     not to build it.

3. **Universal binary from Linux.**
   - Command: configure a `universal` target in `build.mac` and run
     `electron-builder --mac --dir` on Linux with both arches cached.
   - Required environment: Linux x64, both darwin-x64 and darwin-arm64
     Electron downloads cached.
   - Success criteria: single `.app` whose `Contents/MacOS/BlissWork`
     binary reports both architectures (checkable via `lipo -info` — on
     Linux, via `file` or a Mach-O-aware tool if `lipo` itself is
     unavailable).
   - Failure indicators: merge step fails or produces a single-arch binary
     under the `universal` label.
   - Mac required: **No** for the build attempt; a Mac is useful (not
     required) to confirm the result with Apple's own `lipo -info`.

## 15. Risks and limitations

- Section 9's DMG finding is the single highest-value, least-tested claim
  in this report — it directly contradicts a comment already in this
  repo's own build script (`desktop-build-in-container.sh`), so it must be
  treated as a hypothesis pending experiment 1, not an established fact,
  before anyone changes release behavior on the strength of it.
- Even if experiment 1 succeeds, shipping an unsigned macOS artifact to
  real users is a materially worse experience than BlissWork's existing
  unsigned Windows `.exe` (section 10) — this is a product decision, not
  just a technical one, and should not be conflated with "macOS cross-
  building works now."
- Strategy C (remote Mac) still requires acquiring/maintaining a Mac
  (rented or owned) — it reduces GitHub Actions dependency, not macOS
  hardware dependency.
- `@electron/notarize`'s and electron-builder's own hardcoded platform gates
  are maintained upstream and could change in either direction in a future
  major version; any Linux-cross-build plan should pin and re-verify against
  the exact installed version, as this report did, rather than general
  electron-builder documentation.
- This report did not execute any code; "Likely yes"/"Plausible" ratings in
  sections 3-4 are source-code-supported inferences, not confirmed build
  results.

## 16. Exact files that would require modification if implementation is approved

(Listed for planning only — none of these were modified by this
investigation.)

- `Bliss-Work/Makefile` — to add `desktop-release-macos-smoketest` and/or
  `desktop-release-macos-remote` targets (section 13).
- `Bliss-Work/scripts/` — a new script analogous to
  `desktop-build-in-container.sh` for the smoke-test path, and/or a new
  `ssh`/`rsync` orchestration script for the remote-Mac path.
- `Bliss-Work/apps/desktop/package.json` — only if a `universal` target or
  additional mac targets are added to `build.mac`; no change needed for the
  existing `.dmg`/`.zip`, x64/arm64 config, which already supports what
  section 3/9 found plausible.
- `Bliss-Work/apps/desktop/build/notarize.cjs` — not expected to need any
  change; it already correctly no-ops when credentials are absent and
  hard-fails under `MAC_NOTARIZE_REQUIRED`, which is the correct behavior
  for both a Linux smoke-test (credentials absent → skip) and a real Mac
  release (credentials present/required → unchanged).
- `Bliss-Work/.github/workflows/release.yml` — only if/when CI itself should
  stop using `macos-latest` in favor of a self-hosted remote Mac runner
  (Strategy C's GitHub-Actions-side integration) — a larger, separate
  decision from what this investigation was scoped to evaluate.
- `Bliss-Work/docs/macos/` — this new file only; no existing doc in that
  directory was modified.

---

## Final response (section 12 of the task brief)

- **Can the VPS generate macOS artifacts?** Partially: unsigned `.app`,
  `.zip`, and plausibly (per source reading, not yet build-verified) `.dmg`
  — for x64 and arm64 built separately. Universal binaries are unconfigured
  in this repo and unverified either way.
- **Intel + Apple Silicon support?** Both are already configured in
  `package.json` and should cross-package the same way Windows x64 does
  today — no native-dependency blocker found (koffi is runtime-gated to
  Windows only, not packaging-gated).
- **DMG creation possible on Linux?** Plausible with the exact installed
  electron-builder version (26.18.0), which uses a downloaded, arch-keyed
  `dmgbuild` tool rather than `hdiutil` for DMG assembly — contradicting
  this repo's own prior build-script comment. This is UNVERIFIED by an
  actual build in this investigation and should be treated as a hypothesis,
  not a fact, until experiment 1 (section 14) is run.
- **Signing possible on Linux?** No. `app-builder-lib`'s own
  `isSignAllowed()` hardcodes a `process.platform !== "darwin"` → `false`
  gate, and falls back to `/usr/bin/security`/`/usr/bin/codesign` (macOS-only
  binaries) when allowed. There is no supported way around this within
  electron-builder's own code.
- **Notarization possible on Linux?** No. `@electron/notarize` always
  invokes `xcrun notarytool`/`xcrun stapler` — Xcode Command Line Tools,
  macOS-only, Apple-hardware-licensed.
- **Gatekeeper validation possible on Linux?** No — it is downstream of
  signing/notarization, neither of which is possible on Linux.
- **Is remote Mac infrastructure necessary?** Yes, for any artifact meant
  for end users. Not necessary for a Linux-only packaging-config smoke test
  (section 12's secondary recommendation), which is a validation aid, not a
  release path.
- **Recommended unified build architecture?** Keep macOS releases on real
  macOS; consider replacing GitHub Actions' `macos-latest` runner with a VPS-
  orchestrated remote Mac over SSH (Strategy C) if removing the GitHub
  Actions dependency specifically is the goal, since that reuses
  electron-builder's existing unmodified pipeline. Optionally add a Linux-
  only unsigned packaging smoke-test target for faster config-mistake
  detection — never as a release substitute.
- **Recommended future implementation steps?** Run experiment 1 (section 14)
  to confirm or refute the DMG finding before building any Linux-packaging
  tooling on top of it; if confirmed, add the smoke-test Makefile target;
  separately, if GitHub Actions dependency removal is wanted, scope and
  build Strategy C's SSH/rsync orchestration against a real, provisioned Mac
  (rented or owned) — that scoping is a distinct follow-up task, not
  something this read-only investigation should preempt.
