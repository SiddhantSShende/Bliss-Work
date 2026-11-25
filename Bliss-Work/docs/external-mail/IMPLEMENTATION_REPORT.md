# External mail — implementation report (final verification, 2026-11-24)

**Decision: NOT PRODUCTION READY. Do not deploy and do not enable `EXTMAIL_ENABLED` in production yet.**
The feature is implemented and passes its local automated verification, and an independent code-level security review is complete
(one High finding fixed). It has never touched a real Google or Microsoft account, its entitlement source does not match the live
billing model, and nothing is committed or deployed. Exact blockers are in "Readiness" below.

## Status by dimension
Statuses: IMPLEMENTED / TESTED / VERIFIED / BLOCKED / NOT IMPLEMENTED. "VERIFIED" is used only when the behaviour was observed
against the real thing, not a local stand-in.

| Dimension | Status | Basis |
|---|---|---|
| 1. Local implementation completeness | **IMPLEMENTED** (web/desktop); mobile **NOT IMPLEMENTED** | all components in ARCHITECTURE.md exist; listed gaps in "Remaining defects" |
| 2. Local automated verification | **TESTED** | messaging-svc 1367 pass / 6 pre-existing baseline fails / 11 env skips; race detector clean on external-mail packages; other services and frontend green except one unrelated Settings test; real Postgres+RLS and real ClamAV; no real browser, no real provider |
| 3. Security review | **TESTED** — review complete, findings dispositioned | one fresh read-only reviewer, all 26 areas covered, plus my independent validation of each finding against code; High fixed; Medium/Low documented (below). A second independent review of the *fixes* was not performed |
| 4. External provider verification | **BLOCKED** | no real Gmail or Microsoft login/sync/send/refresh was exercised; Google verification + CASA outstanding; reconciliation behaviour unobserved |
| 5. Deployment readiness | **BLOCKED** | entitlement-source mismatch (B1), provider verification (B2), operational prerequisites (B3), nothing committed/deployed |

Per feature area:

| Area | Status |
|---|---|
| IMAP/SMTP clients, TLS enforcement, SSRF guard, hostile-server limits | IMPLEMENTED, TESTED (in-process TLS servers) |
| MIME parsing, HTML sanitiser, inbound attachment policy | IMPLEMENTED, TESTED |
| ClamAV fail-closed gate, outgoing attachment scan | IMPLEMENTED, TESTED against a real local clamd. **Not** verified in production (see below) |
| Storage, tenant isolation, RLS, owner scoping, ciphertext at rest | IMPLEMENTED, TESTED (real Postgres, non-superuser, FORCE RLS) |
| Plan/suspension/deactivation pausing and resume; auth-svc endpoint | IMPLEMENTED, TESTED locally; BLOCKED on B1 for real plans |
| Org/account quotas, retention policy | IMPLEMENTED, TESTED (a loader bug that disabled them was found and fixed) |
| Compose with attachments; durable send state machine; ambiguous/held states | IMPLEMENTED, TESTED |
| Gmail / Outlook OAuth | IMPLEMENTED, TESTED against a fake token endpoint; **not verified** with real providers |
| Generic IMAP/SMTP | IMPLEMENTED, TESTED against in-process servers; no real provider |
| Frontend (8 locales, filters, accounts, compose, paused/ambiguous/held, storage) | IMPLEMENTED, TESTED (jsdom); no real-browser pass |
| Prometheus rules (10) | IMPLEMENTED; syntax validated; no rule unit tests; not loaded in any Prometheus |
| Mobile UI | NOT IMPLEMENTED |
| Member-removal credential purge | NOT IMPLEMENTED |

## What was built
Gmail, Outlook and generic IMAP/SMTP mailboxes inside the existing mail UI, served by messaging-svc (Go) with hardened pieces
derived from Aerion (Apache-2.0; `internal/extmail/NOTICE.md`, `LICENSE.aerion`). Design: ARCHITECTURE.md. Ops: DEPLOYMENT.md.
Tests: TESTING.md. Provider needs: PROVIDER_REQUIREMENTS.md. Feature flag `EXTMAIL_ENABLED` defaults to false.

## Changed files (all uncommitted; `git status` is permanently dirty here, so this list is the record)
**messaging-svc (new)** `migrations/0046_ext_mail.sql`, `0047_ext_mail_hardening.sql`; `internal/extmail/{netguard,limitconn,imapc,smtpc,mimeparse,scan,oauth,entitle,syncer,service,metrics}`, `internal/extmail/wire.go`, `NOTICE.md`, `LICENSE.aerion`, test servers `internal/extmail/{imaptest,smtptest,testtls,exttest}`; `internal/store/extmail_{accounts,sync,read,outgoing,audit,entitle,quota,staged}.go` + `extmail_db_test.go`, `extmail_quota_db_test.go`; `internal/api/extmail.go`, `extmail_unified.go`, `extmail_http_db_test.go`, `extmail_hardening_http_db_test.go`; `internal/kafka/consumer_extmail_db_test.go`.
**messaging-svc (edited)** `cmd/server/main.go`, `internal/api/api.go`, `internal/config/config.go` + `config_test.go`, `internal/store/inbox.go`, `internal/store/org_purge.go`, `go.mod`/`go.sum`.
**This verification pass touched:** `internal/config/config.go` and `config_test.go` (F-01), `internal/extmail/smtpc/client.go` + new `quit_test.go` (F-02), `internal/store/extmail_outgoing.go`, `internal/extmail/service/send.go` + new `fence_test.go` + `delivery_test.go` (F-06), `internal/extmail/imaptest/imaptest.go`, `service/env_test.go`, `service/oauthflow_test.go`, `internal/api/extmail_http_db_test.go` (race-free test fixture), and the five docs in this directory.
**shared / other services** `services/shared/jwtauth/jwtauth.go` (additive `Claims.Plan`) + `plan_claim_test.go`, `plan_claim_helpers_test.go`; `services/auth-svc/app/routes/internal.py` (entitlement endpoint; the file also carries unrelated concurrent changes) + `services/auth-svc/tests/test_internal_org_entitlement.py`.
**Frontend (new)** `packages/shared/src/types/extMail.ts`; `packages/app/src/{lib/extMail.ts,lib/extMailPrefs.ts,lib/extMail.test.ts,features/extmail/*,routes/UnifiedMailList.tsx,routes/ExtMail{Detail,Compose,Accounts}.tsx,routes/extmail.{routes,compose}.test.tsx}`, `i18n/locales/{de,en,es,fr,hi,ja,ko,pt,zh}/extmail.json`.
**Frontend (edited)** `packages/shared/src/api/client.ts`, `packages/shared/src/index.ts`, `packages/app/src/{App.tsx,lib/mailView.ts,routes/MailFolders.tsx,routes/MailList.tsx,routes/MailLayout.tsx}`.
**Ops (new)** `docker-compose.extmail.yml`, `infra/clamav/clamd.conf`, `infra/observability/prometheus/rules/extmail.yml`, `docs/external-mail/`.
Not mine and deliberately untouched: `packages/app/src/lib/razorpayCheckout.ts` (shows ` D`; belongs to the concurrent billing/donations work), all billing/donations files.

## Migrations
- **0046** — 8 tables (accounts, folders, messages, attachments, sync_runs, outgoing, oauth_states, audit).
- **0047 `ext_mail_hardening`** — `ext_mail_org_state` (plan/suspension known to workers), `ext_mail_org_usage` + triggers (storage accounting, quota serialisation via `FOR UPDATE`), `ext_mail_send_attempts`, `ext_mail_staged_attachments` (encrypted staged bytes); columns `paused_reason`, `stored_bytes`, `message_id`, `size_bytes`, `data_started_at`, `provider_code`, `provider_reply_enc`, `resolution`; the `ext_mail_outgoing.status` CHECK widened to `queued, sending, sent, failed, ambiguous, held, discarded`; usage counters reconciled from existing rows.
Both additive and idempotent; applied via the production path and twice by hand as a non-superuser; all 12 tables are `FORCE` RLS and in `orgPurgeTables`.

## Independent security review — results
A fresh read-only reviewer inspected the current source for all 26 requested areas (Phase-0 and post-review checksums confirmed it modified nothing).
I validated each finding against the code myself before acting. **Sound (no finding):** tenant isolation, RLS (all 12 tables, non-`SECURITY DEFINER` triggers), owner scoping, mid-sync cancellation, OAuth state/PKCE/cookie handling,
token encryption and non-leakage, IMAP/SMTP TLS enforcement, MIME parsing and HTML sanitisation, attachment validation, ClamAV fail-closed (only an exact `stream: OK` is clean),
download/staging authorization, post-downgrade authorization, idempotency scope across users.

| ID | Severity | Status | Finding | Disposition |
|---|---|---|---|---|
| F-01 | **High** | Confirmed | `loadExtMail` never read `EXTMAIL_AUTH_URL/_INTERNAL_TOKEN`, entitlement timings, org/account/staged quotas, retention cap, send limits. Production startup always refused; elsewhere quotas = 0 = unlimited and no auth-svc backstop | **FIXED**; loader test mutation-checked (see TESTING.md) |
| F-02 | Medium | Confirmed | QUIT failing after the final 250 (or a 2xx other than 250) was treated as a failed send and re-queued ⇒ duplicate delivery | **FIXED** (4 tests, mutation-checked). Fixed despite the severity because it violated the documented send guarantee and the fix is contained |
| F-06 | Medium-Low | Confirmed in code | no claim fencing on `MarkExtDataStarted`; `Finish/Hold` could overwrite sent/failed/discarded; a panic after DATA was re-queued; a panic after `sent` could flip a delivered message to queued | **FIXED** (attempt-number fence, status guards, `SettleExtSendPanic`; 3 tests, mutation-checked) |
| F-08 | Medium-Low | Confirmed | plan source is the retired `orgs.plan` column ⇒ always `free`; Gmail/IMAP never entitled; a lapsed subscription would not downgrade if an operator set `orgs.plan` by SQL | **OPEN — blocker B1** (needs a product decision; billing code is out of scope here). Fails closed |
| F-07 | Medium | Suspected | auto re-send of an ambiguous Gmail/Outlook message when it is absent from Sent after 2 min assumes provider Sent-copy behaviour | **OPEN — blocker B2**; documented in PROVIDER_REQUIREMENTS with the removal instruction. Not verifiable here |
| F-03 | Medium | Confirmed (design gap) | no per-org/per-IP fairness; a tarpit host can occupy sync slots (10 min/pass) and delay the send batch | **Accepted for now**, documented; remediation: per-org concurrency + non-blocking send loop |
| F-04 | Medium | Confirmed | removing/deactivating a member stops sync/send but never deletes credentials, mirror or provider grant | **Accepted for now**, documented; needs a `user.removed` consumer that runs disconnect+revoke |
| F-09 | Low | Confirmed | Redis suspension check fails open; the DB backstop was not real until F-01 | Fail-open is the documented platform trade-off; the backstop is now real when auth-svc is configured (F-01 fix). Documented |
| F-10 | Low | Confirmed | connect/OAuth-callback use the JWT plan claim and don't re-check suspension/active at callback | Accepted; worker pauses the account afterwards |
| F-11 | Low | Mechanism confirmed in code | one empty/partial IMAP SEARCH deletes the local mirror window, not re-ingested | Accepted (cache only); documented |
| F-12 | Low | Confirmed | `netguard` misses `::/96`, SIIT `::ffff:0:0:0/96`, `192.88.99.0/24`, `fec0::/10` | Accepted (not routed by default); trivial follow-up |
| F-13 | Low-Medium | Confirmed | uploads read fully into memory with no concurrency cap; (the quota half was F-01) | Accepted; add an upload semaphore |
| F-14 | Low | Confirmed | idempotency key not bound to payload; daily/pending limits not atomic with enqueue; NUL in key may 500 | Accepted |
| F-15 | Low | Confirmed | `EXTMAIL_AUTH_URL` not validated; client follows redirects forwarding `X-Internal-Token` (a broad token) | Accepted (operator-controlled); use a dedicated narrow token + disable redirects as follow-up |
| F-05 | Low | Confirmed | disconnect leaves staged attachments (≤24 h) and silently drops queued sends | Accepted |

Not verified by the reviewer (and not by me): Microsoft's Sent-copy behaviour; library-level mutation-XSS and STARTTLS response-injection behaviour of the pinned `bluemonday`/`go-imap` versions; the frontend components `ExtMailAccounts.tsx`/`ExtMailDetail.tsx` were not audited line by line.
Earlier-round items (hostile-server limits, NUL-id wedging, redirect TAB, SMTP injection, ClamAV encrypted archives, 6to4/Teredo) remain fixed with tests.

## Test results (full detail and commands: TESTING.md)
- messaging-svc `go test ./... -p 1`: **1367 pass, 6 fail, 11 skip**. All 6 failures are pre-existing and reproduced on pristine HEAD: 4 × `TestChannelSeen*`, `TestMigrate_UpgradeFromProductionSchema_0039_To_0042` (stale count), `TestInternalCallStints_RealFeed` (never migrates its database; fails on any empty DB, passes once migrated; no race found).
- Race detector clean on all external-mail packages. `go vet ./...` clean.
- auth-svc unit 543, email-worker 291, integrations-svc unit 176, notification-svc, shared/jwtauth: pass. Integration suites needing testcontainers: not run.
- Frontend: extmail/mail/i18n 164 pass; whole app 2653/2654 (the one failure is `Settings.theme.test.tsx`, in the concurrent donations work); `tsc` has the one baseline error; locales OK for 8 languages.
- Packaging: image builds; compose (dev+overlay, prod+overlay) valid; `promtool` 10 rules OK.

## Remaining defects and limitations
See ARCHITECTURE.md "Known limitations" (20 items). The ones that matter for a go/no-go: B1 below; Redis suspension fails open; mirrored mail stays readable after a downgrade (policy); generic-IMAP ambiguous sends need the member; no purge on member removal; no mobile UI; F-03/F-04/F-13 above.

## Provider verification requirements (none satisfied)
Gmail: restricted-scope verification + annual CASA, test-user run of connect/sync/actions/send/disconnect. Microsoft: multi-tenant Entra app, admin consent, IMAP + SMTP AUTH enabled on the mailbox, real refresh-token rotation, personal-account behaviour. Generic IMAP: at least one real non-Google/Microsoft provider. **Both Gmail and Outlook: force an ambiguous send and confirm the Message-ID appears in Sent (F-07).**
ClamAV: verified against a local `clamav/clamav:stable` container only. A local pass says nothing about production: the production container's health, signature freshness, memory headroom, network isolation and the alert path (`extmail_scanner_up`) are unverified.

## Readiness
**Not production ready.** Blockers, in order:
- **B1 — Entitlement source (product decision + auth-svc change).** `orgs.plan` is retired; define which subscription state means "external mail enabled" and derive both the entitlement endpoint and the JWT `plan` claim from it. Until then Gmail/IMAP are unavailable (Outlook works).
- **B2 — Real-provider verification** (above), including the Sent-reconciliation observation and Google verification/CASA for general availability.
- **B3 — Operational prerequisites:** auth-svc with the entitlement endpoint deployed first; `EXTMAIL_AUTH_URL` and the internal token in `.env.prod`; ClamAV running and healthy; OAuth apps registered; WAF method/body checks; a Prometheus reload and an Alertmanager that actually reaches a human (ops notes of 2026-11 say it did not). `.env.prod` points at a domain that does not reach this VPS — edge recreation needs care.
- **B4 — Process:** nothing is committed or reviewed by a human; the fixes made in this pass (F-01/F-02/F-06) have been tested but not re-reviewed by an independent reviewer.
Recommended before enabling: close F-04 (member removal) and F-03 (fairness), or consciously accept them; add the upload semaphore.
