# macOS Signing & Notarization — Action Plan for the Apple Developer Account Owner

This is an actionable checklist for whoever holds (or will hold) the Apple
Developer account for BlissWork. It does not contain any real credential
values. See `MACOS_SIGNING_CREDENTIALS_CHECKLIST.md` for the point-in-time
audit this builds on, and `MACOS_RELEASE_SECURITY_HARDENING.md` for the code
change that now makes these credentials *mandatory* for a real release (a
release without them will fail the build instead of shipping unsigned).

## 1. Apple Developer Program enrollment

- [ ] Confirm (or create) an Apple Developer Program membership ($99/year)
      for the account that will own the BlissWork Developer ID.
- [ ] Decide whether this is an individual or an Organization enrollment —
      an Organization enrollment requires a D-U-N-S number and takes longer;
      start this early if not already done.

## 2. Developer ID Application certificate

- [ ] In Xcode or the Apple Developer portal (Certificates, Identifiers &
      Profiles → Certificates), create a **Developer ID Application**
      certificate (NOT "Apple Distribution" or "Mac App Store" — those are
      for the App Store, not a direct-download `.dmg`).
- [ ] Export it as a `.p12` file with a password, from the keychain where it
      was generated. Keep the exported `.p12` and its password somewhere
      only the release-secrets owner controls (a password manager, not a
      repo, not Slack).
- [ ] Record the certificate's expiry date and set a renewal reminder —
      Developer ID certs are typically valid 5 years, but letting one lapse
      silently breaks every future signed release.

## 3. Team ID

- [ ] Look up the 10-character Team ID at the Apple Developer portal
      (Membership details page, or `developer.apple.com/account` →
      Membership).

## 4. Notarization credentials (pick ONE of these two methods)

### Option A — Apple ID + app-specific password (what the code already defaults to)

- [ ] Generate an app-specific password at https://appleid.apple.com/
      (Sign-In and Security → App-Specific Passwords). This is NOT the
      Apple ID's normal login password.
- [ ] Note which Apple ID email this belongs to.

### Option B — App Store Connect API key

- [ ] In App Store Connect (Users and Access → Integrations → Keys), create
      an API key with at least the "Developer" role.
- [ ] Download the `.p8` key file ONCE (Apple only allows this once) and
      store it securely.
- [ ] Record the Key ID and Issuer ID shown next to it.
- [ ] `apps/desktop/build/notarize.cjs` already supports this path
      (`APPLE_API_KEY` / `APPLE_API_KEY_ID` / `APPLE_API_ISSUER`), but as of
      this writing no GitHub secrets or workflow env wiring exist for it —
      if Option B is chosen over Option A, the workflow's `build` job env
      block (the "Package installers" step) needs the three `APPLE_API_*`
      vars added alongside the existing `APPLE_ID`/`APPLE_APP_SPECIFIC_
      PASSWORD`/`APPLE_TEAM_ID` ones. That wiring is NOT part of this task
      and was intentionally left out to keep this change minimal — flag it
      back to engineering if Option B is the chosen path.

## 5. Add the GitHub repository secrets

Go to the repository's **Settings → Secrets and variables → Actions** and
add exactly these names (case-sensitive; these are the names the code and
workflow already reference — do not invent alternatives):

| Secret name | Value |
|---|---|
| `MAC_CSC_LINK` | base64 of the Developer ID Application `.p12` from step 2 (`base64 -i cert.p12 \| pbcopy` on macOS) |
| `MAC_CSC_KEY_PASSWORD` | the `.p12` export password from step 2 |
| `APPLE_ID` | the Apple ID email from step 4A |
| `APPLE_APP_SPECIFIC_PASSWORD` | the app-specific password from step 4A |
| `APPLE_TEAM_ID` | the Team ID from step 3 |

(If Option B was chosen instead, see the note in step 4 — those three
secrets plus the workflow wiring are additional work outside this plan.)

## 6. Verify without spending a real release

- [ ] Trigger the workflow manually via `workflow_dispatch` with
      `build_only: true`. This builds all platforms, including mac, and
      uploads them as inspectable workflow artifacts — it does NOT sign,
      notarize, or publish (and, per the hardening in this change set, does
      NOT require `MAC_NOTARIZE_REQUIRED`, so it still works even before
      these secrets are added).
- [ ] Once the secrets above are added, trigger a real release (push to
      `Prod-Sid`, or a `v*` tag) and confirm the `build (macos-latest)` job's
      "Package installers" step logs `[notarize] submitting ... to Apple`
      and `[notarize] done`.
- [ ] On an actual Mac, download the published `.dmg`/`.zip` from
      `https://communication.rnrtechs.com/downloads/` and confirm Gatekeeper
      opens it without the "cannot be opened because it is from an
      unidentified developer" warning (`spctl -a -vvv -t install
      BlissWork.app` should report `accepted` and `source=Notarized
      Developer ID`).

## 7. Ongoing

- [ ] Track the Developer ID certificate's expiry (step 2) and the
      app-specific password / API key's validity; rotate before they lapse.
- [ ] If the app-specific password or API key is ever rotated or revoked,
      update the corresponding GitHub secret promptly — a real release will
      now hard-fail (by design, see `MACOS_RELEASE_SECURITY_HARDENING.md`)
      rather than silently ship unsigned, which is the intended outcome but
      will block releases until fixed.

No real secret values appear anywhere in this file.
