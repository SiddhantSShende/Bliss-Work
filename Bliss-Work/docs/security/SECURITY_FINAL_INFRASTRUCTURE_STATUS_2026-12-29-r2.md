# Security Final Infrastructure Status — 2026-12-29 (r2)

**Correction (final review A, F-2):** "nothing is committed or pushed" applies to the *security remediation changes in this document set*. HEAD `ca59f85c` ("chore: retire the blisswork.rnrtechs.com and communication.rnrtechs.com domains", made by a separate session before these reports) **is on `origin/Prod-Sid`** (contains in `git branch -r --contains`). It touches the four Caddyfiles, `infra/deploy/targets.conf`, legal pages, CI guard scripts and docs. Whether the push auto-deployed it was not checked from this host (no `gh`/CI access); an operator should confirm against the deploy log. The working-tree security changes are all still uncommitted and unpushed.

**All items are working-tree changes verified in disposable containers. None is deployed.** The running production containers were recreated by a VM restart from the *existing* images/config; they carry none of these settings.

| Area | Change (file) | Verification level |
|---|---|---|
| App tier (14 services) `no-new-privileges` | `docker-compose.prod.yml` x-svc-defaults + doc-converter | disposable: all 14 images start identically; real LibreOffice conversion; the old "EPERM" claim did not reproduce on Docker 29.1.3 / kernel 7.0 |
| Stateful/edge least privilege (redis, postgres, nginx, caddy, kafka, coturn, livekit, clamav) | `cap_drop: ALL` + minimal `cap_add` + nnp in `docker-compose.prod.yml` | disposable per service (redis/postgres/clamav find the minimal set by removal; coturn needs NET_BIND_SERVICE because the binary has a file capability). Caddy as root without DAC_OVERRIDE must be able to read its bind mounts |
| Observability (10 services) | cap_drop ALL + nnp; 7 readiness healthchecks; 9 images digest-pinned | disposable project: healthy; kafka-exporter unhealthy when Kafka stops |
| nginx 80→8080 + Caddy upstream | `infra/nginx/default.conf`, 4 Caddyfiles, Makefile verify | Makefile snippet executed against the real config; Caddy→nginx:8080 routes pass; **production cut-over needs both recreated in one window (502 gap)**; rollback also needs the Caddyfiles reverted (`Caddyfile.waf` is itself 8080 now) |
| Dockerfiles | `COPY --chown` removed (13 images built+started; 12 Rust images only edited); `apps/web` docroot root-owned (rebuilt, uid 101, 200); pip pinned in Python images; `USER` for postgres (verified on volume copies) and toolchain | as stated |
| Caddy non-root | **not changed in the repo** | migration rehearsed on disposable volumes (uid 1000, 80/443/8088 with NET_BIND_SERVICE, reload, rollback); ACME/renewal untested; owner approval + staging needed |
| Dev/test compose | cap_drop / nnp / healthchecks | resolved model only (FIXED_NOT_TESTED); an overlay duplicate-key regression was found and fixed |
| Compose guard | `scripts/check-prod-compose-env.py` (hermetic: TB_ENV=production reaches ws-gateway and auth-svc; no REDIS_TLS_SKIP_VERIFY) | PASS + negative control |

Not hardened / still open: cadvisor (host mounts by design), one-shot kafka-init/web-builder, profile-only nats*/livekit-egress, `media_blobs` volume read-write shared with the recording egress (profile `recording`), otel-collector / redis-exporter / postgres-exporter without healthchecks (shell-less images), apt/apk pinning (owner policy), `ios_backup`, `debug.keystore`, R8, Expo OTA signing.
Host: the VM restarted during this work with MemTotal 24→19 GB and no swap; the safety guard in `cargo.sh` (12 GiB available) is kept and was never lowered.
