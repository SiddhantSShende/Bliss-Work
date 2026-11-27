# External mail — deployment, operations and rollback

> **Update 2026-11-26 (verified against the repository).** external mail is now a paid feature: an organisation has it only while its billing entitlement is `PAID` or `COMPLIMENTARY`, grants access and is not suspended (`entitle/authclient.go`, commit `a77d8a1b`); statements below that derive entitlement from `orgs.plan` predate that change.


**Nothing here has been deployed, committed or pushed.** Production deployment needs explicit authorisation, and the
open items in ARCHITECTURE.md (section "Merged record: External mail — implementation report (final verification, 2026-11-24)") ("Blockers") must be decided first. The feature is OFF by default: with
`EXTMAIL_ENABLED` unset, messaging-svc registers no new route and starts no worker.

## What ships

| Artifact | Notes |
|---|---|
| `services/messaging-svc` (new code + migrations `0046_ext_mail.sql`, `0047_ext_mail_hardening.sql`) | same image, same Dockerfile. Image build verified locally (`docker build -f services/messaging-svc/Dockerfile .`) |
| `services/auth-svc` — `GET /internal/v1/orgs/{id}/entitlement` (`app/routes/internal.py`) | **new dependency.** messaging-svc asks it for each org's plan and suspension. In production messaging-svc refuses to start with the feature enabled unless it is configured |
| `shared/jwtauth` (additive `Claims.Plan`) | rebuild messaging-svc **and** notification-svc (both import it); backward compatible |
| `docker-compose.extmail.yml` + `infra/clamav/clamd.conf` | opt-in overlay: ClamAV (own network, no published port, `AlertEncrypted`/`AlertExceedsMax`) + messaging-svc env. `docker compose config -q` valid for dev+overlay and prod+overlay |
| `infra/observability/prometheus/rules/extmail.yml` | 10 alert rules; `promtool check rules` OK. Not loaded until Prometheus is reloaded (see "Prometheus") |
| web/desktop (`packages/app`, `packages/shared`) | UI appears only if the server answers `GET /mail/ext/accounts`. Mobile has no external-mail UI |

The auth-svc working tree also carries unrelated concurrent changes (billing/donations/governance). Deploying "the auth-svc
endpoint" means deploying whatever auth-svc build you have vetted; the endpoint itself is ~40 lines in `internal.py`
plus `tests/test_internal_org_entitlement.py` (9 tests).

## Migrations
Both are additive and idempotent and run automatically at messaging-svc start (ledger + advisory lock, under RLS bypass).
- **0046** creates 8 tables (`ext_mail_accounts, _folders, _messages, _attachments, _sync_runs, _outgoing, _oauth_states, _audit`).
- **0047** (`ext_mail_hardening`) creates `ext_mail_org_state`, `ext_mail_org_usage`, `ext_mail_send_attempts`,
  `ext_mail_staged_attachments`; adds `ext_mail_accounts.paused_reason` / `.stored_bytes` and several `ext_mail_outgoing`
  columns (`message_id, size_bytes, data_started_at, provider_code, provider_reply_enc, resolution`); **widens** (never
  narrows) the `ext_mail_outgoing.status` CHECK to add `ambiguous, held, discarded`; installs the usage triggers
  (`ext_mail_usage_trg` on `ext_mail_messages`, `ext_mail_staged_trg` on staged attachments); and recomputes usage counters
  from existing rows. Nothing is deleted. All 12 tables have `FORCE` RLS (`org_isolation`).
Verified locally: applied through the production path (`Store.Migrate`, ledger, non-superuser role: 51 ledger entries,
last = 0047) and re-applied twice by hand as a non-superuser over a populated database with no error. Not run against a
copy of production data.

## Secrets and configuration (`.env.prod`; never commit values)
Both env files are needed for prod compose (`--env-file .env --env-file .env.prod`). `.env.prod.example` currently has no
`EXTMAIL_*` entries (it is being edited by another session); this table is the reference.

| Variable | Default | Purpose |
|---|---|---|
| `EXTMAIL_ENABLED` | false | **master switch**; off ⇒ no routes, no workers |
| `EXTMAIL_WORKERS` | true | run sync/send/entitlement workers in this process. Set false on API replicas and true on **one** dedicated replica (same image) |
| `EXTMAIL_AUTH_URL` | – | auth-svc base URL, e.g. `http://auth-svc:8001`. **Required in production** (startup refuses otherwise) |
| `AUTH_INTERNAL_TOKEN` (→ `EXTMAIL_AUTH_INTERNAL_TOKEN`) | – | auth-svc's shared internal token; the overlay maps it. **Required in production.** It is a credential: it unlocks every auth-svc `/internal/*` route, not only entitlement |
| `EXTMAIL_ENTITLEMENT_INTERVAL_SECONDS` | 300 | how often each org's plan/suspension is re-read from auth-svc |
| `EXTMAIL_ENTITLEMENT_WATCH_SECONDS` | 30 | how often a running sync pass re-checks eligibility |
| `EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS` | 86400 | plan knowledge older than this ⇒ plan-gated mailboxes pause `entitlement_unverified` |
| `EXTMAIL_GOOGLE_CLIENT_ID/_SECRET` | – | BlissWork's Google OAuth app (restricted scope — see PROVIDER_REQUIREMENTS) |
| `EXTMAIL_MICROSOFT_CLIENT_ID/_SECRET`, `EXTMAIL_MICROSOFT_TENANT` | –, –, `common` | multi-tenant Entra app |
| `EXTMAIL_OAUTH_REDIRECT_BASE` | – | public https prefix, e.g. `https://<domain>/api/messaging/ext-mail/oauth/callback`; register `<base>/gmail` and `<base>/microsoft` exactly. Must be https in production |
| `EXTMAIL_WEB_BASE` | – | app origin for the post-OAuth redirect. Required in production |
| `EXTMAIL_CLAMAV_ADDR` | `clamav:3310` (overlay) | scanner. **Required in production** |
| `EXTMAIL_FREE_PROVIDERS` | `microsoft` | providers allowed on every plan; everything else needs `enterprise` |
| `EXTMAIL_ORG_MAX_BYTES` / `EXTMAIL_ACCOUNT_MAX_BYTES` | 20 GiB / 5 GiB | mirrored-mail quotas (a value ≤ 0 is floored at 1, never "unlimited") |
| `EXTMAIL_MAX_RETENTION_DAYS` | 365 | org cap on any mailbox's retention |
| `EXTMAIL_ORG_STAGED_MAX_BYTES` | 512 MiB | staged outgoing attachments per org |
| `EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES` | 18 MiB | attachments per outgoing message (encoded size must stay under the provider's ~25 MB) |
| `EXTMAIL_SEND_PER_DAY` | 500 | sends per member per rolling 24 h |
| `EXTMAIL_DEFAULT_RETENTION_DAYS`, `EXTMAIL_SYNC_INTERVAL_SECONDS`, `EXTMAIL_SYNC_CONCURRENCY`, `EXTMAIL_PER_HOST_CONNECTIONS`, `EXTMAIL_ATTACHMENT_MAX_BYTES`, `EXTMAIL_CONNECT_PER_HOUR` | 90, 300, 4, 2, 25 MiB, 10 | tuning; attachment cap must be ≤ clamd `StreamMaxLength` (25 MiB) |
| `EXTMAIL_ALLOW_PRIVATE_HOSTS` | false | **dev only**; disables the SSRF guard; startup refuses it in production (deliberately not in the overlay) |

Mailbox credentials use the existing org-DEK / Vault Transit machinery (`DATA_KEK_PROVIDER=kms`, `vault-transit`);
no new key mechanism was added. Production startup checks (`config.validateExtMail`): https redirect base, `EXTMAIL_WEB_BASE`,
`EXTMAIL_AUTH_URL` + token, scanner address, no private-hosts flag, OAuth id/secret supplied in pairs.
A regression test now proves the loader actually reads every one of these variables (an earlier build silently ignored
the auth, quota and entitlement settings).

## ClamAV
`clamav/clamav:stable` on its own compose network (`extmail-scan`) shared only with messaging-svc: clamd's protocol is
unauthenticated, so nothing else may reach 3310. ~1.2–1.5 GB resident (limit 2.5 GiB). First boot downloads signatures —
allow ~5 minutes (`start_period: 300s`); the container needs outbound internet for freshclam. `infra/clamav/clamd.conf` is
bind-mounted read-only and sets `AlertEncrypted yes` / `AlertExceedsMax yes` — without it clamd calls archives it could not open
"clean". Health: container `healthy` and `extmail_scanner_up == 1`. A scanner that is down means attachments are refused,
never served unscanned.

## Order of operations (when authorised)
1. **Decide the plan mapping** (IMPLEMENTATION_REPORT blocker B1). Until the entitlement endpoint/claim reflect the live
   billing model, only Outlook (free) can be used.
2. Deploy **auth-svc** with the entitlement endpoint. Verify: `curl -H "X-Internal-Token: …" http://auth-svc:8001/internal/v1/orgs/<org>/entitlement` → `{orgId, plan, suspended}`; wrong token → 401; unknown org → 404.
   (The edge Caddyfile 404s `*/internal/*` — keep it that way; this is service-to-service only.)
3. Review `.env.prod`; add the variables above, with `EXTMAIL_ENABLED=false`.
4. Bring up the scanner: `docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml -f docker-compose.extmail.yml up -d clamav`; wait for `healthy`.
5. Deploy messaging-svc **and notification-svc** (both rebuild on the jwtauth change) with the overlay, flag still false → migrations 0046/0047 apply; verify `/readyz`.
6. Set `EXTMAIL_ENABLED=true`, recreate messaging-svc. Startup fails loudly if a production prerequisite is missing. Verify:
   `GET /api/v1/mail/ext/accounts` as a member → 200 with `entitlements`; logs show "external mail workers starting".
7. Register OAuth redirect URIs with Google/Microsoft; test with a **test-user** Google account and a Microsoft tenant admin account (PROVIDER_REQUIREMENTS).
8. Reload Prometheus so `rules/extmail.yml` loads (see below) and confirm `extmail_scanner_up == 1`.
9. Roll out web/desktop clients (deploy messaging-svc before any client that shows the UI).
Heed the standing ops notes in this repo: `.env.prod` currently points at a domain that does not reach this VPS, so any recreate of
edge containers needs care; dev and prod LiveKit collide on 7880; Postgres cert ownership breaks on recreate.

## Edge notes
- The OAuth callback is public and reached as `/api/messaging/ext-mail/oauth/callback/<provider>` (Caddy `handle_path /api/messaging/*`
  strips the prefix). No new Caddy rule is needed.
- The API uses `PATCH`, `PUT` and `DELETE`; the WAF blocks those methods when its CRS setup is missing (rule 911100) — confirm they pass.
- The callback carries `code`/`state`; if the WAF flags them (SQLi false positives have happened on cookies), exempt this one path.
- The WAF request-body limit (12.5 MB) is below the 18 MiB attachment cap; larger uploads fail at the edge with no useful message.

## Health checks and metrics
- `/readyz` on messaging-svc; container health on clamav.
- `extmail_scanner_up` (1/0, probed every 30 s), `extmail_sync_runs_total{outcome}`, `extmail_sync_duration_seconds`,
  `extmail_sync_inflight`, `extmail_messages_ingested_total`, `extmail_messages_removed_total`, `extmail_send_results_total{result}`
  (`sent, failed, retry, ambiguous, held, resolved_sent, resolved_retry`), `extmail_attachment_verdicts_total{verdict}`,
  `extmail_oauth_results_total{provider,outcome}`, `extmail_entitlement_checks_total{result}` (`ok, error, org_gone`),
  `extmail_entitlement_pauses_total{reason}`, `extmail_quota_blocked_total`.
- Alerts (`extmail.yml`): ScannerDown, SyncFailing, AuthFailureBurst, OAuthCallbackFailures, MalwareQuarantined, SendsFailing,
  **EntitlementLookupFailing** (auth-svc unreachable), MassUnverifiedPause, QuotaReached, AmbiguousSends.
- Logs are structured (`slog`), carry ids and machine codes only — no addresses, subjects, tokens or passwords.
- Audit: table `ext_mail_audit` (400-day retention).

### Prometheus
Prometheus keeps its start-time config and the `prometheus.yml` bind mount can be a stale inode (a SIGHUP then loads rules only).
Ops notes from 2026-11 record that the running Prometheus had not been reloaded since 2026-09-29 and that the running
Alertmanager was a dev sink (no alert reached a human). **Verify both before treating these alerts as live**, and reload
Prometheus before recreating Alertmanager (otherwise stale rules produce false alerts).

## Backup and recovery
`ext_mail_*` live in `messagingdb` and ride its existing backups. Ciphertext is only readable with the org DEKs, so restore
`org_keys` with the rest of the database. The mirror is a **cache**: losing it loses nothing at the provider — a resync
rebuilds it. Credentials are the only non-reproducible data; members re-authorise if they are lost. Queued/ambiguous
outgoing messages exist only in `ext_mail_outgoing`.

## Feature-disable procedure (fast, no data loss)
1. Set `EXTMAIL_ENABLED=false` (or remove it) and recreate messaging-svc. The `/mail/ext/*` routes and the OAuth callback
   vanish, and no sync, sender or entitlement worker runs. The UI hides itself when `GET /mail/ext/accounts` stops answering.
2. In-flight `ext_mail_outgoing` rows stay as they are (a `sending` row past DATA becomes `ambiguous` when re-enabled; nothing is
   re-sent automatically); they resume if re-enabled.
3. To stop only background activity but keep the API, set `EXTMAIL_WORKERS=false`.
4. Optionally drop the overlay `-f` to stop ClamAV (volume `clamav_db` can stay). With the flag off nothing needs the scanner.
5. To cut one organisation off, suspend it in auth-svc (mailboxes pause as `org_suspended` within one revalidation, 5 min).

## Rollback
1. Disable the feature (above). This is the normal rollback and is sufficient.
2. Roll the messaging-svc image back if needed. 0046/0047 are additive; an older image runs on the migrated database. Caveats:
   an image older than 0047 does not know the four new tables, so **do not delete an organisation with an older image while
   0047 data exists** (staged-attachment bytes and usage rows would be orphaned). The widened status CHECK and the usage triggers
   are harmless to older code.
3. Roll auth-svc back independently: if the entitlement endpoint disappears, messaging-svc keeps the last known org state
   until the max age (24 h), then plan-gated mailboxes pause as `entitlement_unverified` (fail closed; Outlook unaffected).
   `EXTMAIL_ENABLED=true` in production will refuse to *start* without `EXTMAIL_AUTH_URL`, but a running pod survives the endpoint vanishing.
4. Data removal (only with explicit authorisation; destructive): `DROP TABLE ext_mail_send_attempts, ext_mail_staged_attachments,
   ext_mail_org_usage, ext_mail_org_state, ext_mail_audit, ext_mail_oauth_states, ext_mail_outgoing, ext_mail_sync_runs,
   ext_mail_attachments, ext_mail_messages, ext_mail_folders, ext_mail_accounts` (children first; the triggers and functions
   `ext_mail_usage_trg`, `ext_mail_staged_trg`, `ext_mail_msg_bytes` go with them or can be dropped), and remove the entries from
   `orgPurgeTables` in the same release or org deletion will fail.
5. Google grants can additionally be revoked by users at myaccount.google.com; BlissWork revokes on disconnect.
