# External mail — architecture

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/external-mail/IMPLEMENTATION_REPORT.md` | [External mail — implementation report (final verification, 2026-11-24)](#merged-record-external-mail--implementation-report-final-verification-2026-11-24) | `6ad3033e1fa5ecd1` |


> **Update 2026-11-26 (verified against the repository).** the entitlement endpoint's `plan` field is retired (always `free`), and the client now decides external-mail access from the billing entitlement fields instead — see `services/messaging-svc/internal/extmail/entitle/authclient.go` (`PlanFromEntitlement`) — so statements below that the entitlement/JWT plan is always `free` and that Gmail/IMAP is therefore never entitled describe the state before commit `a77d8a1b`.


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/external-mail/ASSESSMENT.md` | [External mail (Aerion-derived) — baseline assessment and architecture decision](#merged-record-external-mail-aerion-derived--baseline-assessment-and-architecture-decision) | `e5a9c2d28c905a7d` |


Updated 2026-11-24 for engineers who will run or change this. Everything here was checked against the
code in `services/messaging-svc`, `services/auth-svc` and `packages/app`. What was actually executed is in
TESTING.md; what is still unverified is in ARCHITECTURE.md (section below) and PROVIDER_REQUIREMENTS.md.

## Amendments to ARCHITECTURE.md (section below)
- OAuth lives in **messaging-svc**, not integrations-svc (reasons in ASSESSMENT §3).
- Gmail's existing Hub scopes include `gmail.readonly` (the first assessment said send-only).
- Aerion's sanitizer/SMTP/IMAP defects (ASSESSMENT §2) were fixed, not carried over.
- ARCHITECTURE.md (section below) is a point-in-time document; where it disagrees with this file, this file wins.

## One mailbox, two sources
`INTERNAL` mail (BlissWork's own: `mail_messages`/`inbox_items`) and `EXTERNAL` mail
(`ext_mail_*`) are **not** merged into one table: they have different owners and rules.
`GET /api/v1/mail/unified` merges two independent keyset streams and stamps each row with
`source`, decided by *which table it came from* — never by looking at addresses. The existing
internal feed, `/inbox`, `/mail/{id}`, `/internal/mail/inbound` and transactional email
(email-worker) are unchanged. With `EXTMAIL_ENABLED=false` none of the new routes exist and no worker starts.
The UI filters All / Internal / External and by account; it only appears if `GET /mail/ext/accounts` answers.

## Components

| Where | Package | Role |
|---|---|---|
| messaging-svc | `extmail/netguard` | SSRF-safe dialer: resolve → check **every** address → dial the IP literal; mail ports only (143/993/465/587) |
| | `extmail/limitconn` | per-operation byte budget + absolute deadline under TLS (hostile-server defence) |
| | `extmail/imapc`, `smtpc` | TLS ≥1.2 with full verification, no plaintext mode, no custom trust, STARTTLS mandatory, creds only after TLS; XOAUTH2 |
| | `extmail/mimeparse` | bounded MIME parse (depth 8, 200 parts, 1 MiB text), strict allow-list HTML sanitiser, attachment *metadata* only |
| | `extmail/scan` | ClamAV INSTREAM client + type/signature policy; **fail closed** |
| | `extmail/oauth` | auth-code + PKCE, central apps, refresh-token rotation under a row lock |
| | `extmail/entitle` | `Checker` (is this mailbox eligible now?), `AuthClient` (asks auth-svc), `Revalidator` (periodic refresh + pause reasons) |
| | `extmail/syncer` | leased, per-account async sync worker; re-checks entitlement while a pass runs |
| | `extmail/service` | connect, OAuth flow, provider actions, attachment download, outgoing staging, send queue + sender |
| | `store/extmail_*.go` | encrypted storage, RLS, owner scoping, quota accounting |
| | `api/extmail*.go` | HTTP; routes registered only when enabled |
| auth-svc | `GET /internal/v1/orgs/{id}/entitlement` | authoritative `{plan, suspended}` for an org (`X-Internal-Token`) |
| clamav | container | the only malware scanner; own network, no published port |

## Data model (`0046_ext_mail.sql` + `0047_ext_mail_hardening.sql`, additive, idempotent)
12 tables, all `ENABLE`+`FORCE` row level security with an `org_isolation` policy (USING and WITH CHECK):

| Table | Purpose |
|---|---|
| `ext_mail_accounts` | one mailbox; credentials encrypted; `paused_reason`, `stored_bytes` (0047) |
| `ext_mail_folders`, `_messages` | the mirror (UNIQUE `(folder, uidvalidity, uid)`); content is ciphertext |
| `ext_mail_attachments` | attachment **metadata** only — bytes are never stored |
| `ext_mail_sync_runs`, `_audit`, `_oauth_states` | bookkeeping |
| `ext_mail_outgoing` | durable send queue; states `queued, sending, sent, failed, ambiguous, held, discarded` (CHECK widened in 0047) |
| `ext_mail_send_attempts` | one row per delivery attempt (outcome, SMTP code, encrypted reply) |
| `ext_mail_staged_attachments` | outgoing attachments awaiting a send; **bytes encrypted in this row** (not the shared blob store), 24 h TTL |
| `ext_mail_org_state` | what workers know about an org without a JWT: `plan`, `suspended`, `source` (`auth-svc`\|`jwt`), `checked_at` |
| `ext_mail_org_usage` | per-org `stored_bytes`, `message_count`, `staged_bytes`, maintained by **triggers** |

Every content/identity field is ciphertext under the org DEK; plaintext columns are only routing/scheduling
(ids, hosts, ports, role, UIDs, flags, sizes, timestamps, Message-IDs). Owner isolation is in code
(`owner_user_id = $n`, answering 404 not 403). All 12 tables are in `orgPurgeTables` (children first) so org deletion
erases them. The usage triggers are not `SECURITY DEFINER`; they run under the caller's org context.

## Entitlement: who may be served, and when
One rule table, `entitle.Checker.Decide`, is applied in four places — the SQL claim gate for the sync worker, the
sender before every delivery, every provider-touching API call (`ensureEntitled`), and the mid-sync watcher:

| Order | Condition | Result (`paused_reason`) |
|---|---|---|
| 1 | owner is not an active member | `owner_inactive` |
| 2 | org suspended (auth-svc DB fact **or** the platform Redis flag) | `org_suspended` |
| 3 | provider is in `EXTMAIL_FREE_PROVIDERS` (default `microsoft`) | eligible |
| 4 | no plan record, or older than `EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS` (24 h) | `entitlement_unverified` (fail closed) |
| 5 | plan is not `enterprise` | `plan_required` |

Facts come from `ext_mail_org_state`, written by the `Revalidator` (every 5 min, asks auth-svc for each org that
has mailboxes) and, until auth-svc has answered once, seeded from the `plan` claim of a member's JWT. If auth-svc is
unreachable the **last known state is kept** (trusted until the max age, then plan-gated mailboxes pause as
`entitlement_unverified`). An org auth-svc reports as gone is treated as suspended.

What "paused" means: nothing is deleted. Sync stops claiming the account; a pass already running is cancelled by the
30-second watcher; queued sends are **held** (`held`, retried every 10 min, failed after 24 h); reconciliation of
ambiguous sends is skipped. When the org is reinstated the next evaluation resumes everything — no reconnect, no
resync from scratch. The UI shows the pause reason per account.

**After a downgrade or suspension** (from the code): blocked — connect, OAuth start/re-auth, send, attachment upload,
message actions (read/star/archive/trash), attachment download, sync. Still allowed — listing and reading
already-mirrored mail, disconnect, editing account settings, reconnecting a password, deleting a staged file,
reading outgoing status, resend/discard of an ambiguous send. See "Known limitations" for the mirrored-mail decision.

## Quotas
- **Mirrored mail:** per-org (`EXTMAIL_ORG_MAX_BYTES`, 20 GiB) and per-account (`EXTMAIL_ACCOUNT_MAX_BYTES`, 5 GiB)
  byte caps, plus the 100k-message per-account cap. Counters are maintained by triggers on `ext_mail_messages`, so
  ingest, retention prune, folder reset, disconnect and org purge are all counted. Enforcement takes
  `SELECT … FOR UPDATE` on the org's usage row, so concurrent ingests cannot overshoot. A full org/account shows
  `quota_exceeded`; the sync keeps what it has and stops ingesting.
- **Retention:** per-account `retention_days`, capped by org policy `EXTMAIL_MAX_RETENTION_DAYS` (365). Retention prunes
  **local** rows only; the provider is never touched.
- **Outgoing:** 500 sends / 24 h and 50 queued per member, 100 MiB of pending queue per member, ≤10 attachments and
  `EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES` (18 MiB) per message, `EXTMAIL_ORG_STAGED_MAX_BYTES` (512 MiB) staged per org.
- **Downloads:** 3 concurrent per member, 8 globally.

## Synchronisation
Poll loop → `ClaimExtAccounts` (`FOR UPDATE SKIP LOCKED` + lease + entitlement gate) → per account, per mirrored folder:
EXAMINE (read-only; never marks mail seen) → UIDVALIDITY check (changed ⇒ discard the folder mirror) →
SEARCH the retention window → delete local rows the server no longer has → refresh changed flags →
fetch new mail newest-first in bounded batches (≥25 MiB ⇒ header-only) → upsert idempotently →
advance the UID watermark only after the whole folder succeeded.
Failure classes: auth ⇒ `needs_reauth` (never retried, no lockout spiral); blocked host ⇒ `error`;
TLS/network/timeouts ⇒ exponential backoff to 6 h, `error` after 24 consecutive failures.
Concurrency: global cap, per-host cap (default 2), lease fencing on `FinishExtAccount` / `ExtendExtLease`.
Cancellation: the pass runs under a context the entitlement watcher can cancel with a cause; disconnecting an account
mid-sync fails the batch (the account row is gone / locked by the delete).

## Sending
`POST /mail/ext/send` validates (CRLF-rejecting composer), enforces limits, consumes any staged attachments, enqueues
durably (idempotent per `(account, Idempotency-Key)`) and returns 202. The Message-ID is fixed **at enqueue** and
survives every retry. A sender worker delivers through the member's own SMTP (so DMARC aligns); Gmail/Outlook file the
Sent copy themselves, generic servers get an IMAP APPEND.

State machine (`ext_mail_outgoing.status`):

| State | Meaning | Leaves by |
|---|---|---|
| `queued` | waiting for a worker | claim → `sending` |
| `sending` | a worker holds the lease | `sent`, `failed`, `queued` (retry), `held`, `ambiguous` |
| `sent` | provider returned a 2xx to end-of-data (any 2xx; QUIT problems afterwards are ignored) | final |
| `failed` | definitive rejection, auth failure, retries (8) exhausted, or held > 24 h | final |
| `held` | not entitled right now | resumes when entitled; fails after 24 h |
| `ambiguous` | the connection died after the body was sent, or the worker vanished after `data_started_at` was stamped | reconciliation, or the member's resend/discard |
| `discarded` | the member chose not to resend | final |

Rules that make this safe: `data_started_at` is written **before** DATA, fenced on the claim's attempt number, so a
stalled worker cannot start sending a message another worker re-claimed; a row past DATA is never re-claimed, only
settled to `ambiguous`; a panic is settled by `SettleExtSendPanic` (ambiguous if DATA had started, else re-queued, and
untouched if already settled); `FinishExtOutgoing`/`HoldExtOutgoing` never overwrite a `sent`/`failed`/`discarded`
row. Body/recipients are wiped when a send reaches a final state; an ambiguous row keeps them so the member can resend.

Reconciliation of an ambiguous send (providers that file a Sent copy: Gmail, Outlook): after a 2-minute grace the Sent
folder is searched for the Message-ID — found ⇒ `sent`; **absent ⇒ re-queued automatically**. Generic IMAP servers do not
file a copy, so those are never resolved automatically: the member decides (resend, accepting a possible duplicate, or
discard). Delivery is therefore *at-most-once for known outcomes, at-least-once for a lost final reply that reconciliation
mis-reads* (see limitation 3).

## Attachments
**Download:** fetch one part from the provider → size cap → extension/declared-type deny list (incl. double
extensions, macro Office, html/svg) → decode → content-signature check → **ClamAV** → serve as an opaque download
(`octet-stream`, `attachment`, `nosniff`, sandbox CSP, `no-store`). No scanner / unreachable / unknown reply ⇒ **not
served**. `clean` is written only after the scanner said so.
**Compose (outgoing):** `POST /mail/ext/attachments` (multipart) validates ownership + entitlement → size → type
policy → content signature → ClamAV, then stores the bytes **encrypted in `ext_mail_staged_attachments`**. A refused
file keeps only its hash and verdict. Staged files belong to one `(owner, account)`, expire after 24 h (reaper),
and are consumed atomically (`UPDATE … RowsAffected == len`) when the message is queued; at send time they are re-hashed.
Password-protected archives cannot be inspected by ClamAV; the shipped `clamd.conf` makes them *quarantined* instead of clean.

## OAuth
Start (JWT) → state (sha256 stored) + PKCE + HttpOnly/Lax cookie binding → provider → public callback
(`/ext-mail/oauth/callback/{provider}`) → single-use state consume → cookie check → code exchange →
identity from the id_token (label only) → **proves IMAP login works before storing anything** → account
created. Re-authorisation must resolve to the same mailbox. `redirectAfter` is restricted to same-site paths.
The refresh token is encrypted with the org DEK; it never appears in API responses, logs or errors.

## Hostile-server defences
A tenant picks the IMAP/SMTP host, so the far end is an adversary. `extmail/limitconn` wraps every socket under TLS with a
per-operation byte budget and absolute deadline, sessions are torn down when the caller's context ends, listings are capped
(2000 folders, 250k UIDs, 1 KiB names, 500 mirrored folders), SMTP replies are capped. Header-derived ids are stripped of
control bytes / invalid UTF-8 so one hostile email cannot wedge a mailbox. Host slots wait with a bound; lease (15 min)
outlives `AccountTimeout` (10 min). A name that resolves to a private address is reported as plain "unreachable".

## Known limitations (honest list)
1. **Redis suspension check fails open.** `Guard.OrgSuspended` returns false on any Redis error (a few minutes of extra
   sync is judged better than taking every org offline). The backstop is the auth-svc database fact
   (`ext_mail_org_state.suspended`), refreshed every 5 minutes by the Revalidator — it is only a real backstop when
   `EXTMAIL_AUTH_URL`/`EXTMAIL_AUTH_INTERNAL_TOKEN` are configured (required in production). While Redis is down **and**
   the recorded state is stale, a suspended org's sync/sends continue until recovery.
2. **Already-mirrored mail stays readable after a downgrade.** List/get/unified-list are gated only by the JWT and org
   suspension guard. It is the member's own data and never crosses users; sync, send, actions and downloads are blocked.
   Reinstatement needs no action. This is a policy decision, not an oversight.
3. **Generic IMAP ambiguous-send reconciliation requires member intervention** (no Sent copy is filed by those servers).
   For Gmail/Outlook the automatic "not found in Sent ⇒ re-send" path assumes the provider files an SMTP-submitted message
   in Sent with the Message-ID unchanged within 2 minutes. **Unverified against real providers**; if wrong, an accepted
   message is sent twice. Treat the first real ambiguous send as a verification event.
4. **Real provider OAuth verification is outstanding.** No real Google or Microsoft login, token refresh or Sent-folder
   behaviour has been exercised. Gmail needs Google verification + CASA for restricted scopes.
5. **Mobile UI is not implemented** (`apps/mobile`).
6. **The entitlement source has no mapping to the live billing model.** auth-svc's `orgs.plan` is retired (migration 0033);
   subscriptions live in `organization_subscriptions` (`plan_type` trial/monthly/annual). The new endpoint and the JWT
   `plan` claim still read `orgs.plan`, which is `free` for every org, so Gmail/IMAP are **never** entitled until a
   product decision defines which subscription state means "enterprise" and the endpoint/claim derive it. Fails closed.
   Microsoft (free) is unaffected.
7. Removing/deactivating a member stops sync, sends and actions, but **does not delete** their stored credentials,
   mirrored mail or provider grant (deactivation is reversible; there is no `user.removed` purge consumer).
8. No per-org / per-IP fairness in the sync and send workers (a tenant using a tarpit host can occupy worker slots for
   up to 10 min/pass; the send loop waits for its slowest worker per batch).
9. A transient empty/partial IMAP SEARCH makes the syncer delete the local mirror for that window; deleted rows are not
   re-ingested (UID ≤ watermark) until a UIDVALIDITY reset. Cache-only: the provider still has the mail. Raising
   `retention_days` does not backfill older mail for the same reason.
10. OAuth refresh-token rotation: if the DB write fails *after* Microsoft rotated the token, the new token is lost and the
    user must reconnect.
11. Plaintext metadata at rest by design: `rfc_message_id`, `in_reply_to`, `content_id`, `content_type`, provider hostnames,
    sizes, folder roles.
12. Legacy OLE macro documents (`.doc`/`.xls`) are not blocked by type; they depend on ClamAV signatures.
13. Search of external mail is a bounded decrypt-scan of the newest 3000 local rows.
14. Compose is plain text; replies thread via stored Message-IDs.
15. Upload memory: an upload (≤18 MiB) is read fully into memory; 20 uploads/min/member, no concurrency cap.
16. The edge WAF has a 12.5 MB body limit; uploads larger than that are refused at Caddy before reaching the service.
17. `EXTMAIL_AUTH_URL` is not validated beyond being a URL and the client follows redirects; the token is auth-svc's
    shared `AUTH_INTERNAL_TOKEN`, which unlocks every auth-svc `/internal/*` route. Operator-controlled configuration.
18. `netguard` does not block `::/96`, `::ffff:0:0:0/96`, `192.88.99.0/24`, `fec0::/10` (not routed by default on Linux).
19. Idempotency keys are not bound to the payload (reusing a key with different content returns the earlier message).
20. Disconnecting an account does not delete its staged attachments (the 24 h reaper does) and silently drops its queued sends.


---

## Merged record: External mail (Aerion-derived) — baseline assessment and architecture decision

> **Former file:** `docs/external-mail/ASSESSMENT.md` (last modified 2026-11-25, SHA-256 `e5a9c2d28c905a7d…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Status: **baseline audit (2026-11-23). Superseded where marked by ARCHITECTURE.md — read the "Amendments" section first.** Implementation exists; see IMPLEMENTATION_REPORT.md.
Date: 2026-11-23. Every claim below was checked against source in this repo or in
the cloned Aerion tree (`github.com/SiddhantSShende/aerion`, HEAD `7f50a62`, v0.3.6),
not against docs.

### 1. What BlissWork email is today

| Concern | Reality in code |
|---|---|
| Internal mailbox | **messaging-svc (Go)**. Tables `mail_messages`, `mail_recipients`, `mail_deliveries` (migration `0023_mail.sql`), org-RLS forced, every human field encrypted under the per-org DEK (`internal/crypto`). |
| How mail reaches the UI | A mail is projected into `inbox_items` with `item_kind = 'MAIL'`. There is **deliberately no `GET /mail` list**: the mailbox is the unified inbox feed (threads + tasks + mail), keyset-paginated. `GET /api/v1/mail/{id}` returns the body; drafts have `GET/POST /mail/drafts`. |
| Folders (frontend) | `packages/app/src/lib/mailView.ts` — Inbox/Sent/Favorites are **client-side filters** over the one feed (`inFolder`), Deleted Items is the same feed with `hidden_for_owner` inverted, Drafts has its own listing. Favorites live on the device (`mailPrefs`). |
| Inbound from outside | `POST /internal/mail/inbound` (`mail_inbound.go`): a *pre-parsed* contract, dedup on `(org_id, external_message_id)`, **addresses that are not org members are dropped**. Its own doc says MIME parsing belongs to the caller. Nothing in the repo currently calls it with real traffic. |
| Outbound | `SendMail` writes rows + outbox events in one tx; **email-worker (Python)** consumes the relay topic and sends over the single deployment SMTP relay, or through the member's own Gmail via integrations-svc (`provider_mail.py`, fails open to the relay). |
| Transactional email | email-worker templates (`templates*.py`) + Mailpit in dev. Independent of messaging-svc's mail tables. Must not be touched. |
| OAuth / tokens | **integrations-svc (Python)** owns Gmail/Microsoft OAuth, refresh worker, per-org OAuth apps. Gmail scopes today: `gmail.send` + `gmail.readonly` (Gmail API); Microsoft: `Chat.ReadWrite` (Teams). **No IMAP/SMTP scopes** (the first version of this document wrongly said "send only"). Connecting is gated to the **enterprise plan** (`routes/integrations_connect.py:52`). |
| Prior art | Outlook mail sync + write-back **was built and then deleted** (commit `235f0a24`; `0021_drop_outlook_mail_sync.sql`). Any design that repeats it needs to say why it will survive. |
| Rust migration | **Does not exist in this repo**: no `Cargo.toml` anywhere, no `cargo`/`rustc` on the host. Services are Go (messaging-svc, graph-gw, region-bridge) and Python (the rest). |
| Malware scanning | **None** anywhere in the repo (no ClamAV or equivalent). |

### 2. What Aerion offers (and what it does not)

Licence: **Apache-2.0** (`LICENSE`), module path `github.com/hkdb/aerion`; this fork is
**byte-identical to `hkdb/aerion` main** (fetched and compared: 0 ahead, 0 behind,
empty diff at `7f50a62`), so upstream's licence and history apply unchanged.
Apache-2.0 permits vendoring with modification provided the licence text, a NOTICE
and "changed files" markers are kept. No ambiguity → not an escalation item.

| Package | LOC | Internal deps | Verdict |
|---|---|---|---|
| `internal/imap` | 2.9k | `logging` only | **Reuse** (vendor). Built on `emersion/go-imap/v2` + `go-message` (MIT). Needs TLS hardening, below. |
| `internal/smtp` | 1.5k | `logging`, `message` (one type) | **Reuse after fix** — has a silent-downgrade bug. |
| `internal/oauth2` | 2.2k | `logging` | **Do not reuse.** Desktop loopback-redirect flow; integrations-svc already owns server-side OAuth. Keep only `xoauth2.go` (SASL XOAUTH2/OAUTHBEARER, tiny). |
| `internal/email` (sanitizer, attachment, tnef) | 1.1k | `message` | **Reuse** the bluemonday HTML sanitizer and attachment-name sanitising. |
| `internal/sync` | 6.4k | `account`, `folder`, `message`, `pgp`, `smime` — all SQLite-backed | **Do not import.** Reference only for the UIDVALIDITY/UIDNEXT/CONDSTORE logic; the store layer must be rewritten for Postgres + RLS. |
| `account`, `credentials`, `database`, `keyring`, `message` store | — | SQLite, OS keyring | **Exclude** (single-user, machine-bound). |
| Wails app, frontend, extensions, carddav, pgp, smime | — | — | **Exclude.** |

#### Independently verified defects in the code we would reuse

1. **SMTP silently downgrades STARTTLS** — `internal/smtp/client.go:172-181`: if the
   server does not advertise STARTTLS it logs a warning and *continues in plaintext*,
   then authenticates. Violates "never silently downgrade". Fix: fail closed.
2. **`SecurityNone` exists in both clients** (plaintext IMAP/SMTP). Remove.
3. **No TLS floor**: `tls.Config{ServerName: host}` with no `MinVersion`; a caller-supplied
   `TLSConfig` (cert TOFU) can override verification. Pin TLS ≥ 1.2, forbid custom trust.
4. **No SSRF control.** Aerion is a desktop app so the user's own LAN is fair game; a
   multi-tenant server that dials a *tenant-supplied* host:port is an SSRF primitive
   (metadata endpoint, `postgres:5432`, `kafka`, etc.). Needs resolve-then-pin dialer
   that rejects loopback/link-local/RFC1918/ULA and re-checks after DNS.
5. CRLF header injection was fixed upstream for `writeHeader` ("Strip CRLF in writeHeader",
   CHANGELOG) — re-test in our wrapper rather than trust it.

### 3. Decision: Rust vs Go

| Option | Verdict |
|---|---|
| A. Rust port | **Rejected.** No Rust in the repo, no toolchain here, nothing to be "consistent" with. Would mean a from-scratch IMAP/MIME stack and a new build/CI/deploy chain for zero reuse. |
| B. Selected Aerion Go packages | **Chosen**, vendored under `services/messaging-svc/internal/extmail/…` with attribution. |
| C. New standalone Go worker service | **Rejected for v1.** It would duplicate org-DEK crypto, RLS wiring, the attachment blob store and the Kafka/outbox plumbing that messaging-svc already has, and would need a second owner for mail data. |

**Placement:** extend **messaging-svc** (Go, already owns mail, crypto, RLS, outbox,
blob store). The sync worker is an in-process goroutine pool started from
`cmd/server/main.go`, **off by default** behind `EXTMAIL_ENABLED`, using
`FOR UPDATE SKIP LOCKED` leases so N replicas never sync one account twice. Because it
is the same binary it can later be run as a dedicated replica (`EXTMAIL_ROLE=worker`)
with no code change if sync load starts competing with API latency.

~~OAuth stays in integrations-svc~~ **AMENDED during implementation — OAuth lives in
messaging-svc**, next to the mailbox credentials it unlocks. integrations-svc's provider
model is built for chat/Hub connections (a DB `CHECK` on provider names, Hub UI listings,
its own enterprise-only gate) and would have needed all of that widened plus a new
token-minting endpoint between services. Keeping the refresh token in `ext_mail_accounts`
(same org-DEK encryption as an IMAP password; KEK wrapped by Vault Transit in production)
keeps every mailbox secret in one trust domain and leaves integrations-svc untouched.

### 4. Data model (messaging-svc, new additive migration)

Not extending `mail_messages`: its semantics (author, per-user deliveries, drafts,
local recipients) are internal-ownership; external mail is *account-owned* and
provider-identified. Two models, one API.

- `ext_mail_accounts` — org_id, owner user_id, provider (`gmail|microsoft|imap`), auth
  (`oauth|password`), imap/smtp host/port/security (`tls|starttls` only, CHECKed),
  `email_enc`, `username_enc`, `secret_enc` (password only — OAuth uses an
  integrations-svc connection id), status (`active|needs_reauth|error|disabled`), timestamps.
- `ext_mail_folders` — account, remote name, role, `uidvalidity`, `highest_uid`, `highest_modseq`.
- `ext_mail_messages` — **UNIQUE (folder_id, uidvalidity, uid)** (idempotent upsert),
  RFC-5322 Message-ID, encrypted subject/from/to/cc/snippet/body, **sanitised** HTML only,
  flags, received_at, has_attachments. Keyset index on `(owner_user_id, received_at DESC, id DESC)`.
- `ext_mail_attachments` — metadata only. **Bytes are fetched from the provider on demand**
  (streamed, size-capped), never stored — this bounds storage and removes a malware-at-rest surface.
- `ext_mail_sync_runs` — history (counts, error class) with retention prune.
- RLS `org_isolation` forced on all five (same policy as `0023_mail.sql`), plus
  owner-scoped queries in code (RLS isolates orgs, not users).

Classification: the API stamps `source: "INTERNAL" | "EXTERNAL"` from **which table the
row came from**, never from address inspection.

### 5. Unified API

`GET /api/v1/mail/unified?source=all|internal|external&folder=…&accountId=…&q=…&cursor=…`
returns a merged page; the cursor is a composite of two independent keysets
(internal feed position, external `(received_at,id)`), merged newest-first. Internal
rows keep their existing endpoints and cache keys — **no change to the existing feed,
`MailList` behaviour for the `internal` source, or `/internal/mail/inbound`.**

### 6. Decisions (resolved by the product owner, 2026-11-23)

1. OAuth: centrally managed BlissWork apps; commit to Google verification + CASA for
   production Gmail; multi-tenant Microsoft app with organisational admin consent. No
   customer-owned apps by default.
2. Generic IMAP/SMTP passwords: stored server-side under the org DEK / Vault Transit KEK.
3. Plan gating: Outlook = Free, Gmail = Enterprise, generic IMAP/SMTP = Enterprise.
4. Malware: ClamAV **and** attachment-type restrictions; quarantine; fail closed.
5. Retention: 90 days default, configurable; local only, never deletes at the provider.

### 7. Not verifiable in this environment

No real Google/Microsoft credentials and no network path to their IMAP hosts from tests.
Gmail and Microsoft flows can be unit-tested (token exchange, XOAUTH2 framing, error
mapping) against fakes, and the IMAP/SMTP engine can be tested end-to-end against an
in-process `go-imap` memory server, but **a real Gmail/Outlook login cannot be exercised
here** and will be reported as unverified, not as working.


---

## Merged record: External mail — implementation report (final verification, 2026-11-24)

> **Former file:** `docs/external-mail/IMPLEMENTATION_REPORT.md` (last modified 2026-11-25, SHA-256 `6ad3033e1fa5ecd1…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Decision: NOT PRODUCTION READY. Do not deploy and do not enable `EXTMAIL_ENABLED` in production yet.**
The feature is implemented and passes its local automated verification, and an independent code-level security review is complete
(one High finding fixed). It has never touched a real Google or Microsoft account, its entitlement source does not match the live
billing model, and nothing is committed or deployed. Exact blockers are in "Readiness" below.

### Status by dimension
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

### What was built
Gmail, Outlook and generic IMAP/SMTP mailboxes inside the existing mail UI, served by messaging-svc (Go) with hardened pieces
derived from Aerion (Apache-2.0; `internal/extmail/NOTICE.md`, `LICENSE.aerion`). Design: ARCHITECTURE.md. Ops: DEPLOYMENT.md.
Tests: TESTING.md. Provider needs: PROVIDER_REQUIREMENTS.md. Feature flag `EXTMAIL_ENABLED` defaults to false.

### Changed files (all uncommitted; `git status` is permanently dirty here, so this list is the record)
**messaging-svc (new)** `migrations/0046_ext_mail.sql`, `0047_ext_mail_hardening.sql`; `internal/extmail/{netguard,limitconn,imapc,smtpc,mimeparse,scan,oauth,entitle,syncer,service,metrics}`, `internal/extmail/wire.go`, `NOTICE.md`, `LICENSE.aerion`, test servers `internal/extmail/{imaptest,smtptest,testtls,exttest}`; `internal/store/extmail_{accounts,sync,read,outgoing,audit,entitle,quota,staged}.go` + `extmail_db_test.go`, `extmail_quota_db_test.go`; `internal/api/extmail.go`, `extmail_unified.go`, `extmail_http_db_test.go`, `extmail_hardening_http_db_test.go`; `internal/kafka/consumer_extmail_db_test.go`.
**messaging-svc (edited)** `cmd/server/main.go`, `internal/api/api.go`, `internal/config/config.go` + `config_test.go`, `internal/store/inbox.go`, `internal/store/org_purge.go`, `go.mod`/`go.sum`.
**This verification pass touched:** `internal/config/config.go` and `config_test.go` (F-01), `internal/extmail/smtpc/client.go` + new `quit_test.go` (F-02), `internal/store/extmail_outgoing.go`, `internal/extmail/service/send.go` + new `fence_test.go` + `delivery_test.go` (F-06), `internal/extmail/imaptest/imaptest.go`, `service/env_test.go`, `service/oauthflow_test.go`, `internal/api/extmail_http_db_test.go` (race-free test fixture), and the five docs in this directory.
**shared / other services** `services/shared/jwtauth/jwtauth.go` (additive `Claims.Plan`) + `plan_claim_test.go`, `plan_claim_helpers_test.go`; `services/auth-svc/app/routes/internal.py` (entitlement endpoint; the file also carries unrelated concurrent changes) + `services/auth-svc/tests/test_internal_org_entitlement.py`.
**Frontend (new)** `packages/shared/src/types/extMail.ts`; `packages/app/src/{lib/extMail.ts,lib/extMailPrefs.ts,lib/extMail.test.ts,features/extmail/*,routes/UnifiedMailList.tsx,routes/ExtMail{Detail,Compose,Accounts}.tsx,routes/extmail.{routes,compose}.test.tsx}`, `i18n/locales/{de,en,es,fr,hi,ja,ko,pt,zh}/extmail.json`.
**Frontend (edited)** `packages/shared/src/api/client.ts`, `packages/shared/src/index.ts`, `packages/app/src/{App.tsx,lib/mailView.ts,routes/MailFolders.tsx,routes/MailList.tsx,routes/MailLayout.tsx}`.
**Ops (new)** `docker-compose.extmail.yml`, `infra/clamav/clamd.conf`, `infra/observability/prometheus/rules/extmail.yml`, `docs/external-mail/`.
Not mine and deliberately untouched: `packages/app/src/lib/razorpayCheckout.ts` (shows ` D`; belongs to the concurrent billing/donations work), all billing/donations files.

### Migrations
- **0046** — 8 tables (accounts, folders, messages, attachments, sync_runs, outgoing, oauth_states, audit).
- **0047 `ext_mail_hardening`** — `ext_mail_org_state` (plan/suspension known to workers), `ext_mail_org_usage` + triggers (storage accounting, quota serialisation via `FOR UPDATE`), `ext_mail_send_attempts`, `ext_mail_staged_attachments` (encrypted staged bytes); columns `paused_reason`, `stored_bytes`, `message_id`, `size_bytes`, `data_started_at`, `provider_code`, `provider_reply_enc`, `resolution`; the `ext_mail_outgoing.status` CHECK widened to `queued, sending, sent, failed, ambiguous, held, discarded`; usage counters reconciled from existing rows.
Both additive and idempotent; applied via the production path and twice by hand as a non-superuser; all 12 tables are `FORCE` RLS and in `orgPurgeTables`.

### Independent security review — results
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

### Test results (full detail and commands: TESTING.md)
- messaging-svc `go test ./... -p 1`: **1367 pass, 6 fail, 11 skip**. All 6 failures are pre-existing and reproduced on pristine HEAD: 4 × `TestChannelSeen*`, `TestMigrate_UpgradeFromProductionSchema_0039_To_0042` (stale count), `TestInternalCallStints_RealFeed` (never migrates its database; fails on any empty DB, passes once migrated; no race found).
- Race detector clean on all external-mail packages. `go vet ./...` clean.
- auth-svc unit 543, email-worker 291, integrations-svc unit 176, notification-svc, shared/jwtauth: pass. Integration suites needing testcontainers: not run.
- Frontend: extmail/mail/i18n 164 pass; whole app 2653/2654 (the one failure is `Settings.theme.test.tsx`, in the concurrent donations work); `tsc` has the one baseline error; locales OK for 8 languages.
- Packaging: image builds; compose (dev+overlay, prod+overlay) valid; `promtool` 10 rules OK.

### Remaining defects and limitations
See ARCHITECTURE.md "Known limitations" (20 items). The ones that matter for a go/no-go: B1 below; Redis suspension fails open; mirrored mail stays readable after a downgrade (policy); generic-IMAP ambiguous sends need the member; no purge on member removal; no mobile UI; F-03/F-04/F-13 above.

### Provider verification requirements (none satisfied)
Gmail: restricted-scope verification + annual CASA, test-user run of connect/sync/actions/send/disconnect. Microsoft: multi-tenant Entra app, admin consent, IMAP + SMTP AUTH enabled on the mailbox, real refresh-token rotation, personal-account behaviour. Generic IMAP: at least one real non-Google/Microsoft provider. **Both Gmail and Outlook: force an ambiguous send and confirm the Message-ID appears in Sent (F-07).**
ClamAV: verified against a local `clamav/clamav:stable` container only. A local pass says nothing about production: the production container's health, signature freshness, memory headroom, network isolation and the alert path (`extmail_scanner_up`) are unverified.

### Readiness
**Not production ready.** Blockers, in order:
- **B1 — Entitlement source (product decision + auth-svc change).** `orgs.plan` is retired; define which subscription state means "external mail enabled" and derive both the entitlement endpoint and the JWT `plan` claim from it. Until then Gmail/IMAP are unavailable (Outlook works).
- **B2 — Real-provider verification** (above), including the Sent-reconciliation observation and Google verification/CASA for general availability.
- **B3 — Operational prerequisites:** auth-svc with the entitlement endpoint deployed first; `EXTMAIL_AUTH_URL` and the internal token in `.env.prod`; ClamAV running and healthy; OAuth apps registered; WAF method/body checks; a Prometheus reload and an Alertmanager that actually reaches a human (ops notes of 2026-11 say it did not). `.env.prod` points at a domain that does not reach this VPS — edge recreation needs care.
- **B4 — Process:** nothing is committed or reviewed by a human; the fixes made in this pass (F-01/F-02/F-06) have been tested but not re-reviewed by an independent reviewer.
Recommended before enabling: close F-04 (member removal) and F-03 (fairness), or consciously accept them; add the upload semaphore.
