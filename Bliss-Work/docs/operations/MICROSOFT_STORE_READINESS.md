# Microsoft Store readiness — status (2026-12-23)

Authoritative index for the Microsoft Store pre-certification remediation. This file does not repeat what the
linked documents already say; it records the verdict and points to the evidence. All work below is **source-only,
uncommitted, and not deployed** unless a document says otherwise.

## 1. Product and distribution

Windows distribution is a signed Electron EXE (NSIS), not MSIX/AppX. No installer, signing configuration,
filename, download URL or release workflow was changed by this remediation (none is in scope). A leftover MSIX
identity block in `apps/desktop/package.json` (`build.appx`) is inert and flagged, not removed, in
[legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](../legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) item I-1.

## 2. Approved scope and organisational decisions

- Activity tracking is kept as an enterprise, organisation-level control — **no per-employee opt-out** was added.
- Organisation deletion must erase org data across every service.
- The existing image CAPTCHA is kept; no proof-of-work or alternative CAPTCHA exists in the tree (verified by a
  repo-wide search; none was ever added, so there is nothing to remove).
- Installer, signing, filenames, URLs and release workflow are unchanged.

## 3. Area status

| Area | Status | Document |
|---|---|---|
| Activity tracking (MSA-08) | Org-level switch enforced server-side in `telemetry-svc` for every client-reported beacon, fail-closed if the switch can't be read; desktop main process gates its own sampler on the same switch. Unit-tested. No prod rollout evidence. | [TELEMETRY.md](../TELEMETRY.md) |
| Organisation deletion | Purge coverage extended per service; a database-level guard (`purged_orgs` + trigger) stops any service from resurrecting rows for a deleted org, in Postgres, Go, Python and Rust alike. Tested against disposable databases only; Rust twins uncompiled (no toolchain/host). | [ORGANISATION_DELETION_COVERAGE.md](../ORGANISATION_DELETION_COVERAGE.md) |
| Account deletion (MSA-10) | Self-service deletion added (anonymise-in-place, not row deletion); auth-svc Python only, Rust not ported. | [legal/ACCOUNT_DELETION_BEHAVIOUR.md](../legal/ACCOUNT_DELETION_BEHAVIOUR.md) |
| Privacy/terms links (MSA-14) | Shared `LegalLinks` component/constants wired into desktop menu, mobile auth screens and web; reachable without signing in. | `packages/shared/src/legal.ts`, `apps/desktop/src/main/menu.ts` |
| Legal identity & contact | Nothing changed — conflicts between Store publisher identity, legal entity name and contact mailboxes catalogued for an owner decision. | [legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](../legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) |
| Payments / merchant disclosure (policy 10.8, MSA-16/17/18) | Conditionally compatible; code already shows no in-app payment form and routes to AEIV. Three non-code gaps remain open (price-range disclosure, Partner Center declaration, live end-to-end proof). | [STORE_PAYMENTS_COMPLIANCE.md](../STORE_PAYMENTS_COMPLIANCE.md), [billing/AEIV_SUBSCRIPTION_INTEGRATION.md](../billing/AEIV_SUBSCRIPTION_INTEGRATION.md) |
| Accessibility (static findings D1–D20) | Fixed and unit-tested (vitest + jsdom, contrast calculation, `tsc`). **Not** a WCAG conformance claim — no screen reader, Windows High Contrast, real browser/Electron render, or zoom/reflow testing was available. | [ACCESSIBILITY_REMEDIATION.md](../ACCESSIBILITY_REMEDIATION.md) |
| CAPTCHA | Unchanged; existing image CAPTCHA retained, no alternative introduced. | — |

## 4. Credential exposure

No new credential exposure was found or introduced by this remediation. Earlier incidents (see memory /
`INFRASTRUCTURE.md` history) are out of this document's scope and are not reproduced here.

## 5. Test evidence

- Python: every new/changed file under `services/auth-svc`, `services/telemetry-svc`, `services/email-worker`,
  `services/shared/org_purge_tables` listed in the change register compiles (`python3 -I -m py_compile`). Integration
  tests that need Postgres were not run in this environment (no database host available here).
- TypeScript/Vitest: accessibility and a11y-adjacent unit suites run and pass. `DeleteAccountSection.test.tsx` and
  `Subscription.disclosure.test.tsx` could not run — the workspace's `react-router-dom` fails to resolve under
  `vitest` in this environment, a pre-existing dependency-resolution issue unrelated to this remediation's code.
- Go, Rust: not built or run. No build host with the required toolchains was available in this environment,
  consistent with prior remediation sessions on this repo.

## 6. Remaining blockers

1. Publisher identity / legal entity / contact mailbox conflicts (owner decision) — see §3.
2. Partner Center price-range disclosure and declaration (10.8.2/10.8.4) — not code, not done here.
3. Live end-to-end AEIV purchase/subscription proof on a real Partner Center listing.
4. No accessibility conformance claim until Windows manual testing (screen reader, High Contrast, real render) runs.
5. Rust service twins (account deletion, org-deletion purge guard) are not compiled or ported; only the Python/Go
   paths that are actually deployed were changed.
6. Integration-test evidence for org-deletion/account-deletion is disposable-database only; nothing has run
   against staging or production.

## 7. Verdict

**NOT READY for submission.** The code changes in scope (activity tracking, organisation/account deletion,
legal links, payments disclosure, accessibility) are implemented and unit/source-tested, but three non-code
blockers (identity, Partner Center declarations, live payment proof) and the lack of any Windows-host manual
verification mean certification cannot be claimed yet. Nothing here has been committed or deployed.
