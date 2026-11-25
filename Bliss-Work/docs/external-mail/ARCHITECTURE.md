# External mail — architecture

Updated 2026-11-24 for engineers who will run or change this. Everything here was checked against the
code in `services/messaging-svc`, `services/auth-svc` and `packages/app`. What was actually executed is in
TESTING.md; what is still unverified is in IMPLEMENTATION_REPORT.md and PROVIDER_REQUIREMENTS.md.

## Amendments to ASSESSMENT.md
- OAuth lives in **messaging-svc**, not integrations-svc (reasons in ASSESSMENT §3).
- Gmail's existing Hub scopes include `gmail.readonly` (the first assessment said send-only).
- Aerion's sanitizer/SMTP/IMAP defects (ASSESSMENT §2) were fixed, not carried over.
- ASSESSMENT.md is a point-in-time document; where it disagrees with this file, this file wins.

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
