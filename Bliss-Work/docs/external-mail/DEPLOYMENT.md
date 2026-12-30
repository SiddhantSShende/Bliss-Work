# External mail — deployment, operations, rollback and test evidence

> **Deferred to Version 2 (status 2026-12-08, re-checked 2026-12-30).** The feature is intentionally disabled (`feature.mail.external` default off; `EXTMAIL_ENABLED=false` in `.env.prod.example`, the compose default and `.env.prod`). Statements below that `EXTMAIL_ENABLED=true` is set in `.env.prod` describe the earlier state (2026-11-25). Running replicas were still `true` on 2026-12-08 until messaging-svc is recreated (owner action; **Unverified today**). Reactivation checklist, retained-files list and open items: [../architecture/DEFERRED_EXTERNAL_MAIL_V2.md](../architecture/DEFERRED_EXTERNAL_MAIL_V2.md).

## Purpose

How to deploy, configure, operate, disable and roll back the external-mailbox feature (Gmail / Outlook / IMAP in the mail UI), and the test plan with the evidence from the 2026-11-24 verification and how to re-run it. Design and decisions: [ARCHITECTURE.md](ARCHITECTURE.md). This file is cited by `docker-compose.prod.yml` (formerly the overlay `docker-compose.extmail.yml`), the Prometheus rules `infra/observability/prometheus/rules/extmail.yml`, `services/messaging-svc/internal/config/config.go` and migration `0046_ext_mail.sql`; keep the filename.

## Scope and status

- **Not deployed.** The 2026-11-24 report said nothing was committed, deployed or pushed; the paid-plan change and the Makefile overlay wiring were committed in `a77d8a1b` (2026-11-25), whose message says "Not deployed. EXTMAIL_ENABLED=true is set in .env.prod (not tracked)". No evidence of the feature running in production was found. Production deployment needs explicit authorisation and the open blockers in [ARCHITECTURE.md](ARCHITECTURE.md) §14 decided first.
- **Paid plans only.** Per the 2026-11-25 change, an org has external mail only while its billing entitlement is `PAID` or `COMPLIMENTARY` with access and not suspended (`entitle/authclient.go`). Statements in older notes that derive entitlement from `orgs.plan` are obsolete. `EXTMAIL_FREE_PROVIDERS` still defaults to `microsoft` (Outlook allowed on every plan); set `EXTMAIL_FREE_PROVIDERS=none` for strictly paid-only. The production value is **not decided** in the sources.
- **Go messaging-svc only.** The Rust messaging-svc does not port external mail and **refuses to start with `EXTMAIL_ENABLED=true`** (read from `rust-services/messaging-svc/src/config.rs`; the Makefile Rust-first logic keeps messaging-svc on Go because `.env.prod` sets the flag). Any rollout with the flag on must use the Go image; with the variable unset the Rust build reads and registers nothing.
- The feature is **OFF by default**: with `EXTMAIL_ENABLED` unset, messaging-svc registers no new route and starts no worker.

## What ships

| Artifact | Notes |
|---|---|
| `services/messaging-svc` (new code + migrations `0046_ext_mail.sql`, `0047_ext_mail_hardening.sql`) | same image, same Dockerfile; image build verified locally (`docker build -f services/messaging-svc/Dockerfile .`, 132 MB) |
| `services/auth-svc` — `GET /internal/v1/orgs/{id}/entitlement` (`app/routes/internal.py`) | **new dependency**; returns `{orgId, plan, suspended, subscriptionType, access}`. In production messaging-svc refuses to start with the feature enabled unless it is configured. The endpoint is ~40 lines plus `tests/test_internal_org_entitlement.py` (9 tests); the auth-svc tree also carried unrelated concurrent changes, so deploy whatever auth-svc build you have vetted |
| `shared/jwtauth` (additive `Claims.Plan`) | rebuild messaging-svc **and** notification-svc (both import it); backward compatible |
| `docker-compose.prod.yml` (`clamav` service + messaging-svc `EXTMAIL_*` env + `extmail-scan` network) + `infra/clamav/clamd.conf` | ClamAV (own network `extmail-scan`, no published port, `AlertEncrypted`/`AlertExceedsMax`) + messaging-svc env, **part of the prod file** since the 2026-12-07 consolidation (it used to be the separate overlay `docker-compose.extmail.yml`, which `make prod-deploy` always layered, so the running configuration is unchanged; the Makefile keeps a rollback-only check for that file in case a rollback checks out an older commit). Every value defaults OFF; the feature is switched by `EXTMAIL_ENABLED` in `.env.prod`. The ClamAV image is pulled before any production change and is **not** in a health gate (300 s first boot) |
| `infra/observability/prometheus/rules/extmail.yml` | 10 alert rules; `promtool check rules` OK; not loaded until Prometheus is reloaded |
| web/desktop (`packages/app`, `packages/shared`) | UI appears only if the server answers `GET /mail/ext/accounts`; mobile has no external-mail UI |

## Migrations

Both are additive and idempotent and run automatically at messaging-svc start (ledger + advisory lock, under RLS bypass). **0046** creates 8 tables (`ext_mail_accounts, _folders, _messages, _attachments, _sync_runs, _outgoing, _oauth_states, _audit`). **0047** creates `ext_mail_org_state`, `ext_mail_org_usage`, `ext_mail_send_attempts`, `ext_mail_staged_attachments`; adds `ext_mail_accounts.paused_reason`/`.stored_bytes` and several `ext_mail_outgoing` columns (`message_id, size_bytes, data_started_at, provider_code, provider_reply_enc, resolution`); **widens** (never narrows) the `ext_mail_outgoing.status` CHECK with `ambiguous, held, discarded`; installs usage triggers (`ext_mail_usage_trg` on `ext_mail_messages`, `ext_mail_staged_trg` on staged attachments); recomputes usage counters from existing rows. Nothing is deleted. All 12 tables have `FORCE` RLS (`org_isolation`).

## Secrets and configuration (`.env.prod`; never commit values)

Prod compose needs both env files (`--env-file .env --env-file .env.prod`). `.env.prod.example` had no `EXTMAIL_*` entries when the source was written (re-grepped 2026-12-04: still none); this table is the reference. Production startup checks (`config.validateExtMail`): https redirect base, `EXTMAIL_WEB_BASE`, `EXTMAIL_AUTH_URL` + token, scanner address, no private-hosts flag, OAuth id/secret supplied in pairs. A regression test proves the loader reads every variable below (an earlier build silently ignored the auth, quota and entitlement settings).

| Variable | Default | Purpose |
|---|---|---|
| `EXTMAIL_ENABLED` | false | **master switch**; off ⇒ no routes, no workers |
| `EXTMAIL_WORKERS` | true | run sync/send/entitlement workers in this process; false on API replicas, true on **one** dedicated replica (same image) |
| `EXTMAIL_AUTH_URL` | compose default `http://auth-svc:8001` | auth-svc base URL. **Required in production** (startup refuses otherwise) |
| `AUTH_INTERNAL_TOKEN` (→ `EXTMAIL_AUTH_INTERNAL_TOKEN`) | – | auth-svc's shared internal token; `docker-compose.prod.yml` maps it. **Required in production.** A credential: it unlocks every auth-svc `/internal/*` route |
| `EXTMAIL_ENTITLEMENT_INTERVAL_SECONDS` | 300 | how often each org's entitlement is re-read from auth-svc |
| `EXTMAIL_ENTITLEMENT_WATCH_SECONDS` | 30 | how often a running sync pass re-checks eligibility |
| `EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS` | 86400 | older plan knowledge ⇒ plan-gated mailboxes pause `entitlement_unverified` |
| `EXTMAIL_GOOGLE_CLIENT_ID/_SECRET` | – | BlissWork's Google OAuth app (restricted scope; see [ARCHITECTURE.md](ARCHITECTURE.md) §12) |
| `EXTMAIL_MICROSOFT_CLIENT_ID/_SECRET`, `EXTMAIL_MICROSOFT_TENANT` | –, –, `common` | multi-tenant Entra app |
| `EXTMAIL_OAUTH_REDIRECT_BASE` | – | public https prefix, e.g. `https://<domain>/api/messaging/ext-mail/oauth/callback`; register `<base>/gmail` and `<base>/microsoft` exactly; https in production |
| `EXTMAIL_WEB_BASE` | – | app origin for the post-OAuth redirect; required in production |
| `EXTMAIL_CLAMAV_ADDR` | `clamav:3310` (compose default) | scanner; **required in production** |
| `EXTMAIL_FREE_PROVIDERS` | `microsoft` | providers allowed on every plan; everything else needs a paid plan; **`none`** = no free provider (paid-only) |
| `EXTMAIL_ORG_MAX_BYTES` / `EXTMAIL_ACCOUNT_MAX_BYTES` | 20 GiB / 5 GiB | mirrored-mail quotas (≤ 0 is floored at 1, never "unlimited") |
| `EXTMAIL_MAX_RETENTION_DAYS` | 365 | org cap on any mailbox's retention |
| `EXTMAIL_ORG_STAGED_MAX_BYTES` | 512 MiB | staged outgoing attachments per org |
| `EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES` | 18 MiB | attachments per outgoing message (encoded size must stay under the provider's ~25 MB) |
| `EXTMAIL_SEND_PER_DAY` | 500 | sends per member per rolling 24 h |
| `EXTMAIL_DEFAULT_RETENTION_DAYS`, `EXTMAIL_SYNC_INTERVAL_SECONDS`, `EXTMAIL_SYNC_CONCURRENCY`, `EXTMAIL_PER_HOST_CONNECTIONS`, `EXTMAIL_ATTACHMENT_MAX_BYTES`, `EXTMAIL_CONNECT_PER_HOUR` | 90, 300 (floor 30), 4, 2, 25 MiB, 10 | tuning; the attachment cap must be ≤ clamd `StreamMaxLength` (25 MiB). `EXTMAIL_CONNECT_PER_HOUR` is not passed by the compose file (default is fine) |
| `EXTMAIL_ALLOW_PRIVATE_HOSTS` | false | **dev only**; disables the SSRF guard; startup refuses it in production; deliberately not in the compose file |

Mailbox credentials use the existing org-DEK / Vault Transit machinery (`DATA_KEK_PROVIDER=kms`, `vault-transit`); no new key mechanism.

## ClamAV

`clamav/clamav:stable` on its own compose network (`extmail-scan`) shared only with messaging-svc: clamd's protocol is unauthenticated, so nothing else may reach 3310. The network is not `internal` because freshclam must reach the signature mirrors (outbound internet needed). Memory: ~1.2–1.5 GB resident in the original sizing; the compose file now sets only a memory **reservation** of 960M (a floor from the measured median 952 MiB / peak 1176 MiB on 2026-11-26, not a limit; see `../operations/memory-reservations.md`), and does not prevent an OOM kill. First boot downloads signatures — allow ~5 minutes (`start_period: 300s`). `infra/clamav/clamd.conf` is bind-mounted read-only and sets `AlertEncrypted yes` / `AlertExceedsMax yes` — without it clamd calls archives it could not open "clean". Health: container `healthy` and `extmail_scanner_up == 1`. A scanner that is down means attachments are refused, never served unscanned.

## Operational instructions

### Order of operations (when authorised)

1. **Decide `EXTMAIL_FREE_PROVIDERS`** (`microsoft` default vs `none`) and confirm the billing-entitlement mapping with the owner ([ARCHITECTURE.md](ARCHITECTURE.md) §3, B1). Confirm the Go messaging-svc image will be used (the Rust build refuses the flag).
2. Deploy **auth-svc** with the entitlement endpoint. Verify (read-only): `curl -H "X-Internal-Token: …" http://auth-svc:8001/internal/v1/orgs/<org>/entitlement` → JSON with `plan`, `suspended`, `subscriptionType`, `access`; wrong token → 401; unknown org → 404. The edge Caddyfile 404s `*/internal/*` — keep it that way (service-to-service only).
3. Review `.env.prod`; add the variables above with `EXTMAIL_ENABLED=false`.
4. **[WRITE]** Bring up the scanner: `docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml up -d clamav`; wait for `healthy`.
5. **[WRITE]** Deploy messaging-svc **and notification-svc** (both rebuild on the jwtauth change) with the current `docker-compose.prod.yml`, flag still false → migrations 0046/0047 apply; verify `/readyz`.
6. **[WRITE]** Set `EXTMAIL_ENABLED=true`, recreate messaging-svc. Startup fails loudly if a production prerequisite is missing. Verify `GET /api/v1/mail/ext/accounts` as a member → 200 with `entitlements`; logs show "external mail workers starting".
7. Register OAuth redirect URIs with Google/Microsoft; test with a **test-user** Google account and a Microsoft tenant admin account ([ARCHITECTURE.md](ARCHITECTURE.md) §12).
8. **[WRITE]** Reload Prometheus so `rules/extmail.yml` loads and confirm `extmail_scanner_up == 1`.
9. Roll out web/desktop clients (messaging-svc before any client that shows the UI).

Standing ops notes: `.env.prod` points at a domain that does not reach this VPS, so any recreate of edge containers needs care; dev and prod LiveKit collide on 7880; Postgres cert ownership breaks on recreate. Never run `docker compose config` without `-q` against `.env.prod` — it prints real secrets.

### Edge notes

- The OAuth callback is public, reached as `/api/messaging/ext-mail/oauth/callback/<provider>` (Caddy `handle_path /api/messaging/*` strips the prefix). No new Caddy rule is needed.
- The API uses `PATCH`, `PUT`, `DELETE`; the WAF blocks those methods when its CRS setup is missing (rule 911100) — confirm they pass.
- The callback carries `code`/`state`; if the WAF flags them (SQLi false positives have happened on cookies), exempt this one path.
- The WAF body limit (12.5 MB) is below the 18 MiB attachment cap; larger uploads fail at the edge with no useful message.

### Health checks and metrics

`/readyz` on messaging-svc; container health on clamav. Metrics: `extmail_scanner_up` (1/0, probed every 30 s), `extmail_sync_runs_total{outcome}`, `extmail_sync_duration_seconds`, `extmail_sync_inflight`, `extmail_messages_ingested_total`, `extmail_messages_removed_total`, `extmail_send_results_total{result}` (`sent, failed, retry, ambiguous, held, resolved_sent, resolved_retry`), `extmail_attachment_verdicts_total{verdict}`, `extmail_oauth_results_total{provider,outcome}`, `extmail_entitlement_checks_total{result}` (`ok, error, org_gone`), `extmail_entitlement_pauses_total{reason}`, `extmail_quota_blocked_total`. Alerts (`extmail.yml`, 10): ScannerDown, SyncFailing, AuthFailureBurst, OAuthCallbackFailures, MalwareQuarantined, SendsFailing, **EntitlementLookupFailing** (auth-svc unreachable), MassUnverifiedPause, QuotaReached, AmbiguousSends. Logs are structured (`slog`), carry ids and machine codes only (no addresses, subjects, tokens or passwords). Audit: table `ext_mail_audit` (400-day retention).

**Prometheus caveat.** Prometheus keeps its start-time config and the `prometheus.yml` bind mount can be a stale inode (a SIGHUP then reloads rules only). Ops notes from 2026-11 recorded that the running Prometheus had not been reloaded since 2026-09-29 and that the running Alertmanager was a dev sink (no alert reached a human). **Verify both before treating these alerts as live**; reload Prometheus before recreating Alertmanager (otherwise stale rules produce false alerts).

### Backup and recovery

`ext_mail_*` live in `messagingdb` and ride its existing backups. Ciphertext is readable only with the org DEKs, so restore `org_keys` with the rest of the database. The mirror is a **cache**: losing it loses nothing at the provider; a resync rebuilds it. Credentials are the only non-reproducible data (members re-authorise if lost). Queued/ambiguous outgoing messages exist only in `ext_mail_outgoing`.

### Feature-disable procedure (fast, no data loss)

1. **[WRITE]** Set `EXTMAIL_ENABLED=false` (or remove it) and recreate messaging-svc: `/mail/ext/*` routes and the OAuth callback vanish, no sync/sender/entitlement worker runs, and the UI hides itself when `GET /mail/ext/accounts` stops answering.
2. In-flight `ext_mail_outgoing` rows stay as they are (a `sending` row past DATA becomes `ambiguous` when re-enabled; nothing is re-sent automatically) and resume if re-enabled.
3. To stop only background activity but keep the API, set `EXTMAIL_WORKERS=false`.
4. Optionally stop ClamAV (`docker compose … stop clamav`; volume `clamav_db` can stay) — corrected 2026-12-30: `clamav` is now part of `docker-compose.prod.yml` and `DEPLOY_CORE_SERVICES`, so a deploy restarts it; with the flag off nothing needs the scanner.
5. To cut one organisation off, suspend it in auth-svc (mailboxes pause as `org_suspended` within one revalidation, 5 min).

### Rollback

1. Disable the feature (above) — the normal rollback and sufficient.
2. Roll the messaging-svc image back if needed. 0046/0047 are additive; an older image runs on the migrated database. Caveat: an image older than 0047 does not know the four new tables, so **do not delete an organisation with an older image while 0047 data exists** (staged-attachment bytes and usage rows would be orphaned). The widened status CHECK and usage triggers are harmless to older code.
3. Roll auth-svc back independently: if the entitlement endpoint disappears, messaging-svc keeps the last known org state until the max age (24 h), then plan-gated mailboxes pause as `entitlement_unverified` (fail closed; an allowed free provider is unaffected). A running pod survives the endpoint vanishing; a production start with `EXTMAIL_ENABLED=true` without `EXTMAIL_AUTH_URL` is refused.
4. **[WRITE, destructive — explicit authorisation only]** Data removal: `DROP TABLE ext_mail_send_attempts, ext_mail_staged_attachments, ext_mail_org_usage, ext_mail_org_state, ext_mail_audit, ext_mail_oauth_states, ext_mail_outgoing, ext_mail_sync_runs, ext_mail_attachments, ext_mail_messages, ext_mail_folders, ext_mail_accounts` (children first; the triggers/functions `ext_mail_usage_trg`, `ext_mail_staged_trg`, `ext_mail_msg_bytes` go with them or can be dropped), and remove the entries from `orgPurgeTables` in the same release or org deletion will fail.
5. Users can revoke Google grants at myaccount.google.com; BlissWork revokes on disconnect.

## Test plan and evidence (runs of 2026-11-24 on the then-uncommitted tree; not re-run for this consolidation)

Raw logs were in the session scratchpad; nothing here is estimated. Go is at `/usr/local/go/bin/go`; Docker needs `sudo -n`.

### Scratch infrastructure (no production resource is touched)

```
sudo docker run --rm -d --name bw-extmail-pg -p 127.0.0.1:55440:5432 -e POSTGRES_PASSWORD=<scratch> postgres:17-alpine
sudo docker exec bw-extmail-pg psql -U postgres -c "CREATE ROLE messaging_user LOGIN PASSWORD '<scratch>' NOSUPERUSER NOBYPASSRLS"
# one fresh database per run (messaging_user must own them):
sudo docker exec bw-extmail-pg psql -U postgres -c "CREATE DATABASE m_run OWNER messaging_user" -c "CREATE DATABASE a_run OWNER messaging_user" -c "CREATE DATABASE mw_run OWNER messaging_user"
sudo docker run -d --name bw-extmail-clam-stock -p 127.0.0.1:53310:3310 clamav/clamav:stable        # stock config; ~2 min for signatures
sudo docker run -d --name bw-extmail-clam      -p 127.0.0.1:53311:3310 -v "$PWD/infra/clamav/clamd.conf:/etc/clamav/clamd.conf:ro" clamav/clamav:stable   # shipped config
```

The DB role **must not** be a superuser (RLS is skipped for those; `exttest.OpenStore` refuses it).

### Commands

```
cd services/messaging-svc
export MESSAGING_TEST_DATABASE_URL='postgres://messaging_user:<scratch>@127.0.0.1:55440/m_run?sslmode=disable'
export MESSAGING_API_TEST_DATABASE_URL='postgres://messaging_user:<scratch>@127.0.0.1:55440/a_run?sslmode=disable'
export MESSAGING_MW_TEST_DATABASE_URL='postgres://messaging_user:<scratch>@127.0.0.1:55440/mw_run?sslmode=disable'
export CLAMAV_TEST_ADDR=127.0.0.1:53310 CLAMAV_HARDENED_ADDR=127.0.0.1:53311
go test ./... -p 1 -count=1 -v                                   # full suite, natural package order
go test -race -p 1 -count=1 ./internal/extmail/... ./internal/config
go test -race -p 1 -count=1 ./internal/store -run TestExt
go test -race -p 1 -count=1 ./internal/api -run 'ExtMail|UnifiedMail'
go test -race -p 1 -count=1 ./internal/kafka
go vet ./...
# other services
(cd ../auth-svc && .venv/bin/python -m pytest tests -o addopts= --ignore=tests/integration)
(cd ../email-worker && .venv/bin/python -m pytest -o addopts=)
(cd ../integrations-svc && .venv/bin/python -m pytest -o addopts= --ignore=tests/integration)
(cd ../notification-svc && go build ./... && go test ./... -count=1) ; (cd ../shared/jwtauth && go test ./...)
# frontend (from packages/app; repo root for i18n:check)
npx vitest run ; npx tsc --noEmit ; (cd ../.. && npm run -s i18n:check)
# packaging (repo root)
sudo docker build -f services/messaging-svc/Dockerfile -t extmail-verify/messaging-svc:local .
sudo docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml config -q
sudo docker run --rm --entrypoint promtool -v $PWD/infra/observability/prometheus/rules:/r:ro prom/prometheus:v3.1.0 check rules /r/extmail.yml
```

Use a **fresh database per full run** and `-p 1` so packages do not migrate one database concurrently. Note: this VM has crashed under heavy parallel load before; run one heavy job at a time.

### Results

**messaging-svc full suite** (`go test ./... -p 1 -v`, fresh DBs, final tree): **1367 PASS, 6 FAIL, 11 SKIP; 20 packages ok, 2 failing — every failure is a pre-existing baseline failure** (reproduced on pristine HEAD `4728a13c` in a throwaway worktree with a fresh database). Passing among others: `config`, `crypto`, `convert`, `blob`, `events`, `extmail/{imapc,limitconn,mimeparse,netguard,oauth,scan,service,smtpc,syncer}`, `kafka`, `livekit`, `media`, `middleware`, `readcache`, `recurrence`; `go vet ./...` clean. Race detector clean on every `internal/extmail/...` package, `config`, `store -run TestExt`, `api -run 'ExtMail|UnifiedMail'`, `kafka` (the first `-race` run found a data race in the **test fixture** `imaptest`, a token field written by the test and read by server goroutines; fixed with a mutex, no production code involved).

**Skipped (11), need external infrastructure:** 9 × `TestS3Integration*` (`internal/blob`, need `S3_TEST_ENDPOINT`; `minio/minio` could not be pulled); `TestPoller_MissingTopicRowDoesNotBlockHealthyRows_RealKafka` (needs `MESSAGING_TEST_KAFKA_BROKERS`); `TestHelmChartAsksTheSFUForRoomCallbacks` (needs helm). None touch external mail; the real-ClamAV tests were not skipped.

**Known baseline failures (6), not caused by external mail:**

| Test | Package | Cause |
|---|---|---|
| `TestChannelSeenCountsFollowTheReadCursors`, `TestChannelReadCursorNeverMovesBackwardsAndDoesNotDuplicate`, `TestChannelSeenByListsTheRealReadersAndTheOthersSeparately`, `TestChannelSeenByPagesWithoutSkippingOrRepeating` | store | read-cursor "seen" counts return 0 (`seen=0 … want exactly 1`); fail identically on HEAD |
| `TestMigrate_UpgradeFromProductionSchema_0039_To_0042` | store | stale expectation (assumes only 0040–0043 exist; HEAD already had 0044/0045) |
| `TestInternalCallStints_RealFeed` | api | migration-order dependency (below) |

`TestInternalCallStints_RealFeed`: fails on pristine HEAD on an empty database (`relation "calls" does not exist`, SQLSTATE 42P01) and identically on the working tree; passes once the database has been migrated by any store test (e.g. `TestCallLifecycleSweepingTwiceEndsNothingTheSecondTime`). Cause: the test uses `MESSAGING_TEST_DATABASE_URL` and `store.New`, which only opens a pool — it never migrates and relies on the `store` package's `migrateOnce`; under `go test ./...` `api` runs before `store` (alphabetical), so a fresh database always fails it. No parallel race (5 serial runs plus 4 concurrent processes × 5 runs all passed on a migrated DB). Untouched by this work; fix not applied (call the migrate helper the other `api` DB tests use).

| Other suite | Result |
|---|---|
| auth-svc unit (excluding `integration`) | **543 passed**, incl. `test_internal_org_entitlement.py` (9) |
| email-worker | **291 passed** |
| integrations-svc unit (excluding `integration`) | **176 passed** |
| integrations-svc / auth-svc `tests/integration` | **not run** (need Docker testcontainers; error in this environment) |
| notification-svc (`go build`, `go test ./...`), shared/jwtauth | ok (incl. the 2 new plan-claim test files) |

| Frontend check | Result |
|---|---|
| vitest — extmail routes/compose/components, `lib/extMail`, `mailView`, MailCompose, i18n | 16 files, **164 passed** |
| vitest — whole app | 240 files: 239 passed, 1 failed (`Settings.theme.test.tsx` "Contact card appears above Theme"; in the concurrent donations work, attributed by inspection, not reproduced at HEAD) — 2653 of 2654 tests |
| `tsc --noEmit` | 1 error `InviteImportDialog.test.tsx(95,22)`, byte-identical in HEAD (pre-existing) |
| `npm run i18n:check` | OK — 8 locales (es, fr, de, hi, pt, ja, zh, ko) match English: 23 namespaces, 3187 keys |

Frontend coverage: routes and mailbox list for All/Internal/External and per-account filtering; account management (connect, status, paused reasons, storage usage); compose with attachments, ambiguous and held states and resend/discard; attachment list/download controls; source badges. **No real-browser pass** — all jsdom with the API mocked; layout, the sandboxed HTML iframe and drag-and-drop upload were not exercised.

| Packaging check | Result |
|---|---|
| `docker build` of messaging-svc | success (exit 0, 132 MB) |
| `docker compose config -q`, dev+overlay and prod+overlay | exit 0 |
| `promtool check rules extmail.yml` | SUCCESS: 10 rules; every referenced metric exists in `extmail/metrics` |
| Overlay env coverage | every `EXTMAIL_*` the loader reads is passed through except `EXTMAIL_ALLOW_PRIVATE_HOSTS` (deliberate) and `EXTMAIL_CONNECT_PER_HOUR` |
| Container started with the new image / smoke run | **not done** (needs full prod env: DB, Kafka, JWKS, KMS) |
| Rule unit tests for `extmail.yml` | **none** (syntax only) |

**Migrations:** applied through the production path (`Store.Migrate`: ledger, advisory lock, non-superuser role) on a fresh database — 51 ledger entries, last `0047_ext_mail_hardening.sql`; 0046 and 0047 re-applied twice each by hand as `messaging_user` (NOSUPERUSER, NOBYPASSRLS) over a populated database, exit 0 every time; 12 `ext_mail_*` tables, 12 policies, 12 FORCE RLS. Not run on a copy of production data.

### Regressions found and fixed during verification (each mutation-checked: fix reverted, test observed failing)

- **F-01 (High)** `loadExtMail` never read `EXTMAIL_AUTH_URL`, `EXTMAIL_AUTH_INTERNAL_TOKEN`, entitlement timings or any quota/send limit → `TestLoadExtMailReadsEveryEntitlementAndQuotaSetting`.
- **F-02** QUIT error after the final 250 reported as a failed send and re-queued (duplicate delivery); a non-250 2xx treated as failure → `smtpc/quit_test.go` (hang-up, unexpected reply, 251, 554).
- **F-06** outgoing transitions lacked fencing → `service/fence_test.go` (3 tests). Details: [ARCHITECTURE.md](ARCHITECTURE.md) §13.

### What each layer is tested against

| Area | Against | Not real |
|---|---|---|
| IMAP/SMTP clients, sync, actions, send | in-process go-imap / go-smtp over **real TLS sockets** (STARTTLS, no-TLS refusal, bad cert, XOAUTH2) plus a scripted raw SMTP server | **any real provider** |
| Storage / isolation / leases / quotas | real Postgres 17, non-superuser role, RLS enforced | production data/volume |
| Malware gate | **real clamd 1.5.x** (EICAR, EICAR-in-ZIP across chunk boundaries, encrypted ZIP: stock config calls it clean, shipped config quarantines it, oversize) | production clamd / signature freshness |
| HTTP contract | real router, real EdDSA-JWT verification, handlers, service, store | edge (Caddy/WAF) |
| Entitlement | store + checker + syncer + sender on the real DB; auth-svc endpoint unit-tested separately | auth-svc ⇄ messaging-svc over HTTP (never started together) |
| OAuth | local fake token endpoint enforcing PKCE, single-use codes, refresh rotation | **Google/Microsoft themselves** |
| Frontend | vitest + Testing Library, API mocked | real browser |

Note: the 2026-11-25 paid-plan change added Go tests (per its commit message, build/vet/gofmt clean); they were not part of the 2026-11-24 counts above.

### Not run (need external credentials or infrastructure)

Real Gmail login and sync; real Microsoft login, admin consent, SMTP AUTH and IMAP enablement; Microsoft refresh-token rotation; Google verification/CASA; a real third-party IMAP/SMTP provider; Sent-folder reconciliation against real providers; production ClamAV; S3/MinIO; real Kafka for the poller test; auth-svc ⇄ messaging-svc over the network; Caddy/WAF paths (PATCH/PUT/DELETE, callback query parameters, 12.5 MB body limit); mobile.

### Security properties with a failing-first test

Never-plaintext (STARTTLS absent ⇒ no AUTH attempted, no message delivered), cert/hostname verification, SSRF ranges (incl. IPv4-mapped, NAT64, metadata), port policy, header/SMTP injection, hostile HTML (19 vectors), MIME bombs, oversize literal drop, ciphertext-at-rest, tenant and owner isolation (404s), single-use/cookie-bound OAuth state, open-redirect, re-auth same-mailbox, concurrent refresh = one refresh, lease recovery/fencing, interrupted-sync resume without duplicates, never-served-without-scanner (3 scanner failure modes), plan gating, downgrade/suspension/deactivation pausing and resuming, quota concurrency, staged-attachment ownership/expiry/single-use, ambiguous-send handling and reconciliation, connect rate limit, body caps on every new route, local retention never touching the provider.

## Known limitations

See [ARCHITECTURE.md](ARCHITECTURE.md) (21 known limitations, 15 review findings). Deployment-specific: no container smoke run with the new image; no rule unit tests; Prometheus/Alertmanager liveness unverified; WAF paths unexercised; the Rust messaging-svc cannot host the feature.

## Related documentation

[ARCHITECTURE.md](ARCHITECTURE.md); `../operations/memory-reservations.md`; `../DEPLOY.md`; `../OBSERVABILITY-ALERTS.md`; `../BACKUPS.md`. Merged here from the former DEPLOYMENT.md and TESTING.md.

## Last verified

2026-12-04 — consolidated from 2 source documents; not re-verified against a live system. Re-checked in the source tree on 2026-12-04 (read only): `docker-compose.extmail.yml` (env, ClamAV reservation, overlay), Makefile overlay wiring, `config.go` `EXTMAIL_FREE_PROVIDERS`, `entitle/authclient.go`, Rust messaging-svc config refusal, `.env.prod.example` (no `EXTMAIL_*`). Test results and the verification commands are from 2026-11-24 and were not re-run.
