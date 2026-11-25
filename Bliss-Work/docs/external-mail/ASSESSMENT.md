# External mail (Aerion-derived) — baseline assessment and architecture decision

Status: **baseline audit (2026-11-23). Superseded where marked by ARCHITECTURE.md — read the "Amendments" section first.** Implementation exists; see IMPLEMENTATION_REPORT.md.
Date: 2026-11-23. Every claim below was checked against source in this repo or in
the cloned Aerion tree (`github.com/SiddhantSShende/aerion`, HEAD `7f50a62`, v0.3.6),
not against docs.

## 1. What BlissWork email is today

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

## 2. What Aerion offers (and what it does not)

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

### Independently verified defects in the code we would reuse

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

## 3. Decision: Rust vs Go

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

## 4. Data model (messaging-svc, new additive migration)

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

## 5. Unified API

`GET /api/v1/mail/unified?source=all|internal|external&folder=…&accountId=…&q=…&cursor=…`
returns a merged page; the cursor is a composite of two independent keysets
(internal feed position, external `(received_at,id)`), merged newest-first. Internal
rows keep their existing endpoints and cache keys — **no change to the existing feed,
`MailList` behaviour for the `internal` source, or `/internal/mail/inbound`.**

## 6. Decisions (resolved by the product owner, 2026-11-23)

1. OAuth: centrally managed BlissWork apps; commit to Google verification + CASA for
   production Gmail; multi-tenant Microsoft app with organisational admin consent. No
   customer-owned apps by default.
2. Generic IMAP/SMTP passwords: stored server-side under the org DEK / Vault Transit KEK.
3. Plan gating: Outlook = Free, Gmail = Enterprise, generic IMAP/SMTP = Enterprise.
4. Malware: ClamAV **and** attachment-type restrictions; quarantine; fail closed.
5. Retention: 90 days default, configurable; local only, never deletes at the provider.

## 7. Not verifiable in this environment

No real Google/Microsoft credentials and no network path to their IMAP hosts from tests.
Gmail and Microsoft flows can be unit-tested (token exchange, XOAUTH2 framing, error
mapping) against fakes, and the IMAP/SMTP engine can be tested end-to-end against an
in-process `go-imap` memory server, but **a real Gmail/Outlook login cannot be exercised
here** and will be reported as unverified, not as working.
