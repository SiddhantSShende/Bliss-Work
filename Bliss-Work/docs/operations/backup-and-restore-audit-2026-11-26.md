# Backup and restore audit — 2026-11-26

**Headline: this VM has no scheduled backup of anything, and the repo's backup scripts could not have
worked on it as written.** Both are now understood and the scripts are fixed and proven end to end, but
**nothing is scheduled** until you decide the open questions below. Production scheduling was not changed.

## 1. Why the timers are not installed
- The repo ships `blisswork-backup.{service,timer}` and `blisswork-restore-test.{service,timer}` in `infra/systemd/`.
  Their README says they were installed on **a different host** ("the production VPS", 2026-08-06): checkout at
  `/home/ubuntu/BlissWork/Bliss-Work`, snap Docker (`snap.docker.dockerd.service`), key at `/home/ubuntu/bliss-backup-key.txt`.
- **This VM** (`Blisswork-prod`, user `blisswork`) never got them: `systemctl list-unit-files 'blisswork*'` is empty, there is
  no cron entry, and none of the paths the units reference exist here. Copying the units verbatim would install timers that fail.
- If that original host is still alive, its timers protect *its* data, not this VM's.
- **None** of the other `blisswork-*` maintenance timers are installed here either (gc-attachments, org-purge,
  prune-event-tables, redact-expired-secrets, refresh-token-prune, telemetry-prune/rollup, billing-*, media-disk).
  Not verified whether their effects are achieved some other way; nothing on this host schedules them.

## 2. Defects found by actually running the scripts (all fixed, uncommitted)
| # | Defect | Effect | Fix |
|---|---|---|---|
| 1 | `scripts/lib/compose-job.sh` ran `docker compose` without `--env-file .env/.env.prod`; the prod compose file has required `${VAR:?}` variables | **every** compose call failed (`required variable ... is missing`) — so `backup-db.sh` and 15 other maintenance scripts could not run here | `compose()` now passes `.env` and `.env.prod` when present (same files, same order as the Makefile); no secret is copied or printed |
| 2 | `restore-test.sh` probed the scratch Postgres over the unix socket; the official image runs a socket-only init server first | first `createdb` died with "the database system is shutting down" | probe `-h 127.0.0.1` (only the final server listens on TCP) |
| 3 | Backups did not include **roles**; dumps reference them (`OWNER TO auth_user`) | a restore into a fresh cluster fails at the first ownership statement; the restore test failed the same way | `backup-db.sh` now also writes `globals-<ts>.sql.enc` (`pg_dumpall --globals-only`, encrypted, verified); `restore-test.sh` restores it first (placeholder NOLOGIN roles for older sets) |
| 4 | Units hard-code the other host's paths | would fail on install | `infra/systemd/install-backup-timers.sh` renders host-correct units |
| 5 | `backup-offsite.sh` defaults to `OFFSITE_REQUIRED=1` and no `BACKUP_REMOTE` is configured | with the stock unit the offsite step fails after the local backup succeeds, failing the unit | installer requires an explicit `--offsite-remote` or `--local-only` |

## 3. What actually exists on this host
| Item | State |
|---|---|
| Scheduled backups | **none** |
| `/var/backups/blisswork` | root:700; only `postgres/recovery-20261027T061725Z/` (a 2 KB cluster-globals dump from a one-off recovery on 2026-10-27) |
| `/etc/blisswork-backup.env`, backup key file | **missing** |
| WAL archiving / PITR | **off** (`archive_mode=off`, `wal_level=replica`); `infra/postgres/pgbackrest.conf` + `PGBACKREST-SETUP.md` exist in the repo but are not applied |
| Offsite target | **none configured** |
| Last manual backup | `/home/blisswork/rnr-backups/dst-20261125T094737Z/` — taken **2026-11-25 09:47Z** by the RNR migration session before its load: 9 databases (`pg_dump` custom format) + `globals.sql`. SHA-256 manifest **verified OK today**; that session's recorded live-vs-restored table counts are equal for **all 9** databases (I re-compared the files; I did not redo the restore). It is **plaintext, 0600, in a home directory, a day old, one-off, not offsite** |

## 4. Verification performed today (not assumed)
Ran the repo's own `backup-db.sh` then `restore-test.sh` end to end (script `/home/blisswork/backups/resource-limits-2026-11-25/backup-verification/run-e2e.sh`):
- Key: **throwaway, held only in that process's memory, never written**. Output went to a test directory; the encrypted test set (256 MB) was **deleted afterwards** (it was undecryptable by design, to avoid any false sense of cover).
- `backup-db.sh`: 9 databases + globals + media volume, each "verified" by the script (decrypts, looks like a pg_dump/tar). Sizes: authdb 18.8 MB, telemetrydb 83 MB, messagingdb 2.5 MB, media 162 MB (314 entries).
- `restore-test.sh` into a disposable scratch Postgres (never a live volume): **PASSED** — 329 tables, ~471k rows (planner estimates, not exact counts), table counts per database equal the live baseline taken before the incident (authdb 35, taskdb 14, messagingdb 116, notificationdb 5, emaildb 3, integrationsdb 11, telemetrydb 124, stickydb 4, billingdb 17).
- First two attempts **failed** and found defects 2 and 3 above.
- What this does **not** prove: that a backup exists on a schedule (none does), exact row counts, application-level correctness of restored data, or a full disaster recovery onto a new host.

## 5. Coverage audit
| Asset | Protected by | Gap |
|---|---|---|
| PostgreSQL (9 DBs, ~270 MB) | `backup-db.sh` logical dumps (**once scheduled**) | RPO ~24 h; no WAL/PITR; globals only since today's fix |
| Uploaded files (`media_blobs`, 162 MB) | media tar in the same job (**once scheduled**) | full tar each night (~162 MB, grows with usage) |
| **Redis** (`redisdata`: AOF + RDB) | nothing | holds the replay outbox (7-day TTL) and presence; recoverable from Kafka/Postgres per the code comments, but a loss is user-visible |
| **Kafka** (`kafkadata`, now persistent) | nothing; my one-off 26 MB tarball from 2026-11-25 13:06 is stale | a consistent copy needs the broker stopped; single broker, RF=1. Postgres outbox is the durable source for events |
| **Critical config** | nothing | `.env` / `.env.prod` and `keys/` (Ed25519 JWT pair) are gitignored and unbacked-up. **`DATA_MASTER_PASSPHRASE` / `DATA_MASTER_SALT` unlock the encrypted columns: a database restore without them yields unreadable data.** Also `infra/postgres/certs`, `caddy_data` (ACME account), `livekit.yaml` |

## 6. Installation procedure (needs your authorization; not run)
Decisions first:
1. **Encryption key.** Create `/etc/blisswork/backup.key` (root:root 0600, >= 32 bytes) and **store a copy off this host** (a password manager / vault). Lose it and every backup is junk.
2. **Destination.** `--offsite-remote user@host:/path` (recommended; ciphertext only leaves the host, no `--delete`) or `--local-only`.
3. Retention (default 14 days) and whether to also schedule the other maintenance timers (separate decision).

Then:
```bash
# review (dry run, changes nothing):
infra/systemd/install-backup-timers.sh --offsite-remote backup@HOST:/srv/blisswork --ssh-key /root/.ssh/blisswork-backup
# install (root):
sudo infra/systemd/install-backup-timers.sh --offsite-remote backup@HOST:/srv/blisswork --ssh-key /root/.ssh/blisswork-backup --apply
# prove it, once, now:
sudo systemctl start blisswork-backup.service  && journalctl -u blisswork-backup.service -n 40 --no-pager
sudo systemctl start blisswork-restore-test.service && journalctl -u blisswork-restore-test.service -n 40 --no-pager
```
Schedule: backup 02:30 UTC (+<=5 min jitter), restore-test 03:30 UTC, both `Persistent=true`. The restore test mails on failure (`SMTP_*`
in `.env.prod`) — that alert path is **unexercised**.

Immediate protection (also needs the key decision): until timers exist, take one manual encrypted backup with
`BACKUP_ENCRYPTION_KEY=<key> BACKUP_DIR=<dir> scripts/backup-db.sh`.

## 7. Restore procedure (as the scripts implement it)
1. Fresh cluster: the compose Postgres init (`infra/postgres/init/01-create-databases.sql`, `02-create-roles.sh`) creates the databases and roles on first boot; or apply `globals-<ts>.sql.enc`
   (`openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY -in ... | psql -U <superuser> -d postgres`).
2. Per database: `scripts/restore-db.sh backups/<db>-<ts>.sql.enc <targetdb>`.
3. Media: decrypt `media-<ts>.tar.enc` and untar into the `media_blobs` volume.
4. Restore `.env.prod` and `keys/` from the off-host secret store **before** starting services.
Only steps 1-2 (into a scratch instance) and the media listing were exercised today; a full DR onto a new host has not been.
