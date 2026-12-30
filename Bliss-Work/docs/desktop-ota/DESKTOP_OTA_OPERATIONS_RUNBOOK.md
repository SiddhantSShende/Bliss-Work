# Desktop OTA — operations runbook and release checklist

Audience: the on-call platform operator and the release owner. All changes are made in the **Admin Panel → Product →
Desktop controls** (shown as "App controls" since the mobile work) or the `/admin/v1/feature-control` API. Requires the
super-admin credential and `features:manage` (or `features:view` to look).

**Nothing in this document has been exercised against production.** Procedures were derived from the code and the sandbox
tests (2026-12-07). Mark **[WRITE]** = publishes configuration; **[APPROVAL]** = needs owner approval (this documentation
authorises no deployment, commit, push, restart, migration or Store submission).

## 0. Mental model

* Two scopes: **Global** (everyone) and **Organisation override** (one workspace, applied on top).
* Precedence: default → global → organisation → kill switches → parent module off.
* Clients pick up a change within their TTL (default 15 min) or immediately on focus/online/"Check again". There is no push.
* A client that cannot reach the server keeps its last valid config until `maxStaleSeconds` (default 7 days), then reverts to
  defaults (everything at its catalogue default).
* Hiding a module does **not** block its API. For a security incident use the backend controls (suspend the org, revoke
  access, etc.) in addition.

## 1. Emergency: switch a feature off for everyone **[WRITE]**

1. Desktop controls → Scope **Global** → tick **Kill switch** on the feature → reason ("INC-123 mail send loop").
2. **Preview changes** → read the high-impact box → tick the confirmation → **Publish**.
3. Verify: the history shows `v<N> kill_switch`; for a sample org open *Scope: Organisation → Effective* and confirm
   "GLOBAL KILL SWITCH".
4. Expect ≤ 15 min (default TTL) for open clients. Tell support that "Check again"/restart is instant.

**Undo:** untick the kill switch and publish, or History → **Roll back** to the revision before it.

## 2. One organisation only **[WRITE]**

Scope **Organisation override** → choose the org → set feature to *off* or tick its kill switch → Preview → Publish.
To remove an override entirely, set each feature back to **inherit**.

## 3. Retire an old desktop build **[WRITE]**

1. Publish the new build to the Store first. Wait until it is actually installable.
2. Set `recommendedVersion` and `notify` (soft nudge) — publish. Watch support volume.
3. Only then set `minimumSupportedVersion` + `restrict` (needs confirmation). Provide the Store URL and a short message.
4. **Rollback is the escape hatch** if the new build has a problem: clients stay gated until they refresh, so act fast.

Never set `restrict` with a minimum above the newest version actually published.

## 4. Roll back a bad change **[WRITE]**

History → find the last good revision → **Roll back to vN** → reason → (confirm if high-impact). A rollback is a new
revision (history is never rewritten). Revisions that no longer validate under today's schema are greyed out.

## 5. Reading the system

* *Effective for this organisation* table: current value of every feature and why.
* History: who, when, why, the exact diff, and (in `admin_audit_log`, action `feature_control.*`) the hash-chained entry.
* Server logs: `feature_control_published`, `feature_control_kill_switch`, `feature_control_rejected`, `client_config_read_failed`
  (all four confirmed in `services/auth-svc/app/feature_control/` 2026-12-30).
* Client logs (renderer, warn): `featureControl:*` events — names and counts only, never payloads or identities.

## 6. Symptoms

| Symptom | Likely cause | Action |
|---|---|---|
| Users report a module missing | kill switch / org override / parent module off | Effective table for that org |
| Users stuck on "Update required" | `restrict` + minimum above their build | Roll back or lower the minimum; tell them "Check again" |
| Change not visible | TTL not elapsed, or client offline | Wait ≤ TTL; "Check again"; check connectivity |
| Publish fails `stale_base_version` | someone else published | Reload, review, re-apply |
| Publish fails `invalid_configuration` | see the listed paths | fix the field; values are not echoed |
| `/config/client` returns 503 | DB problem | clients keep their last config; fix the DB |
| Admin Panel signs you out on Publish | missing `features:manage` (SECURITY F4) | have a role with the permission assigned |

## 7. Deployment notes (not performed as of 2026-12-07)

* Migration `0044` is additive and idempotent; rollback script is in `services/auth-svc/rollback/` (drops history).
* Before applying: resolve migration `0043` / donation-row blockers (SECURITY F7; `0043` is now
  `0043_remove_donation_schema.sql` — re-assess, **Unverified**) and verify the prod DB role (F8).
* Deploy auth-svc first, then publish nothing until the desktop build containing this client is released.

## 8. Release checklist

None of the items below were done as of 2026-12-07. Mark each when performed.

### A. Before merging
- [ ] **[APPROVAL]** Owner reviews the diff; other sessions' hunks in shared files (`App.tsx`, `Rail.tsx`, `AppShell.tsx`, `Tasks.tsx`,
      `WorkspaceOverview.tsx`, `TopNavbar.tsx`, `shared/api/client.ts`, `auth-svc/app/main.py`, `admin/routes.py`) are split from this work.
- [ ] Re-run: auth-svc sandbox suite, `packages/app` + `shared` vitest, three `tsc`, locale + migration checks, lint (CI).
- [ ] Re-run the desktop suite on a host **with** the Electron binary (3 suites could not load).
- [ ] `git diff -- apps/desktop` contains nothing attributable to OTA (`DESKTOP_OTA_SECURITY.md` §7).

### B. Backend rollout (staging first)
- [ ] Resolve migration `0043` / donation-row start-up blocker (SECURITY F7) before any auth-svc release.
- [ ] Apply `0044` in **staging** with the **real application DB role**; confirm publish works under `FORCE ROW LEVEL SECURITY` (F8).
- [ ] Confirm Caddy routes `/api/auth/config/client` and `/api/auth/admin/v1/feature-control/*` (existing `/api/auth/*` rule — `handle_path /api/auth/*` present in `infra/caddy/Caddyfile` 2026-12-30; verify in staging).
- [ ] Super-admin role has `features:view` / `features:manage` as intended; org admins have neither.
- [ ] **[APPROVAL]** Production deploy through the normal pipeline (single-tag deploy). Do not build on the prod VM.
- [ ] Verify `GET /config/client` for a test org returns catalogue defaults, correct headers, and `304` on `If-None-Match`.
- [ ] Take a DB backup before migration (`../BACKUPS.md`); keep `rollback/0044_desktop_feature_control_down.sql` ready (it drops history).

### C. Desktop build
- [ ] Build the Windows Store package from the commit that contains this client (`npm run package:store`, on a build host, not prod; see `../DESKTOP_RELEASE.md`).
- [ ] Confirm `appx` identity/publisher in `apps/desktop/package.json` match Partner Center (**unverified**: values are in the file; the Store account was not checked).
- [ ] Smoke test on Windows: signs in; with no config published nothing changes; offline start works; kill a module in staging → it disappears within TTL / on "Check again"; `restrict` shows the gate and Sign out works; rollback restores.
- [ ] Verify the Store link opens the system browser (not an in-app window).
- [ ] Confirm CSP `connect-src` in the packaged `index.html` allows the production API origin (unchanged file; check the packaged output).
- [ ] **[APPROVAL]** Microsoft Store submission (certification notes: "server-driven feature flags/UI visibility only; no remote code").

### D. Enabling controls
- [ ] Only after the OTA-capable build is the live Store version (earlier builds cannot be controlled).
- [ ] First publish: a no-op or `notify`-only change; watch `feature_control_*` logs and support volume.
- [ ] Never set `restrict` above the newest published Store version (§3).

### E. Legacy domains
- [ ] Builds/installers pointing at a retired legacy origin (before the 2026-11-25 two-domain change; the old hosts were retired 2026-12-29) are separate clients: they will not call this endpoint unless they carry this client **and** their API base serves auth-svc with `0044`. Verify per origin.

### F. Rollback
- [ ] Config: Admin Panel → History → Roll back. Whole-mechanism off-switch: publish nothing / roll global to v-initial.
- [ ] Backend: redeploy previous auth-svc (the table is inert without routes; clients treat 404 as an ordinary failure and keep defaults).
- [ ] Schema: `rollback/0044_desktop_feature_control_down.sql` only after exporting history.

## Related documentation

* `DESKTOP_OTA_IMPLEMENTATION.md` · `DESKTOP_OTA_API_CONTRACT.md` · `DESKTOP_OTA_SECURITY.md` ·
  `DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md` · mobile counterpart `../mobile-ota/MOBILE_OTA_OPERATIONS_RUNBOOK.md`.
* **Former documents** (tracked; `git show 275ae9a5:Bliss-Work/docs/desktop-ota/<name>`): `DESKTOP_OTA_RELEASE_CHECKLIST.md`
  (merged as §8; the reference to a `billing-svc-isolation-plan` note was a session-memory pointer with no document and is dropped).

Last verified 2026-12-30 (paths, log names, Caddy rule; procedures not exercised).
