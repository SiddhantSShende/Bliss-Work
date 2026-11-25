# External mail — how it was tested, what the results were, how to re-run it

Results below are from runs on 2026-11-24 against the working tree (uncommitted). Raw logs were kept in the session
scratchpad; nothing here is estimated. Go is at `/usr/local/go/bin/go`; Docker needs `sudo -n`.

## Scratch infrastructure (no production resource is touched)
```
sudo docker run --rm -d --name bw-extmail-pg -p 127.0.0.1:55440:5432 -e POSTGRES_PASSWORD=scratch postgres:17-alpine
sudo docker exec bw-extmail-pg psql -U postgres -c "CREATE ROLE messaging_user LOGIN PASSWORD 'scratch' NOSUPERUSER NOBYPASSRLS"
# one fresh database per run (messaging_user must own them):
sudo docker exec bw-extmail-pg psql -U postgres -c "CREATE DATABASE m_run OWNER messaging_user" -c "CREATE DATABASE a_run OWNER messaging_user" -c "CREATE DATABASE mw_run OWNER messaging_user"
sudo docker run -d --name bw-extmail-clam-stock -p 127.0.0.1:53310:3310 clamav/clamav:stable        # stock config; ~2 min for signatures
sudo docker run -d --name bw-extmail-clam      -p 127.0.0.1:53311:3310 -v "$PWD/infra/clamav/clamd.conf:/etc/clamav/clamd.conf:ro" clamav/clamav:stable   # shipped config
```
The DB role **must not** be a superuser (RLS is skipped for those; `exttest.OpenStore` refuses it).

## Exact commands
```
cd services/messaging-svc
export MESSAGING_TEST_DATABASE_URL='postgres://messaging_user:scratch@127.0.0.1:55440/m_run?sslmode=disable'
export MESSAGING_API_TEST_DATABASE_URL='postgres://messaging_user:scratch@127.0.0.1:55440/a_run?sslmode=disable'
export MESSAGING_MW_TEST_DATABASE_URL='postgres://messaging_user:scratch@127.0.0.1:55440/mw_run?sslmode=disable'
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
sudo docker compose -f docker-compose.yml -f docker-compose.extmail.yml config -q
sudo docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml -f docker-compose.extmail.yml config -q
sudo docker run --rm --entrypoint promtool -v $PWD/infra/observability/prometheus/rules:/r:ro prom/prometheus:v3.1.0 check rules /r/extmail.yml
```
Use a **fresh database per full run**, and `-p 1` so packages do not migrate one database concurrently.
(`compose config` without `-q` prints real secrets from `.env.prod`; always use `-q`.)

## Results

### messaging-svc — full suite (`go test ./... -p 1 -v`, fresh DBs, final tree)
**1367 PASS, 6 FAIL, 11 SKIP; 20 packages ok, 2 packages failing — and every failure is a pre-existing baseline failure**
(reproduced on pristine HEAD; see below). Passing, among others: `config`, `crypto`, `convert`, `blob`, `events`,
`extmail/{imapc,limitconn,mimeparse,netguard,oauth,scan,service,smtpc,syncer}`, `kafka`, `livekit`, `media`, `middleware`,
`readcache`, `recurrence`. Packages `store` and `api` pass except the failures listed below. `go vet ./...` is clean.

Race detector (`-race`): clean on every `internal/extmail/...` package, `config`, `store -run TestExt`, `api -run 'ExtMail|UnifiedMail'`
and `kafka`. (The first `-race` run found a data race in the **test fixture** `imaptest` — a token field written by the test and
read by the server goroutines; fixed with a mutex, production code was not involved.)

### Skipped (11) — need external infrastructure
- 9 × `TestS3Integration*` (`internal/blob`): need an S3/MinIO endpoint (`S3_TEST_ENDPOINT`); `minio/minio` cannot be pulled here.
- `TestPoller_MissingTopicRowDoesNotBlockHealthyRows_RealKafka`: needs `MESSAGING_TEST_KAFKA_BROKERS` (a real Kafka).
- `TestHelmChartAsksTheSFUForRoomCallbacks`: needs a helm chart checkout/binary.
None of these touch external mail. The real-ClamAV tests were **not** skipped (both scanners were running).

### Known baseline failures (6) — NOT caused by external mail
Reproduced on pristine HEAD `4728a13c` in a throwaway worktree with a fresh database (same failing tests, same stage):

| Test | Package | Cause |
|---|---|---|
| `TestChannelSeenCountsFollowTheReadCursors`, `TestChannelReadCursorNeverMovesBackwardsAndDoesNotDuplicate`, `TestChannelSeenByListsTheRealReadersAndTheOthersSeparately`, `TestChannelSeenByPagesWithoutSkippingOrRepeating` | store | read-cursor "seen" counts return 0 (`seen=0 … want exactly 1`); fail on HEAD identically |
| `TestMigrate_UpgradeFromProductionSchema_0039_To_0042` | store | stale expectation (assumes only 0040–0043 exist; HEAD already has 0044/0045) |
| `TestInternalCallStints_RealFeed` | api | **migration-order dependency**, below |

### `TestInternalCallStints_RealFeed` — investigated, with evidence
1. *Fails on pristine HEAD?* **Yes**, on an empty database: `relation "calls" does not exist (SQLSTATE 42P01)`.
2. *Fails in a clean test database on the working tree?* **Yes**, identically (same error).
3. *Passes after the correct migrations?* **Yes** — HEAD and working tree (47 migration files), after migrating the same database by running any
   store test that migrates it (e.g. `TestCallLifecycleSweepingTwiceEndsNothingTheSecondTime`); also passed on the already-migrated DB at the end of the full run.
4. *Actual order dependency?* **Yes.** The test uses `MESSAGING_TEST_DATABASE_URL` and `store.New`, which only opens a pool; **it never
   migrates**. It relies on the `store` package's tests (`migrateOnce`) having prepared that database. Under `go test ./...` the `api`
   package runs before `store` (alphabetical), so a fresh database always fails it; a reused database (already migrated) passes.
   The test file is untouched by the external-mail work. Fix (not applied; unrelated): call the same migrate helper the other `api` DB tests use.
5. *Parallel race?* **No evidence**: 5 serial runs plus 4 concurrent processes × 5 runs on one migrated database all passed (it uses unique UUIDs per run).

### Other services

| Suite | Result |
|---|---|
| auth-svc unit (`tests`, excluding `integration`) | **543 passed**, including `test_internal_org_entitlement.py` (9) |
| email-worker | **291 passed** |
| integrations-svc unit (excluding `integration`) | **176 passed** |
| integrations-svc `tests/integration` | **not run** — needs Docker testcontainers; errors in this environment (unrelated to external mail; nothing in integrations-svc changed) |
| auth-svc `tests/integration` | **not run** (testcontainers) |
| notification-svc (`go build`, `go test ./...`) | build ok; packages with tests ok |
| shared/jwtauth | ok (includes the 2 new plan-claim test files) |

### Frontend

| Check | Result |
|---|---|
| vitest — external mail routes (`extmail.routes`), compose (`extmail.compose`), components, `lib/extMail`, `mailView`, MailCompose, i18n | **16 files, 164 tests passed** |
| vitest — whole app | 240 files: **239 passed, 1 failed** — `Settings.theme.test.tsx` "Contact card appears above Theme". The failing area (`Settings.tsx`, `SettingsSupport.tsx`) is being rewritten by the concurrent donations work and external mail does not touch it; attributed by inspection, **not** reproduced at HEAD (no node_modules in the worktree). 2653 of 2654 tests pass. |
| `tsc --noEmit` | 1 error: `InviteImportDialog.test.tsx(95,22)`; the line is byte-identical in HEAD (pre-existing) |
| `npm run i18n:check` | OK — 8 locales (es, fr, de, hi, pt, ja, zh, ko) match English: 23 namespaces, 3187 keys |

What the external-mail frontend tests cover (files above): routes and the mailbox list for All / Internal / External and per-account
filtering; account management (connect, status, paused reasons, storage usage); compose including attachments, ambiguous and held
send states and resend/discard; attachment list and download controls; source badges. **No real-browser pass was done** — every frontend test
is jsdom with the API mocked; layout, the sandboxed HTML iframe, and drag-and-drop upload were not exercised in a browser.

### Packaging

| Check | Result |
|---|---|
| `docker build` of the messaging-svc image | **success** (exit 0, image 132 MB) |
| `docker compose config -q`, dev + overlay | exit 0, no output |
| `docker compose config -q`, prod + overlay | exit 0, no output |
| `promtool check rules extmail.yml` | **SUCCESS: 10 rules found**; every metric the rules reference exists in `extmail/metrics` |
| Overlay env coverage | every `EXTMAIL_*` the loader reads is passed through except `EXTMAIL_ALLOW_PRIVATE_HOSTS` (dev-only, deliberate) and `EXTMAIL_CONNECT_PER_HOUR` (default is fine) |
| Container started with the new image / smoke run | **not done** (needs the full prod env: DB, Kafka, JWKS, KMS) |
| Rule unit tests for `extmail.yml` | **none exist** (only the rule syntax is validated) |

### Migrations
Applied through the production path (`Store.Migrate`: ledger, advisory lock, non-superuser role) on a fresh database — 51 ledger
entries, last `0047_ext_mail_hardening.sql`; re-applied 0046 and 0047 twice each by hand as `messaging_user` (NOSUPERUSER, NOBYPASSRLS) over a populated database:
exit 0 every time. 12 `ext_mail_*` tables, 12 policies, 12 with FORCE RLS. Not run on a copy of production data.

## Regressions found and fixed during this verification
Each fix has a test that fails against the old behaviour (mutation-checked: the fix was temporarily reverted and the test observed failing).
- **F-01 (High)** `loadExtMail` never read `EXTMAIL_AUTH_URL`, `EXTMAIL_AUTH_INTERNAL_TOKEN`, the entitlement timings or any quota/send limit:
  production startup always refused, and elsewhere quotas read as 0 = unlimited. → `TestLoadExtMailReadsEveryEntitlementAndQuotaSetting`.
- **F-02** A QUIT error after the server's final 250 was reported as a failed send and re-queued (duplicate delivery); a non-250 2xx was also
  treated as failure. → `smtpc/quit_test.go` (hang-up, unexpected reply, 251, 554).
- **F-06** Outgoing transitions lacked fencing: a stalled worker could start DATA for a re-claimed message; a late writer could flip a sent message back
  to queued; a panic after DATA was re-queued although the code comment said ambiguous. → `service/fence_test.go` (3 tests).

## What each layer is tested against

| Area | Against | Not real |
|---|---|---|
| IMAP/SMTP clients, sync, actions, send | in-process go-imap / go-smtp servers over **real TLS sockets** (STARTTLS, no-TLS refusal, bad cert, XOAUTH2) plus a scripted raw SMTP server | **any real provider** |
| Storage / isolation / leases / quotas | real Postgres 17, non-superuser role, RLS enforced | production data/volume |
| Malware gate | **real clamd 1.5.x** (EICAR, EICAR-in-ZIP across chunk boundaries, encrypted ZIP: stock config calls it clean, shipped config quarantines it, oversize) | production clamd/signature freshness |
| HTTP contract | real router, real EdDSA-JWT verification, handlers, service, store | edge (Caddy/WAF) |
| Entitlement | store + checker + syncer + sender against the real DB; auth-svc endpoint unit-tested separately | the two halves talking over HTTP (no test starts auth-svc and messaging-svc together) |
| OAuth | local fake token endpoint enforcing PKCE, single-use codes, refresh-token rotation | **Google/Microsoft themselves** |
| Frontend | vitest + Testing Library, API mocked | no real browser |

## Tests requiring external credentials / infrastructure (not run)
Real Gmail login and sync; real Microsoft login, admin consent, SMTP AUTH and IMAP enablement; refresh-token rotation at Microsoft; Google
verification/CASA; a real third-party IMAP/SMTP provider; Sent-folder reconciliation against real providers; production ClamAV; S3/MinIO; real Kafka for the poller test;
auth-svc ⇄ messaging-svc over the network; Caddy/WAF paths (PATCH/PUT/DELETE, callback query parameters, 12.5 MB body limit); mobile.

## Security properties with a failing-first test
Never-plaintext (STARTTLS absent ⇒ no AUTH attempted, no message delivered), cert/hostname verification, SSRF ranges (incl. IPv4-mapped, NAT64, metadata),
port policy, header/SMTP injection, hostile HTML (19 vectors), MIME bombs, oversize literal drop, ciphertext-at-rest, tenant and owner isolation (404s),
single-use/cookie-bound OAuth state, open-redirect, re-auth same-mailbox, concurrent refresh = one refresh, lease recovery/fencing, interrupted-sync resume without
duplicates, never-served-without-scanner (3 scanner failure modes), plan gating, downgrade/suspension/deactivation pausing and resuming, quota concurrency,
staged-attachment ownership/expiry/single-use, ambiguous-send handling and reconciliation, connect rate limit, body caps on every new route, local retention never
touching the provider.
