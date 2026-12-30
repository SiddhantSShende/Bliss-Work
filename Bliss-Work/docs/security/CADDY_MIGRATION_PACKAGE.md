# Caddy non-root migration package (operator-controlled, not applied)

**Audience:** the operator who owns the production TLS edge, and security reviewers. **Purpose:** the procedure to move the production Caddy container from root to a dedicated non-root user without losing ACME state, with backup, validation and rollback. **Nothing in this package has been applied** (as of 2026-12-30 the live container, its volumes and `infra/caddy/Dockerfile` are unchanged by it). Steps marked **[WRITE]** change files, images, volumes or containers; steps marked **[AUTH]** additionally need the owner's explicit approval and a maintenance window. Read-only checks are unmarked.

Path convention: paths are relative to the application directory (`Bliss-Work/Bliss-Work/`); compose commands run from there.

## 0. Status and decision record

- **Status (2026-12-30): Blocked on owner approval and a staging ACME test.** The package was authored on 2026-12-28 (programme phase 10) from evidence gathered in phases 7C and 10; the context, findings and verdict history are in [AXEBOM_SCAN_REMEDIATION.md](AXEBOM_SCAN_REMEDIATION.md) (risk AXR-01).
- **Decision (phase 7B, kept):** grant `CAP_NET_BIND_SERVICE` and run non-root (option a), rather than remapping Caddy's internal listen ports above 1024 (option b). Reasons: option (a) touches two files (Dockerfile + compose) instead of five (compose + four Caddyfile variants), changes no published port, does not affect ACME HTTP-01 or UDP/443, and has the smaller rollback. Option (b) was documented only and not selected; its rollback would also stack on the unrelated `Caddyfile.waf` rollback role described in `docker-compose.prod.yml`.
- **What changed since the package was written (verified in the tree 2026-12-30):** `docker-compose.prod.yml` `caddy:` already carries `cap_drop: [ALL]`, `cap_add: [NET_BIND_SERVICE]` and `security_opt: ["no-new-privileges:true"]` (added 2026-12-29, comment "non-root migration (B3) is separate"; recorded in `SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md`, being consolidated by the security-documentation consolidation into [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) - that file is created by a parallel consolidation and may not exist yet). So §3 row 2 is already done for the compose file; the container still runs as root, now with a reduced capability set and **without** `DAC_OVERRIDE`. `infra/caddy/Dockerfile` still has no `USER` (verified 2026-12-30).
- **Rehearsal (2026-12-29, disposable volumes, offline host; reported in `SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md` B3):** derived image (`FROM` the current caddy-waf image + `adduser` uid 1000 + `USER caddy`) with `cap_drop ALL` + `NET_BIND_SERVICE` + `no-new-privileges`: ran as uid 1000, no "permission denied" lines, listened on 80/443/8088, `caddy reload` as non-root worked, could write `/data`; rollback (chown back to 0:0, old image) restored a running root Caddy. **Not demonstrated:** ACME account/certificate preservation and renewal (no real ACME CA reachable), HTTP/3, TLS on a real name. Those remain the operator checks in §6-§9. The repository Dockerfile was deliberately left unchanged because shipping `USER caddy` without the volume `chown` would break the next deploy.

## 1. Current state (evidence)

- Image: custom build from `infra/caddy/Dockerfile` (`caddy:2.11-alpine` runtime stage, Coraza WAF compiled in via `xcaddy`). The stock base image has **no pre-created non-root user** (checked phase 10 by running `id` and reading `/etc/passwd` in the pinned image: only `root`).
- Production container `task-board-prod-caddy-1` ran as `uid=0(root)` (phase 7C, `docker exec ... id`, 2026-12-28), `Config.User` empty. At that time `CapAdd`/`CapDrop` were null (full default capability set); since 2026-12-29 the compose file drops all and adds `NET_BIND_SERVICE` (takes effect only when the container is recreated - **Unverified** whether production has been recreated since; check `docker inspect --format '{{json .HostConfig.CapDrop}}' task-board-prod-caddy-1`).
- Volumes (phase 7C, 2026-12-28, read-only `ls -lan` agreeing host-side and container-side): named volumes `task-board-prod_caddy_data` -> `/data` and `task-board-prod_caddy_config` -> `/config`. `/data` is `root:root 0755`; `/data/caddy` is `root:root 1777`; everything under `/data/caddy/acme/**` (ACME account tree, Let's Encrypt and ZeroSSL accounts, certificates and keys) is `root:root` `0700`/`0600`; `/config/caddy/autosave.json` is `root:root 0600`. A non-root UID therefore cannot read any existing ACME state or the autosaved config until the volumes are `chown`ed (the permission conflict is directly confirmed; the exact Caddy failure mode - failed start versus fresh ACME registration - was **inferred, not observed**).
- Mounts that are read-only binds and need only world/root readability: `./infra/caddy/Caddyfile.internal` (the mounted Caddyfile; `Caddyfile.waf` is kept on disk as the rollback artefact), `./infra/caddy/coraza`, and the marketing-site directory. Because Caddy runs as root **without** `DAC_OVERRIDE` since 2026-12-29, every bind-mounted path it reads must be world-readable or owned by the process user (pre-deploy check recorded in the same infrastructure report).
- Published ports (`docker-compose.prod.yml`, 2026-12-30): `80:80`, `443:443`, `443:443/udp`, and a private `192.168.30.200:8088:8088` behind the shared proxy. (corrected 2026-12-30: the 2026-12-28 text said Caddy is the only service publishing host ports; `coturn` and `livekit` use `network_mode: host` and the observability services publish `127.0.0.1` ports. Caddy is still the only TLS terminator for the public domain.) All four Caddyfile variants set `protocols h1`, so UDP/443 (HTTP/3) is intentionally not served today.
- Healthcheck: `wget -q -O /dev/null http://127.0.0.1:2019/config/` (admin API, container-internal only), `interval 10s, timeout 5s, retries 5, start_period 10s`. It exists because a deploy once reported success while the edge crash-looped on an unparseable Caddyfile.

## 2. Target state

- A dedicated non-root user created in `infra/caddy/Dockerfile` (none exists to reuse): `caddy:caddy`, UID/GID **1000:1000** (free in the stock image).
- `CAP_NET_BIND_SERVICE` kept in compose (`cap_drop: [ALL]`, `cap_add: [NET_BIND_SERVICE]` - already present, see §0) so the non-root process can bind 80/443.
- `/data` and `/config` volumes owned `1000:1000`.
- Binding ports 80/443 via a capability was chosen over a port remap because Caddy's ports are the internet-facing ones (a remap changes the host/DNS-facing port story, unlike the internal nginx upstream, which was moved to 8080 - see [AXEBOM_SCAN_REMEDIATION.md](AXEBOM_SCAN_REMEDIATION.md) AX-C5).

## 3. Exact files and volumes affected

| Path | Change | State 2026-12-30 |
|---|---|---|
| `infra/caddy/Dockerfile` | add `RUN addgroup -g 1000 caddy && adduser -D -u 1000 -G caddy caddy` and `USER caddy` after the binary-replace step | not done **[WRITE]** |
| `docker-compose.prod.yml` (`caddy:`) | `cap_drop: [ALL]`, `cap_add: [NET_BIND_SERVICE]` | already present |
| volume `task-board-prod_caddy_data` (`/data`) | `chown -R 1000:1000` | not done **[AUTH]** |
| volume `task-board-prod_caddy_config` (`/config`) | `chown -R 1000:1000` | not done **[AUTH]** |

Confirm the exact mount names before the window: `docker inspect task-board-prod-caddy-1 --format '{{json .Mounts}}'`. No Caddyfile (`Caddyfile`, `Caddyfile.internal`, `Caddyfile.waf`, `Caddyfile.internal.proposed`) needs to change - none references a UID/GID or privileged path.

## 4. Backup (before touching anything live) **[AUTH]**

1. `docker run --rm -v <data-volume>:/data -v $(pwd)/caddy-backup:/backup alpine tar czf /backup/caddy-data-$(date +%Y%m%d-%H%M).tgz -C / data`
2. `docker run --rm -v <config-volume>:/config -v $(pwd)/caddy-backup:/backup alpine tar czf /backup/caddy-config-$(date +%Y%m%d-%H%M).tgz -C / config`
3. Verify both archives extract cleanly into a scratch directory (`tar tzf` at minimum; extract-and-diff is better).
4. Keep both archives and the pre-migration image digest until the new container has survived one real ACME renewal (§8). Do not store the archives anywhere that is committed: they contain the ACME account key and certificate private keys.

## 5. Cutover **[AUTH]** (maintenance window; this is a user-visible outage of every public domain served)

```bash
# 1. Stop only caddy (accept the outage: it is the TLS terminator)
docker compose -f docker-compose.prod.yml stop caddy

# 2. Chown the volumes to the target UID/GID from a throwaway root container
#    (never chown by exec'ing into the running app container)
docker run --rm -v <data-volume>:/data alpine chown -R 1000:1000 /data
docker run --rm -v <config-volume>:/config alpine chown -R 1000:1000 /config

# 3. Rebuild the image with the Dockerfile change from §3
docker compose -f docker-compose.prod.yml build caddy

# 4. Recreate (not restart: image and security options changed)
docker compose -f docker-compose.prod.yml up -d --no-deps caddy
```

The `chown` (step 2) must complete before the non-root container starts, and the Dockerfile change must never be deployed (including by a routine `make prod-deploy` that rebuilds `caddy`) before the `chown`: a non-root Caddy on root-owned `0700` ACME state cannot read it. Do the `chown` first so the running root container never has to downgrade in place. Size the window: the stop/chown/build/up sequence is typically under a minute on this host when cached, but the `addgroup/adduser/USER` layers sit after the `xcaddy` stage in the final image; run a `docker build` dry run beforehand, outside the window, to get real timing, and budget minutes if the layer invalidates the `xcaddy` build.

## 6. ACME certificate preservation

- Caddy's ACME state (account key, certificate, chain, private key) lives under `/data/caddy`. If the `chown` in §5 step 2 completes before the new container starts, Caddy reuses the existing certificates and account; it does not repeat HTTP-01 validation on a restart while the certificate is valid and the key readable.
- After cutover compare the certificate serial before and after: `docker exec <new-container> cat /data/caddy/acme/<ca-directory>/<domain>/<domain>.crt` piped to `openssl x509 -noout -serial` (path varies with the configured CA). An identical serial proves no re-issuance happened. Do not print key material.

## 7. Startup validation

After `up -d` in §5 step 4:

1. `docker exec <new-container> id` must report `uid=1000(caddy) gid=1000(caddy)`.
2. `docker logs <new-container>`: Caddy loads the existing config with no `permission denied` on `/data` or `/config`. A permission error means the `chown` missed a subpath: re-run the `chown` and recreate; do not change ownership back to root as a "fix".
3. `curl -v https://<one real domain>/healthz` (or any known-good endpoint) from outside the host: TLS terminates and the reverse proxy to `nginx:8080` and the services still routes.
4. The compose healthcheck (§1) goes healthy within `start_period`/`retries`; trust it over a manual check.

## 8. Certificate renewal validation

- Do not wait for a natural 60-90 day renewal to learn whether this works.
  - `docker exec <new-container> caddy reload --config /etc/caddy/Caddyfile` confirms a config reload works non-root.
  - To test renewal without waiting, run a **non-production** Caddy built from the same non-root Dockerfile against the ACME **staging** CA (or a throwaway low-TTL domain) and confirm an HTTP-01 challenge completes end to end there before trusting production's certificate to expire into the new setup unattended. (This is the evidence the 2026-12-29 offline rehearsal could not provide.)
- Record the production certificate's `NotAfter` (`openssl x509 -noout -enddate`) at cutover and check `docker logs` around that date for a renewal line.

## 9. HTTP-01 and HTTP/3 validation

- **HTTP-01:** challenges arrive on port 80, exactly the port `CAP_NET_BIND_SERVICE` preserves; validation is §7 step 3 plus §8. If `cap_add` is wrong or dropped by a later compose edit, the failure is Caddy failing to bind `:80` at start - loud in `docker logs`, not silent.
- **HTTP/3:** the same capability covers the UDP side of a privileged port. **Not applicable today:** every Caddyfile variant sets `protocols h1`, so no `alt-svc` h3 advertisement is expected and UDP/443 is not served; if HTTP/3 is ever enabled, validate with a real HTTP/3-capable client (`curl --http3`; `openssl s_client` is TCP only) and treat a missing `alt-svc` header as the first red flag.

## 10. Rollback **[AUTH]**

```bash
# If startup validation (§7) fails:
docker compose -f docker-compose.prod.yml stop caddy
# revert ONLY the Dockerfile USER/adduser change (keep the compose hardening unless it is itself the cause)
git checkout <pre-migration-commit> -- infra/caddy/Dockerfile
docker compose -f docker-compose.prod.yml build caddy
# chown volumes BACK to root BEFORE starting: the old image expects root-owned files,
# and root without DAC_OVERRIDE cannot read files owned by uid 1000 with mode 0700
docker run --rm -v <data-volume>:/data alpine chown -R 0:0 /data
docker run --rm -v <config-volume>:/config alpine chown -R 0:0 /config
docker compose -f docker-compose.prod.yml up -d --no-deps caddy
```

(corrected 2026-12-30: the 2026-12-28 text reverted `docker-compose.prod.yml` as well; since that file now also carries the unrelated 2026-12-29 capability hardening, revert it only if the hardening is the cause, and note that root without `DAC_OVERRIDE` requires the `chown` back to `0:0` before the old image can start.) Keep the pre-migration image tag/digest reachable (do not prune it) until the new setup has survived the renewal check in §8; the rollback assumes the old image can be rebuilt byte-identically, which depends on the base-image digest still being available. The compose file's in-file rollback (`image: caddy:2.8-alpine@sha256:...` plus the plain Caddyfile) remains the emergency fallback for an unparseable-config outage and is unrelated to this migration.

## 11. Maintenance-window requirements

- Caddy is the only TLS terminator for the public domain, so this is a full outage of every public domain for the duration of §5, not a rolling change.
- Explicit operator approval is required before any step in §5 touches the live volumes or the live container. This document is the supporting material for that approval request, not the approval.

## Known limitations

- Failure mode under a permission-denied read of `autosave.json` or the ACME account tree was inferred from permission bits, not observed; test it on a non-production instance.
- ACME renewal, HTTP/3 and real-name TLS were never exercised under the non-root user (the only rehearsal ran offline on disposable volumes).
- Whether the production container has been recreated since the 2026-12-29 compose hardening is **Unverified** from this tree.

## Related documentation

- [AXEBOM_SCAN_REMEDIATION.md](AXEBOM_SCAN_REMEDIATION.md) - programme record, risk AXR-01 and the phase 7B/7C evidence behind this package.
- [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) and [SECURITY_RISK_REGISTER.md](SECURITY_RISK_REGISTER.md) - 2026-12-29 programme and register (created by a parallel consolidation; may not exist yet).
- `docker-compose.prod.yml` (`caddy:` block, healthcheck, rollback comment), `infra/caddy/Dockerfile`, `infra/caddy/Caddyfile*`.
- **Former document:** `docs/security/AXEBOM_PHASE_10_CADDY_MIGRATION_PACKAGE_2026-12-28.md` (git-root `docs/`, i.e. outside the application directory; staged but never committed). Recovery: `~/markdown-cleanup-backup-20261230-pass4.tar.gz`.

**Last verified:** 2026-12-30 against the working tree (`infra/caddy/Dockerfile`, `docker-compose.prod.yml` caddy block, Caddyfile `protocols`, HEAD `275ae9a5`). Production state (`docker inspect`, volume ownership) was **not** re-read on this date.
