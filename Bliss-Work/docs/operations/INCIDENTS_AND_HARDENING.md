# Incidents and hardening register

## Purpose
One place for the production incidents of November 2026, what an operator must never do again, and the hardening
work that came out of them (Kafka persistence, backups, Caddy ACME, credential handling, workload isolation).
Memory, balloon and VM-monitor material is in [memory-reservations.md](./memory-reservations.md).

## Scope
Production VM `Blisswork-prod` (compose project `task-board-prod`, checkout
`/home/blisswork/projects/Bliss-Work/Bliss-Work`). Evidence labels follow the repo vocabulary
(Implemented / verified, Implemented / unverified, Deployed, Proposed, Not implemented, **Blocked**, **Unknown**).
Governance and owner decisions are not covered here (see [OWNER_GOVERNANCE.md](./OWNER_GOVERNANCE.md)).
General deploy/operations context: [DEPLOYMENT_AND_INFRASTRUCTURE.md](./DEPLOYMENT_AND_INFRASTRUCTURE.md),
[../DEPLOY.md](../DEPLOY.md), [../BACKUPS.md](../BACKUPS.md), [../OPERATIONS.md](../OPERATIONS.md).

## 1. Incident register

| Date (UTC) | Incident | Impact | Root cause | Fix / current status | Residual risk |
|---|---|---|---|---|---|
| 2026-11-20 | Kafka down 04:50:46-06:02:43 (1 h 12 min); consumers log `[Errno -3] Temporary failure in name resolution` for `kafka:9092` | Every Kafka client lost the broker (integrations-svc, email-worker, task/telemetry/sticky-svc, auth-svc-2; Go consumers also rejoined 06:03:22). Outbox publishers could not publish; ~20k `NodeNotReadyError` lines/hour/consumer | Root filesystem hit 100% (~04:50) from Rust build output in `rust-services/target` (29-37 GB) built **on the prod host**. Kafka could not write its checkpoint (`No space left on device`), exited; Docker's auto-restart failed (`failed to mount ... no space left on device`), leaving the container stopped, no network endpoint, `kafka` alias unresolvable. `docker ps` kept showing `Up ... (healthy)` | Freed disk (`cargo clean` via `rust-services/tools/dev/cargo.sh`, 30.2 GiB, disk 95% -> 64%), `docker start` of the **existing** container; all consumers rejoined unaided. **Implemented / verified** (recovery); persistence hazard fixed later, see 2026-11-25/26 | Disk refills if builds continue on prod; single node, RF=1, `restart: unless-stopped` leaves it down after a failed restart; consumer lag/offset advance, email idempotency and outbox drain were **not verified** at the time; consumer `/readyz` returned 200 while the broker was unreachable (observed, not known fixed) |
| 2026-11-20 (found) / fixed 2026-11-26 | Kafka data not on a volume | Latent: all topics, offsets, groups lived in the container writable layer (`/tmp/kafka-logs`, 388 MB); the `kafkadata` volume at `/var/lib/kafka/data` was **0 B**. Any container recreate would have destroyed them | Image default log dir; volume mounted but unused | `KAFKA_LOG_DIRS=/var/lib/kafka/data` + pinned `CLUSTER_ID` in `docker-compose.prod.yml` (verified present in the tree 2026-12-04); offline migration, §2. **Implemented / verified** on prod 2026-11-26 (topic ids, 173 partitions, offsets; survived a VM reboot and a `docker restart`) | Kafka is still not backed up (§3); a consistent copy needs the broker stopped |
| 2026-11-25 11:10 | auth-svc-1 and billing-svc-1 crashed at boot (`UniqueViolationError ... pg_type_typname_nsp_index`; `DuplicateColumnError support_donations.payment_provider`), migration 0035 | One restart each, no data loss | The boot-time migration advisory lock never locked anything in six Python services (see §6.3) | Lock fix in six `app/db.py` files + auth-svc regression test. **Implemented / unverified on prod: source/working tree only, not deployed** | Other five services have only a scripted check, no committed regression test; boots with unapplied migrations now run in one transaction |
| 2026-11-25 11:56-12:04 | Edge stall: `query:settings:*` failing after ~30 s, `/auth/*`, tasks, sticky, ws 503s | ~8 min of 18-64 s hangs ending at the client's 30 s abort | Caddy process starved by its cgroup caps (committed compose 0.5 CPU / 128 MiB): cannot complete its own `dynamic a` upstream lookups (§6.1). High confidence for mechanism (reproduced in sandbox); the traffic burst that tipped it over is **Unknown** | Caps were later removed fleet-wide on 2026-11-26 (doc-converter kept), see [memory-reservations.md](./memory-reservations.md). No Caddy config change. The 2 CPU/1024M Caddy proposal in §6.1 is **Proposed, not applied** | No per-container metrics (no cAdvisor/Prometheus in prod), so the next occurrence is again unattributable |
| 2026-11-25 | Desktop `/auth/refresh` 401, auth-svc `code: "unknown"`, `source: body` (x3) | Affected desktop users forced to sign in | Token mirror on disk was not bound to an origin; desktop `PROD_ORIGIN` flipped across builds on 2026-11-25 (see §6.2) | Origin-bound mirror + shape check + rejection log line in `apps/desktop`, `packages/app`. **Implemented / unverified (unit tests only), not deployed** | Origin theory is an **inference** (no client capture); users already holding a foreign legacy token still get one `unknown` |
| 2026-11-26 06:07-06:12, 10:06, 10:08 | Hypervisor balloon shrank the VM (38.7 -> ~13-14 GiB in ~90 min); kernel OOM-killed Kafka's JVM (06:07:30, 06:12:14, 10:06:17) and `clamd` (10:08:14); load reached 117-163; VM powered off and on at 06:15:59 | Kafka, Postgres, Redis recovered without data loss; ClamAV left unhealthy inside a running container (external-mail attachments fail closed) | Balloon reclaim 0.3-0.6 GiB/min on a no-swap VM with caps removed, plus another session's Rust build and a 20 GB RAM-backed `/tmp` | Monitor, reservations, `oom_score_adj`, balloon-floor recommendation: [memory-reservations.md](./memory-reservations.md). Balloon floor is a **Proposed** request to the infrastructure owner | No reservation prevents an OOM kill; only a balloon floor and moving builds off the VM do |

### What an operator must never do again
1. **Never start Kafka against an empty `kafkadata` volume.** The image's `setup` step would format a brand-new
   cluster (same pinned cluster id, no topics) and the platform silently loses all history. Check the volume has data first.
2. **Kafka data lives on the `kafkadata` volume** (`KAFKA_LOG_DIRS=/var/lib/kafka/data`); `CLUSTER_ID` must stay pinned
   to the value in `docker-compose.prod.yml` (a mismatch makes the broker refuse to start). Never `docker rm` / `--force-recreate`
   the Kafka container or remove the volume without the procedure in §2; never copy a *running* broker's log files.
3. **Never build or test on the production host** (no `cargo`, `docker build`, `npm ci`, scratch databases, test suites). The 2026-11-20
   outage (disk) and the 2026-11-26 OOM kills (memory) were both caused by this. See §8.
4. **Never trust `docker ps` for Kafka.** It showed `Up (healthy)` for a dead container. Check `docker inspect` `State.Running`
   and an empty `IPAddress`/`EndpointID`, or probe the endpoint.
5. **Never add per-container CPU/memory caps as the fix for memory pressure** (policy: the VM is the boundary; `doc-converter` keeps
   its sandbox limits). Equally, never cap Caddy tightly: 0.5 CPU / 128 MiB is what stalled the edge.
6. **Never copy `.env` / `.env.prod` into scratch directories or print them** (`cat`, `env`, `printenv`); never paste secret values into
   agent sessions (§7).
7. **Never `cp`/`sed -i` over a single-file bind mount** such as `infra/caddy/Caddyfile.internal`: the container keeps the old inode (§5).
8. **Do not run `docker builder prune` with `--volumes`** or touch Docker volumes while freeing disk.
9. **Do not recreate services without the same compose file set, overlays and `IMAGE_TAG` as the last deploy** (`.deploy/last-good`,
   `.deploy/rust-active`; see §2 step 7). Recreate only the one service (`--no-deps`), never the whole stack, and never Kafka without §2.

## 2. Kafka persistence migration (2026-11-25/26)

### Problem and change
Single-broker KRaft Kafka (`apache/kafka:3.9.0`, node id 1, listeners `PLAINTEXT://:9092`, `CONTROLLER://:9093`,
`KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://kafka:9092`) wrote its log dir, including the KRaft metadata log
(`__cluster_metadata-0`), to `/tmp/kafka-logs` in the writable layer. `docker-compose.prod.yml` `kafka` service now sets:

| Variable | Value | Why |
|---|---|---|
| `KAFKA_LOG_DIRS` | `/var/lib/kafka/data` | log dir and KRaft metadata on the `task-board-prod_kafkadata` volume |
| `CLUSTER_ID` | `5L6g3nShT-eMCtK--X86sw` (image default; what `meta.properties` was formatted with) | pinned; mismatch = broker refuses to start |

Reservation for this service is 1168M with `oom_score_adj: -300` (see [memory-reservations.md](./memory-reservations.md)).

### Procedure used (offline, consistent) - reuse for any future volume move [WRITE throughout]
1. Record topics, partition start/end offsets, consumer groups (`kafka-topics.sh`, `kafka-get-offsets.sh --time -1/-2`, `kafka-consumer-groups.sh`).
2. `docker stop -t 120 task-board-prod-kafka-1` (clean stop, exit 143). Copying a live broker's files is NOT safe.
3. `docker cp task-board-prod-kafka-1:/tmp/kafka-logs/. - > kafka-logs-clean-stop.tar`; `sha256sum` it.
4. Extract into the volume as root with numeric ownership (uid/gid 1000 = `appuser`): `tar -xpf - --numeric-owner -C /data` in a throwaway
   container mounting `task-board-prod_kafkadata`; refuse if `/data` is not empty.
5. Compare a per-file sha256 manifest of the tarball against the volume (1037 files, identical).
6. `docker commit` the stopped container to `task-board-archive/kafka-premigration:20261125` (compose removes the old container on recreate).
7. Recreate only Kafka: `docker compose ... up -d --no-build --no-deps kafka` with the same file set and `IMAGE_TAG` as the last deploy
   (`.deploy/last-good`, `.deploy/rust-active`).
8. Verify: log says `Log directory /var/lib/kafka/data is already formatted`; 12 topics with unchanged topic ids; start offsets identical;
   every end offset >= pre-stop; groups rejoin.

### Verification results (2026-11-26, **Implemented / verified** on prod)
Same topic ids, 173 partitions, start offsets identical, no end offset decreased. Survived an unplanned clean VM reboot (2026-11-26 04:42) and a later
controlled `docker restart` with no loss. (Note: the 2026-11-26 balloon incident later OOM-killed the broker JVM three times; the incident notes record no Kafka data loss.)

### Rollback / restore [WRITE]
Evidence and backups: `/home/blisswork/backups/resource-limits-2026-11-25/kafka/` (tarball + sha256, per-file manifests, before/after offsets and topic descriptions).
1. `docker stop task-board-prod-kafka-1`
2. `sha256sum -c kafka-logs-clean-stop.tar.sha256`
3. Empty the volume only if you intend to replace it, then
   `docker run --rm -i --user root --entrypoint sh -v task-board-prod_kafkadata:/data apache/kafka:3.9.0 -c 'tar -xpf - --numeric-owner -C /data' < kafka-logs-clean-stop.tar`
4. `docker start task-board-prod-kafka-1`

The same files are in the retained image `task-board-archive/kafka-premigration:20261125` (`/tmp/kafka-logs`). Restoring the 2026-11-25 snapshot
**discards everything produced after it**.

### Kafka incident runbook distilled from the 2026-11-20 outage
- On name-resolution errors in consumers, first `docker inspect <kafka>`: empty `IPAddress`/`EndpointID` means the broker lost its network endpoint; do not touch consumers.
- After a restart, compare consumer-group offsets (`kafka-consumer-groups --describe`, needs exec into the Kafka container) and confirm outbox backlogs drain without dead-lettering.
- At-least-once semantics: messages consumed but not committed before a crash may be redelivered; downstream idempotency (notably email-worker) was never examined.
- Recommendations from that incident that remain **Not implemented / unknown** (verify before relying on them): disk alerts at 80/90/95% and free-inode alert;
  `cargo clean`/`cargo sweep` policy with `target/` capped at 10 GB and `CARGO_INCREMENTAL=0`; weekly `docker builder prune --filter until=168h` (never `--volumes`);
  Docker `json-file` `max-size`/`max-file` and journald `SystemMaxUse=1G`; broker-aware consumer readiness (fail `/readyz` when no partitions assigned or last fetch stale);
  lag and group-member-count alerts; bounded reconnect backoff/log throttling in clients; Kafka monitored via `State.Running` or a TCP/metadata probe from outside.
- Disk state on 2026-11-20 after cleanup: 61 GB used of 96 GB (64%); other consumers: Docker images 37.3 GB (26.2 GB reclaimable), build cache 24.5 GB, volumes 7.6 GB (not touched), journals 3.0 GB, `/var/log` 3.3 GB.

## 3. Backup and restore audit (2026-11-26)

**Headline: this VM has no scheduled backup of anything.** The repo's backup scripts could not have worked on it as written; they are now fixed and
proven end to end in a test run, but **nothing is scheduled** until the owner decides the open questions below. Production scheduling was not changed.
Status of the fixes: **Implemented / verified in a test run**, uncommitted at the time of the audit, **not installed on prod**.

### 3.1 Why the timers are not installed
- `infra/systemd/` ships `blisswork-backup.{service,timer}` and `blisswork-restore-test.{service,timer}`, installed (per `infra/systemd/README.md`) on **a different host** ("the production VPS", 2026-08-06): checkout `/home/ubuntu/BlissWork/Bliss-Work`, snap Docker, key under `/home/ubuntu/`.
- This VM never got them: `systemctl list-unit-files 'blisswork*'` empty, no cron, none of the referenced paths exist. Copying the units verbatim would install failing timers. If the original host is alive, its timers protect *its* data only.
- **None** of the other `blisswork-*` maintenance timers are installed here either (gc-attachments, org-purge, prune-event-tables, redact-expired-secrets, refresh-token-prune, telemetry-prune/rollup, billing-*, media-disk). Whether their effects are achieved some other way is **Unknown**.

### 3.2 Defects found by running the scripts (fixed in the working tree)
| # | Defect | Effect | Fix |
|---|---|---|---|
| 1 | `scripts/lib/compose-job.sh` ran `docker compose` without `--env-file .env/.env.prod`; prod compose has required `${VAR:?}` vars | every compose call failed, so `backup-db.sh` and 15 other maintenance scripts could not run | `compose()` passes `.env` and `.env.prod` when present (same order as the Makefile) |
| 2 | `restore-test.sh` probed the scratch Postgres over the unix socket; the official image runs a socket-only init server first | first `createdb` died ("database system is shutting down") | probe `-h 127.0.0.1` |
| 3 | Backups omitted **roles**; dumps reference them (`OWNER TO auth_user`) | restore into a fresh cluster fails at the first ownership statement | `backup-db.sh` writes `globals-<ts>.sql.enc` (`pg_dumpall --globals-only`, encrypted, verified); `restore-test.sh` restores it first (placeholder NOLOGIN roles for older sets) |
| 4 | Units hard-code the other host's paths | fail on install | `infra/systemd/install-backup-timers.sh` renders host-correct units |
| 5 | `backup-offsite.sh` defaults `OFFSITE_REQUIRED=1`, no `BACKUP_REMOTE` configured | offsite step fails after local backup succeeds, failing the unit | installer requires explicit `--offsite-remote` or `--local-only` |

### 3.3 What existed on the host at audit time (2026-11-26)
| Item | State |
|---|---|
| Scheduled backups | **none** |
| `/var/backups/blisswork` | root:700; only a 2 KB cluster-globals dump from a one-off recovery on 2026-10-27 |
| `/etc/blisswork-backup.env`, backup key file | **missing** |
| WAL archiving / PITR | **off** (`archive_mode=off`, `wal_level=replica`); `infra/postgres/pgbackrest.conf` exists, not applied. (The setup guide `infra/postgres/PGBACKREST-SETUP.md` cited by the audit is not in the tree: it was merged into [../BACKUPS.md](../BACKUPS.md) on 2026-11-26, checked 2026-12-05) |
| Offsite target | **none configured** |
| Last manual backup | `/home/blisswork/rnr-backups/dst-20261125T094737Z/`, taken 2026-11-25 09:47Z by the RNR migration session: 9 databases (`pg_dump` custom) + `globals.sql`; SHA-256 manifest verified OK; live-vs-restored table counts equal for all 9 (files re-compared, restore not redone). **Plaintext, 0600, in a home directory, one-off, not offsite** |

### 3.4 End-to-end verification (2026-11-26; Implemented / verified in a throwaway run)
Ran `backup-db.sh` then `restore-test.sh` (harness `/home/blisswork/backups/resource-limits-2026-11-25/backup-verification/run-e2e.sh`). Key was a throwaway held only in process memory; the 256 MB
encrypted test set was deleted afterwards. `backup-db.sh`: 9 databases + globals + media volume, each self-verified (decrypts, looks like pg_dump/tar); sizes authdb 18.8 MB, telemetrydb 83 MB,
messagingdb 2.5 MB, media 162 MB (314 entries). `restore-test.sh` into a disposable scratch Postgres: **PASSED**, 329 tables, ~471k rows (planner estimates), per-database table counts equal to the live
baseline (authdb 35, taskdb 14, messagingdb 116, notificationdb 5, emaildb 3, integrationsdb 11, telemetrydb 124, stickydb 4, billingdb 17). First two attempts failed and exposed defects 2 and 3.
**Not proven:** a backup on a schedule, exact row counts, application-level correctness, a full DR onto a new host.

### 3.5 Coverage audit
| Asset | Protected by | Gap |
|---|---|---|
| PostgreSQL (9 DBs, ~270-280 MB) | `backup-db.sh` logical dumps **once scheduled** | RPO ~24 h; no WAL/PITR |
| Uploaded files (`media_blobs`, 162 MB) | media tar in the same job **once scheduled** | full tar nightly |
| **Redis** (`redisdata`: AOF + RDB) | nothing | holds the replay outbox (7-day TTL) and presence; recoverable from Kafka/Postgres per code comments, but loss is user-visible |
| **Kafka** (`kafkadata`) | nothing; a one-off 26 MB tarball from 2026-11-25 13:06 is stale | consistent copy needs the broker stopped; single broker, RF=1; Postgres outbox is the durable source for events |
| **Critical config** | nothing | `.env` / `.env.prod` and `keys/` (Ed25519 JWT pair) are gitignored and unbacked-up. **`DATA_MASTER_PASSPHRASE` / `DATA_MASTER_SALT` unlock the encrypted columns: a database restore without them yields unreadable data.** Also `infra/postgres/certs`, `caddy_data` (ACME account), `livekit.yaml` |

### 3.6 Installation procedure (needs owner authorization; **not run**)
Decisions first: (1) **encryption key** `/etc/blisswork/backup.key` (root:root 0600, >= 32 bytes) with a copy stored **off this host** (lose it and every backup is junk);
(2) destination: `--offsite-remote user@host:/path` (recommended; ciphertext only, no `--delete`) or `--local-only`; (3) retention (default 14 days) and whether to schedule the other maintenance timers.
```bash
# dry run, changes nothing:
infra/systemd/install-backup-timers.sh --offsite-remote backup@HOST:/srv/blisswork --ssh-key /root/.ssh/blisswork-backup
# [WRITE] install (root):
sudo infra/systemd/install-backup-timers.sh --offsite-remote backup@HOST:/srv/blisswork --ssh-key /root/.ssh/blisswork-backup --apply
# [WRITE] prove it once:
sudo systemctl start blisswork-backup.service  && journalctl -u blisswork-backup.service -n 40 --no-pager
sudo systemctl start blisswork-restore-test.service && journalctl -u blisswork-restore-test.service -n 40 --no-pager
```
Schedule: backup 02:30 UTC (+<=5 min jitter), restore-test 03:30 UTC, both `Persistent=true`. The restore test mails on failure (`SMTP_*` in `.env.prod`); that alert path is **unexercised**.
Immediate protection until timers exist: one manual encrypted backup with `BACKUP_ENCRYPTION_KEY=<key> BACKUP_DIR=<dir> scripts/backup-db.sh` (key decision required first).

### 3.7 Restore procedure (as the scripts implement it; only steps 1-2 into a scratch instance and the media listing were exercised)
1. Fresh cluster: compose Postgres init (`infra/postgres/init/01-create-databases.sql`, `02-create-roles.sh`) creates databases and roles on first boot; or apply `globals-<ts>.sql.enc`
   (`openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY -in ... | psql -U <superuser> -d postgres`).
2. Per database: `scripts/restore-db.sh backups/<db>-<ts>.sql.enc <targetdb>`.
3. Media: decrypt `media-<ts>.tar.enc`, untar into the `media_blobs` volume.
4. Restore `.env.prod` and `keys/` from the off-host secret store **before** starting services.

Current state (2026-12-04): consolidated from the 2026-11-26 audit; whether any timer has since been installed was **not re-checked** (no host access). Treat "no scheduled backups" as the last known state.

## 4. Production workload isolation (policy, **Proposed**; no guard rail applied)

### 4.1 Policy
1. The production VM runs production and its monitoring. Nothing else: no compiling, no test suites, no `npm ci`, no scratch databases, no image builds.
2. Application compilation and automated tests run on CI runners or a dedicated dev/build host.
3. Editors/agents attach to prod only to read, deploy a pre-built image, or run the repo's ops scripts.
4. RAM-backed scratch (`/tmp`, `/dev/shm`) is not for caches or build output.

### 4.2 What was running on the prod VM (observed 2026-11-26; all by other Claude sessions of the same login, none by the stack)
| Workload | Cost |
|---|---|
| Rust gate: `docker run --rm --name rtc-rust-gate --cpus 8 --memory 12g ... cargo check/clippy/test -p ws-gateway -p messaging-svc` on `rust:trixie`, `apt-get install` every run (`CARGO_BUILD_JOBS=4`) | allowed up to 12 GiB |
| Earlier Rust test runs (`busy_allen`) at the 06:07 OOM | ~1.6 GiB seen |
| Go `golang:1.26-alpine` containers (`gofmt`, `go build ./...`, `go vet`, `go test` on `services/messaging-svc`), a new random-named container every few minutes | 100-260 MiB each, CPU bursts |
| Scratch Postgres `lifecycle-pg` on private network `lc-net` | ~60 MiB, isolated from prod |
| Node `npm ci` (1,542 packages) into `/tmp/.../scratchpad/js`, vitest, two `npm exec tsx src/index.ts` | ~2 GiB RAM-backed tmpfs |
| Docker volumes `lc-target` 7.3 GB, `lc-cargo`, `lc-rustup`, `lc-gomod`, `rtc-target` | disk only (disk was 24% used) |
| 4-5 VS Code server node processes (150-410 MiB each), ~6 `claude` processes (~300 MiB each) | ~3 GiB |
| `/tmp` is a **20 GB tmpfs** on a VM whose RAM ranged 13-40 GiB | peaked 4.4 GiB used |
| Repo tooling that builds on the host by design: `rust-services/tools/dev/cargo.sh` (default `--memory 10g --cpus 8`), `make prod-build` | up to 10 GiB |

Positive: those sessions already isolated themselves from production data (own Docker network, throwaway Postgres, repo mounted read-only for Rust). The problem is shared RAM/CPU, not data access.

### 4.3 Recommendation
1. GitHub Actions already defines the suites (`.github/workflows/ci.yml`: pytest, `go test -race`, integration, vitest, doc-converter, migration back-compat; `rust-services.yml`: Rust checks). Make a green run on a pushed branch the gate for "tested".
2. Add a dev/build host (separate VM, own memory policy, 16+ vCPU / 32 GiB) holding cargo target dirs, Go module cache, `node_modules`; point developer Docker at it with `docker context create build --docker host=ssh://dev-build`.
3. Jenkins `build-vm` (specified in the `Jenkinsfile` header) becomes the only place images are built; retire `make prod-build` on the prod host in favour of pulling digest-pinned images.
4. CI job `infra-policy.yml` (exists at the git-root `.github/workflows/infra-policy.yml`) runs the resource-policy check, VM monitor tests and Prometheus rule tests on hosted runners.

### 4.4 Interim guard rails (none applied; need a decision)
- Run `scripts/vm-memory-monitor.sh --status` before any build; do not start one unless the level is `ok` and the balloon is not reclaiming (`reclaim > 0` GiB/min).
- `/tmp`: mount with `tmpfs size=2G` or move to disk (`systemctl mask tmp.mount`).
- Optional `dev.slice` with `MemoryHigh` so non-production work is reclaimed first (limits dev work, not production).
- No copies of `.env`/`.env.prod` in scratch directories.

### 4.5 Application test validation status (as of 2026-11-26; nothing re-run since)
| Suite | Where defined | Status then |
|---|---|---|
| Go | `ci.yml` `test-go`, `test-go-integration`, `test-go-s3` | **not run** (no runner; `go` not installed on the VM) |
| Python | `ci.yml` `test-python`, `test-python-shared`, `test-integration` | **not run** |
| Rust | `rust-services.yml` (`checks`, `doc-converter`, `shared-crates`, `sticky-relay`) | **not run** |
| Frontend | `ci.yml` `test-js` (vitest) | **not run** |
| Prometheus rules | `infra-policy.yml` `prometheus-rules` (`promtool check/test rules`); tests in `infra/observability/tests/rules/vm_memory_rules.test.yml` | **not run** (promtool unavailable) |
| Compose overlay validation | `infra-policy.yml` `resource-policy` (`scripts/check-resource-policy.py`) | run locally 13/13 then (the memory doc cites 18 checks later); mutation-tested |
| VM monitor fixtures | `infra-policy.yml` `vm-memory-monitor` | run locally 85/85 then (99 later); mutation-tested |

The workflow was written without a runner; its first push may need small fixes (action pins, promtool image tag). Running it needs a commit and push, not authorized then.

## 5. Caddy ACME correction (**Proposed, not applied**)

Running config is `infra/caddy/Caddyfile.internal` (bind-mounted at `/etc/caddy/Caddyfile`); proposal is `infra/caddy/Caddyfile.internal.proposed`. Caddy was not restarted/reloaded.

### Findings (2026-11-26)
1. **TLS for every public name is terminated upstream**, so Caddy never needs its own certificate: `app.blissworknetwork.com` -> shared nginx-proxy `192.168.30.2` (holds the cert) -> Caddy plain `http://:8088`;
   `communication.rnrtechs.com` -> served at a separate address with a valid Let's Encrypt certificate (expiry 2027-02-04), `Via: 1.1 Caddy` (apparently another Caddy; not verifiable from here);
   `blissworknetwork.com` -> shared nginx edge, valid certificate (expiry 2027-02-10).
2. **This Caddy has never obtained a certificate.** `/data` (`caddy_data`) holds only ACME account keys and challenge tokens (since 2026-10-27).
3. **Every start it tries and fails** for `communication.rnrtechs.com` and `blissworknetwork.com`: `tls-alpn-01` (`tls: internal error` / `tls: no application protocol`) and `http-01` (`reader size limit exceeded`: validator gets a web page, not the token). Each is a failed Let's Encrypt validation; repeated restarts risk the failed-validation rate limit (5/hour/hostname/account).
4. Not a storage/permissions problem (`caddy_data` persistent, root-owned 0700, writable).
5. No inbound connection to `:443`/`:80`/`:8088` in a 30 s sample (supportive only; finding 2 is the structural evidence).
6. `ACME_EMAIL` in `.env.prod` is a **placeholder**, so Let's Encrypt notices go nowhere.
7. Historical tokens for `app.blissworknetwork.com`, `blisswork.rnrtechs.com` are leftovers, not in the config.

### Proposed change
Global options only: replace `email {$ACME_EMAIL}` with `auto_https disable_certs` (plus an evidence comment). Validated with the running image (`task-board/caddy-waf:3d28c0ce`, Caddy v2.11.4) in `--network none` containers:
`caddy validate` valid for both files; adapted-JSON delta is exactly `automatic_https = {disable_certificates: true}` on `srv0` and `srv1` and removal of the `apps/tls` ACME block; no route/matcher/header differs.

### Status check 2026-12-04 - **do not apply the proposal file verbatim**
`infra/caddy/Caddyfile.internal` still has `email {$ACME_EMAIL}` (ACME change **not applied** in the tree), but it has since diverged from the proposal: it had then carried a donation-webhook
route block that `.proposed` lacked (that route block was removed with the donation feature on 2026-12-05, and the `/api/billing/*` handle was restored), and `.proposed` carries a log-redaction note. The source's "equal to git HEAD" no longer holds (the file is modified in the working tree).
`cat Caddyfile.internal.proposed > Caddyfile.internal` would still discard the live file's other differences. If ACME is to be turned off, **edit only the `email {$ACME_EMAIL}` line** in the live file (replace with `auto_https disable_certs`), re-validate, and refresh the proposal file.

### Procedure when approved (zero-downtime, no restart) [WRITE]
The Caddyfile is a **single-file bind mount**: `cp`/`sed -i` creates a new inode and the container keeps reading the old one. Write *into* the existing file (`cat new > Caddyfile.internal`, same inode), then reload:
```bash
cd infra/caddy
cp -p Caddyfile.internal /home/blisswork/backups/Caddyfile.internal.before-acme-off     # rollback copy
# apply the change in-place (see status check above; write into the same inode)
docker exec task-board-prod-caddy-1 caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile
docker exec task-board-prod-caddy-1 caddy reload   --config /etc/caddy/Caddyfile --adapter caddyfile
docker logs --since 1m task-board-prod-caddy-1 | grep -c acme        # expect: no new ACME activity
```
Verify: `curl -s http://127.0.0.1:2019/config/apps/http/servers/srv1/automatic_https` shows `disable_certificates:true`; app traffic via `192.168.30.2` still 200; the edge probe unchanged (the probe script
`edge-probe.sh` lives in `/home/blisswork/backups/resource-limits-2026-11-25/`, not in the repo). Rollback: `cat <backup> > Caddyfile.internal`, reload again. The Makefile deploy path may overwrite the file from git; commit if it should persist.

If ACME is needed after all (this Caddy terminates TLS for a public name itself): keep ACME for those names only, set a real monitored `ACME_EMAIL`, and make port 80/443 validation traffic actually reach this Caddy.

## 6. Edge stall, desktop refresh `unknown`, migration-lock failure (2026-11-25)

All three were investigated from the working tree and sandboxes; **nothing deployed**. Test runs were in scratch copies/disposable Postgres 17 with real service images, no prod DB contact.

### 6.1 Edge stall (Caddy starved by cgroup caps)
Evidence: Caddy errors 11:55:49-12:04:06 (`dial tcp: lookup nginx: i/o timeout`, `failed getting dynamic upstreams ... lookup <svc>: operation was canceled`, `no upstreams available`), requests failing 18-64 s;
only Caddy logged DNS-class errors; host healthy (sar 96-97% idle, conntrack 149/262144, no OOM, dockerd not restarted); Caddy's own loopback healthcheck calls fell from 6 to 3-4/min (process starved).
Caddy cgroup counters (cumulative since 11:12): CPU throttled in 5,128 of 14,161 periods (203 s), `memory.events max` 1,560,714, refaults 84 M, CPU-pressure stall 105 s, memory stall 50 s.
Committed compose had Caddy at 0.5 CPU / 128 MiB; the live container showed 1 CPU / 512 MiB (163 MiB peak), inferred as raised in place after the event.

Sandbox experiments (same image `caddy-waf:3d28c0ce`, throwaway network): (1) stalled resolver -> every probe hung the full 12 s; Caddy does **not** serve last-known-good upstreams once the 2 s `refresh` expires;
(2) `dial_timeout 1s` -> identical (accepted by v2.11.4 but does not bound the lookup); (3) CPU-starved Caddy (0.1 CPU, 150 clients, 25 s) with healthy DNS logged the production error signature (throttled 257/333 periods).
**Conclusion: explicit resolvers and bounded DNS timeouts are not appropriate** (Docker's embedded resolver 127.0.0.11 is already used; `dial_timeout` does not help; raising timeouts ruled out).

Proposed (**not applied**) compose change for Caddy: `limits: { cpus: "2.00", memory: 1024M }`, `reservations: { cpus: "0.50", memory: 256M }`, Caddyfile unchanged. Note this predates the 2026-11-26 no-caps policy and the finding that
`reservations.cpus` does nothing (see [memory-reservations.md](./memory-reservations.md)); the fleet-wide direction since is no limits and memory-only reservations (Caddy: 128M reservation), so treat the 2 CPU/1 GiB figures as
superseded unless the owner re-decides. Risks if ever applied: 2-CPU Caddy raises `GOMAXPROCS`/GC; Coraza loads one CRS copy per `coraza_waf` block. Rollback: `docker compose up -d caddy` with the previous file, or `docker update --cpus 1 --memory 512m task-board-prod-caddy-1`.
**Not determined:** the burst that starved Caddy; no per-minute container metrics exist and Caddy's access log did not record durations.

### 6.2 Desktop `/auth/refresh` `unknown`
- Rejections 11:00-12:15: `unknown`/body x3 (11:39, 12:06, 12:13), `reused`/cookie x2 (11:55, 12:14). `unknown` = token hash absent from `refresh_tokens` (table intact: 165 rows since 2026-10-27, 7 users, 38 families; prune deletes only rows 24 h past expiry; a spent token reads `reused`). The `reused`/cookie ones are the web client and the existing, correct reuse detection.
- `PROD_ORIGIN` in the desktop build flipped `app.blissworknetwork.com` (4235c3d6, 11-12) -> `communication.rnrtechs.com` (ac10fa2f, 11-25 04:27) -> `app.blissworknetwork.com` (14801cce, 11-25 10:12): different deployments, different databases. `session.bin` (encrypted mirror) survived upgrades and stored the bare token with no origin; `readMirror` also returned raw file bytes as a "token" if decryption threw.
- Changes: `apps/desktop/src/shared/refresh-cookie.ts` (`encodeMirror`/`decodeMirror` versioned envelope `{v:1, origin, token}`, `looksLikeRefreshToken` shape check); `apps/desktop/src/main/session-token.ts` (mirror read only for the current origin; foreign/garbage/unknown-version = no mirror, falls back to the origin-scoped cookie jar; legacy bare tokens still honoured; terminal handling of `unknown` unchanged);
  `packages/app/src/lib/refresh.ts` logs `[auth] refresh rejected status= code= source=body|cookie ms= terminal=` (never the token); `packages/app/src/lib/navPerf.ts` stale-click guard.
- **There is no navigation-preferences API**; `query:settings:projects|tasks|directory` are ordinary queries. `nav:settings:firstRequest SLOW after 469187ms` was a measurement artifact (query began ~8 min after the rail click on an idle screen) fixed by the navPerf guard.
- Not proven: origin-change theory is inference (timing + DB facts). The new log line will confirm or refute it after rollout. Users with a foreign legacy token still get one `unknown` and must sign in once.
- Tests (scratch install): `refresh-cookie.test.ts` 19/19; `navPerf` 7/7 (new test fails without fix); `refresh.outcome.test.ts` 16/16 with 3 new (two log-asserting tests fail on original code); `tsc --noEmit` had 1 pre-existing error in `InviteImportDialog.test.tsx`. **Not run:** full `packages/app` suite (timed out at 450 s), lint, packaged Electron app, session restore across restart, safeStorage per OS (`session-token.ts` needs Electron and has no unit test beyond the extracted helpers).

### 6.3 Migration advisory lock never locked (six Python services)
- auth-svc-1 and -2 both logged `running_migration 0035` at 11:10:52.880; cause: `engine.begin()` under SQLAlchemy's asyncpg adapter does not open the real transaction until the first statement goes through the adapter, so the advisory lock taken on the raw driver connection ran in asyncpg's implicit transaction and was released at the end of its own statement. Affected: auth, task, telemetry, integrations, sticky, billing. email-worker (explicit `conn.transaction()`) and the Rust runner (`begin()` then lock) are correct.
- Reproduction: pre-fix pattern showed 0 advisory locks and **15/15** concurrent rounds failed with the production error; fixed pattern showed the lock in `pg_locks`, 0 errors; for task/billing/telemetry/integrations/sticky, 3 concurrent `run_migrations()` on an empty DB failed originally and passed patched with the full ledger written.
- Fix (in each `services/{auth,task,telemetry,integrations,sticky,billing}-svc/app/db.py`): `await conn.execute(text("SELECT pg_advisory_xact_lock(...)"), {"k": KEY})` through SQLAlchemy, so the lock lives until commit. **Behaviour change:** a boot with unapplied migrations now runs them in **one** transaction, so a failing migration rolls the whole boot back. No shipped migration has top-level transaction control or `CONCURRENTLY`; the full auth-svc suite (38 files) applied under the new runner. Regression test: `services/auth-svc/tests/integration/test_migration_lock.py` (original code 4 failed, patched 4 passed).

### 6.4 Rollout plan for these changes (2026-11-26; **not executed**, still-relevant procedure)
Every step needs explicit owner authorisation; do not run from the prod host's shared checkout without the disk/CPU guardrails in [../DEPLOY.md](../DEPLOY.md). Does not touch HAProxy or OPNsense.

Preconditions: working tree reviewed and committed on a branch separate from unrelated edits; CI green including the new auth-svc migration test against a CI Postgres; fresh `pg_dump` of `authdb`, `taskdb`, `billingdb`, `telemetrydb`, `integrationsdb`, `stickydb` (see [../BACKUPS.md](../BACKUPS.md)); disk > 20% free; builds off-host (or `nice`/`ionice`d, never at peak); confirm current VM RAM before any resource-limit change.

| Step | Change | Blast radius |
|---|---|---|
| 1 | Migration-lock fix, **one service at a time**: billing -> sticky -> telemetry -> integrations -> task -> auth | per service, rolling (2 replicas) |
| 2 | Caddy resource limits, only if re-approved (see 6.1) | brief Caddy restart if recreated |
| 3 | Web bundle (`refresh.ts` log, `navPerf`); no API change | static assets |
| 4 | Desktop installer (origin-bound mirror); needs a signed build, slowest to roll back | per user, on update |

Step 1 [WRITE]: build the image for one service (tag as in `make prod-deploy`); recreate **replica 1 only**, wait for readiness/`healthy`; expect `migrations_complete ... applied=0`; recreate replica 2; repeat. Verify: `docker logs` shows `migrations_complete` with `applied=0`, no `Application startup failed`, `/readyz` 200, `select count(*) from pg_locks where locktype='advisory'` is 0 at steady state. Rollback: redeploy the previous image tag (ledger untouched). Stagger replicas even though the fix makes simultaneous boot safe.
Step 2 (if approved) [WRITE]: `docker compose -f docker-compose.prod.yml config` with the real `.env`, diff against live; apply in a low-traffic window with `up -d --no-deps caddy`; the `caddy_data` volume must not be removed. Verify: Caddy `healthy`, HTTPS 443 and private `:8088` answer, each backend route non-5xx, `cpu.stat nr_throttled` and `memory.events max` stop growing.
Step 3: sign in, force a refresh, confirm no new console errors; with a revoked session the console shows `[auth] refresh rejected status=401 code=... source=cookie` and no token. Rollback: republish the previous bundle.
Step 4: staged update per [../DESKTOP_RELEASE.md](../DESKTOP_RELEASE.md). Legacy bare-token mirrors are still read; a mirror from another origin is ignored. **Downgrade hazard:** a user who ran the new build and then installs an older one has a JSON mirror the old code reads as the token -> `unknown` -> forced sign-in (not data loss). Watch auth-svc `refresh_rejected` by `code`/`source` for 24 h: a drop in `unknown/body` supports the origin theory; no drop means the cause is elsewhere and the new client log identifies it.
Monitoring: auth-svc `refresh_rejected` by `code`/`source`, `Application startup failed` (target 0); Caddy `no upstreams available`/`failed getting dynamic upstreams` (target 0); cgroup `nr_throttled`/`memory.events max` for caddy and nginx; an edge CPU-throttle / memory-high alert is an idea, **not implemented**.
Go/no-go: stop and roll back the current step on any service failing readiness after step 1, any Caddy 5xx burst after step 2, or a rise in terminal `refresh_rejected` codes after step 4.
Out of scope: HAProxy, OPNsense, DNS/resolver config, any production data change, the Rust port, other compose edits that remove other services' limits.

Remaining issues: identify the burst that starved Caddy (needs container metrics); confirm the origin theory after rollout; add the lock regression test to the other five services; out of scope but observed: `AUDIT_ARCHIVE_DATABASE_URL` unset warning in auth-svc.

## 7. Credential exposure assessment (2026-11-26)
**No secret value appears here; findings are by name, count and yes/no only.** Scope: copies of `.env` / `.env.prod` seen in another Claude session's scratchpad and whether any secret reached persistent or transmitted storage.

| Question | Answer |
|---|---|
| Do scratch copies still exist? | **No.** They lived on the RAM-backed `/tmp` tmpfs and were destroyed by the 06:16 reboot. A SHA-256 search of `/home /tmp /var/tmp /root /opt /srv /etc` found only the two real files plus one older 0600 backup in `~/rnr-backups/` |
| Access to the scratch copy | owner `blisswork`, directories 0700; one interactive account on the host |
| **Real files' permissions** | **`.env` and `.env.prod` were mode 0664 (world-readable).** Theoretical today (one human account) but wrong for secret files. Status after the audit: recommendation only (re-check with `stat`) |
| In git? | No: both gitignored, never added in any commit; `keys/*.pem` also gitignored and untracked |
| Elsewhere on disk | transcripts under `~/.claude` (203 MB, 34 sessions): dir 0700, files 0600 |
| Transmitted | **Possibly, in one case**: tool output in an agent session becomes model context, so a secret printed by a command went to the model provider and the local transcript |
| Logs | no container or journald line this boot contained a secret-shaped assignment; shell history none |

Transcript scan (`NAME=value` with secret-style names; would miss JSON/base64): 7 assignments in 3 transcripts: `TELEMETRY_DB_PASSWORD` x2 (**matches the current value**; RNR migration session, 2026-11-25), `BILLING_DB_PASSWORD` x2 and `INTEGRATIONS_INTERNAL_TOKEN` x3 (do not match current values; likely stale/test).
Not found in any transcript: `DATA_MASTER_PASSPHRASE`/`SALT`, JWT/signing keys, Razorpay, LiveKit, TURN, Redis, Postgres superuser password, SMTP, Grafana.

**Assessment:** low-to-moderate and narrow. One live credential (the `telemetry_user` DB password) left the host via agent context; blast radius is `telemetrydb` (telemetry, not credentials or message content), further limited if Postgres' published port is allow-listed. The crown-jewel secrets were not exposed. The world-readable file mode is the more important standing issue.

Recommended actions (**none performed at audit time; they change production secrets/files**):
1. **Rotate `TELEMETRY_DB_PASSWORD`** after authorization [WRITE]: `ALTER ROLE telemetry_user PASSWORD '<new>'`, update `.env.prod`, recreate the two `telemetry-svc` containers, verify `/readyz` (brief telemetry-svc reconnect only).
2. `chmod 600 .env .env.prod` [WRITE] (keep `keys/ed25519_private.pem` at 0600); compose reads them as the invoking user; re-run the compose config check.
3. Treat `~/.claude` transcripts as sensitive (keep 0700, prune old ones).
4. Session hygiene: never copy `.env`/`.env.prod` into scratch; use generated dummy values for tests (`scripts/check-resource-policy.py` uses a throwaway env of `ci-dummy-value`); never `cat`/`env`/`printenv` secret files into a terminal.
5. Rotate `INTEGRATIONS_INTERNAL_TOKEN` and the billing DB password only if the transcript values are believed in use anywhere (likely not).

## Known limitations of this register
- Everything is as of the source dates (2026-11-20 to 2026-11-26); the tree was re-checked on 2026-12-04 only for file existence and the Kafka/Caddy/compose settings quoted above.
- Prod state was not queried. Whether backups, the memory apply script, the Caddy ACME change, secret rotation or `chmod 600` have happened since is **Unknown**.
- Referenced evidence directories (`/home/blisswork/backups/resource-limits-2026-11-25/`, `/home/blisswork/rnr-backups/`) are outside the repo.
- Missing from the tree (2026-12-04): `infra/postgres/PGBACKREST-SETUP.md` (its content is in [../BACKUPS.md](../BACKUPS.md) since 2026-11-26), repo-relative `scripts/edge-probe.sh`, `tools/dev/cargo.sh` (the real path is `rust-services/tools/dev/cargo.sh`). All other cited scripts, units and workflows exist.

## Related documentation
Merged from: `docs/incidents/2026-11-25-edge-stall-auth-refresh-migration-lock`, `docs/incidents/2026-11-26-rollout-plan`, `production-kafka-consumer-incident-2026-11-20`,
`kafka-persistence-migration-2026-11-25`, `backup-and-restore-audit-2026-11-26`, `caddy-acme-correction`, `credential-exposure-assessment-2026-11-26`, `production-workload-isolation`.
See also [memory-reservations.md](./memory-reservations.md), [DEPLOYMENT_AND_INFRASTRUCTURE.md](./DEPLOYMENT_AND_INFRASTRUCTURE.md), [../BACKUPS.md](../BACKUPS.md), [../DEPLOY.md](../DEPLOY.md), [../KEY-ROTATION.md](../KEY-ROTATION.md), [../SECURITY.md](../SECURITY.md).

## Last verified
2026-12-04 - consolidated from 8 source documents; not re-verified against a live system. Checked in the tree only: cited scripts/units/workflows exist (exceptions above),
`KAFKA_LOG_DIRS`/`CLUSTER_ID` present in `docker-compose.prod.yml`, `Caddyfile.internal` still contains `email {$ACME_EMAIL}` and differs from the proposal as described.
