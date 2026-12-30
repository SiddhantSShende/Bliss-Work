# Independent review B (r2) - 2026-12-29

Scope: uncommitted working tree on `Prod-Sid` (mobile Android hardening, prod/dev compose hardening, nginx 8080 move,
Dockerfile changes, Rust guards, shell/CI scripts, tests). Reviewer did not write these changes.
Method: read diffs and surrounding code; `docker compose config` renders (synthetic env only, temp copy of the
compose files, no real `.env.prod` values read); `bash -n` on every changed shell script; compared compose digest
pins with the local image store. No build, no container run, no cargo, no file other than this one modified.
`shellcheck`, `cargo`, `kotlinc`, `pytest` deps (pydantic, argon2) are not available here, so Rust/Kotlin/Python test
suites were reviewed by reading only, not executed.

## Verdict: AGREE WITH CORRECTIONS

No control is disabled and no access is widened. The hardening is directionally right and mostly well evidenced.
One deploy-ordering hazard (F-1) can take the web app down on the first deploy, and two items (F-2, F-3) are
incomplete or fragile. None of the rest blocks release.

## Findings

### F-1  HIGH (deploy / availability)  nginx 80 -> 8080 is not atomic with the Caddy upstream change
- Files: `infra/nginx/default.conf:6`, `infra/caddy/Caddyfile.internal:138,275,306` (and `Caddyfile`, `.waf`,
  `.proposed`), `Makefile:1131-1133`, `Makefile:1821`, `docker-compose.prod.yml` caddy volume
  `./infra/caddy/Caddyfile.internal:/etc/caddy/Caddyfile:ro`.
- Evidence: all four Caddyfiles are consistent (0 remaining `nginx:80`, 14 `nginx:8080`), and the nginx config now
  listens only on 8080, which is required because the new caps (`CHOWN, SETGID, SETUID`, no `NET_BIND_SERVICE`) and the
  pull-mode `USER nginx` cannot bind 80. But the running Caddy (config already in memory, old upstream `nginx:80`)
  and the running nginx are separate containers rolled at different times:
  - `deploy_web_publish` recreates nginx and verifies it (`Makefile:1131-1133`); Caddy is recreated later in
    `deploy_caddy` (`Makefile:1157-1160`). Between the two, every proxied request for the app shell, `/downloads/*`
    and update manifests is a 502.
  - `make web-release` (`Makefile:1818-1821`) recreates ONLY nginx. Run after this change while Caddy is still the old
    container, it breaks the site until someone recreates Caddy.
  - The reverse also holds: any Caddy restart (crash, `docker restart`) after the tree edit but before nginx is
    recreated picks up `nginx:8080` while the old nginx still listens on 80. The live tree is the bind-mount source,
    so this is reachable now.
  - The nginx healthcheck (`docker-compose.prod.yml` nginx, `test -f /usr/share/nginx/html/index.html`) does not test
    the listener, so compose reports healthy while the port is wrong.
- Fix: roll nginx and Caddy in one step (recreate Caddy immediately after nginx in `web-release` and in
  `deploy_web_publish`), run the first rollout in a maintenance window, and make the nginx healthcheck
  `wget -q -O /dev/null http://127.0.0.1:8080/healthz`. The new `:8080` probe in `deploy_verify_nginx_bundle`
  (`Makefile:1148`) is correct for the new container.

### F-2  MEDIUM  auth-svc has its own Redis client that bypasses the new `TB_ENV` production guard
- File: `rust-services/auth-svc/src/redisx.rs:42-43` (`redis::Client::open(url)` directly).
- Evidence: the guard was added only inside `bliss-redis` (`crates/bliss-redis/src/lib.rs`, `open` and
  `open_with_tls`). `auth-svc` does not go through it, so a `rediss://...#insecure` URL still disables certificate
  verification in production there. The doc comment claims "no caller of this crate can disable verification" - true,
  but auth-svc is not a caller. `scripts/check-prod-compose-env.py` only asserts `TB_ENV=production` and
  `REDIS_TLS_SKIP_VERIFY!=1`; it does not look for `#insecure` in URLs.
- Fix: route `redisx::Rx::open` through the same `url_disables_verification` + `is_production_env` check (export a
  helper from `bliss-redis`), and extend the compose check to reject `#insecure` in any `*REDIS*URL` value.
- Bliss-redis itself is correct by reading: `info.addr()` exists in redis 1.8.2, matching is case-insensitive and
  trimmed (same rule as `bliss_config::py::is_production`), an unparsable URL is not treated as insecure but fails
  later in `Client::open`. Fail-open if `TB_ENV` is unset (default development) is by design; real `.env.prod`
  has `TB_ENV=production`.

### F-3  MEDIUM  Removing `COPY --chown` leaves migration dirs dependent on build-context permissions
- Files: `rust-services/{auth,billing,email-worker,integrations,messaging,notification,sticky,task,telemetry}-svc/Dockerfile`
  (`COPY services/<svc>/migrations /migrations`).
- Evidence: binaries copied `--from=build` keep the builder's 0755 and are fine for uid 10001. Files copied from the
  build context keep the context's modes and become root-owned. On this host they are 0664/0775, so readable. A CI
  checkout with `umask 077` (common on hardened Jenkins agents) yields 0600 files that uid 10001 cannot read, and
  migrations are read at startup. Previously `--chown=app:app` made this independent of umask. `graph-gw`
  (`services/graph-gw/Dockerfile`, node_modules/package.json/services copied root-owned) has the same dependency, but
  those come from an earlier build stage so modes are deterministic.
- Fix: `COPY --chmod=a+rX ...` (BuildKit) on every context-sourced COPY that the runtime user must read, or
  a `RUN chmod -R a+rX /migrations`. Add a build-time assertion `RUN su app -s /bin/sh -c 'ls /migrations'` style check.

### F-4  MEDIUM (deploy impact)  First deploy recreates every infrastructure container; host-network hardening is weakly evidenced
- File: `docker-compose.prod.yml` (postgres, redis, kafka, clamav, caddy, coturn, livekit, nginx, observability).
- Evidence: adding `cap_drop`/`cap_add`/`security_opt` changes each service's config hash, so the next
  `compose up` recreates postgres, redis, kafka, caddy (TLS edge), coturn and livekit (live calls drop) together with
  the app tier. Render check: prod model has `cap_drop: [ALL]` + `no-new-privileges` on all 12 always-on app
  services and the infra services listed; only `cadvisor`, `web-builder`, `kafka-init` unchanged (documented).
  Caps are plausible (postgres `CHOWN,DAC_OVERRIDE,FOWNER,SETGID,SETUID`; redis/clamav similar; caddy
  `NET_BIND_SERVICE`; coturn `NET_BIND_SERVICE`). The report itself states coturn was tested on a bridge network
  only ("prod uses host networking: not reproduced") and livekit evidence is "weak". Caddy runs as root without
  `DAC_OVERRIDE`: host paths it reads (`/home/ubuntu/BlissWork/Bliss-Website/dist`, `infra/caddy/*`) were checked
  here and are world-readable (0755/0664), so that is fine today.
- Fix: do not let the Prod-Sid auto-deploy roll infra implicitly; roll in a window, postgres/redis/kafka first with
  health gates, coturn/livekit separately with a call test, and keep the old compose file for rollback. Bring up
  coturn/livekit under host networking on a non-prod host before prod.

### F-5  LOW  Mobile: HMAC intent trust is sound; two weaknesses and one process risk
- Files: `apps/mobile/android/app/src/main/java/com/mayank2109/blissworkmobile/IntentTrust.kt`, `IncomingCallModule.kt:301-305,361-373`,
  `ChatNotifications.kt:457-459`, `ChatNotificationModule.kt:137-143`.
- Verified by reading: HMAC-SHA256 with a 32-byte `SecureRandom` key persisted in app-private prefs
  (`allowBackup="false"` in the manifest), key committed with `commit()` before use, length-prefixed fields,
  `MessageDigest.isEqual` constant-time compare, null/empty token fails closed, any exception fails closed, both
  consumers verify AFTER `removeExtra` so a bad intent is still consumed once and never acted on. The decline path
  uses a non-exported receiver (`exported="false"`), so no token is needed. `FLAG_IMMUTABLE` is used for the activity
  PendingIntents and the token is deterministic, so `FLAG_UPDATE_CURRENT` re-posts are identical. Types and
  imports compile by reading (`catch (_: Exception)` already used elsewhere in this module set).
- Weaknesses: (a) the chat token binds `kind,id` only; `peerId/peerName/channelName` extras are unauthenticated,
  but only a holder of a valid token can reach that code, so this is display data, not an auth bypass. (b) No expiry or
  nonce: a token is valid for the life of the key. Acceptable because tokens never leave the PendingIntent.
  Behaviour change to document: a call/chat notification posted by the previous build and tapped after the update
  opens the app without the deep link or Answer action (stated in the KDoc).
- Process risk: `IntentTrust.kt` and `androidNativeHardening.test.ts` are untracked. If they are not added to the commit
  the Android build fails to compile (`IntentTrust` unresolved). Same for `scripts/check-prod-compose-env.py`,
  `scripts/tests/test_rewrap_crypto_keys_gates.py`, the sticky/telemetry tests and `tls_production_test.go`.
- `androidNativeHardening.test.ts` asserts source text with regexes; no Kotlin unit test exercises `sign/verify` or
  `maxAllowedBytes`. Add JVM tests.

### F-6  LOW  Mobile download hardening (F-12): correct, with two behavioural side effects
- File: `AttachmentDownloadModule.kt:96-98,124,162,219-235`; `src/lib/downloadErrors.ts`, test.
- Evidence: https-only is enforced by `equals("https", ignoreCase = true)`; `HttpURLConnection` does not follow
  https->http redirects, so there is no downgrade path. The cap is enforced twice (declared Content-Length and a running
  count, covering chunked bodies) and the `finally` block deletes the partial MediaStore row/legacy file. Overflow guard
  in `maxAllowedBytes` is correct (`>= ABSOLUTE_MAX/2` short-circuits). `downloadErrors.ts` adds `TOO_LARGE`
  consistently and the test asserts the text.
- Side effects: local/dev flows that serve signed links over `http://` now fail with BAD_URL. The cap derives from the
  attachment's recorded `sizeBytes` (server-side `attachments.size_bytes`), so a mis-recorded small size makes a
  legitimate file fail TOO_LARGE (double or +8 MiB). The absolute 1 GiB ceiling exceeds the default 100 MiB server limit
  by design but is operator-raisable; fine.

### F-7  LOW  Jenkinsfile: 330 lines of comments deleted, no functional change
- File: `Jenkinsfile` (336 line diff, 6 insertions, 330 deletions; 1111 -> 786 lines).
- Evidence: every removed line is a `//` comment or blank; code, stages and credentials are identical. Trailing
  whitespace was left on three `environment` lines. The removed header documents credential roles
  (`docker-registry` push vs `docker-registry-pull` read-only, `prod-ssh`), "nothing is compiled on production" and the
  change-detection path lists. Nothing in the change description accounts for this.
- Fix: restore the comments (or state why they were removed, e.g. to quiet a scanner) and strip the trailing
  whitespace.

### F-8  LOW  nginx redirects will gain `:8080`; healthcheck does not test the listener
- File: `infra/nginx/default.conf` (no `port_in_redirect off;` / `absolute_redirect off;`).
- Evidence: nginx emits absolute redirects with the listening port when it is not 80. Current paths do not normally
  trigger a directory redirect (SPA `try_files`, flat `/downloads/`), so impact is low, but a future directory URL
  without a trailing slash under `/downloads/` would redirect to `http://host:8080/...`.
- Fix: add `port_in_redirect off; absolute_redirect off;` to the server block.

### F-9  LOW  Other items checked, no defect found
- `docker-compose.prod.yml` digests: all 9 new `@sha256` pins equal the digests of the images already in the local store
  (otel, prometheus, pushgateway, redis_exporter, kafka-exporter, alertmanager, tempo, loki, grafana); `golang:1.26-alpine`
  digest `4d2cf55d...` also present locally. Healthchecks use `wget` (busybox) and CMD-SHELL `grep -E` on busybox
  images; none replaces a stronger check. `livekit` running healthy with the same wget probe confirms wget exists there.
- Dev `docker-compose.yml` and `infra/livekit/.livekit-test-override.yml`: both render with all profiles
  (`observability,kms,crossregion,ws-load,billing-staging`) and with the override; no duplicate `security_opt`.
  Grafana dev anonymous role Admin -> Viewer is a tightening. `vault` (kms profile) has caps
  `IPC_LOCK,SETFCAP,SETUID,SETGID` plus no-new-privileges: no-new-privileges blocks file-capability gain, so the
  `IPC_LOCK` file cap on the vault binary is inert; dev-only, unverified whether mlock then matters.
- `apps/web/Dockerfile`: `USER nginx`, pid file and `/var/cache/nginx/*_temp` pre-created and chowned; docroot is
  root-owned read-only (nginx only reads). `/home/ubuntu/BlissWork/downloads` is 0755 root, readable by uid 101.
- `infra/postgres/Dockerfile` `USER postgres`: this Dockerfile is not referenced by either compose file (the services use
  the stock image), so it is inert; if built, bind-mounted data not owned by uid 70 would fail (already documented).
- `rust-services/docker/toolchain.Dockerfile` `USER 1000:1000`: dev tooling only.
- pip pin `pip==26.1.2` + `--no-cache-dir`: fine, but the pin now needs a manual bump to receive pip fixes.
- Rust `invites_batch.rs` (`data_end < data_start` returns `None` instead of panicking) and `billing-svc/src/dto.rs`
  (`str::get` instead of byte slicing; `&text[11..]` is safe because `b[10]` was matched as ASCII) are correct, the
  well-formed empty part still parses, and the regression tests cover both. `ws-gateway.rs` only moves the production
  refusal earlier than any Redis option parsing. Go `store.go` mirrors the Rust rule and its test does not need Redis.
- Shell: `bash -n` passes on all 13 changed scripts. Unquoted heredocs in `nats-gateway-allowlist.sh` and
  `gen-nats-certs.sh` previously ran backtick command substitutions (`crossregion`, `ports:`); the `\`` escapes are
  correct. `publish-desktop.sh` `${BACKUP:?}/${old:?}` is safe. `create-topics.sh` `_` loop variable fine.
  `region-bridge-dependency-check.sh` now passes `"$@"` to `checks`, which activates the previously unreachable
  `--nats` branch (read-only `nats stream ls/info` via `docker exec`); a behaviour change, not a regression.
  `.github/workflows/codeql.yml`: workflow-level `contents: read` with job-level `security-events: write`: correct.
- `scripts/rewrap-crypto-keys.py`: `_require` replaces every `assert`, preserved messages; the new test drives
  `migrate_db` with a fake connection under normal and `-O` and fails on a tampered blind index. It tests something real.

### F-10  INFO  Test changes
- pytest-asyncio `asyncio_mode = "auto"` (3 shared pyprojects) plus pytest 9.0.3 / pytest-asyncio 1.5.0 pins:
  the comment says tests were silently skipped before. That means previously-skipped async tests now run for the first
  time in many packages; I could not execute them here, so a full run of every `services/shared/*` suite should precede merge.
- `prune_events` `FakeConn.execute` now short-circuits any statement containing `bypass_rls`. This matches
  `prune_events.py:73` (`set_config('app.bypass_rls', ...)`) and is legitimate, but the tests no longer prove the bypass is
  issued before each DELETE; add an assertion that one bypass statement precedes each batch.
- `sticky-svc/tests/test_config_failclosed.py`: real assertions against the actual validator messages
  (`dev password`, `sslmode=verify-full`, `INTERNAL_TOKEN`; alias `STICKY_INTERNAL_TOKEN` is valid). It uses
  `pytest.importorskip("app.config")`, so it silently skips where pydantic is absent: make CI fail on skip for this file.
- `telemetry-svc` validator uses `re.fullmatch` (rejects a trailing newline) and `.env.prod` has `ROLLUP_TIMEZONE=UTC`,
  so startup is unaffected.
- `scripts/check-prod-compose-env.py` ran here: PASS (ws-gateway and auth-svc `TB_ENV=production`). It checks only those two
  services; the other Rust services using `bliss-redis` rely on the shared `env_file` carrying `TB_ENV` (true in
  `.env.prod:181`).

## Items not reviewed
`go.mod`/`go.sum`, `requirements*.txt`, `package-lock.json`, `Cargo.lock` version bumps, `docker/toolchain` build, and
`overload.py` (request-id sanitising looked correct, with a matching test) were not examined in depth.
