# External verification requirements (cannot be satisfied or tested from this repository)

**No real Google or Microsoft login was exercised.** The OAuth code is tested against a local fake token endpoint
and a real in-process IMAP/SMTP server speaking XOAUTH2. Items below need real credentials or external processes.

## Google (Gmail) — Enterprise plan
- Scope `https://mail.google.com/` is **restricted**. Production use by arbitrary Google accounts requires Google OAuth
  app verification **and an annual third-party security assessment (CASA)**. Until then only listed test users (≤100)
  can connect, with an "unverified app" warning. The product owner has committed to this process.
- Create an OAuth client (Web application): authorised redirect URI = `<EXTMAIL_OAUTH_REDIRECT_BASE>/gmail`; consent screen
  with the restricted scope, privacy policy and ToS links, homepage on a verified domain.
- The code requests `access_type=offline` + `prompt=consent` so a refresh token is issued; refresh tokens of an app in
  "Testing" status expire after 7 days — another reason verification is needed before real use.
- Verify with a test-user account: connect, first sync, read/star/archive/trash, send (Sent copy appears automatically),
  disconnect (grant revoked at Google).

## Microsoft (Outlook / Exchange Online) — Free plan
- Register a **multi-tenant** Entra app; redirect URI = `<base>/microsoft`; delegated permissions
  `IMAP.AccessAsUser.All`, `SMTP.Send`, `offline_access`, `openid`, `email`, `profile`. Many tenants require **admin
  consent**; users in those tenants will see `imap_denied` until an admin approves — that outcome is surfaced to the user.
- Exchange Online must have **IMAP enabled for the mailbox** and **SMTP AUTH enabled** (authenticated SMTP submission is
  disabled by default in many tenants) — otherwise connect fails with `imap_denied` or sends fail `auth_failed`.
- Microsoft rotates refresh tokens on use; the code serialises refresh per account under a row lock (tested), but real
  rotation behaviour must be observed once against a real tenant.
- Personal Outlook.com accounts: confirm IMAP/SMTP OAuth works for the chosen tenant setting (`common` vs `organizations`).

## ClamAV
Verified here against the real `clamav/clamav:stable` daemon (EICAR plain and inside a multi-chunk ZIP, clean files,
oversize refusal). Production needs the container healthy and signatures fresh; password-protected archives remain
unscannable (see ARCHITECTURE known limits).

## Generic IMAP/SMTP
Verified against an in-process IMAP server (go-imap) and SMTP server (go-smtp) with real TLS/STARTTLS. Real providers
differ (folder naming, MOVE support, quotas, rate limits, UIDVALIDITY behaviour); test at least one real non-Google/
Microsoft provider before relying on it.

## Ambiguous-send reconciliation (Gmail and Outlook) — must be observed once per provider
When the connection dies after the message body was sent, the send is `ambiguous`. For Gmail and Outlook the sender waits
2 minutes, then searches the Sent folder for the message's `Message-ID`: found ⇒ `sent`; **not found ⇒ it is re-queued and
sent again automatically**. That is only safe if, for a message submitted over SMTP with a client-chosen Message-ID,
the provider (a) files a copy in Sent, (b) keeps the Message-ID unchanged, and (c) does so within the grace period.
None of this has been observed against real Gmail or Exchange Online. If any assumption is false, an accepted message is
delivered twice. Before enabling sends for real users: force a dropped-connection send against a test mailbox on each provider
and confirm the Message-ID appears in Sent. If it does not, remove the auto-requeue branch (`reconcileOne` in
`internal/extmail/service/send.go`) so ambiguous sends always go to the member.

## Entitlement mapping (product decision, not a provider item)
Gmail and generic IMAP require plan `enterprise`. auth-svc no longer has such a plan (`orgs.plan` is retired; subscriptions
are `trial/monthly/annual` in `organization_subscriptions`). Until a decision defines which subscription state entitles
external mail and the entitlement endpoint + JWT claim derive it, Gmail/IMAP stay unavailable (fail closed).
