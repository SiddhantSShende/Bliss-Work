# Desktop release — manual, Makefile-driven

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `apps/desktop/SIGNING.md` | [Code-signing & notarization — BlissWork desktop](#merged-record-code-signing--notarization--blisswork-desktop) | `4594f1e78dbd1d8e` |
> | `apps/desktop/STORE.md` | [Microsoft Store submission — BlissWork desktop](#merged-record-microsoft-store-submission--blisswork-desktop) | `cf855731547e442f` |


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

### F. macOS — local Mac release

The same "one local command, publish at the end" shape as Windows/Linux above (`make
desktop-release-local`), but macOS cannot be cross-built: Apple requires a signed, notarized
`.dmg`/`.zip` to be produced ON macOS. So this step runs on a real Apple Silicon Mac, never on
this VPS and never via GitHub Actions. (`.github/workflows/release-macos.yml` is a separate,
still-usable path for when you'd rather let a GitHub-hosted macOS runner do it — see
`MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Apple Silicon release runbook") — but it is not required.)

Everything else is identical in spirit: `scripts/desktop-release-macos-local.sh` resolves the
next version the same way (`scripts/next-desktop-version.mjs`), stamps it the same way
(`scripts/set-desktop-version.mjs`, restored on exit, never committed), and publishes with the
exact same `scripts/publish-desktop.sh` — same downgrade refusal, same backup-then-copy-then-
manifests-last ordering, same `SHA256SUMS.txt`. The only new things are native signing +
notarization and reaching the downloads directory from a different machine.

#### One-time setup on the Mac

1. **This repository**, checked out and `npm ci`-able (Node 22.x, matching `.github/workflows`'s
   `NODE_VERSION`).
2. **A Developer ID Application certificate**, exported as a base64 `.p12` — the same artifact
   used by `.github/workflows/release-macos.yml`'s `MAC_CSC_LINK` secret. Export it once, keep it
   somewhere you control; never commit it.
3. **The downloads directory reachable as a real local path.** The publish target is
   `/home/ubuntu/BlissWork/downloads` on the VPS; this script reuses `scripts/publish-desktop.sh`
   unmodified, which only ever writes to a local path, so mount it:

   ```bash
   brew install macfuse gromgit/fuse/sshfs-mac   # one-time
   mkdir -p ~/blisswork-downloads ~/blisswork-downloads-backup
   sshfs -o ServerAliveInterval=5,ServerAliveCountMax=1 \
     ubuntu@<VPS_HOST>:/home/ubuntu/BlissWork/downloads        ~/blisswork-downloads
   sshfs -o ServerAliveInterval=5,ServerAliveCountMax=1 \
     ubuntu@<VPS_HOST>:/home/ubuntu/BlissWork/downloads-backup ~/blisswork-downloads-backup
   ```

   The `ServerAliveInterval`/`ServerAliveCountMax` options are not cosmetic — **tested against a
   real loopback sshfs↔OpenSSH mount**: killing the underlying ssh process makes the FUSE mount
   vanish entirely, and the mountpoint silently reverts to being an ordinary **empty local
   directory** — not an error, not "stale," just gone, with writes against it then "succeeding"
   straight to local disk instead of reaching the VPS. `scripts/desktop-release-macos-local.sh`
   now checks for exactly this (see below) and refuses to proceed, but a *frozen* (not dead)
   connection can leave a filesystem call in an uninterruptible kernel wait that not even
   `timeout` can reliably cut short — also reproduced for real, a `timeout`-wrapped check stayed
   blocked for minutes against a connection that was alive but unresponsive. These two mount
   options make the ssh client itself give up within seconds on an unresponsive connection
   (collapsing a "frozen" connection into the clean "dead" case above) rather than leaving the
   script to discover a hang on its own. Unmount with `umount ~/blisswork-downloads` when done.

   For a genuinely local rehearsal (no VPS involved), set `ALLOW_LOCAL_DEST_FOR_TESTING=1` so the
   script's remote-mount check doesn't reject a real local directory.

#### Running it

```bash
cd Bliss-Work
export MAC_CSC_LINK="$(base64 < /path/to/DeveloperIDApplication.p12)"
export MAC_CSC_KEY_PASSWORD='...'
export APPLE_ID='you@example.com'
export APPLE_APP_SPECIFIC_PASSWORD='...'            # appleid.apple.com → App-Specific Passwords
export APPLE_TEAM_ID='XXXXXXXXXX'

DEST=~/blisswork-downloads BACKUP=~/blisswork-downloads-backup \
  make desktop-release-macos-local
```

- Fails immediately, before touching anything, if run on anything other than Darwin/arm64, if the
  `$DEST` mount fails a live write/read/delete probe, or if any of the five credential variables
  is unset, malformed, or doesn't decode to a matching Developer ID Application certificate —
  checked locally with `openssl`, before the several-minutes-long build starts, not deep inside
  `electron-builder`/`notarize.cjs`.
- Prompts `Type RELEASE to continue:`, exactly like `desktop-release-local`.
- `DESKTOP_VERSION=x.y.z` overrides the auto patch bump; `BACKUP_RETENTION=n` (default 3) as above.
- `make desktop-build-macos-local` runs the identical build/sign/notarize/verify sequence
  without publishing (no prompt) — the macOS analogue of `desktop-build-local`.
- Order inside: verify the `$DEST` mount is live → validate Apple credentials → `npm ci` → stamp
  version → `electron-vite build` → `electron-builder --mac` (arm64-only,
  `electron-builder.mac-arm64.cjs` — the same config the CI workflow uses) → sign (Keychain-free;
  electron-builder imports `MAC_CSC_LINK`/`MAC_CSC_KEY_PASSWORD` itself) → notarize + staple
  (`apps/desktop/build/notarize.cjs`, `MAC_NOTARIZE_REQUIRED=true`) →
  `scripts/check-release-artifacts.mjs` → `scripts/verify-macos-release.mjs --mode release` →
  sha256 → re-verify the mount is still live → `scripts/publish-desktop.sh`.
- Publishes `BlissWork-mac-arm64.dmg`, `BlissWork-mac-arm64.zip` and `latest-mac.yml` only.
  Windows/Linux feeds are untouched, exactly as `desktop-release-local` leaves macOS untouched.
- Intel Macs: out of scope here, same as the GitHub Actions path — `latest-mac.yml` is arm64-only
  until dropping Intel is decided (see `MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Apple Silicon release runbook") "Decisions that are yours").
- **Interrupted mid-run (Ctrl-C, or a crash):** the version stamp in `apps/desktop/package.json`
  and `package-lock.json` is restored from a sidecar snapshot (`<file>.release-local.bak`) on any
  clean exit, INT or TERM — tested by sending SIGINT mid-build and confirming both files were
  byte-identical to before and the sidecars were gone afterward. A SIGKILL or a Mac crash can skip
  that trap entirely; the **next** run then refuses to proceed if a `.release-local.bak` sidecar
  is still there (also tested) rather than guess whether it's safe to overwrite — restore it by
  hand (`cp apps/desktop/package.json.release-local.bak apps/desktop/package.json` etc.) and
  delete the `.bak` files before retrying. The published version itself can't double-increment
  from a retry either way: it's derived fresh from the live feed each run, and nothing is ever
  published until the very last step.

#### What was actually tested, and how

Everything below was exercised for real — against a loopback sshfs mount (sshfs client ↔ this
VPS's own OpenSSH `sftp-server`, the same server software the real `<VPS_HOST>` runs) and
generated test Apple-style certificates — not assumed. Still open: an actual signed+notarized
build, a real publish+update cycle, and macFUSE's exact behavior on real macOS (this was all
exercised through Linux's FUSE/sshfs instead) — those need the real Mac and Apple credentials,
the same gap already recorded in `MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Apple Silicon release runbook")'s "Hardware checklist".

- **Dead mount → caught, not silently "succeeded."** Killing the sshfs connection mid-test made
  the mountpoint revert to a local directory, exactly as described above; the script's mount
  probe correctly refused to proceed instead of writing to it. Confirmed no stray files were left
  behind on the (now-local) path either.
- **Atomic publish rename, verified, not assumed.** A background reader polled a manifest file
  thousands of times per second while a writer replaced it via the exact `mktemp` + `mv` sequence
  `scripts/publish-desktop.sh` uses, over the loopback mount: zero torn/partial reads. This is
  real evidence for an OpenSSH-backed SFTP destination specifically (its `sftp-server` implements
  rename via the host's own `rename(2)`, which is atomic) — not a general claim about every
  possible SFTP server. No change was needed to `publish-desktop.sh` as a result.
  `scripts/publish-desktop.sh` itself is otherwise unmodified by any of this.
- **Credential validation, all four required cases, against generated test certificates:** a
  valid Developer-ID-shaped cert + correct password + matching team ID passes; invalid base64,
  wrong password, and a mismatched `APPLE_TEAM_ID` are each rejected with a specific, correct
  message. Also confirmed real Apple/Keychain-exported `.p12` files need OpenSSL's `-legacy` flag
  to even read (they use RC2/3DES, which OpenSSL 3.x's default providers reject) — the check tries
  both rather than assume one.
- **Crash-recovery sidecar check**, both arms: a normal run leaves no `.bak` files; a simulated
  leftover from a killed prior run is detected and blocks the new run with instructions, without
  touching the real `package.json`.
- **Found and fixed a real bug while testing the interrupt path:** trapping `INT`/`TERM`
  explicitly (needed to restore the version stamp) also overrides their normal "stop the script"
  behavior in bash — before the fix, Ctrl-C mid-build correctly restored the files but then the
  script kept going anyway. The trap now clears itself and exits explicitly.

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

## Installing a build (user instructions)

Merged on 2026-11-05 from the former `apps/desktop/INSTALL.md` (`git show 8e2fe50a:Bliss-Work/apps/desktop/INSTALL.md`).

Until the app is code-signed (see `DESKTOP_RELEASE.md` (section below)), your operating system will warn
that the publisher is "unknown." The app is safe — verify the download with the
published **SHA-256 checksum**, then follow the steps for your OS.

#### Verify your download (recommended, all platforms)
Compare your file's hash against `SHA256SUMS.txt` (served next to the installers,
e.g. `https://blissworknetwork.com/downloads/SHA256SUMS.txt`).

- **Windows (PowerShell):** `Get-FileHash .\BlissWork-windows-x64.exe -Algorithm SHA256`
- **macOS:** `shasum -a 256 BlissWork-mac-arm64.dmg`
- **Linux:** `sha256sum BlissWork-linux-x64.AppImage`

If the hash matches the one in `SHA256SUMS.txt`, the file is authentic.

---

#### Windows 10 / 11
1. Run `BlissWork-windows-x64.exe`.
2. On the blue **"Windows protected your PC"** screen, click **More info** →
   **Run anyway**.
3. If **Smart App Control** blocks it outright (newer/clean Windows 11): right-click
   the `.exe` → **Properties** → tick **Unblock** → **OK**, then run it again.
   (Smart App Control fully clears only once the app is signed — see `DESKTOP_RELEASE.md` (section below).)

#### macOS 11+
> The `.dmg` is built on a macOS CI runner by `release.yml` — real, but unsigned
> and un-notarized until certificates are in place, so expect Gatekeeper to object.
1. Open the `.dmg`, drag **BlissWork** to **Applications**.
2. First launch: **Control-click** (right-click) the app in Applications → **Open**
   → **Open** in the dialog. (Double-clicking is blocked for unsigned apps.)
3. If it says *"is damaged / can't be opened"*, clear the quarantine flag:
   ```bash
   xattr -dr com.apple.quarantine /Applications/BlissWork.app
   ```
   (A signed + notarized build removes this step entirely — see `DESKTOP_RELEASE.md` (section below).)

#### Linux
**AppImage (any distro):**
```bash
chmod +x BlissWork-linux-x64.AppImage
./BlissWork-linux-x64.AppImage
```
If it complains about FUSE: `sudo apt install libfuse2` (Debian/Ubuntu) or your
distro's equivalent, or run with `--appimage-extract-and-run`.

**Debian / Ubuntu (.deb):**
```bash
sudo apt install ./BlissWork-linux-x64.deb
# or:  sudo dpkg -i BlissWork-linux-x64.deb && sudo apt -f install
```
Then launch **BlissWork** from your app menu.

## Branding assets

Merged on 2026-11-05 from the former root `BRANDING.md` (`git show 8e2fe50a:Bliss-Work/BRANDING.md`). Covers where the logo and brand assets live for the web and desktop apps, the React logo components, and how to regenerate the desktop icons (`apps/desktop/build/gen-icons-from-brand.py`, which needs Pillow).

This document explains how the BlissWork logo and branding assets are organized and used across the application.

#### Centralized Asset Location

All branding assets are centralized in the `/assets/` directory:

```
/assets/
├── logo.png              # Master BlissWork logo (PNG)
├── index.ts              # TypeScript export of asset paths
└── README.md             # Asset documentation
```

#### Logo Usage by App

##### Web App (`/apps/web/`)

**Favicon (Browser Tab):**
- Uses SVG favicon at `/apps/web/public/favicon.svg`
- This should be updated to match the centralized logo or replaced with the PNG version

**Navbar Logo:**
- Component: `<Wordmark />` (from `@blisswork/ui`)
- Location: `packages/app/src/features/TopNavbar.tsx`
- Renders the SVG Logo + "BlissWork" text

**Background Branding:**
- CSS gradient mesh (`.brand-mesh`) with brand colors
- Location: `apps/web/src/index.css` and `packages/app/src/routes/AppShell.tsx`
- Colors: Blue (#4F6BF6) to Purple (#9A4DF0) gradient

##### Desktop App (`/apps/desktop/`)

**Window/Taskbar Icon:**
- File: `apps/desktop/build/icon.png`
- Should be copied from `/assets/logo.png` during build setup
- Used in: Window title bar, taskbar, system menus
- Reference: `apps/desktop/src/main/assets.ts`

**System Tray Icon:**
- Same `icon.png` file, automatically resized to 16×16 by Electron
- Used across Windows, macOS, and Linux

**Microsoft Store (AppX/MSIX):**
- Store tiles generated from icon: `apps/desktop/build/appx/` directory
  - `StoreLogo.png` (50×50)
  - `Square44x44Logo.png` (44×44)
  - `Square150x150Logo.png` (150×150)
  - `Wide310x150Logo.png` (310×150)
  - `LargeTile.png` (310×310)
  - `SmallTile.png` (71×71)
  - `SplashScreen.png` (620×300)
- Generated by: `apps/desktop/build/gen-appx-assets.sh`
- Command: `npm run icon` (in apps/desktop)

#### React Logo Components

Available in `@blisswork/ui` package:

##### `<Logo />`
SVG logo mark with theme color support. Renders with CSS variables for color theming.

```tsx
import { Logo } from '@blisswork/ui'

<Logo size={32} />  {/* Default 32px */}
<Logo size={64} className="my-custom-class" />
```

##### `<Wordmark />`
Logo + text lockup ("BlissWork" with "Work" in accent color).

```tsx
import { Wordmark } from '@blisswork/ui'

<Wordmark size={26} />  {/* Default 28px */}
```

##### `<ImageLogo />`
PNG-based logo for static display without theme styling.

```tsx
import { ImageLogo } from '@blisswork/ui'

<ImageLogo size={32} />
```

#### Asset Exports

Centralized exports in `/assets/index.ts`:

```typescript
import { ASSETS } from '../assets'

// Use in component:
const logoUrl = ASSETS.logo  // => '/assets/logo.png'
```

#### Brand Colors

Primary colors defined in CSS:

```css
--color-brand-from: oklch(0.62 0.19 264);  /* Blue #4F6BF6 */
--color-brand-to: oklch(0.6 0.23 302);     /* Purple #9A4DF0 */
--color-accent: oklch(0.58 0.22 285);      /* Violet */
```

Used in:
- `apps/web/src/index.css`
- `apps/desktop/src/renderer/index.css`
- `packages/ui/src/components/Logo.tsx`

#### Updating the Logo

> **The source of truth is `assets/logo.png` — the real BlissWork mark.
> Every desktop raster is DERIVED from it. Never copy a PNG over `icon.png`
> directly: it must be square, transparent, and ≥256px, and the generator
> handles all three.**
>
> Two things went wrong here historically, and both are fixed:
>
> 1. This page used to say "`cp assets/logo.png apps/desktop/build/icon.png`".
>    That silently broke packaging — `assets/logo.png` is **257×237**, not
>    square, while electron-builder needs a square ≥256×256 icon to generate
>    the `.ico`/`.icns`. Following the step replaced a usable icon with an
>    unusable one and the app fell back to the stock Electron mark.
>
> 2. The fix for (1) made `build/icon.svg` the source — but that file is a
>    hand-drawn 48×48 *approximation*: square-cornered "B", oversized
>    rectangular bubble. So the app shipped a rough copy of its own logo rather
>    than the logo. `build/gen-icons-from-brand.py` now derives every desktop
>    raster from `assets/logo.png` itself.

##### To change the logo

1. Replace `assets/logo.png` with the new mark. A transparent background is
   ideal; if it ships on white, the generator flood-fills the background from
   the border (which leaves an enclosed bubble intact) and feathers the
   antialiased edge so the icon doesn't halo on a dark taskbar.
2. Regenerate the desktop rasters:
   ```bash
   python3 apps/desktop/build/gen-icons-from-brand.py   # needs Pillow
   bash apps/desktop/build/gen-desktop-icons.sh         # .icns (macOS)
   ```
   That writes `build/icon.png` (1024²), `build/icon.ico` (16→256) and all
   seven Store tiles.

> **Resolution ceiling:** `assets/logo.png` is 257×237, which is at or above
> native for everything Windows needs (`.ico` tops out at 256) and for the Store
> tiles, but the 1024×1024 macOS slot is upscaled. If a vector or larger master
> ever exists, point `SOURCE` in the generator at it — nothing else changes.

`packages/ui/src/components/Logo.tsx` still draws the older approximated
geometry. It is what both the web app and the desktop app render in-page, so
they match each other; aligning it to the brand mark is a separate change that
affects both.
3. Commit the regenerated assets (they're committed so CI needs no renderer):
   ```bash
   git add apps/desktop/build apps/web/public/favicon.svg \
           apps/desktop/src/renderer/public/favicon.svg assets/logo.png
   ```

Tooling: `librsvg2-bin` is required; `icoutils` and `icnsutils` are optional —
without them the `.ico`/`.icns` step is skipped and electron-builder falls back
to converting `icon.png`.

##### Why a hand-built .ico

electron-builder can convert `icon.png` itself, but that gives no control over
the small end of the ladder. This mark has thin details — the chat bubble's tail
and the three dots — that turn to mush when a 1024px raster is downscaled to
16px. `gen-desktop-icons.sh` renders 16/24/32/48/64/128/256 straight from the
vector so they stay legible in the taskbar, Explorer and the Start menu.

##### Windows taskbar identity

`app.setAppUserModelId("com.blisswork.desktop")` (in `src/main/index.ts`) binds
the running process to the installed app's identity. Without it Windows treats
the process as a generic Electron host: the taskbar shows the stock Electron
icon regardless of how good `icon.ico` is, pinning targets the wrong thing, and
notifications are attributed to "Electron". The string must match `build.appId`
in `apps/desktop/package.json`, because that is what the installer stamps on the
Start-menu shortcut.

#### Brand Colors Usage

- **Web/Desktop UI:** CSS variables automatically applied
- **Logo Component:** Uses `--color-brand-from`, `--color-brand-to`, `--color-accent`
- **AppX Manifest:** `backgroundColor` set to `#6D5BF0` (brand midpoint) in `apps/desktop/package.json`
- **Theme System:** Tailwind v4 @theme block defines all tokens

#### Summary

- **Single Source of Truth:** `/assets/logo.png`
- **Web Display:** `<Logo />` or `<Wordmark />` components
- **Static Images:** `<ImageLogo />` component
- **Desktop App:** `apps/desktop/build/icon.png` (should mirror `/assets/logo.png`)
- **Icons:** Generated from SVG source via build scripts
- **Colors:** CSS variables + Tailwind theme

All branding should reference this centralized location. Never hardcode logo paths elsewhere.

## Desktop main-process notes and open follow-ups

Merged on 2026-11-05 from the former `apps/desktop/src/main/refactor-log.md`.

**Provenance.** The main-process refactor log (2026-10-26) recorded: `apps/desktop/src/main` split into 41 single-responsibility files (≤ 250 lines each; `index.ts` stays ~450 lines because two source-reading tests, `quit-flow.test.ts` and `permissions.test.ts`, pin the quit flow and the permission-handler wiring verbatim inside it; `screenshot-guard.ts` and `updater.ts` were deliberately left unsplit), `preload/index.ts` split into 14 `preload-*.ts` modules (the file is now a ~112-line composer), runtime validation added to the `ws-process.ts`, comments-proxy and sticky-tasks IPC payloads, and `auth:token` rejecting non-string/non-null tokens. The refactors changed no contracts; 425 tests and `tsc` were green, and the Electron app itself was **not** exercised at runtime.

**Deferred or flagged, still open (from that log):**
- `rtc:send` sender check — deferred pending approval.
- `bootstrapApp` single-responsibility split — deferred.
- `window-paths.ts` consolidation — deferred.
- **Unsigned app + no-op second-source update-integrity check (HIGH, architectural/ops).** The update path's independent integrity check is a no-op unless configured; see `DEPLOY.md` ("The second-source integrity check") and `DESKTOP_RELEASE.md` (section below).


---

## Merged record: Code-signing & notarization — BlissWork desktop

> **Former file:** `apps/desktop/SIGNING.md` (last modified 2026-11-26, SHA-256 `4594f1e78dbd1d8e…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Your installers download fine; they're **blocked by the OS because they're
unsigned**. Windows SmartScreen / Smart App Control refuses executables without
a *verified publisher*, and macOS Gatekeeper refuses apps that aren't signed +
notarized. The ONLY way to make them install **without warnings** is a real,
paid code-signing certificate tied to your organization's identity.

electron-builder is already wired for this (see `apps/desktop/package.json` +
`build/notarize.cjs` + `build/entitlements.mac.plist`). **You don't change any
code** — you provide certificates via environment variables and rebuild.

---

### Windows — Authenticode certificate

#### ⚠️ First: the "download a .pfx" era ended in June 2023
The CA/Browser Forum now requires the private key of every **publicly-trusted**
code-signing certificate (OV **and** EV) to live on certified hardware — a
FIPS 140-2 USB token or a cloud HSM. CAs no longer hand you a freely-exportable
`.pfx` for a new public cert, so you sign via one of three routes:

| Route | Cost | Key lives on | SmartScreen | Best for |
|-------|------|--------------|-------------|----------|
| **Azure Trusted Signing** ⭐ | ~$10 / month | Microsoft cloud HSM | Good; clears fast | Most teams — no hardware, cheapest, CI-friendly |
| **EV / OV on USB token** (DigiCert, Sectigo, SSL.com) | ~$200–600 / yr | Shipped USB token | EV = instant · OV = builds reputation | Teams OK plugging a token into a Windows box |
| **Cloud signing** (SSL.com eSigner, DigiCert KeyLocker) | ~$200–600 / yr | Vendor cloud HSM | same as their OV/EV | Token-free but not Azure |

> **Eligibility:** Azure Trusted Signing needs your org verified; organizations
> **younger than 3 years** must supply extra documentation. If AEIV Global can't
> verify yet, use SSL.com or Sectigo (token or cloud eSigner).

The repo's `CSC_LINK` + `.pfx` flow still works for a **self-signed test cert**
(see the bottom of this file) or any **legacy exportable `.pfx`** you already own:
```bash
export CSC_LINK="/absolute/path/to/blisswork-codesign.pfx"   # or base64 of the file
export CSC_KEY_PASSWORD="the-pfx-password"
cd apps/desktop && npm run build && npx electron-builder --win
```

#### Route A — Azure Trusted Signing (recommended)
1. Azure Portal → create a **Trusted Signing account**, then a **Certificate
   profile** (this runs Microsoft's identity validation of AEIV Global).
2. Create an **App registration** (service principal); grant it the
   *Trusted Signing Certificate Profile Signer* role on the account.
3. Add the Azure signing block to `package.json` → `build.win` (keys stay in env,
   never here):
   ```jsonc
   "win": {
     "target": [{ "target": "nsis", "arch": ["x64"] }],
     "azureSignOptions": {
       "publisherName": "AEIV Global Private Limited",
       "endpoint": "https://eus.codesigning.azure.net",
       "codeSigningAccountName": "<your-trusted-signing-account>",
       "certificateProfileName": "<your-certificate-profile>"
     }
   }
   ```
4. Build **on Windows** with the service-principal creds in the environment:
   ```powershell
   $env:AZURE_TENANT_ID="…"; $env:AZURE_CLIENT_ID="…"; $env:AZURE_CLIENT_SECRET="…"
   cd apps\desktop; npm run build; npx electron-builder --win
   ```
   electron-builder pulls the cert from Azure and signs — no key ever hits disk.

#### Route B — USB token (EV/OV) or cloud eSigner
The key can't be exported, so you sign on a **Windows** machine with the token
plugged in (or the vendor's cloud agent running):
1. Buy from DigiCert / Sectigo / SSL.com; pass org validation; receive the token
   (or eSigner cloud credentials).
2. Install the vendor's signing client + `signtool` (Windows SDK).
3. Add a custom `win.sign` hook to `build.win` that shells out to the vendor's
   `signtool` (they give the exact command), e.g. for a token thumbprint:
   ```powershell
   signtool sign /sha1 <THUMBPRINT> /tr http://timestamp.digicert.com /td sha256 /fd sha256 "$file"
   ```
4. `cd apps\desktop; npm run build; npx electron-builder --win` on that machine.

#### Route C — SSL.com eSigner (⭐ recommended for AEIV: org < 3 yrs, no Azure)
Cloud HSM signing with **no USB token** and — because SSL.com's `CodeSignTool` is
cross-platform Java — you can sign the `.exe` **on the Linux VPS or in CI**, not
just Windows. Buy **EV** for instant SmartScreen trust (or OV to save money;
OV warns until reputation builds).
1. Buy an **EV Code Signing** cert at ssl.com and choose the **eSigner (cloud)**
   option. Complete org validation (company registration docs + a verification
   call; EV takes ~3–10 business days). No 3-year age rule.
2. In the SSL.com dashboard, enable eSigner and note: **username, password,
   credential ID, TOTP secret**.
3. Install CodeSignTool on the build host (`sudo apt install default-jre unzip`,
   then download+unzip CodeSignTool), OR use SSL.com's Docker image / the
   `sslcom/esigner-codesign` GitHub Action.
4. Turn on the ready-made hook — in `package.json` → `build.win` add:
   ```jsonc
   "sign": "build/sign-win.cjs"
   ```
   (and stop setting `CSC_LINK` — a custom `sign` replaces default signing).
5. Build with the eSigner creds in the env:
   ```bash
   export ES_USERNAME=…  ES_PASSWORD=…  ES_CREDENTIAL_ID=…  ES_TOTP_SECRET=…
   export CODE_SIGN_TOOL_PATH=/opt/CodeSignTool/CodeSignTool.sh
   cd apps/desktop && npm run build && npx electron-builder --win
   ```
   `build/sign-win.cjs` calls CodeSignTool per artifact; the cert never leaves
   SSL.com's HSM. (Verify the CodeSignTool flags against SSL.com's current docs —
   linked in that file.)

> ### ⚠️ Keep the action pinned
> `.github/workflows/release.yml` pins `sslcom/esigner-codesign` to a full
> 40-character commit SHA (verified 2026-11-26; the `# develop` comment records which
> branch it was taken from). Keep it pinned: a mutable ref such as `@develop` would let
> whoever can push to that branch change code that runs in a job where our eSigner
> credentials are in scope. Re-pin to a reviewed SHA when updating the action. The step is
> harmless today only because it is gated on `ES_USERNAME` being set, so setting
> that secret is exactly what makes the risk live.
>
> Also note `release.yml` re-signs the `.exe` *after* packaging and then reruns
> `scripts/regen-update-manifest.mjs` — signing rewrites the binary, so the sha512
> in `latest.yml` must be recomputed or electron-updater rejects every update.

#### Verify (any route)
```powershell
signtool verify /pa /v .\BlissWork-windows-x64.exe    # → "Successfully verified"
```
Then **regenerate `SHA256SUMS.txt`** (signed binaries have new hashes) and
re-upload the `.exe` + checksums to the VPS `downloads/` folder.

---

### macOS — Developer ID + notarization

#### 1. Enroll + create certs
- Join the **Apple Developer Program** ($99/yr).
- Create a **Developer ID Application** certificate, export it as a `.p12`.
- Create an **app-specific password** at appleid.apple.com (for notarization),
  and note your **Team ID** (10 chars).

#### 2. Sign + notarize (no code change — env only)
The mac block already sets `hardenedRuntime`, entitlements, and an `afterSign`
notarize hook that runs automatically when Apple creds are present:

```bash
export CSC_LINK="/absolute/path/to/DeveloperID-Application.p12"
export CSC_KEY_PASSWORD="the-p12-password"
export APPLE_ID="you@company.com"
export APPLE_APP_SPECIFIC_PASSWORD="abcd-efgh-ijkl-mnop"
export APPLE_TEAM_ID="XXXXXXXXXX"
cd apps/desktop
npm run build && npx electron-builder --mac        # MUST run on a real Mac
```

(Or use an App Store Connect API key: `APPLE_API_KEY`, `APPLE_API_KEY_ID`,
`APPLE_API_ISSUER`.)

> macOS installers can ONLY be built on macOS. The `.dmg` files currently in the
> download folder are placeholders — build them on a Mac with the above.

Verify:
```bash
codesign --verify --deep --strict --verbose=2 "BlissWork.app"
xcrun stapler validate "BlissWork-mac-arm64.dmg"
spctl -a -vvv -t install "BlissWork-mac-arm64.dmg"   # should say "accepted / Notarized Developer ID"
```

---

### Linux
No signing is needed to install. `.AppImage` just needs the execute bit
(`chmod +x`) + FUSE; `.deb` installs via `apt`/`dpkg`. (Optional: GPG-sign the
`.deb` for an apt repo, or add a detached signature to the AppImage.)

---

### 💸 Free path for MANAGED fleets (no CA purchase)
If BlissWork's Windows users are on machines **your organization manages** (AD/Intune),
you can get **clean, no-warning installs for free** with a self-signed cert:

1. Generate a cert you control (keep the `.pfx` private):
   ```bash
   cd apps/desktop && bash build/gen-selfsigned-cert.sh "AStrongPassword"
   ```
2. Sign the installer **on the VPS/Linux** (no Windows box needed):
   ```bash
   build/sign-win-pfx.sh build/certs/blisswork-selfsigned.pfx "AStrongPassword" \
     /home/ubuntu/BlissWork/downloads/BlissWork-windows-x64.exe
   # Signing rewrites the .exe, so afterwards regenerate BOTH digests or every
   # install breaks its integrity check:
   #   cd /home/ubuntu/BlissWork/downloads && sha256sum BlissWork-* > SHA256SUMS.txt
   #   node scripts/regen-update-manifest.mjs . latest.yml BlissWork-windows-x64.exe
   ```
   There is only one installer directory on the VPS — the old `public/downloads`
   and `dist/downloads` mirrors are gone. Note this whole path is a manual
   override: the next release run overwrites the file with an unsigned build.
3. **Trust the cert on your fleet** — push `build/certs/blisswork-selfsigned.crt` to both
   **Trusted Root Certification Authorities** and **Trusted Publishers** via Group Policy
   (Computer Config → Windows Settings → Security Settings → Public Key Policies) or Intune.
   On those machines Windows then shows "AEIV Global Private Limited" and installs with **no
   warning**.

> This ONLY clears the warning on machines that trust your cert. For the **general
> public** (unmanaged PCs), a self-signed cert does not help — you need a real CA
> certificate (Routes A/B/C above).

### Testing the pipeline without buying a cert (Windows)
Prove signing works end-to-end with a **self-signed** cert (still warns on other
machines — not for public release):

```bash
cd apps/desktop
bash build/gen-selfsigned-cert.sh "YourTestPassword"
CSC_LINK="$PWD/build/certs/blisswork-selfsigned.pfx" \
CSC_KEY_PASSWORD="YourTestPassword" \
npx electron-builder --win
```
Import `build/certs/blisswork-selfsigned.crt` into **Trusted Root** + **Trusted
Publishers** on a test PC (or push via GPO on a managed fleet) and it installs
without a warning **on those machines only**.

---

### CI (recommended)
Store the cert + passwords as encrypted secrets (never commit them — `build/certs/`
is git-ignored). In GitHub Actions set `CSC_LINK` (base64 of the `.pfx`),
`CSC_KEY_PASSWORD`, and the `APPLE_*` secrets, then run the package step. Windows
signing needs a Windows (or self-hosted token) runner; mac needs a macOS runner.


---

## Merged record: Microsoft Store submission — BlissWork desktop

> **Former file:** `apps/desktop/STORE.md` (last modified 2026-11-12, SHA-256 `cf855731547e442f…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

How to get BlissWork into the Microsoft Store, using the pieces already wired
up in this repo:

- `package.json` → `build.appx` — static Store packaging config (brand color,
  publisher display name, tiles).
- `build/icon.svg` + `build/gen-appx-assets.sh` — renders the brand mark into
  every required package tile size (`build/appx/*.png`).
- `build/build-appx.sh` — local/CI build wrapper.
- `.github/workflows/build-msix.yml` — manually triggered CI job that builds
  the Windows Store package on a Windows runner, verifies its manifest, and
  uploads the `.appx` as an artifact.
- the *Store listing assets* section at the end of this file — the Store *listing* assets (screenshots,
  description copy) you upload by hand in Partner Center.

electron-builder packages Windows Store apps using its **`appx` target**;
there is no separate `msix` target in the installed electron-builder version.
The workflow verifies the generated AppX manifest and uploads the real
`.appx` output. Partner Center accepts `.appx` packages as well as `.msix`
packages ([Microsoft documentation](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/upload-app-packages)).

Unlike the direct-download installers in `SIGNING.md`, **you don't need to
buy a code-signing certificate for the Store** — Microsoft signs the package
itself during certification. This path is simpler than the direct-download
one for that reason.

---

### 1. Enroll + reserve the app name

1. Go to [partner.microsoft.com](https://partner.microsoft.com) and enroll
   in the developer program (one-time fee; can be waived/reduced for some
   account types — Partner Center shows current pricing).
2. **Apps and games → + Create a new app** → reserve the name "BlissWork"
   (or a close variant if taken).
3. Open the new app → **App identity**. Partner Center shows two values you
   need for everything below:
   - **Package/Identity/Name** → `STORE_IDENTITY_NAME`
   - **Package/Identity/Publisher** → `STORE_PUBLISHER_ID`
     (of the form `CN=XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`)

**This step is already done for the current account.** The reserved values are
committed in `package.json` → `build.appx`:

```json
"identityName":         "SiddhantSShende.BlissWork",
"publisher":            "CN=8577DCDE-7A86-447A-B011-0283EB9A3FAC",
"publisherDisplayName": "SiddhantSShende"
```

so `npm run package:store` works with no environment setup. These are **public
identifiers, not secrets** — they appear in the shipped package manifest — so
committing them is fine and having them in the repo is what makes a local Store
build reproducible.

The `STORE_IDENTITY_NAME` / `STORE_PUBLISHER_ID` env vars used by
`build/build-appx.sh` are an **override** for building locally under a
different Partner Center account. The GitHub Actions workflow reads the
committed identity directly; no repository secrets are needed.

> If you re-reserve the app under a different publisher, change **both** places:
> the `build.appx` block in `package.json` *and* whichever env vars/CI secrets
> you use. A package whose identity does not exactly match the Partner Center
> reservation is rejected at submission, not at build time.

### 2. Build the .appx

#### Locally (Windows or macOS only — see note below)

Using the committed identity — nothing to configure:
```bash
cd apps/desktop
npm run package:store
```

Or, to build under a **different** Partner Center account:
```bash
cd apps/desktop
export STORE_IDENTITY_NAME="OtherPublisher.BlissWork"                # from step 1
export STORE_PUBLISHER_ID="CN=XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX"  # from step 1
bash build/build-appx.sh
```
Output: `apps/desktop/release/BlissWork-*.appx`.

> electron-builder's `appx` target shells out to Windows Kits
> (`makeappx.exe`/`makepri.exe`), and only runs where Node reports
> `process.platform` as `win32` or `darwin` — **not Linux, not WSL**. If
> you're not on Windows/macOS, use CI instead (below).

#### Via CI (recommended)
1. In the repository, open **Actions → Build BlissWork Microsoft Store package
   → Run workflow**.
   It builds the revision selected in GitHub Actions; it does not publish or
   submit anything to Partner Center.
2. Download `BlissWork-Store-Package` from that run's **Artifacts** section.
   It contains the `.appx` generated by electron-builder. The workflow keeps its
   real extension; it does not relabel an AppX file as `.msix`.

The workflow uses the public identity and publisher already configured in
`apps/desktop/package.json`; no signing or Store API secrets are required to
build the artifact. Microsoft signs Store-distributed packages as part of its
certification and distribution process. The workflow artifact is not a
standalone signed, trusted installer.

### 3. Re-render brand assets (only if the logo changes)
```bash
cd apps/desktop
bash build/gen-appx-assets.sh   # requires rsvg-convert: sudo apt install librsvg2-bin
```
This regenerates `build/icon.png` and all of `build/appx/*.png` from
`build/icon.svg` (the same mark used on the website favicon). The PNGs are
committed so CI doesn't need `rsvg-convert` installed.

### 4. Prepare the Store listing
Follow the *Store listing assets* section below to capture screenshots (Microsoft
requires at least one, 1366×768 or 1920×1080 — real UI, not mockups) and
pull together the description copy.

In Partner Center, fill in:
- **Properties**: category **Productivity**, support contact info.
- **Age ratings**: complete the ratings questionnaire (BlissWork should
  qualify for the lowest/no-rating tier).
- **Pricing and availability**: Free, pick your markets.
- **Store listings**: screenshots, short/full description
  (the *Store listing assets* section has starter copy).
- **Packages**: upload the `.appx` from step 2.

### 5. Submit for certification
**Submit for certification** in Partner Center. Microsoft's automated +
manual review usually takes 24–72 hours. Common rejection reasons to check
before submitting:
- App crashes on first launch on a clean Windows VM.
- Missing/broken privacy policy URL (BlissWork has one at
  `https://blissworknetwork.com/privacy`; verify it remains available and
  that the Store listing links to this exact page).
- Windows desktop activity disclosure: while signed in, the app records the
  foreground executable name and active/OS-idle spans. The privacy policy now
  describes this behavior; review the listing and applicable consent
  requirements before submission.
- Placeholder-looking branding — already fixed here (the icon used to be
  electron-vite's default sample icon; `build/icon.svg` is now the real
  BlissWork mark).
- **Deep links must be declared in the package manifest.** A Store app cannot
  register a URI scheme at runtime the way a desktop installer can, so
  `app.setAsDefaultProtocolClient("taskboard")` alone is not enough — Windows
  only routes `taskboard://` to a Store app if the package declares it. The
  `protocols` key in `package.json` generates that declaration
  (`<uap:Extension Category="windows.protocol">`) for AppX, and the equivalent
  for macOS (`CFBundleURLTypes`) and Linux (`MimeType=x-scheme-handler/…`).
  Verify it survived packaging before submitting:
  ```bash
  # unzip the .appx and grep the manifest
  unzip -p release/BlissWork-*.appx AppxManifest.xml | grep -A3 windows.protocol
  ```
  Without it, emailed invite links and the OAuth return silently do nothing for
  every Store user.

### 6. After approval
- The Store handles updates: bump `version` in `package.json`, rebuild
  (steps 1–2 don't need repeating unless identity changes), and submit a new
  package as an update in Partner Center.
- Consider wiring `electronUpdaterAware: true` under `build.appx` later if
  you want in-app update checks to recognize Store-installed copies
  differently from direct-download ones — not set up here since this repo's
  direct-download builds already use their own updater path (see
  `SIGNING.md`).

---

### Submission and updates

The workflow only builds and uploads an artifact. Upload the `.appx` to Partner
Center manually, complete certification, and submit it there. Store-installed
builds are updated by the Store; the existing `electron-updater` feed is for
direct download installers and does not install Store packages.

### Store listing assets

Merged on 2026-11-05 from the former `apps/desktop/build/store-assets/README.md` (`git show 8e2fe50a:Bliss-Work/apps/desktop/build/store-assets/README.md`).

These are the **Store listing** images you upload directly in Partner Center
(Store listings page) — different from the *package* tile assets in
`build/appx/`, which electron-builder embeds inside the .appx itself and
don't need manual uploading.

Nothing in this folder is generated automatically: screenshots have to show
the real running app, so capture them yourself once BlissWork is built and
running on Windows.

##### Required

| Asset | Size | Notes |
|---|---|---|
| Screenshots | 1366×768 or 1920×1080 (16:9) | 1 minimum, **4–8 recommended**. PNG or JPG, no transparency. Show real UI — the sticky notes board, a task in progress, etc. |

##### Optional but recommended

| Asset | Size | Notes |
|---|---|---|
| Store logo (square) | 300×300 | Falls back to your package's `Square150x150Logo` if omitted — already generated in `build/appx/`. |
| Hero art | 1920×1080 | Shown on featured/promo placements. |
| Poster art | 720×1080 | Used in some collection/category tiles. |

##### How to capture screenshots

1. Build + run BlissWork on Windows: `npm run build -w @taskboard/desktop && npm run start -w @taskboard/desktop` (or install the packaged app).
2. Resize the window so the client area is exactly 1920×1080 (or 1366×768) — Windows' own Snipping Tool / `Win+Shift+S` works, or use a tool that captures an exact window size.
3. Capture 4–8 shots covering: the main board, creating/editing a task, an always-on-top sticky note, and any standout feature (team/collaboration view, etc.).
4. Save as PNG into this folder (e.g. `screenshot-1.png` … `screenshot-8.png`) — they're just working files; the real upload happens in Partner Center → Store listings → Screenshots.

##### Description copy (paste into Partner Center → Store listings)

**Short description** (max 100 chars):
> Always-on-top sticky task notes for teams

**Full description** — adapt from `apps/desktop/package.json` → `description`
and the website copy at https://blissworknetwork.com; keep it free of
unverifiable claims Microsoft's certification might flag (e.g. avoid
superlatives like "the best").
