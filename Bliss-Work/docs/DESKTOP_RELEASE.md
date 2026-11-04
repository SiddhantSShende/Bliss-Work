# Desktop release — manual, Makefile-driven

How to build, validate, publish, verify and (if necessary) recover a BlissWork
desktop release **from the VPS, by hand**. The Makefile is the entry point for
every step except rollback (no target exists; see [Recovery](#e-recovery)).

This is the supported manual path. `make desktop-release` (GitHub Actions
dispatch) is a different path and is not used here; `docs/DEPLOY.md` describes
it. Nothing below touches backend services or the website.

## Status record

| Release | Status |
|---|---|
| 0.3.24 | Last known-good Windows build before the regression (built by the retired `desktop-builder` pipeline). |
| 0.3.26 | **Windows black-screen regression.** Packaged app opened to a permanently black window. |
| 0.3.27 | Published 2026-11-03 via `make desktop-release-local` (Windows + Linux; macOS not built). **Windows install, launch and renderer visually verified on a Windows machine.** Full functional acceptance testing is **not** recorded — only startup and rendering were checked. |

### 0.3.26 regression — root cause and fix

- **Root cause:** the afterPack hook (`apps/desktop/build/fuses.cjs`) set the Electron fuse
  `GrantFileProtocolExtraPrivileges: false`. The packaged renderer is loaded with
  `win.loadFile()` and its entry is `<script type="module" crossorigin>`; with that fuse off,
  Chromium refuses the top-level `file://` navigation into `app.asar`
  (`net::ERR_FILE_NOT_FOUND`) and the window stays black with an empty console.
  Reproduced on the real 0.3.26 binary: identical `app.asar`, only that one fuse byte differed.
- **Fix:** `GrantFileProtocolExtraPrivileges: true`, explicit in `fuses.cjs`
  (commit `d91655f4`). It may only become `false` after the renderer is served from a
  registered custom protocol instead of `file://`.
- The build, hash and installer checks all passed for 0.3.26 — only the fuse byte was wrong.
  That is why the checks below inspect the packaged binary rather than the build log.

## Known-good baseline (0.3.27)

Treat any future deviation from this table as something to explain, not accept.

| Item | Value |
|---|---|
| Build entry point | `make desktop-release-local` (HEAD `b2bc7c02`, branch `Prod-Sid`) |
| Builder image | `electronuserland/builder@sha256:41ae540902461b6cbc988987db79547fcc10cda04d2a6c6367504f59d4b37c64` (pinned by digest, **not** the floating `:wine` tag) |
| Node / npm / Wine in image | 24.15.0 / 11.12.1 / wine-11.0 |
| Electron | 42.11.18 (`ELECTRON_MAJOR_VER=42` via `npm run build -w @taskboard/desktop`) |
| electron-builder | 26.18.0 (0.3.24: 26.15.3 — the `^26.15.3` range floated) |
| `@electron/fuses` used by afterPack | 2.1.3 (`apps/desktop/node_modules`); the root hoist is 1.8.0 (what 0.3.24 used). The packaged-fuse check reads the real bytes, so the library version cannot hide a wrong fuse. |
| koffi | 2.16.3, `win32_x64` and `linux_x64` binaries verified by magic bytes before the build |
| BrowserWindow `sandbox` | `true` (0.3.24: disabled; changed 2026-10-30). Built preloads only `require("electron")`. |
| Fuses | RunAsNode **off**, EnableCookieEncryption on, EnableNodeOptionsEnvironmentVariable off, EnableNodeCliInspectArguments off, EnableEmbeddedAsarIntegrityValidation on, OnlyLoadAppFromAsar on, LoadBrowserProcessSpecificV8Snapshot off, **GrantFileProtocolExtraPrivileges on** |
| Windows installer | unsigned NSIS, `differentialPackage: false` |
| `BlissWork-windows-x64.exe` (installer) sha256 | `164ac6a9840139973f82591be4b8a6dc9dfe3f5b5eef6e25f2f66a5a890a4355` |
| Installer sha512 (latest.yml) | `L08g/DyZqAK4dyBjLJVxWy9P/d++dl0JEy03mrLGPxI1bqgJZe8JhqkxsVSxpqoeMVcawsUMF4EyaCgQk6j30Q==` |
| `win-unpacked/BlissWork.exe` sha256 | `2fc6fc8956a0ea7924ba7ca5a4dcd7a75f70649612ffde36db1bb3414ec1469e` |
| `app.asar` sha256 | `320b69e409c33516e082eafd0c20c70bbefe61b85cbd5f67b83e9d8b809e0eff` |

The installer hash is **not** reproducible: two builds of identical source produced identical
`BlissWork.exe`, `app.asar` and extracted installer payload but different installer bytes
(NSIS wrapper). Compare the exe/asar hashes, not the installer hash, to decide whether two
builds are the same program.

## Safeguards against the black-screen class of regression

A release cannot be published unless all of these pass; `scripts/desktop-build-in-container.sh`
runs them before `publish-desktop.sh`, under `set -e`.

| Safeguard | Where |
|---|---|
| `GrantFileProtocolExtraPrivileges: true` stated explicitly, with the reason | `apps/desktop/build/fuses.cjs` |
| Unit test on the fuse config (renderer fuse on; Node escape hatches off) | `apps/desktop/src/main/fuses.test.ts` |
| **Packaged-binary** check of all 8 fuses on `win-unpacked/BlissWork.exe` and `linux-unpacked/BlissWork`, reading the real bytes; `RunAsNode` must be off | `scripts/check-packaged-fuses.mjs` |
| Build aborts if `win-unpacked/BlissWork.exe` is absent (the fuse check alone would pass on a Linux-only result) | `scripts/desktop-build-in-container.sh` |
| Packaged `app.asar`: main entry, preload and `renderer/index.html` exist; every local `src`/`href` in each renderer page resolves inside the asar; absolute (`/…`) paths rejected | `scripts/check-packaged-renderer.mjs` |
| ASAR integrity: electron-builder embeds the asar hash in the exe; the `EnableEmbeddedAsarIntegrityValidation` + `OnlyLoadAppFromAsar` fuses are asserted on. (No separate recomputation of the embedded hash.) | builder step + fuse check |
| Update feed is the generic public URL, installers are real PE/ELF files above a size floor, exe carries our icon, native bindings (get-windows, koffi) present for the right platform | `scripts/check-release-artifacts.mjs` |
| Pinned image and toolchain; host Wine/Node not involved | `DESKTOP_BUILD_IMAGE` in `Makefile` |
| Downgrade of the live feed refused | `scripts/publish-desktop.sh` |

**Fuse changes are deliberate two-place edits.** `check-packaged-fuses.mjs` mirrors `fuses.cjs`
on purpose. If you intentionally change a fuse, change both and say why in the commit; a release
that fails the check is telling you they disagree.

**Do not** weaken a check, comment one out, or build with host tooling (`make desktop-build`) and
copy the result to `downloads/`. The tests above exist because 0.3.26 passed everything else.

## Runbook

Run everything from `/home/ubuntu/BlissWork/Bliss-Work`. Docker needs `sudo -n` here; the
Makefile handles that itself.

### A. Pre-release checks

```bash
cd /home/ubuntu/BlissWork/Bliss-Work

# Branch and tree. A local release builds the WORKING TREE, so anything uncommitted ships.
git branch --show-current                  # expect: Prod-Sid
git status --short                         # expect: nothing under Bliss-Work/ (untracked ../.regression-variants/ is outside the build)
git diff --quiet HEAD && echo "tracked files clean"
git log -1 --oneline                       # the commit you are about to release

# What is live, and what the next version will be
grep -H '^version:' ../downloads/latest.yml ../downloads/latest-linux.yml
node scripts/next-desktop-version.mjs ../downloads      # auto patch bump of the highest live version

# Build environment present
sudo -n docker image inspect electronuserland/builder@sha256:41ae540902461b6cbc988987db79547fcc10cda04d2a6c6367504f59d4b37c64 >/dev/null && echo "pinned image present"
sudo -n docker volume ls | grep -E 'desktop_(node_modules|electron_cache|builder_cache)'
df -h /home/ubuntu | tail -1                            # a build needs several GB free

# Preview exactly what the publish target will run (prints only; runs nothing)
make -n desktop-release-local < /dev/null
```

If the image is missing (new host): `bash scripts/setup-desktop-build-env.sh`.

### B. Build and validate — does NOT publish

```bash
make desktop-build-local                      # version auto-derived (next patch)
DESKTOP_VERSION=0.3.28 make desktop-build-local   # or pin it
```

Same container, toolchain and checks as the real release; `downloads/` is mounted read-only,
so it cannot change the live feed. Output: `apps/desktop/release/`. It ends with
`▶ desktop X built and validated; NOT published` and prints installer sha256s. Takes ~10 minutes.

Re-run the checks on the existing output without rebuilding (read-only):

```bash
make desktop-check
```

The preview build and the later publish build are **separate builds**: publishing does not
promote the preview. Expect an identical `BlissWork.exe`/`app.asar` and a different installer hash.

### C. Publish

```bash
DESKTOP_VERSION=0.3.28 make desktop-release-local
```

- Prompts `Type RELEASE to continue:` — anything else aborts before anything is built.
- `DESKTOP_VERSION` is optional; unset = next patch of the highest live version. Set it for a
  minor/major bump, and **always set it after a rollback** (see Recovery).
- `BACKUP_RETENTION=n` (default 3) is how many `downloads-backup/` snapshots are kept.
- `DEST=` / `BACKUP=` redirect the publish and backup directories. Use them to rehearse into a
  scratch feed: `DEST=/home/ubuntu/scratch-feed BACKUP=/home/ubuntu/scratch-feed-backup`
  (create the directories first; `DEST` needs a `latest.yml` or the version restarts at 0.1.1).
- Order inside: build → artifact check → fuse check → renderer check → back up live
  `downloads/` → copy installers → regenerate `SHA256SUMS.txt` → manifests **last**.
- It does not run any compose or deploy command and cannot restart services.
- Publishes Windows + Linux. macOS is never built here; `latest-mac.yml` and the mac files are untouched.
- The files it writes in `downloads/` are owned by root; that does not affect serving.

### D. Post-release verification

```bash
DESKTOP_VERSION=0.3.28 make desktop-verify-published
```

Read-only. Fetches `https://communication.rnrtechs.com/downloads/` and checks: public
`latest.yml` and `latest-linux.yml` both carry the expected version; public `latest.yml`
equals the on-disk one; the downloaded Windows installer is a PE file whose **sha512 matches
`latest.yml`**, whose **sha256 matches the public `SHA256SUMS.txt`**, and which is
byte-identical to `downloads/BlissWork-windows-x64.exe`. Prints the installer sha256 — record it.

Additional spot checks:

```bash
curl -s https://communication.rnrtechs.com/downloads/latest.yml          # eyeball version/sha512/releaseDate
ls -1 ../downloads-backup | tail -3                                         # the previous release's snapshot exists
grep -H '^version:' ../downloads-backup/$(ls -1 ../downloads-backup | tail -1)/latest.yml   # = previous version
sudo -n docker ps --format '{{.Names}} {{.Status}}' | grep -v builder        # service uptimes unchanged
```

A release is not accepted until you have **installed it on Windows and confirmed the main
window renders**. The server-side checks cannot prove that.

### E. Recovery

**Build or validation failed.** Nothing was published and `downloads/` is unchanged (the
publish step is last). Read the first `✗` line, fix the cause, re-run. Do not edit a check to
make it pass.

**Publish failed part-way.** Manifests are written last, so a feed that still says the old
version still points at files that exist. The pre-publish snapshot is the newest directory in
`/home/ubuntu/BlissWork/downloads-backup/`. Re-run the same `make desktop-release-local`
command; `DESKTOP_VERSION` must be the same value each time. Then run `desktop-verify-published`.

**The new installer is live but does not launch.** There is **no Makefile target for rollback**
and `publish-desktop.sh` deliberately refuses downgrades, so this is a manual copy. Two facts
shape it:

1. Restoring the previous files only stops *new* downloads and updates. `electron-updater` never
   downgrades, so anyone who already updated stays on the bad version until you publish a
   **higher** one. The real fix is always a forward fix: `DESKTOP_VERSION=<higher> make desktop-release-local`.
2. After a restore the live manifest is the old version, so the auto version bump would
   re-issue the version you just withdrew. Always pass `DESKTOP_VERSION=` explicitly afterwards.

Stop-the-bleeding restore (installers first, manifests last — the same order the publisher uses):

```bash
D=/home/ubuntu/BlissWork/downloads
ls -1 /home/ubuntu/BlissWork/downloads-backup            # pick the snapshot that holds the version you want
B=/home/ubuntu/BlissWork/downloads-backup/<STAMP>        # fill in
grep -H '^version:' "$B"/latest.yml "$B"/latest-linux.yml   # confirm it is the version you intend

# 1. keep what is live now (the name is not auto-pruned by the publisher)
df -h /home/ubuntu | tail -1                              # snapshot is ~0.8 GB
cp -a "$D" "/home/ubuntu/BlissWork/downloads-backup/manual-pre-rollback-$(date -u +%Y%m%dT%H%M%SZ)"

# 2. installers first
for f in BlissWork-windows-x64.exe BlissWork-windows-x64.exe.blockmap BlissWork-linux-x64.AppImage BlissWork-linux-x64.deb; do
  t=$(mktemp "$D/.$f.tmp.XXXXXX"); cp "$B/$f" "$t"; chmod 644 "$t"; mv -f "$t" "$D/$f"
done
# 3. checksums describe what is now live
( cd "$D" && sha256sum BlissWork-* ) > "$D/.SHA256SUMS.tmp" && chmod 644 "$D/.SHA256SUMS.tmp" && mv -f "$D/.SHA256SUMS.tmp" "$D/SHA256SUMS.txt"
# 4. manifests LAST
for f in latest.yml latest-linux.yml; do
  t=$(mktemp "$D/.$f.tmp.XXXXXX"); cp "$B/$f" "$t"; chmod 644 "$t"; mv -f "$t" "$D/$f"
done

DESKTOP_VERSION=<restored version> make desktop-verify-published
```

Then publish the forward fix with an explicit, higher `DESKTOP_VERSION`.

`make prod-rollback` is for backend services only and has nothing to do with the desktop feed.

## Known limitations

- **Windows runtime is only verified by hand.** Nothing on the VPS can launch the Windows build.
- **Unsigned installer** (signing credentials live only in CI): SmartScreen warns.
- **Second-source integrity mirror is not part of this flow.** `docs/DEPLOY.md` lists
  `node scripts/publish-second-source-manifest.mjs /home/ubuntu/BlissWork/downloads` as required
  after every publish, but it pushes to a public GitHub repo, so no Makefile target runs it. As of
  2026-11-03 the mirror's `manifest.json` still reads `0.0.0-unpublished`; clients treat a version
  mismatch as non-blocking and fall back to the primary feed's own check, so updates work, but the
  extra check is inactive. Running it is a separate, deliberate step.
- **Stale `BlissWork-windows-x64.exe.blockmap`.** `differentialPackage` is `false`, so builds no
  longer generate one; an old file (dated 2026-09-22) sits in `apps/desktop/release/` and is
  republished every time. It is inert (`latest.yml` has no `blockMapSize`, so no client attempts a
  differential download) but it does not describe the current installer.
- **Direct-publish guard does not apply in the container.** `publish-desktop.sh` refuses the
  production directory without `ALLOW_DIRECT_DESKTOP_PUBLISH=1`, but inside the container the
  destination is `/downloads`, so the `RELEASE` prompt is the only gate.
- **electron-builder floats** within `^26.15.3`; a lockfile change can move it. Compare the version
  printed in the build log with the baseline above.
