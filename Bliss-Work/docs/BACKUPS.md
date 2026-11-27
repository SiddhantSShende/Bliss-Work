# Backups & Point-in-Time Recovery

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `infra/postgres/PGBACKREST-SETUP.md` | [Activating WAL archiving / PITR (A7) — prepared, not yet applied](#merged-record-activating-wal-archiving--pitr-a7--prepared-not-yet-applied) | `fdb2d710b0ca66a7` |


## Encrypted logical backups (any environment)

`scripts/backup-db.sh` dumps every service database and streams each through
AES-256-CBC so plaintext never lands on disk:

```sh
BACKUP_ENCRYPTION_KEY='<strong-passphrase>' ./scripts/backup-db.sh
# -> backups/<db>-<UTC-ts>.sql.enc  (authdb, taskdb, messagingdb, notificationdb, emaildb)

# restore one:
BACKUP_ENCRYPTION_KEY='<same>' ./scripts/restore-db.sh backups/authdb-<ts>.sql.enc authdb
```

- **Column encryption interplay:** the `*_enc` columns stay ciphertext inside the
  dump; the `org_keys` rows are dumped too, so a restore is readable — unless that
  org was crypto-shredded (its `org_keys` row deleted), which stays unreadable
  even from backup. Store `BACKUP_ENCRYPTION_KEY` in the secret manager, NOT with
  the backups.
- Schedule via cron / a Kubernetes CronJob; ship the `.sql.enc` files to
  object storage (S3/GCS) with bucket-level encryption + lifecycle expiry.

## Point-in-Time Recovery (production)

Logical dumps give a daily restore point; for PITR (restore to any second) use
**pgBackRest** (or WAL-G) with encryption + WAL archiving:

```ini
# pgbackrest.conf
[global]
repo1-path=/var/lib/pgbackrest
repo1-cipher-type=aes-256-cbc          # encrypted repo
repo1-cipher-pass=<from-secret-manager>
repo1-retention-full=14

[taskboard]
pg1-path=/var/lib/postgresql/data
```

```ini
# postgresql.conf
archive_mode = on
archive_command = 'pgbackrest --stanza=taskboard archive-push %p'
```

```sh
pgbackrest --stanza=taskboard stanza-create
pgbackrest --stanza=taskboard --type=full backup     # nightly
pgbackrest --stanza=taskboard --type=incr backup     # hourly
# restore to a timestamp:
pgbackrest --stanza=taskboard --type=time \
  --target='2026-06-25 14:30:00+00' restore
```

Run backups against a replica where possible. Managed Postgres (RDS/Cloud SQL)
gives encrypted automated backups + PITR out of the box — prefer it in prod.

**PITR itself is documented above, not deployed.** The production host runs
the nightly logical-dump path only (`blisswork-backup.timer`, below) —
`archive_mode`/`archive_command` are not set on the live `postgres` service,
so RPO today is bounded by the nightly backup window (~24h), not continuous.
Wiring up the `pgbackrest.conf`/`postgresql.conf` blocks above against the
real deployment is open work (Part A.7 of the scaling roadmap).

## Restore testing

"Test restores regularly (an untested backup is not a backup)" used to be the
entire content of this section — advice, not a mechanism, and there was no
evidence a restore had ever actually been exercised. `blisswork-restore-test.timer`
(see `infra/systemd/README.md`) now does this automatically every night: it
restores the previous backup set into a disposable scratch Postgres, checks
every database actually has data in it (not just that `psql` exited 0), and
alerts on anything short of a full pass. It currently covers the logical-dump
path only — extending it to verify a PITR restore, once that's wired up, is
the natural next step rather than a new script.


---

## Merged record: Activating WAL archiving / PITR (A7) — prepared, not yet applied

> **Former file:** `infra/postgres/PGBACKREST-SETUP.md` (last modified 2026-10-26, SHA-256 `fdb2d710b0ca66a7…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

`infra/postgres/Dockerfile` and `infra/postgres/pgbackrest.conf` are ready to
review. This document is the exact remaining diff and command sequence to
activate them against the live production Postgres — written out rather than
applied automatically, because **the last step recreates the live `postgres`
container**, and `docs/DEPLOY.md` already documents that a Postgres capacity
setting change "recreates the container — a brief outage for every service,
not a reload." `archive_mode` is exactly that kind of setting: not reloadable,
requires a restart. Get sign-off on the outage window before running the
last two steps against production.

### What changes in `docker-compose.prod.yml`

The `postgres` service currently pulls a stock, pinned image
(`image: postgres:17-alpine@sha256:...`). It needs to build the image in
`infra/postgres/` instead, and add two `-c` flags plus a repo volume:

```diff
   postgres:
-    image: postgres:17-alpine@sha256:dc17045ccfd343b49600570ea734b9c4991cf1c3f3302e67df51e3b402dd55c4
+    build: infra/postgres
     restart: unless-stopped
     command:
       - postgres
       - -c
       - ssl=on
       # ... existing ssl/-c flags unchanged ...
       - -c
       - max_wal_size=4GB
+      # ── WAL archiving / PITR (A7) ──────────────────────────────────────
+      - -c
+      - archive_mode=on
+      - -c
+      - archive_command=pgbackrest --config=/etc/pgbackrest/pgbackrest.conf --stanza=taskboard archive-push %p
     environment:
       # ... unchanged ...
     volumes:
       - pgdata:/var/lib/postgresql/data
       - ./infra/postgres/init:/docker-entrypoint-initdb.d:ro
       - ./infra/postgres/certs:/etc/postgres/certs:ro
+      - ./infra/postgres/pgbackrest.conf:/etc/pgbackrest/pgbackrest.conf:ro
+      - pgbackrest_repo:/var/lib/pgbackrest
```

And add the new named volume alongside the existing `pgdata`/`media_blobs`
declarations at the bottom of the file:

```diff
 volumes:
   pgdata:
+  pgbackrest_repo:
```

`repo1-cipher-pass` in `pgbackrest.conf` ships as a placeholder — replace it
with a real secret (same secret-manager path as `BACKUP_ENCRYPTION_KEY`)
before building, not by editing the committed file.

### One-time activation sequence

```sh
# 1. Build the new image (does not touch the running container yet).
docker compose -f docker-compose.prod.yml build postgres

# 2. Recreate postgres with the new image + archive_mode=on. THIS IS THE
#    BRIEF-OUTAGE STEP — every service loses its DB connection until the new
#    container is healthy again (docs/DEPLOY.md's existing "Postgres restarts
#    for capacity settings are NOT rolling" note applies verbatim here).
docker compose -f docker-compose.prod.yml up -d postgres

# 3. Wait for healthy, then create the pgBackRest stanza — a ONE-TIME
#    operation; running it again against an already-initialized stanza is
#    safe (idempotent) but unnecessary.
docker compose -f docker-compose.prod.yml exec postgres \
  pgbackrest --config=/etc/pgbackrest/pgbackrest.conf --stanza=taskboard stanza-create

# 4. First full backup — WAL archiving alone with no base backup is not yet
#    a working PITR chain.
docker compose -f docker-compose.prod.yml exec postgres \
  pgbackrest --config=/etc/pgbackrest/pgbackrest.conf --stanza=taskboard --type=full backup

# 5. Verify archiving is actually flowing (should show a growing WAL segment
#    count, not stay at zero):
docker compose -f docker-compose.prod.yml exec postgres \
  pgbackrest --config=/etc/pgbackrest/pgbackrest.conf --stanza=taskboard info
```

Restore to a point in time:

```sh
docker compose -f docker-compose.prod.yml exec postgres \
  pgbackrest --config=/etc/pgbackrest/pgbackrest.conf --stanza=taskboard \
  --type=time --target='2026-06-25 14:30:00+00' restore
```

### Scheduling incremental backups

`docs/BACKUPS.md`'s template suggests nightly full + hourly incremental. Add a
new systemd timer/service pair (`infra/systemd/blisswork-pgbackrest.{service,timer}`)
following the exact pattern every other unit in `infra/systemd/` already uses
(see `infra/systemd/README.md`) — not written here, since it's a mechanical
follow of that established pattern once the steps above are confirmed working
against production, not something to speculatively add before archiving is
even flowing.

### Integrating with `blisswork-restore-test.timer`

`scripts/restore-test.sh` (A8) already documents this as a known gap: it only
verifies the nightly logical dumps, not a PITR restore. Once the sequence
above is live, extend that same script's pattern (disposable scratch
container, real integrity checks, not just "the command exited 0") to also
restore a `pgbackrest` backup and confirm it comes up clean — the scratch-
restore-and-verify mechanism is already built; this is applying it to a
second backup mechanism, not writing a new one.

### Off-host copy

`pgbackrest_repo` starts as local-disk-only (see the comment at the top of
`pgbackrest.conf`). Extend `scripts/backup-offsite.sh`'s existing rsync target
to also cover this volume's mount point, or migrate `repo1-path` to S3-
compatible object storage (pgBackRest supports this natively via
`repo1-type=s3` and the same `MEDIA_S3_*`-style credentials messaging-svc
already uses for its own S3 backend) once a bucket exists. Local-only is a
real improvement over the current ~24h RPO in the meantime, not a reason to
wait for the off-host piece before shipping this.
