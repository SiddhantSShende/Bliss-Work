# Desktop OTA — release checklist

Nothing below has been done. Items needing owner approval are marked **[APPROVAL]**; this change authorises no deployment,
commit, push, restart, migration, or Store submission.

## A. Before merging
- [ ] **[APPROVAL]** Owner reviews the diff; other sessions' hunks in shared files (`App.tsx`, `Rail.tsx`, `AppShell.tsx`, `Tasks.tsx`,
      `WorkspaceOverview.tsx`, `TopNavbar.tsx`, `shared/api/client.ts`, `auth-svc/app/main.py`, `admin/routes.py`) are split from this work.
- [ ] Re-run: auth-svc sandbox suite, `packages/app` + `shared` vitest, three `tsc`, locale + migration checks, lint (CI).
- [ ] Re-run the desktop suite on a host **with** the Electron binary (3 suites could not load here).
- [ ] `git diff -- apps/desktop` contains nothing attributable to OTA (SECURITY §7).

## B. Backend rollout (staging first)
- [ ] Resolve migration `0043` / donation-row start-up blocker (SECURITY F7) before any auth-svc release.
- [ ] Apply `0044` in **staging** with the **real application DB role**; confirm publish works under `FORCE ROW LEVEL SECURITY` (F8).
- [ ] Confirm Caddy routes `/api/auth/config/client` and `/api/auth/admin/v1/feature-control/*` (existing `/api/auth/*` rule; verify in staging).
- [ ] Super-admin role has `features:view` / `features:manage` as intended; org admins have neither.
- [ ] **[APPROVAL]** Production deploy through the normal pipeline (single-tag deploy; see `billing-svc-isolation-plan`). Do not build on the prod VM.
- [ ] Verify `GET /config/client` for a test org returns all-defaults, correct headers, and `304` on `If-None-Match`.
- [ ] Take a DB backup before migration (`docs/BACKUPS.md`); keep `rollback/0044_…down.sql` ready (it drops history).

## C. Desktop build
- [ ] Build the Windows Store package from the commit that contains this client (`npm run package:store`, on a build host, not prod).
- [ ] Confirm `appx` identity/publisher in `apps/desktop/package.json` match Partner Center (**unverified**: values are in the file; I could not check the Store account).
- [ ] Smoke test on Windows: signs in; with no config published nothing changes; offline start works; kill a module in staging → it disappears within TTL / on "Check again"; `restrict` shows the gate and Sign out works; rollback restores.
- [ ] Verify the Store link opens the system browser (not an in-app window).
- [ ] Confirm CSP `connect-src` in the packaged `index.html` allows the production API origin (unchanged file; check the packaged output).
- [ ] **[APPROVAL]** Microsoft Store submission (certification notes: "server-driven feature flags/UI visibility only; no remote code").

## D. Enabling controls
- [ ] Only after the OTA-capable build is the live Store version (earlier builds cannot be controlled).
- [ ] First publish: a no-op or `notify`-only change; watch `feature_control_*` logs and support volume.
- [ ] Never set `restrict` above the newest published Store version (RUNBOOK §3).

## E. Legacy domains
- [ ] Builds/installers pointing at the legacy origin (the retired legacy-domain era, before 2026-11-25) are separate clients: they will not call this endpoint unless they carry this client **and** their API base serves auth-svc with `0044`. Verify per origin.

## F. Rollback
- [ ] Config: Admin Panel → History → Roll back. Feature off-switch for the whole mechanism: publish nothing / roll global to v-initial.
- [ ] Backend: redeploy previous auth-svc (the table is inert without routes; clients treat 404 as an ordinary failure and keep defaults).
- [ ] Schema: `rollback/0044_desktop_feature_control_down.sql` only after exporting history.
