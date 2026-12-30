# Security Final Residual Blockers — 2026-12-29 (r2)

Nothing here can be closed by more work inside this repository without an owner/operator action. Items keep their ledger status (BLOCKED_EXTERNAL or OPEN).

| # | Item | Exact action required | Evidence |
|---|---|---|---|
| B1 | None of the security changes is committed, pushed or deployed (but see the correction below) | Review the working tree, approve commit/push. **Pushing to `Prod-Sid` auto-deploys**; prod-deploy is single-tag | all reports |
| B2 | nginx 80→8080 + all four Caddyfiles | Deploy nginx and Caddy together in one window (`make prod-deploy` recreates nginx then Caddy: expect a 502 gap of the nginx health-gate time; `make web-release` alone would break the edge). Rollback = revert default.conf **and** the Caddyfiles (the `.waf` rollback file is also 8080) | Phase B report |
| B3 | Stateful/edge hardening takes effect only on recreate (redis, postgres, nginx, caddy, kafka, coturn, livekit, clamav) | Operator recreates in a window; pre-checks: Caddy bind-mount readability (no DAC_OVERRIDE), kafka/redis/postgres volume ownership unchanged, never start Kafka against an empty volume | Phase C report |
| B4 | Caddy non-root | Approve the Phase 10 migration package; run in staging with an ACME staging CA first (renewal untested) | Phase C report |
| B5 | messaging-svc migrations 0046/0047 (NEW-14) and the stale Rust checksum fixture (NEW-06) | `SELECT filename, checksum FROM schema_migrations WHERE filename IN ('0046_ext_mail.sql','0047_ext_mail_hardening.sql')` in the production `messagingdb` vs the Go migrator's checksum of the tree files; decide on billing 0014; then regenerate the fixture | Phase G report |
| B6 | NEW-05 late payment after organisation deletion | Owner decides: ledger the payment (finance refund trail) or not; then fix test or code | Phase G report |
| B7 | css-what/domutils; pillow; chrono; ttf-parser | upstream: react-native-svg → css-select ≥7, or an ESM-capable Jest/Metro setup; pillow/chrono/ttf-parser: a release | Phase D report |
| B8 | Expired load-test JWTs in history | approve a `git filter-repo` rewrite + force-push of 48 refs, or accept | Phase G report |
| B9 | Android: F-11/F-12/F-13 device tests; F-14 R8 release build; F-16 Expo OTA code-signing certificate | device/EAS access; owner certificate | Phase F2 report |
| B10 | Rust ws-gateway `?token=` (F-4) | port the WS ticket scheme before ever deploying the Rust gateway | Phase F report |
| B11 | apt/apk version pinning (≈62 rows) | owner policy decision | Phase C report |
| B12 | cadvisor host mounts; `media_blobs` shared RW with recording egress; shell-less exporters without healthchecks | owner decisions/design | Phase C report |
| B13 | DAST, E2E, load, device, ~250 service-level Rust PG tests, Rust images, dev compose end-to-end | a staging environment and a build host | final test results |
| B14 | 10,286 dropped AxeBOM findings; Objective-C analyzer; cargo audit/deny | uncapped re-scan; tools on a build host | coverage report |
| B15 | Host capacity | the VM restarted under combined docker/cargo load; keep one heavy job at a time; do not lower the cargo memory guard | Phase C/H notes |


## Added in the final review round
**Correction (final review A, F-2):** "nothing is committed or pushed" applies to the *security remediation changes in this document set*. HEAD `ca59f85c` ("chore: retire the blisswork.rnrtechs.com and communication.rnrtechs.com domains", made by a separate session before these reports) **is on `origin/Prod-Sid`** (contains in `git branch -r --contains`). It touches the four Caddyfiles, `infra/deploy/targets.conf`, legal pages, CI guard scripts and docs. Whether the push auto-deployed it was not checked from this host (no `gh`/CI access); an operator should confirm against the deploy log. The working-tree security changes are all still uncommitted and unpushed.

| # | Item | Operator action |
|---|---|---|
| B16 | **nginx 80→8080 and Caddy must be recreated together.** All four Caddyfiles point at `nginx:8080`, but the *running* Caddy still has port 80 loaded and its `Caddyfile.internal` is bind-mounted from the live tree, so any Caddy restart/reload before nginx is recreated, or any nginx recreate before Caddy (`make web-release` at `Makefile:~1821` recreates nginx only; the deploy path recreates nginx well before `deploy_caddy`), returns 502 for the web app and /downloads. The nginx healthcheck only checks that `index.html` exists, not the listener. (final review B, F-1) | Do the cut-over in one maintenance window; do not run `make web-release` or restart Caddy until both are done; consider a listener-based nginx healthcheck. |
| B17 | The first deploy recreates postgres, redis, kafka, caddy, coturn and livekit; live calls drop. coturn/livekit hardening was not tested under host networking. (F-4) | Schedule off-hours; test coturn/livekit on staging first. |
| B18 | `COPY` without `--chown` in the Rust Dockerfiles leaves `/migrations` readable by uid 10001 only if the build checkout's umask allows (0600 files would not be). Not built. (F-3) | Build one Rust image in CI and run it; or use `COPY --chmod=a+rX` (needs BuildKit). |
| B19 | `IntentTrust.kt` and several new test files are **untracked**: a commit that omits them breaks the Android build. Chat tokens bind kind+id only, no expiry. (F-5) | `git add` all untracked source files when committing; decide on token expiry. |
| B20 | `http://` attachment links now fail by design (https-only) and a wrongly recorded attachment size can cause a false TOO_LARGE. (F-6) | Product decision / device test. |
| B21 | `Jenkinsfile` lost ~330 comment lines with no functional change and trailing whitespace remains; the removal is unexplained. (F-7) | Review the diff; restore the comments if not intended. |
