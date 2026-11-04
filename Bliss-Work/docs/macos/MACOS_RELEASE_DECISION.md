# macOS Release Decision

## Classification: **Technically ready — operationally unverified**

Not "Not ready" because the source/CI pipeline genuinely builds a correctly-configured macOS
artifact today (real `macos-latest` CI leg, correct `build.mac` config, working signing/
notarization hooks, entitlements, fuses, deep links, menu, login items, screen-share picker — see
`MACOS_RELEASE_READINESS_AUDIT.md` §1-5 and the underlying `MACOS_ARCHITECTURE_AUDIT.md`).

Not "Ready for controlled hardware testing" or "Ready for production" because the thing that would
actually get produced by a release *today* is an **unsigned, un-notarized** artifact (zero mac
signing/notarization secrets exist in this repository per a live `gh secret list` — see below),
and because literally nothing in this pipeline has ever been run against real Apple hardware or
Apple's notarization service, which is a hard precondition for either of those higher tiers.

## Release-readiness matrix

| Area | Status | Evidence |
|---|---|---|
| Apple Developer Program enrollment | UNVERIFIED | Not a fact that can exist in a git repo; no out-of-band confirmation obtained. |
| Developer ID Application certificate | UNVERIFIED / likely absent | `MAC_CSC_LINK` secret, which would carry it, does not exist in this repo (`gh secret list`, 2026-11-03). |
| Private key for that cert | UNVERIFIED / likely absent | Same reasoning — no `.p12` secret present. |
| Apple Developer Team ID | UNVERIFIED / likely absent | `APPLE_TEAM_ID` secret absent. |
| CI secrets configured | **FAILED** | VERIFIED absent, not merely unknown: `gh secret list` returns only `VPS_HOST`, `VPS_PATH`, `VPS_SSH_KEY`, `VPS_USER`. None of `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` exist. |
| macOS build success (unsigned) | VERIFIED (config-level) / UNVERIFIED (run-level) | `build.mac` config is correct and the CI matrix includes `macos-latest`; whether a run has actually gone green was not checked (no `gh run list` executed — out of this audit's read-only scope as specified). |
| Universal binary (both arches published) | VERIFIED (config-level) | `build.mac.target` lists `arch: ["x64","arm64"]` for both `dmg` and `zip` — this is two single-arch builds published together, not one fat binary; electron-builder's standard model for Electron apps. |
| Code signing | **FAILED today, correctly wired for when creds exist** | No creds present → `CSC_IDENTITY_AUTO_DISCOVERY=false` → build is unsigned by design (`release.yml:323`). Mechanism is correct; current outcome is unsigned. |
| Hardened runtime | VERIFIED (config-level) | `build.mac.hardenedRuntime: true`. Whether the packaged binary actually carries the `runtime` codesign flag is UNVERIFIED (no artifact to inspect). |
| Entitlements | VERIFIED (file exists, content plausible) / UNVERIFIED (Apple acceptance) | `build/entitlements.mac.plist` declares camera/mic/location/network/JIT entitlements consistent with the app's calling feature; never actually submitted to Apple's notarization service, so "Apple accepts these as sufficient" is unverified. |
| Notarization | **FAILED today** (no creds) | `notarize.cjs` no-ops without `APPLE_ID`/`APPLE_APP_SPECIFIC_PASSWORD`/`APPLE_TEAM_ID` (or API-key trio), all absent. Mechanism correct for when creds exist; see the warn-vs-fail asymmetry in `MACOS_RELEASE_READINESS_AUDIT.md` §2. |
| Stapling | NOT APPLICABLE today | Only relevant after a successful notarization, which cannot happen without credentials. |
| Gatekeeper acceptance | **FAILED (would fail) today** | An unsigned, un-notarized app triggers Gatekeeper's "cannot be opened" block on any real macOS machine with default security settings. |
| Installation | UNVERIFIED | Never attempted on real hardware per this audit's scope and per the absence of any test logs/evidence in-repo. |
| Launch | UNVERIFIED | Same. |
| Feature parity (menu, deep links, login items, screen share, title bar) | VERIFIED (source-level) / UNVERIFIED (runtime) | All confirmed present and platform-correct in source per `MACOS_ARCHITECTURE_AUDIT.md` and this audit's independent spot-checks; none has been exercised on real macOS hardware. |
| Feature parity — Dock hide in tray mode | **FAILED (genuine gap)** | Confirmed absent; see `MACOS_REMAINING_IMPLEMENTATION_PLAN.md` Gap 1. |
| Feature parity — sticky notes across Spaces | VERIFIED (source-level), UNVERIFIED (runtime) | Corrected finding: code exists (`sticky-window.ts:120`) and is unit-tested; only hardware verification is outstanding — see `MACOS_REMAINING_IMPLEMENTATION_PLAN.md` Gap 2. |
| Auto-update (feed correctness) | VERIFIED (config/CI-check level) | `release.yml` asserts `latest-mac.yml` lists both `.zip` arches and matches the published version; `update-artifact.ts` correctly maps darwin→`.zip`. Never verified against a real installed app checking for and applying an update. |

## What would move this to "Ready for controlled hardware testing"

1. Provision the 5 Apple signing/notarization secrets (`MACOS_SIGNING_CREDENTIALS_CHECKLIST.md`).
2. Run the release workflow (a `build_only` dispatch first is safe — it explicitly skips signing/
   publishing per `release.yml:77`/`124`/`170` and is meant for exactly this kind of check) and
   confirm a signed, notarized `.dmg`/`.zip` is actually produced — not inferred from config, but
   checked with the procedures in `MACOS_RELEASE_READINESS_AUDIT.md` §6.
3. Run the full `MACOS_HARDWARE_VALIDATION_RUNBOOK.md` Gatekeeper section (GK-01..06) on a machine
   that has never trusted this app before.
4. Implement and verify the one real remaining code gap (Dock-hide,
   `MACOS_REMAINING_IMPLEMENTATION_PLAN.md` Gap 1) if Dock behavior parity matters for the first
   controlled test cohort — it is cosmetic, not blocking, so this can run in parallel rather than
   gating step 1-3.

## What would move this further to "Ready for production"

5. Complete the full hardware validation runbook (install/lifecycle/deep-links/permissions/
   calling/desktop-behavior/updates), with every row's "Actual" filled in and passing, on both
   `arm64` and `x64` real hardware.
6. Close Risk #1 from `MACOS_RISK_REGISTER.md` properly: add a CI gate that hard-fails a "real"
   release (push to `Prod-Sid` / `v*` tag) if the resulting mac artifact is not actually signed
   and notarized — today a missing credential degrades silently to a green, shippable-looking,
   broken release, which is not an acceptable production posture even after credentials are
   initially provisioned (a credential could later expire/rotate-fail and the same silent
   degradation would recur).
7. Surface a macOS download link on the actual download surfaces (per
   `MACOS_RISK_REGISTER.md` #10 — not independently re-verified in this audit, carried forward as
   still-open).

## Explicit non-inferences

This document does not claim or imply that signing, notarization, installation, or launch have
succeeded, because no step in this audit executed a release, built a real mac artifact, or
touched real Apple hardware — by this task's own read-only/no-build/no-deploy constraints. Every
"VERIFIED" row above is verified at the **source/config/CI-script** level only, explicitly labeled
as such; it is not evidence of a working end-to-end release. The one live, non-source check
performed — `gh secret list` — is called out individually wherever it changes a prior "unknown" to
a confirmed "absent."
