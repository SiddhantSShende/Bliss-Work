# External mail — architecture, decisions, provider requirements and review findings

> **Deferred to Version 2 (status 2026-12-08, re-checked 2026-12-30).** External mail is intentionally **disabled** in the tree: the client capability `feature.mail.external` ships `default=False` and server `EXTMAIL_ENABLED` is `false` in `.env.prod.example`, the compose default and `.env.prod`; the implementation is retained, not dead code. The running production `messaging-svc` replicas still had `EXTMAIL_ENABLED=true` on 2026-12-08 until recreated (owner action; **Unverified today**). Where this document says `EXTMAIL_ENABLED=true` is set in `.env.prod`, that is the pre-2026-12-08 state. Why, what is retained, the reactivation checklist and tests: [../architecture/DEFERRED_EXTERNAL_MAIL_V2.md](../architecture/DEFERRED_EXTERNAL_MAIL_V2.md).

## Purpose

Design reference for engineers who run or change the external-mailbox feature (Gmail, Outlook/Exchange Online and generic IMAP/SMTP inside the existing BlissWork mail UI): components, data model, entitlement, sync, send, attachments, OAuth, the baseline assessment and decisions that shaped it, provider verification requirements, the security-review findings and the known limitations. Deployment, configuration, test evidence and rollback are in [DEPLOYMENT.md](DEPLOYMENT.md).

## Scope

Implemented in the **Go** `services/messaging-svc` (plus an entitlement endpoint in `services/auth-svc`, an additive `Claims.Plan` in `services/shared/jwtauth`, and web/desktop UI in `packages/app` / `packages/shared`). Everything here was checked against that code on 2026-11-24, with the entitlement section re-checked on 2026-12-04.

## Status

| Item | Status |
|---|---|
| Feature flag | `EXTMAIL_ENABLED`, default **false**: no routes, no workers. **Deferred to V2 (2026-12-08):** also `feature.mail.external` default off — see the banner above |
| Implementation (web/desktop) | **Implemented / unverified against real providers**; locally tested (see [DEPLOYMENT.md](DEPLOYMENT.md) §Test evidence) |
| Mobile UI (`apps/mobile`) | **Not implemented** |
| Member-removal credential purge | **Not implemented** |
| Real Google / Microsoft login, token refresh, Sent-folder behaviour | **Not verified** (Blocked, §6) |
| Production deployment | **Not deployed.** Commit `a77d8a1b` (2026-11-25) says "Not deployed"; it records `EXTMAIL_ENABLED=true` in the untracked `.env.prod`. No evidence of enablement on a running stack was found |
| Plan gating | **Paid plans only** (2026-11-25, `a77d8a1b`): see §3 |
| Rust messaging-svc | **Does not port external mail.** `rust-services/messaging-svc/src/config.rs` reproduces the Go `loadExtMail`/`validateExtMail` and then **refuses `EXTMAIL_ENABLED=true`** with an explicit message ("not implemented by the Rust messaging-svc … keep the Go service where external mail is on"); with the variable unset nothing is read or registered. The Makefile's Rust-first logic therefore keeps messaging-svc on Go by default (the Rust build "refuses to boot with EXTMAIL_ENABLED=true … and .env.prod sets it"). Migration status docs list it as unfinished (slices 1–2 of 6 only in an agent worktree: store, entitlement, OAuth, SSRF netguard, limited conn). The Rust source is documented as written without a compiler. Verified by reading the tree, 2026-12-04 |
| Readiness verdict (report of 2026-11-24) | **Not production ready.** Blockers B2–B4 below; B1 was addressed in code on 2026-11-25 but not re-reviewed |

## 1. One mailbox, two sources

`INTERNAL` mail (BlissWork's own: `mail_messages`/`inbox_items`) and `EXTERNAL` mail (`ext_mail_*`) are **not** merged into one table: different owners and rules. `GET /api/v1/mail/unified?source=all|internal|external&folder=…&accountId=…&q=…&cursor=…` merges two independent keysets (cursor = composite of the internal feed position and external `(received_at,id)`), newest first, and stamps each row `source` by **which table it came from** — never by inspecting addresses. The internal feed, `/inbox`, `/mail/{id}`, `/internal/mail/inbound` and transactional email (email-worker) are unchanged. With `EXTMAIL_ENABLED=false` none of the new routes exist and no worker starts. The UI filters All / Internal / External and by account, and appears only if `GET /mail/ext/accounts` answers.

Why two models: `mail_messages` semantics (author, per-user deliveries, drafts, local recipients) are internal-ownership; external mail is account-owned and provider-identified.

## 2. Components

| Where | Package | Role |
|---|---|---|
| messaging-svc | `extmail/netguard` | SSRF-safe dialer: resolve → check **every** address → dial the IP literal; mail ports only (143/993/465/587) |
| | `extmail/limitconn` | per-operation byte budget + absolute deadline under TLS (hostile-server defence) |
| | `extmail/imapc`, `smtpc` | TLS ≥ 1.2, full verification, no plaintext mode, no custom trust, STARTTLS mandatory, credentials only after TLS; XOAUTH2 |
| | `extmail/mimeparse` | bounded MIME parse (depth 8, 200 parts, 1 MiB text), strict allow-list HTML sanitiser, attachment *metadata* only |
| | `extmail/scan` | ClamAV INSTREAM client + type/signature policy; **fail closed** |
| | `extmail/oauth` | auth-code + PKCE, central apps, refresh-token rotation under a row lock |
| | `extmail/entitle` | `Checker` (is this mailbox eligible now?), `AuthClient` (asks auth-svc), `Revalidator` (periodic refresh + pause reasons) |
| | `extmail/syncer` | leased, per-account async sync worker; re-checks entitlement mid-pass |
| | `extmail/service` | connect, OAuth flow, provider actions, attachment download, outgoing staging, send queue + sender |
| | `store/extmail_*.go`, `api/extmail*.go` | encrypted storage, RLS, owner scoping, quota accounting; HTTP (routes only when enabled) |
| auth-svc | `GET /internal/v1/orgs/{id}/entitlement` | authoritative org entitlement (`X-Internal-Token`) |
| clamav | container | the only malware scanner; own network, no published port |

**Placement.** Extends messaging-svc (already owns mail, org-DEK crypto, RLS, outbox, blob store): the sync worker is an in-process goroutine pool started from `cmd/server/main.go`, off by default, using `FOR UPDATE SKIP LOCKED` leases so N replicas never sync an account twice. The same binary can run as a dedicated worker replica (`EXTMAIL_WORKERS=false` on API replicas, true on one) with no code change.

## 3. Entitlement: who may be served, and when

**Current rule (verified in `entitle/authclient.go` `PlanFromEntitlement`, commit `a77d8a1b`).** External mail is a **paid** feature. An org has it only while auth-svc's billing entitlement reports `subscriptionType` `PAID` or `COMPLIMENTARY`, `access` true and not suspended; that maps to internal plan `enterprise`. Anything not clearly paid is `free` (fail closed). auth-svc's `plan` field (`orgs.plan`, retired by migration 0033, always `free` under the AEIV billing model) is used only as a fallback when an auth-svc that predates `subscriptionType` leaves it empty. Request paths use `EffectivePlan` (service/plan.go; cached, fail-closed) instead of the JWT `plan` claim; workers apply the same rule. The auth-svc endpoint returns `{orgId, plan, suspended, subscriptionType, access}`.

**Free providers.** `EXTMAIL_FREE_PROVIDERS` lists providers allowed on every plan. The code and compose default is `microsoft` (Outlook), so out of the box Outlook still works on a free org; **`EXTMAIL_FREE_PROVIDERS=none` makes every provider paid-only** (non-nil empty list, `config.go`). Which value production should use is **Unknown/undecided** in the sources (the 2026-11-23 owner decision was "Outlook = Free, Gmail = Enterprise, IMAP = Enterprise"; the 2026-11-25 commit message states "paid plans only"). The `a77d8a1b` change makes `none` available; it did not change the default.

One rule table, `entitle.Checker.Decide`, applied in four places — the SQL claim gate for the sync worker, the sender before each delivery, every provider-touching API call (`ensureEntitled`), and the mid-sync watcher:

| Order | Condition | Result (`paused_reason`) |
|---|---|---|
| 1 | owner is not an active member | `owner_inactive` |
| 2 | org suspended (auth-svc DB fact **or** the platform Redis flag) | `org_suspended` |
| 3 | provider is in `EXTMAIL_FREE_PROVIDERS` | eligible |
| 4 | no plan record, or older than `EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS` (24 h) | `entitlement_unverified` (fail closed) |
| 5 | plan is not `enterprise` | `plan_required` |

Facts live in `ext_mail_org_state`, written by the `Revalidator` (every 5 min, asks auth-svc per org that has mailboxes) and, until auth-svc answers once, seeded from the JWT `plan` claim. If auth-svc is unreachable the **last known state is kept** (trusted until the max age, then plan-gated mailboxes pause as `entitlement_unverified`). An org auth-svc reports as gone is treated as suspended.

**Paused** means nothing is deleted: sync stops claiming the account; a pass in progress is cancelled by the 30-second watcher; queued sends are **held** (retried every 10 min, failed after 24 h); ambiguous-send reconciliation is skipped. When reinstated, the next evaluation resumes everything (no reconnect, no resync). The UI shows the pause reason per account.

**After a downgrade or suspension.** Blocked: connect, OAuth start/re-auth, send, attachment upload, message actions (read/star/archive/trash), attachment download, sync. Still allowed: listing/reading already-mirrored mail, disconnect, editing account settings, reconnecting a password, deleting a staged file, reading outgoing status, resend/discard of an ambiguous send (limitation 2).

## 4. Data model (`0046_ext_mail.sql` + `0047_ext_mail_hardening.sql`, additive, idempotent)

12 tables, all `ENABLE` + `FORCE` row-level security with an `org_isolation` policy (USING and WITH CHECK):

| Table | Purpose |
|---|---|
| `ext_mail_accounts` | one mailbox: provider (`gmail\|microsoft\|imap`), auth (`oauth\|password`), imap/smtp host/port/security (`tls\|starttls` only, CHECKed), `email_enc`, `username_enc`, `secret_enc`, status (`active\|needs_reauth\|error\|disabled`), `paused_reason`, `stored_bytes` (0047) |
| `ext_mail_folders`, `_messages` | the mirror (UNIQUE `(folder, uidvalidity, uid)`, idempotent upsert; keyset index on `(owner_user_id, received_at DESC, id DESC)`); content is ciphertext; only **sanitised** HTML is stored |
| `ext_mail_attachments` | attachment **metadata** only — bytes are fetched from the provider on demand (streamed, size-capped), never stored; bounds storage and removes malware-at-rest |
| `ext_mail_sync_runs`, `_audit`, `_oauth_states` | bookkeeping (audit retention 400 days) |
| `ext_mail_outgoing` | durable send queue; states `queued, sending, sent, failed, ambiguous, held, discarded` (CHECK widened in 0047) |
| `ext_mail_send_attempts` | one row per delivery attempt (outcome, SMTP code, encrypted reply) |
| `ext_mail_staged_attachments` | outgoing attachments awaiting a send; **bytes encrypted in this row** (not the shared blob store), 24 h TTL |
| `ext_mail_org_state` | what workers know about an org without a JWT: `plan`, `suspended`, `source` (`auth-svc`\|`jwt`), `checked_at` |
| `ext_mail_org_usage` | per-org `stored_bytes`, `message_count`, `staged_bytes`, maintained by **triggers** (not `SECURITY DEFINER`; they run under the caller's org context) |

0046 creates 8 tables (accounts, folders, messages, attachments, sync_runs, outgoing, oauth_states, audit); 0047 adds the rest and columns `paused_reason`, `stored_bytes`, `message_id`, `size_bytes`, `data_started_at`, `provider_code`, `provider_reply_enc`, `resolution`.

Every content/identity field is ciphertext under the org DEK (KEK wrapped by Vault Transit in production, same machinery as an IMAP password; no new key mechanism); plaintext columns are only routing/scheduling (ids, hosts, ports, role, UIDs, flags, sizes, timestamps, Message-IDs). RLS isolates orgs, not users, so owner isolation is also in code (`owner_user_id = $n`, answering 404 not 403). All 12 tables are in `orgPurgeTables` (children first) so org deletion erases them.

## 5. Quotas

- **Mirrored mail:** per-org (`EXTMAIL_ORG_MAX_BYTES`, 20 GiB) and per-account (`EXTMAIL_ACCOUNT_MAX_BYTES`, 5 GiB) byte caps plus a 100k-message per-account cap. Counters are maintained by triggers on `ext_mail_messages` (ingest, retention prune, folder reset, disconnect, org purge all counted); enforcement takes `SELECT … FOR UPDATE` on the org usage row so concurrent ingests cannot overshoot. A full org/account shows `quota_exceeded`; sync keeps what it has and stops ingesting.
- **Retention:** per-account `retention_days` (default 90), capped by `EXTMAIL_MAX_RETENTION_DAYS` (365). Prunes **local** rows only; the provider is never touched.
- **Outgoing:** 500 sends / 24 h and 50 queued per member, 100 MiB pending queue per member, ≤ 10 attachments and `EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES` (18 MiB) per message, `EXTMAIL_ORG_STAGED_MAX_BYTES` (512 MiB) staged per org.
- **Downloads:** 3 concurrent per member, 8 globally.

## 6. Synchronisation

Poll loop → `ClaimExtAccounts` (`FOR UPDATE SKIP LOCKED` + lease + entitlement gate) → per account, per mirrored folder: EXAMINE (read-only; never marks mail seen) → UIDVALIDITY check (changed ⇒ discard the folder mirror) → SEARCH the retention window → delete local rows the server no longer has → refresh changed flags → fetch new mail newest-first in bounded batches (≥ 25 MiB ⇒ header-only) → idempotent upsert → advance the UID watermark only after the whole folder succeeded.

Failure classes: auth ⇒ `needs_reauth` (never retried, no lockout spiral); blocked host ⇒ `error`; TLS/network/timeouts ⇒ exponential backoff to 6 h, `error` after 24 consecutive failures. Concurrency: global cap, per-host cap (default 2), lease fencing on `FinishExtAccount`/`ExtendExtLease`; lease (15 min) outlives `AccountTimeout` (10 min). The pass runs under a context the entitlement watcher can cancel with a cause; disconnecting mid-sync fails the batch.

## 7. Sending

`POST /mail/ext/send` validates (CRLF-rejecting composer), enforces limits, consumes staged attachments, enqueues durably (idempotent per `(account, Idempotency-Key)`) and returns 202. The Message-ID is fixed **at enqueue** and survives every retry. A sender worker delivers through the member's own SMTP (so DMARC aligns); Gmail/Outlook file the Sent copy themselves, generic servers get an IMAP APPEND.

| State | Meaning | Leaves by |
|---|---|---|
| `queued` | waiting for a worker | claim → `sending` |
| `sending` | a worker holds the lease | `sent`, `failed`, `queued` (retry), `held`, `ambiguous` |
| `sent` | provider returned a 2xx to end-of-data (any 2xx; QUIT problems afterwards ignored) | final |
| `failed` | definitive rejection, auth failure, retries (8) exhausted, or held > 24 h | final |
| `held` | not entitled right now | resumes when entitled; fails after 24 h |
| `ambiguous` | connection died after the body was sent, or the worker vanished after `data_started_at` was stamped | reconciliation, or the member's resend/discard |
| `discarded` | member chose not to resend | final |

Safety rules: `data_started_at` is written **before** DATA, fenced on the claim's attempt number, so a stalled worker cannot start a message another worker re-claimed; a row past DATA is never re-claimed, only settled to `ambiguous`; a panic is settled by `SettleExtSendPanic` (ambiguous if DATA had started, else re-queued, untouched if already settled); `FinishExtOutgoing`/`HoldExtOutgoing` never overwrite `sent`/`failed`/`discarded`. Body/recipients are wiped at a final state; an ambiguous row keeps them for resend.

**Reconciliation of an ambiguous send** (Gmail, Outlook, which file a Sent copy): after a 2-minute grace the Sent folder is searched for the Message-ID — found ⇒ `sent`; **absent ⇒ re-queued automatically**. Generic IMAP servers file no copy, so those are never resolved automatically: the member decides (resend, accepting a possible duplicate, or discard). Delivery is at-most-once for known outcomes and at-least-once for a lost final reply that reconciliation mis-reads (limitation 3; provider requirement P4).

## 8. Attachments

**Download:** fetch one part → size cap → extension/declared-type deny list (incl. double extensions, macro Office, html/svg) → decode → content-signature check → **ClamAV** → serve as an opaque download (`octet-stream`, `attachment`, `nosniff`, sandbox CSP, `no-store`). No scanner / unreachable / unknown reply ⇒ **not served**; `clean` is written only after the scanner said exactly `stream: OK`. **Compose:** `POST /mail/ext/attachments` (multipart) validates ownership + entitlement → size → type policy → signature → ClamAV, stores bytes **encrypted in `ext_mail_staged_attachments`**; a refused file keeps only its hash and verdict. Staged files belong to one `(owner, account)`, expire after 24 h (reaper), are consumed atomically (`UPDATE … RowsAffected == len`) when the message is queued, and are re-hashed at send. Password-protected archives cannot be inspected by ClamAV; the shipped `infra/clamav/clamd.conf` (`AlertEncrypted yes`, `AlertExceedsMax yes`) makes them *quarantined* instead of clean.

## 9. OAuth

Start (JWT) → state (sha256 stored) + PKCE + HttpOnly/Lax cookie binding → provider → public callback (`/ext-mail/oauth/callback/{provider}`) → single-use state consume → cookie check → code exchange → identity from the id_token (label only) → **proves IMAP login works before storing anything** → account created. Re-authorisation must resolve to the same mailbox; `redirectAfter` is restricted to same-site paths. The refresh token is encrypted with the org DEK and never appears in API responses, logs or errors. Gmail scopes in the existing Hub include `gmail.readonly` (the first assessment wrongly said send-only).

## 10. Hostile-server defences

A tenant picks the IMAP/SMTP host, so the far end is an adversary. `limitconn` wraps every socket under TLS with a per-operation byte budget and absolute deadline; sessions end with the caller's context; listings are capped (2000 folders, 250k UIDs, 1 KiB names, 500 mirrored folders); SMTP replies are capped; header-derived ids are stripped of control bytes/invalid UTF-8 so one hostile email cannot wedge a mailbox; host slots wait with a bound. A name resolving to a private address is reported as plain "unreachable".

## 11. Baseline assessment and decisions (2026-11-23, Aerion-derived)

Aerion (`github.com/SiddhantSShende/aerion`, HEAD `7f50a62`, v0.3.6; byte-identical to `hkdb/aerion` main; **Apache-2.0**) supplied the IMAP/SMTP/sanitiser code; attribution kept in `internal/extmail/NOTICE.md` and `LICENSE.aerion` (licence text, NOTICE and changed-file markers retained; no escalation needed).

| Aerion package | Verdict |
|---|---|
| `internal/imap` (2.9k LOC; emersion/go-imap v2 + go-message, MIT) | Reuse (vendored), after TLS hardening |
| `internal/smtp` (1.5k) | Reuse after fixing a silent-downgrade bug |
| `internal/oauth2` (2.2k; desktop loopback flow) | Do not reuse; keep only `xoauth2.go` (SASL XOAUTH2/OAUTHBEARER) |
| `internal/email` (bluemonday sanitiser, attachment, tnef) | Reuse sanitiser and attachment-name sanitising |
| `internal/sync` (6.4k, SQLite-backed) | Do not import; reference only for UIDVALIDITY/UIDNEXT/CONDSTORE logic |
| account/credentials/database/keyring/message store; Wails app, frontend, extensions, carddav, pgp, smime | Exclude (single-user, machine-bound) |

**Defects found in the code to be reused (fixed, not carried over):** (1) SMTP silently downgraded STARTTLS (`internal/smtp/client.go`: logged and continued in plaintext, then authenticated) → fail closed; (2) `SecurityNone` plaintext mode in both clients → removed; (3) no TLS floor and caller-overridable verification → TLS ≥ 1.2, no custom trust; (4) no SSRF control (fine for a desktop app, a primitive for a server dialing tenant-supplied host:port: metadata endpoint, `postgres:5432`, `kafka`) → resolve-then-pin dialer rejecting loopback/link-local/RFC1918/ULA, re-checked after DNS; (5) CRLF header injection fixed upstream — re-tested in our wrapper, not trusted.

**Rust vs Go (decision).** A. Rust port **rejected** (at the time: no Rust in the repo, no toolchain, would need a from-scratch IMAP/MIME stack and a new build chain for zero reuse). B. Selected Aerion Go packages vendored under `services/messaging-svc/internal/extmail/…` **chosen**. C. A new standalone Go worker service **rejected for v1** (would duplicate org-DEK crypto, RLS wiring, blob store and Kafka/outbox plumbing; second owner for mail data). *Later development:* the repo now has a Rust migration; the Rust messaging-svc deliberately does not carry this feature (Status table).

**OAuth placement (amended during implementation):** OAuth lives in **messaging-svc**, not integrations-svc — integrations-svc's provider model is built for chat/Hub connections (DB `CHECK` on provider names, Hub UI listings, its own enterprise-only gate) and would have needed all of that widened plus a token-minting endpoint; keeping the refresh token in `ext_mail_accounts` (same org-DEK encryption as an IMAP password) keeps every mailbox secret in one trust domain.

**Baseline facts about internal mail (still true):** internal mailbox = `mail_messages`/`mail_recipients`/`mail_deliveries` (migration `0023_mail.sql`, forced RLS, fields encrypted under the org DEK), projected into `inbox_items` with `item_kind = 'MAIL'`; there is deliberately no `GET /mail` list (the mailbox is the unified inbox feed); `POST /internal/mail/inbound` is a *pre-parsed* contract (dedup `(org_id, external_message_id)`, non-member addresses dropped); outbound goes through email-worker (Python) via the SMTP relay or the member's Gmail via integrations-svc. Prior art: Outlook mail sync was built and deleted (commit `235f0a24`; `0021_drop_outlook_mail_sync.sql`) — this design must survive where that did not.

**Product-owner decisions (2026-11-23):** (1) OAuth via centrally managed BlissWork apps; commit to Google verification + CASA for production Gmail; multi-tenant Microsoft app with organisational admin consent; no customer-owned apps by default. (2) Generic IMAP/SMTP passwords stored server-side under the org DEK / Vault Transit KEK. (3) Plan gating — original: Outlook = Free, Gmail = Enterprise, IMAP = Enterprise; **superseded 2026-11-25 by "paid plans only"** (§3). (4) Malware: ClamAV **and** attachment-type restrictions; quarantine; fail closed. (5) Retention: 90 days default, configurable; local only.

## 12. Provider requirements (cannot be satisfied or tested from this repository)

No real Google or Microsoft login was exercised. OAuth is tested against a local fake token endpoint and a real in-process IMAP/SMTP server speaking XOAUTH2.

| # | Provider | Requirement | Status |
|---|---|---|---|
| P1 | **Google (Gmail)** | Scope `https://mail.google.com/` is **restricted**: production use by arbitrary accounts needs Google OAuth app verification **and an annual third-party security assessment (CASA)**; until then only listed test users (≤ 100) with an "unverified app" warning. Owner has committed to the process. OAuth client type Web application; redirect URI `<EXTMAIL_OAUTH_REDIRECT_BASE>/gmail`; consent screen with the restricted scope, privacy-policy and ToS links, homepage on a verified domain. The code requests `access_type=offline` + `prompt=consent`; refresh tokens of apps in "Testing" status expire after 7 days. Verify with a test user: connect, first sync, read/star/archive/trash, send (Sent copy appears automatically), disconnect (grant revoked at Google) | **Not done** |
| P2 | **Microsoft (Outlook / Exchange Online)** | Register a **multi-tenant** Entra app; redirect `<base>/microsoft`; delegated `IMAP.AccessAsUser.All`, `SMTP.Send`, `offline_access`, `openid`, `email`, `profile`. Many tenants need **admin consent** (users see `imap_denied` until approved; surfaced to the user). Exchange Online needs **IMAP enabled for the mailbox** and **SMTP AUTH enabled** (disabled by default in many tenants) — else `imap_denied` / `auth_failed`. Refresh tokens rotate on use; refresh is serialised per account under a row lock (tested) but real rotation must be observed once against a real tenant. Personal Outlook.com: confirm IMAP/SMTP OAuth for the chosen tenant setting (`common` vs `organizations`) | **Not done** |
| P3 | **Generic IMAP/SMTP** | Verified only against in-process go-imap/go-smtp servers with real TLS/STARTTLS; real providers differ (folder naming, MOVE, quotas, rate limits, UIDVALIDITY). Test at least one real non-Google/Microsoft provider | **Not done** |
| P4 | **Ambiguous-send reconciliation (Gmail and Outlook)** | The auto-requeue after 2 minutes is safe only if, for a message submitted over SMTP with a client-chosen Message-ID, the provider (a) files a copy in Sent, (b) keeps the Message-ID unchanged, (c) within the grace period. None observed. Before enabling sends for real users: force a dropped-connection send on a test mailbox per provider and confirm the Message-ID appears in Sent. If not, **remove the auto-requeue branch** (`reconcileOne` in `internal/extmail/service/send.go`) so ambiguous sends always go to the member | **Not done** (finding F-07) |
| P5 | **ClamAV** | Verified only against a local `clamav/clamav:stable` container (EICAR plain and in a multi-chunk ZIP, clean files, oversize refusal); production needs a healthy container, fresh signatures, memory headroom, network isolation and a working alert path (`extmail_scanner_up`). Password-protected archives remain unscannable | Production **Unverified** |
| P6 | **Entitlement mapping** | Originally a blocker (auth-svc had no `enterprise` plan). Addressed in code by `a77d8a1b` (§3: billing `PAID`/`COMPLIMENTARY` + access + not suspended). Remaining: which `EXTMAIL_FREE_PROVIDERS` value production uses; the two halves (auth-svc ⇄ messaging-svc over HTTP) were never tested together | Code done; **unverified end to end** |

## 13. Security review findings (independent read-only review, 2026-11-24, 26 areas)

Sound (no finding): tenant isolation, RLS (all 12 tables, non-`SECURITY DEFINER` triggers), owner scoping, mid-sync cancellation, OAuth state/PKCE/cookie handling, token encryption and non-leakage, IMAP/SMTP TLS enforcement, MIME parsing and HTML sanitisation, attachment validation, ClamAV fail-closed, download/staging authorisation, post-downgrade authorisation, idempotency scope across users. A second independent review of the *fixes* was not performed.

| ID | Sev | Finding | Disposition |
|---|---|---|---|
| F-01 | High | `loadExtMail` never read `EXTMAIL_AUTH_URL/_INTERNAL_TOKEN`, entitlement timings, quotas, retention cap, send limits (production startup always refused; elsewhere quotas = 0 = unlimited, no auth-svc backstop) | **Fixed**; `TestLoadExtMailReadsEveryEntitlementAndQuotaSetting` (mutation-checked) |
| F-02 | Med | QUIT failing after the final 250 (or a non-250 2xx) was treated as a failed send and re-queued ⇒ duplicate delivery | **Fixed** (`smtpc/quit_test.go`) |
| F-06 | Med-Low | no claim fencing on `MarkExtDataStarted`; `Finish/Hold` could overwrite sent/failed/discarded; panic after DATA re-queued | **Fixed** (attempt-number fence, status guards, `SettleExtSendPanic`; `service/fence_test.go`) |
| F-08 | Med-Low | plan source was the retired `orgs.plan` ⇒ Gmail/IMAP never entitled | Was **open (B1)**; code fix in `a77d8a1b` (§3), fails closed; not re-reviewed |
| F-07 | Med | auto re-send of an ambiguous Gmail/Outlook message assumes provider Sent-copy behaviour | **Open (B2)** — P4 |
| F-03 | Med | no per-org/per-IP fairness; a tarpit host can occupy sync slots (10 min/pass) and delay the send batch | Accepted; remediation: per-org concurrency + non-blocking send loop |
| F-04 | Med | removing/deactivating a member stops sync/send but never deletes credentials, mirror or provider grant | Accepted; needs a `user.removed` consumer (disconnect + revoke) |
| F-09 | Low | Redis suspension check fails open | Documented trade-off; DB backstop is real now (F-01) |
| F-10 | Low | connect/OAuth-callback use the JWT plan claim, no suspension/active re-check at callback | Accepted; worker pauses afterwards |
| F-11 | Low | one empty/partial IMAP SEARCH deletes the local mirror window, not re-ingested | Accepted (cache only) |
| F-12 | Low | `netguard` misses `::/96`, `::ffff:0:0:0/96`, `192.88.99.0/24`, `fec0::/10` | Accepted (not routed by default) |
| F-13 | Low-Med | uploads read fully into memory, no concurrency cap | Accepted; add an upload semaphore |
| F-14 | Low | idempotency key not bound to payload; daily/pending limits not atomic with enqueue; NUL in key may 500 | Accepted |
| F-15 | Low | `EXTMAIL_AUTH_URL` not validated; client follows redirects forwarding the broad `X-Internal-Token` | Accepted (operator-controlled); use a narrow token + disable redirects |
| F-05 | Low | disconnect leaves staged attachments (≤ 24 h) and silently drops queued sends | Accepted |

Not verified by the reviewer: Microsoft's Sent-copy behaviour; library-level mutation-XSS and STARTTLS response-injection behaviour of the pinned `bluemonday`/`go-imap`; `ExtMailAccounts.tsx`/`ExtMailDetail.tsx` were not audited line by line. Earlier-round items (hostile-server limits, NUL-id wedging, redirect TAB, SMTP injection, ClamAV encrypted archives, 6to4/Teredo) remain fixed with tests.

## 14. Readiness blockers (report of 2026-11-24, status updated)

- **B1 — Entitlement source.** Code addressed 2026-11-25 (§3); production `EXTMAIL_FREE_PROVIDERS` decision and end-to-end test outstanding.
- **B2 — Real-provider verification** (§12), incl. the Sent-reconciliation observation and Google verification/CASA for general availability.
- **B3 — Operational prerequisites:** auth-svc with the entitlement endpoint deployed first; `EXTMAIL_AUTH_URL` and the internal token in `.env.prod`; ClamAV running and healthy; OAuth apps registered; WAF method/body checks; a Prometheus reload and an Alertmanager that reaches a human; `.env.prod` points at a domain that does not reach this VPS, so edge recreation needs care (details in [DEPLOYMENT.md](DEPLOYMENT.md)).
- **B4 — Process:** nothing reviewed by a human at the time; F-01/F-02/F-06 fixes tested but not independently re-reviewed.
- Recommended before enabling: close F-04 and F-03 or consciously accept them; add the upload semaphore.

## Known limitations

1. **Redis suspension check fails open.** `Guard.OrgSuspended` returns false on any Redis error. The backstop is the auth-svc database fact (`ext_mail_org_state.suspended`, refreshed every 5 min) and is only real when `EXTMAIL_AUTH_URL`/`EXTMAIL_AUTH_INTERNAL_TOKEN` are configured (required in production). While Redis is down **and** the recorded state is stale, a suspended org's sync/sends continue until recovery.
2. **Already-mirrored mail stays readable after a downgrade** (list/get/unified-list gated only by JWT and suspension guard): the member's own data; sync/send/actions/downloads are blocked. Policy decision, not an oversight.
3. **Generic IMAP ambiguous-send reconciliation needs the member**; for Gmail/Outlook the auto path is unverified (P4) — if wrong, an accepted message is sent twice. Treat the first real ambiguous send as a verification event.
4. **Real provider OAuth verification outstanding**; Gmail needs Google verification + CASA.
5. **Mobile UI not implemented.**
6. ~~Entitlement source not mapped to billing~~ — superseded by §3 (the 2026-11-24 text said Gmail/IMAP were never entitled because `orgs.plan` is `free`; true only before `a77d8a1b`).
7. Removing/deactivating a member stops sync/sends/actions but **does not delete** credentials, mirrored mail or provider grant (no `user.removed` purge consumer).
8. No per-org / per-IP fairness in sync/send workers (tarpit host can hold slots ≤ 10 min/pass; the send loop waits for its slowest worker).
9. A transient empty/partial IMAP SEARCH makes the syncer delete the local mirror for that window; not re-ingested (UID ≤ watermark) until a UIDVALIDITY reset; raising `retention_days` does not backfill older mail for the same reason.
10. OAuth refresh-token rotation: if the DB write fails *after* Microsoft rotated the token, the new token is lost and the user must reconnect.
11. Plaintext metadata at rest by design: `rfc_message_id`, `in_reply_to`, `content_id`, `content_type`, provider hostnames, sizes, folder roles.
12. Legacy OLE macro documents (`.doc`/`.xls`) are not blocked by type; they depend on ClamAV signatures.
13. External-mail search is a bounded decrypt-scan of the newest 3000 local rows.
14. Compose is plain text; replies thread via stored Message-IDs.
15. An upload (≤ 18 MiB) is read fully into memory; 20 uploads/min/member, no concurrency cap.
16. The edge WAF body limit is 12.5 MB; larger uploads are refused at Caddy before reaching the service.
17. `EXTMAIL_AUTH_URL` is not validated beyond being a URL, the client follows redirects, and the token is auth-svc's shared `AUTH_INTERNAL_TOKEN`, which unlocks every auth-svc `/internal/*` route.
18. `netguard` does not block `::/96`, `::ffff:0:0:0/96`, `192.88.99.0/24`, `fec0::/10`.
19. Idempotency keys are not bound to the payload (reusing a key with different content returns the earlier message).
20. Disconnecting an account does not delete its staged attachments (24 h reaper does) and silently drops its queued sends.
21. **Rust messaging-svc cannot run this feature** (Status table): any deployment with `EXTMAIL_ENABLED=true` must keep the Go messaging-svc.

## Change inventory (all uncommitted at the 2026-11-24 report; `a77d8a1b` later committed the paid-plan change and Makefile wiring)

- **messaging-svc (new):** migrations `0046`, `0047`; `internal/extmail/{netguard,limitconn,imapc,smtpc,mimeparse,scan,oauth,entitle,syncer,service,metrics}`, `wire.go`, `NOTICE.md`, `LICENSE.aerion`, test servers `{imaptest,smtptest,testtls,exttest}`; `internal/store/extmail_{accounts,sync,read,outgoing,audit,entitle,quota,staged}.go` + DB tests; `internal/api/extmail.go`, `extmail_unified.go` + HTTP DB tests; `internal/kafka/consumer_extmail_db_test.go`. **Edited:** `cmd/server/main.go`, `internal/api/api.go`, `internal/config/config.go`(+test), `internal/store/inbox.go`, `org_purge.go`, `go.mod`/`go.sum`.
- **Shared / other services:** `services/shared/jwtauth/jwtauth.go` (additive `Claims.Plan`) + tests; `services/auth-svc/app/routes/internal.py` (entitlement endpoint) + `tests/test_internal_org_entitlement.py` (9 tests).
- **Frontend:** `packages/shared/src/types/extMail.ts`; `packages/app/src/{lib/extMail.ts,lib/extMailPrefs.ts,features/extmail/*,routes/UnifiedMailList.tsx,routes/ExtMail{Detail,Compose,Accounts}.tsx}` + tests; locale files `extmail.json` for 9 locales; edits to `api/client.ts`, `index.ts`, `App.tsx`, `lib/mailView.ts`, `MailFolders.tsx`, `MailList.tsx`, `MailLayout.tsx`.
- **Ops:** the `clamav` service and messaging-svc `EXTMAIL_*` env in `docker-compose.prod.yml` (formerly the overlay `docker-compose.extmail.yml`, merged in 2026-12-07; `make prod-deploy` always layered it, `a77d8a1b`), `infra/clamav/clamd.conf`, `infra/observability/prometheus/rules/extmail.yml`.

## Related documentation

[DEPLOYMENT.md](DEPLOYMENT.md) — configuration, rollout, operations, rollback, test plan and results. Merged here from the former ARCHITECTURE.md, its merged baseline assessment (ASSESSMENT) and implementation report (IMPLEMENTATION_REPORT), and PROVIDER_REQUIREMENTS. Rust migration status: `../migration/rust/MIGRATION_STATUS.md`, `../migration/rust/SERVICE_MIGRATIONS.md`.

## Last verified

2026-12-04 — consolidated from 3 source documents (ARCHITECTURE incl. merged ASSESSMENT and IMPLEMENTATION_REPORT, PROVIDER_REQUIREMENTS); not re-verified against a live system. Re-checked in the source tree on 2026-12-04 (read only): `entitle/authclient.go` `PlanFromEntitlement`, `config.go` `loadExtMail` (`EXTMAIL_FREE_PROVIDERS=none`), `service.EffectivePlan` callers, `docker-compose.extmail.yml`, Makefile external-mail overlay wiring and the Rust messaging-svc config refusal, commit `a77d8a1b`. Test counts and review findings are from 2026-11-24 and were not re-run.
