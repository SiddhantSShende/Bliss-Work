# macOS Signing & Notarization Credentials Checklist

Names only. No secret values appear in this file or were fetched/printed while producing it.
Status reflects a live, read-only `gh secret list` run against this repository on 2026-11-03.

## Prerequisites (account-level — cannot be verified from a git repo)

| Item | Status | Notes |
|---|---|---|
| Apple Developer Program enrollment (paid, $99/yr) | UNVERIFIED | No evidence either way exists in source control; this is purely an Apple-account fact. |
| Developer ID Application certificate issued | UNVERIFIED | Required to produce `MAC_CSC_LINK`. |
| Associated private key for that cert | UNVERIFIED | Must exist in whoever generated the `.p12`'s keychain; never stored in the repo. |
| Apple Developer Team ID known | UNVERIFIED | A 10-character string from the Apple Developer account; needed for `APPLE_TEAM_ID`. |
| App Store Connect API key (alternative notarization auth) | UNVERIFIED / NOT CONFIGURED | Code supports it (`build/notarize.cjs:27`) but no corresponding GitHub secrets or workflow wiring exist — see `MACOS_RELEASE_READINESS_AUDIT.md` §2. |

## Repository secrets required (GitHub Actions → Settings → Secrets and variables → Actions)

Current state per live `gh secret list` (names only):

```
VPS_HOST       (present — unrelated to macOS)
VPS_PATH       (present — unrelated to macOS)
VPS_SSH_KEY    (present — unrelated to macOS)
VPS_USER       (present — unrelated to macOS)
```

Required for macOS signing + notarization — **all currently ABSENT**:

| Secret | Purpose | Referenced at |
|---|---|---|
| `MAC_CSC_LINK` | Base64 of the Developer ID Application `.p12` | `release.yml:131,148,163,248,297-311,323` |
| `MAC_CSC_KEY_PASSWORD` | Password protecting that `.p12` | `release.yml:300,308-310` |
| `APPLE_ID` | Apple ID email for notarization (password flow) | `release.yml:132,149,324`, `notarize.cjs:9,26,46` |
| `APPLE_APP_SPECIFIC_PASSWORD` | App-specific password generated at appleid.apple.com | `release.yml:325`, `notarize.cjs:10,26,47` |
| `APPLE_TEAM_ID` | 10-char Apple Developer Team ID | `release.yml:326`, `notarize.cjs:11,26,48` |

Optional alternative (ASC API key flow) — supported in code, **not wired into the workflow at all**
(would need new `env:`/`secrets.` lines added to `release.yml`'s "Package installers" step before
it can be used in CI):

| Env var (code-level only, no matching GH secret today) | Purpose |
|---|---|
| `APPLE_API_KEY` | ASC API key contents |
| `APPLE_API_KEY_ID` | ASC API key ID |
| `APPLE_API_ISSUER` | ASC API issuer ID |

## Setup steps (procedural — not performed as part of this audit; no credentials were created,
imported, or modified)

1. Confirm active Apple Developer Program membership under the account that will own this app's
   Developer ID.
2. In Xcode or the Apple Developer portal, create a **Developer ID Application** certificate
   (not "Apple Development" or "Mac App Store" — those won't satisfy `hardenedRuntime` +
   notarization for direct distribution outside the Mac App Store, which is this app's model per
   the `generic` electron-updater feed).
3. Export that certificate + its private key as a `.p12` from Keychain Access, protected by a
   password.
4. `base64 -i Certificate.p12 | pbcopy` → store as repo secret `MAC_CSC_LINK`; store the `.p12`'s
   password as `MAC_CSC_KEY_PASSWORD`.
5. Record the Team ID (Apple Developer portal → Membership) → store as `APPLE_TEAM_ID`.
6. Generate an app-specific password at appleid.apple.com (Sign-In and Security → App-Specific
   Passwords) for the Apple ID used for notarization → store as `APPLE_APP_SPECIFIC_PASSWORD`;
   store that Apple ID's email as `APPLE_ID`.
7. Add all five secrets at the repository level (Settings → Secrets and variables → Actions →
   New repository secret) — not environment-scoped, since `release.yml` reads them as plain
   `secrets.*` at the job level without an `environment:` gate.
8. After adding secrets, the next push to `Prod-Sid` (or a `v*` tag) will pick them up
   automatically — no workflow file change is required, since `release.yml` already branches on
   their presence (see `MACOS_RELEASE_READINESS_AUDIT.md` §1–2).
9. Recommended (not yet implemented anywhere in this repo): add a CI step that hard-fails the mac
   leg specifically when credentials are present-but-the-resulting-artifact-is-unsigned, to close
   the "credential silently absent → green CI, broken artifact" gap documented in
   `MACOS_RELEASE_READINESS_AUDIT.md` §2 and Risk #1 in `MACOS_RISK_REGISTER.md`. This checklist
   does not implement that gate — it is a recommendation only, per this task's read-only scope.
10. Rotate: app-specific passwords and `.p12` certs expire/can be revoked; track renewal dates
    outside the repo (this checklist deliberately does not store any dates or values that would
    need separate protection).

## Verification that secrets are present (without ever reading their values)

```
gh secret list
```
Confirms names and last-updated timestamps only. Never use `gh secret get` — that subcommand does
not exist for GitHub Actions secrets (they are write-only by design); there is no read-back
command, which is also why this checklist can only track "present since <timestamp>," never
content or validity.
