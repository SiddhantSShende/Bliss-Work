# Microsoft Store readiness — status (2026-12-23)

Audience: engineers and owners preparing the Microsoft Store submission. Authoritative index for the Microsoft Store
pre-certification remediation. This file does not repeat what the linked documents already say; it records the verdict
and points to the evidence. Status as written 2026-12-23: **source-only and not deployed** unless a document says
otherwise. Update 2026-12-30: the source changes are committed (`f47bfff4`, "harden store readiness across a11y, legal, and
data deletion"; the domain retirement is `ca59f85c`); whether they are **deployed** to production is **Unverified**
(no production access from this work). The verdict in section 7 is unchanged.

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
| Privacy/terms links (MSA-14) | Shared `LegalLinks` component/constants wired into desktop menu, mobile auth screens and web; reachable without signing in. Since 2026-12-29 `LEGAL_URLS` points at `https://app.blissworknetwork.com/{privacy,terms,dpa}`, static pages shipped from `apps/web/public` (reported live 2026-12-29; not re-verified). No support page exists. | `packages/shared/src/legal.ts`, `apps/desktop/src/main/menu.ts`, [legal/public-pages/README.md](../legal/public-pages/README.md) |
| Application domain (Partner Center rejection under policy 10.1.2.7) | The two RnR Techs application hostnames were removed from source, CI, Caddy and the guard; DNS, the marketing website, GitHub secrets, the old VPS and Partner Center fields are operator actions still open. | [RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md](RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md) |
| Legal identity & contact | Nothing changed — conflicts between Store publisher identity, legal entity name and contact mailboxes catalogued for an owner decision. | [legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](../legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) |
| Payments / merchant disclosure (policy 10.8, MSA-16/17/18) | Conditionally compatible; code already shows no in-app payment form and routes to AEIV. Three non-code gaps remain open (price-range disclosure, Partner Center declaration, live end-to-end proof). | [STORE_PAYMENTS_COMPLIANCE.md](../STORE_PAYMENTS_COMPLIANCE.md), [billing/AEIV_SUBSCRIPTION_INTEGRATION.md](../billing/AEIV_SUBSCRIPTION_INTEGRATION.md) |
| Accessibility (static findings D1–D20) | Fixed and unit-tested (vitest + jsdom, contrast calculation, `tsc`). **Not** a WCAG conformance claim — no screen reader, Windows High Contrast, real browser/Electron render, or zoom/reflow testing was available. | [ACCESSIBILITY_REMEDIATION.md](../ACCESSIBILITY_REMEDIATION.md) |
| CAPTCHA | Unchanged; existing image CAPTCHA retained, no alternative introduced. | — |

## 4. Credential exposure

No new credential exposure was found or introduced by this remediation. Earlier incidents (see the
`INFRASTRUCTURE.md` history; an earlier Store-focused audit reported a credential in that file's history; **Unverified** by this consolidation, rotation is an owner item if still valid) are out of this document's scope and are not reproduced here.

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
   Also open: owner approval of the published v2.0 legal pages, the public support contact, and fixing the marketing apex (retirement record §5, §10.7).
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

## 8. Related documentation

- [../legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](../legal/LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) (owner decisions I-1..I-13, EXE installer dependencies, CAPTCHA/tester access) and [../legal/public-pages/README.md](../legal/public-pages/README.md).
- [../STORE_PAYMENTS_COMPLIANCE.md](../STORE_PAYMENTS_COMPLIANCE.md) (policy 10.8) and [../billing/AEIV_SUBSCRIPTION_INTEGRATION.md](../billing/AEIV_SUBSCRIPTION_INTEGRATION.md).
- [../legal/ACCOUNT_DELETION_BEHAVIOUR.md](../legal/ACCOUNT_DELETION_BEHAVIOUR.md) and [../ORGANISATION_DELETION_COVERAGE.md](../ORGANISATION_DELETION_COVERAGE.md).
- [../ACCESSIBILITY_REMEDIATION.md](../ACCESSIBILITY_REMEDIATION.md) (also holds the 2026-12-22 UI geometry refinement record, formerly `UI_GEOMETRY_REFINEMENT.md`) and [../TELEMETRY.md](../TELEMETRY.md).
- [RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md](RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md).

Last verified 2026-12-30 (link targets and cited paths checked against the tree; remediation outcomes not re-run).
