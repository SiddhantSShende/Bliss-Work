# Desktop OTA — security assessment

Scope: the configuration channel added by this work. Method: code review of every changed/new file, targeted tests
(`DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md` §6), and a diff check of the Electron security surface. **No penetration test, no review on a real
Windows/Store build, no production observation.** Findings marked *open* are not fixed.

## 1. Electron security architecture — unchanged

`apps/desktop/**` contains **no change from this work** (verified with `git status`/`git diff` on 2026-12-07). Context
isolation, sandbox, CSP (`connect-src` allow-list unchanged — the endpoint is on the API origin the app already calls),
preload surface (the existing `app:version` bridge was reused), fuses, IPC sender validation, local renderer loading and the
single external-URL gate are as they were. Diffs present in that tree belong to other sessions and are not security-relevant
(`ipc-sender.ts`: two lint-comment lines removed; two test files: doc-reference text). Desktop suites covering fuses, IPC
sender policy, window-open hardening and external-URL policy pass (see `DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md` §6).

## 2. Why this is not remote code execution

* The payload is JSON validated against a closed schema on the server **and again on the client**. Every key is checked;
  feature ids must exist in an in-code catalogue (unknown-but-well-formed ids are ignored; malformed ones reject everything).
* No field is ever evaluated, imported, injected as HTML/CSS, used as a route, a selector, a file path, or a URL other than
  the Store link. There is no code path from the payload to `eval`/`Function`/`innerHTML`/script or style injection
  (`dangerouslySetInnerHTML` is not used; server text is rendered as React text — covered by a test with an `<img onerror>` string).
* Operator text (`notice`, `message`) is plain text: `<`/`>`/control characters rejected, ≤ 280 chars, locale map must include `en`.
* The Store link must be `https` on `apps.microsoft.com` / `www.microsoft.com` / `microsoft.com`, no userinfo/port — checked
  by the server schema, again by the client schema, and again by Electron's `openExternalSafely` (https only) when opened.
* The UI shell, bundles and CSS ship only through Store packages. OTA cannot add a screen; it can only hide, reorder
  (Analytics widgets) or message.

## 3. Trust boundaries

| Actor | Can | Cannot |
|---|---|---|
| Org user / org admin | read **their own** merged config | write anything; read another org's overrides (JWT org + forced RLS); pass an org id |
| Platform super-admin with `features:manage` | publish / kill / rollback, any scope | edit or delete history (DB trigger); skip the audit entry (same transaction); skip confirmation on high-impact changes |
| Super-admin with `features:view` | read all scopes, preview | write |
| Anyone on the network | — | read config without a valid token; reach `/admin/v1` without the operator credential |
| Local user of the PC | alter the localStorage cache | gain server access; the cache is re-validated strictly, so tampering can only yield a *valid-shaped* config for that same identity (see F3) |

## 4. Integrity and audit

Append-only table (trigger), forced RLS, per-scope advisory lock + `baseVersion` (lost-update protection), every write also
appends to the hash-chained `admin_audit_log` (`feature_control.*`, actor, reason, diff) **before** the revision insert in one
transaction, and the revision stores `audit_id`. Rejected attempts are logged with the actor and error class (no values).
Rollback is itself audited, creates a new revision, and is refused if the target no longer validates.

## 5. Findings

| ID | Sev | Finding | Status |
|---|---|---|---|
| F1 | Medium | Kill switches and version restriction are **UI-level**. The API, WS gateway, notifications, incoming calls and sticky windows are not gated; a modified client ignores them | **Open — by design, documented.** Server-side enforcement needs a client-version/feature header plus per-service checks |
| F2 | Medium | A compromised super-admin credential could publish `restrict` with a high minimum and lock out every desktop user | Mitigated: needs `features:manage`, mandatory confirmation, audit trail, one-click rollback; clients keep polling while gated so a rollback reaches them within the TTL (default 15 min) or on "Check again". **Residual:** protect the operator credential (MFA/IP policy are outside this change) |
| F3 | Low | The cache is in renderer `localStorage`; a local user could re-enable a killed module until the next refresh by forging a valid entry | Accepted: the user controls their own client anyway and there is no server-side enforcement (F1) to bypass |
| F4 | Low | `AdminApi` treats any 403 as "session expired", so an admin lacking `features:manage` who clicks Publish is signed out of the Admin Panel | **Open**, pre-existing behaviour of the shared admin client; UX only, no security impact |
| F5 | Low | Operator announcements could be used for social engineering | Accepted: plain text, ≤ 280 chars, expiry, audit; the operator credential is the trust boundary |
| F6 | Low | No dedicated rate limit on `/config/client` | Accepted: two indexed reads; clients enforce ≥ 15 s between attempts with exponential backoff; edge limits apply |
| F7 | Info | Migration `0044` follows `0043`; the runner applies in order, and `0043` can refuse to start auth-svc if donation rows still exist (known, owned by another session — see `prod-rollback` notes) | **Deployment blocker to resolve first**, not a defect of this change |
| F8 | Info | The prod DB role's privileges on the new table were **not verified**; tests ran with the sandbox owner role. With `FORCE ROW LEVEL SECURITY` the application role must be able to set `app.bypass_rls` for writes | **Unverified** — check in staging with the real role before enabling writes |
| F9 | Info | Translations of operator text exist only if the operator supplies them | By design |

No critical or high finding. Nothing found that allows code injection, cross-tenant read, or unaudited change.

## 6. Version enforcement — security properties

Unknown version ⇒ never restricted. Verdict recomputed locally from this build's version. `restrict` blocks the *signed-in UI*;
sign-out remains available; there is no data-destructive action. The server never trusts the client-reported version for
authorization, only for the advisory `version` block.

## 7. Re-verification checklist (run after any change here)

`git diff --stat -- apps/desktop` shows nothing attributable to OTA · desktop `fuses`/`ipc-sender-core`/`harden.window-open`/
`external-url` tests green · CSP `connect-src` unchanged · no `dangerouslySetInnerHTML`/`eval` in `lib/featureControl` ·
catalogue drift test green · `test_feature_control*.py` green (incl. org isolation, RLS direct, append-only, no-leakage).

## Related documentation

* `DESKTOP_OTA_IMPLEMENTATION.md` (design, fallback policy §6, limits §8) · `DESKTOP_OTA_API_CONTRACT.md` ·
  `DESKTOP_OTA_OPERATIONS_RUNBOOK.md` · `DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md` (test evidence §6).
* Mobile extension (EAS Update trust surface, platform layers): `../mobile-ota/MOBILE_OTA_SECURITY.md`.
* This file is cited from code (`packages/app/src/lib/featureControl/UpdateGate.tsx`, "version enforcement" = §6) — keep the path and §6 heading.
* **Former documents:** none merged into this file.

Status notes 2026-12-30: assessment is the 2026-12-07 record. F7 refers to migration `0043`, which is now
`0043_remove_donation_schema.sql` (and `0045`–`0048` follow `0044`); whether the start-up blocker still applies is
**Unverified**. F8 remains **Unverified**. The `feature.mail.external` catalogue id is default OFF (External Mail deferral).
Last verified 2026-12-30 (references only; no re-assessment).
