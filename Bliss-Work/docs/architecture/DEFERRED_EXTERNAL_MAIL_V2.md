# External Mail — deferred to Version 2

**Status (2026-12-08): External Mail is temporarily DISABLED. Its implementation is intentionally retained. Do not delete it as dead code.**

This page is for engineers who find External Mail code that nothing reaches, and for whoever reactivates it. Design, data model, provider requirements and the 2026-11 security review are in [../external-mail/ARCHITECTURE.md](../external-mail/ARCHITECTURE.md); deployment and rollback are in [../external-mail/DEPLOYMENT.md](../external-mail/DEPLOYMENT.md). This page does not repeat them.

## 1. Why it is disabled

External Mail lets a member connect a Gmail, Outlook/Microsoft 365 or generic IMAP/SMTP mailbox into the BlissWork mail UI. The Google and Microsoft OAuth apps it needs (client id/secret pairs, Google verification and CASA, Microsoft admin consent) do not exist, so the Gmail and Outlook flows cannot complete. The business decision is to ship Internal Mail now and External Mail in V2. Internal Mail (`mail_messages` / `inbox_items`) is a separate system and is unaffected.

## 2. What "disabled" means — two independent switches

| Layer | Switch | Disabled value | Effect |
|---|---|---|---|
| Client capability | `feature.mail.external` in the feature-control catalogue (`services/auth-svc/app/feature_control/catalogue.py`, mirrored in `packages/app/src/lib/featureControl/catalogue.ts`) | `default=False` / `fallback: false` | `useExtMail().enabled` is false and **makes no request**; `ExtMailNav`, the unified list, the account manager, the external reader and composer render nothing; `/app/mail/ext/:id`, `/app/mail/ext-compose`, `/app/mail/accounts` show the standard "unavailable" screen. An admin can still switch it on per scope in the admin console, which is the V2 rollout path. |
| Server | `EXTMAIL_ENABLED` (messaging-svc; code default `false`, compose default `false`) | `false` | No `/api/v1/mail/unified`, no `/api/v1/mail/ext/*`, no `/ext-mail/oauth/callback/{provider}` (all registered only when `s.ext != nil`), no sync/send workers, and **no EXTMAIL_* setting is validated or required** — so missing Google/Microsoft credentials cannot stop startup. |

Each layer is sufficient alone to stop a user connecting an account; both are set so that neither a stray admin toggle nor a stray env value brings the feature back on its own. With the capability on but the server off, the client probe fails and the UI stays hidden.

`.env.prod` previously set `EXTMAIL_ENABLED=true`. It now sets `false`. **The change only takes effect when messaging-svc is next recreated**: on 2026-12-08 the running `messaging-svc` replicas still had `EXTMAIL_ENABLED=true`, which is an owner action (see §7). `.env.prod.example` documents the disabled value; no credentials were added to any env file.

The Rust `messaging-svc` never implemented External Mail and refuses `EXTMAIL_ENABLED=true` (`rust-services/messaging-svc/src/config.rs`); that is consistent with the disabled state.

## 3. What is retained (do not remove)

Files that carry the `DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2` comment:

- **Go, `services/messaging-svc`:** everything under `internal/extmail/` (`wire.go`, `entitle`, `imapc`, `limitconn`, `metrics`, `mimeparse`, `netguard`, `oauth` (Google and Microsoft), `scan` (ClamAV), `service`, `smtpc`, `syncer`, plus the `exttest`/`imaptest`/`smtptest`/`testtls` test helpers), `internal/api/extmail*.go`, `internal/store/extmail_*.go`, the `ExtMailConfig` block in `internal/config/config.go`, the registration block in `cmd/server/main.go` and the route blocks in `internal/api/api.go`.
- **Web/desktop, `packages/app`:** `routes/ExtMailAccounts.tsx`, `ExtMailCompose.tsx`, `ExtMailDetail.tsx`, `UnifiedMailList.tsx`, `features/extmail/*` (`ExtAttachments`, `ExtMailNav`, `SandboxedHtml`, `SourceBadge`), `lib/extMail.ts`, `lib/extMailPrefs.ts`, the lazy imports and routes in `App.tsx`, the `extmail` i18n namespace (`i18n/locales/*/extmail.json`, 10 locales).
- **Shared client:** `packages/shared/src/types/extMail.ts` and the "external mailboxes" block of `packages/shared/src/api/client.ts`.
- **Database (never drop):** messaging migrations `0046_ext_mail.sql`, `0047_ext_mail_hardening.sql`, `0051_ext_mail_org_isolation_helper.sql` and the 12 `ext_mail_*` tables (RLS forced; included in `orgPurgeTables`). Migration files carry **no** comment on purpose: the migration runner checksums them. They are empty/inert while the feature is off.
- **Config:** `EXTMAIL_*` in `docker-compose.prod.yml` (messaging-svc environment), the `clamav` service and `extmail-scan` network, `infra/clamav/clamd.conf`, `infra/observability/prometheus/rules/extmail.yml` (its metrics do not exist while disabled, so no alert fires), `EXTMAIL_*` reads in `rust-services/messaging-svc/src/config.rs`.
- **Auth-svc side:** the org entitlement endpoint `GET /internal/v1/orgs/{id}/entitlement` and the additive `Claims.Plan` in `services/shared/jwtauth`.

## 4. Dependency map

**External Mail only** — the retained list in §3.

**Internal Mail only** — `mail_messages`, `mail_recipients`, `mail_deliveries`, `inbox_items` (`item_kind='MAIL'`) and their routes (`/inbox`, `/mail/{id}`, `/mail/drafts`, `/internal/mail/inbound`); web `routes/MailList|MailDetail|MailThread|MailCompose|MailLayout|MailFolders|MailTask.tsx`, `features/Mail*.tsx`, `lib/mailView.ts`, `lib/mailPrefs.ts`, `lib/mailActions.ts`; mobile `apps/mobile/src/**/mail*` (mobile never had External Mail).

**Shared — must not be removed or disabled** (used by both, or by neither exclusively):
- Org-DEK crypto, RLS helpers, blob store, Kafka/outbox plumbing in messaging-svc.
- `email-worker` (transactional email, SMTP relay) and the Go messaging→integrations "send mail" path.
- `module.mail` (the parent capability; External Mail is its child, so killing `module.mail` still hides everything).
- `lib/extMail.ts`'s consumers `MailList.tsx` and `MailFolders.tsx` call `useExtMail()`; with the capability off they behave exactly as before External Mail existed (internal feed; no Archive folder, which only exists for external mail).
- `lib/externalForward.ts` lists `gmail`/`outlook` as *forward destinations* for the chat forward badge; this is chat provenance, not External Mail.

**Adjacent, NOT part of this deactivation — `services/integrations-svc` (and its Rust port).** It has Gmail and Teams OAuth providers for the Hub (chat/forward integrations). They use per-org Google credentials (Teams: a central Microsoft app), require the enterprise plan, and the generic "Integrations" UI that started those flows was deleted, so nothing in the client starts them (see the note in `app/routes/oauth_finish.py`). They are not External Mail (External Mail's OAuth lives in messaging-svc by design — ARCHITECTURE §11) and were left untouched. If the owner wants those API paths shut as well, that is a separate decision.

## 5. Reactivation checklist (V2)

Do these in order; nothing here is done yet.

1. **Approve External Mail V2** and re-run the review items still open in [ARCHITECTURE.md §12–14](../external-mail/ARCHITECTURE.md) (real Google/Microsoft logins, Sent-copy behaviour, `EXTMAIL_FREE_PROVIDERS` decision, F-03/F-04/F-07 findings).
2. **Create the OAuth apps and set credentials in `.env.prod`** (never in an example file):
   - Google: Web application client; redirect URI `<EXTMAIL_OAUTH_REDIRECT_BASE>/gmail`; restricted scope `https://mail.google.com/` → Google verification and CASA before general availability. `EXTMAIL_GOOGLE_CLIENT_ID`, `EXTMAIL_GOOGLE_CLIENT_SECRET`.
   - Microsoft: multi-tenant Entra app; redirect URI `<EXTMAIL_OAUTH_REDIRECT_BASE>/microsoft`; delegated `IMAP.AccessAsUser.All`, `SMTP.Send`, `offline_access`, `openid`, `email`, `profile`; admin consent in many tenants. `EXTMAIL_MICROSOFT_CLIENT_ID`, `EXTMAIL_MICROSOFT_CLIENT_SECRET`, `EXTMAIL_MICROSOFT_TENANT` (default `common`).
   - Production values today (for reference): `EXTMAIL_OAUTH_REDIRECT_BASE=https://app.blissworknetwork.com/api/messaging/ext-mail/oauth/callback`, `EXTMAIL_WEB_BASE=https://app.blissworknetwork.com`. Each provider needs its **pair** (half-configured is rejected at startup when enabled).
3. Also required when enabled in production: `EXTMAIL_AUTH_URL`, `EXTMAIL_AUTH_INTERNAL_TOKEN` (from `AUTH_INTERNAL_TOKEN`), `EXTMAIL_CLAMAV_ADDR` with a healthy `clamav` container.
4. Set `EXTMAIL_ENABLED=true` and recreate messaging-svc (Go image; the Rust service refuses it).
5. Turn on the client capability: admin console → feature control → `feature.mail.external` = on (global, or per organisation for a staged rollout), **or** flip `default`/`fallback` to `true` in the two catalogues together (a test, `catalogue.test.ts`, fails if they drift).
6. Reload Prometheus with `extmail.yml`; confirm `extmail_scanner_up` and an alert path that reaches a human.
7. Remove or replace the "DEFERRED" comments when V2 is approved.

Rollback is the reverse: `EXTMAIL_ENABLED=false`, recreate messaging-svc, capability off. Tables and mirrored data stay in place.

## 6. Tests

Run before a V2 release (they all exist today):

- `packages/app`: `src/lib/extMail.test.ts`, `src/lib/extMail.deferred.test.tsx` (the deactivation itself; its "reactivation path" case shows the on-switch), `src/features/extmail/extmail.components.test.tsx`, `src/routes/extmail.routes.test.tsx`, `src/routes/extmail.compose.test.tsx`, and `src/lib/featureControl/*` (drift guard against the server catalogue). The `extmail.*` tests switch the capability on explicitly via `StaticFeatureControl`.
- `services/auth-svc`: `tests/test_feature_control_logic.py` (incl. `test_external_mail_is_deferred_to_v2_…`), `tests/integration/test_feature_control.py` (needs Postgres).
- `services/messaging-svc` (Go, needs a Go toolchain; several need Postgres via `scripts/go-pg-tests.sh`): everything under `internal/extmail/…`, `internal/api/extmail*_test.go`, `internal/store/extmail*_test.go`, `internal/config` (`TestExtMailIsOffByDefaultAndGuardedInProduction`, `TestExtMailDeferredDisabledNeedsNoOAuthCredentialsInProduction`).
- Not yet exercised anywhere: real Google/Microsoft login, token refresh, Sent-copy reconciliation, ClamAV in production, auth-svc ⇄ messaging-svc entitlement end to end (ARCHITECTURE §12).

## 7. Open items at the time of this change

- **Running production still has External Mail on.** `messaging-svc` replicas were observed with `EXTMAIL_ENABLED=true` (and a `clamav` container up). The edit to `.env.prod` takes effect only when the owner recreates messaging-svc; the client side is off as soon as the new web/desktop build is deployed. Nothing was deployed or recreated by this change.
- The Go changes (comments and one config test) were not compiled: there is no Go toolchain on this host.
- `.env.prod` is not tracked; this page and `.env.prod.example` are the record of the change. Previous value: `EXTMAIL_ENABLED=true`.
