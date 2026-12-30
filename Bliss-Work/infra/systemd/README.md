# systemd units (production host)

**Last verified:** 2026-12-30 against the tree (unit files in this directory, `scripts/*.sh` named below, `docker-compose*.yml`). Not verified: which units are installed/enabled on the production host today — that needs host access; the install state recorded below is dated.

Units installed on the production VPS. The copies here are the source of truth —
`/etc/systemd/system/` is a deployment target, not a place to edit.

## blisswork-backup.{service,timer}

Daily encrypted dumps of all nine databases (`DATABASES` in `scripts/backup-db.sh`: authdb, taskdb, messagingdb, notificationdb, emaildb, integrationsdb, telemetrydb, stickydb, billingdb; corrected 2026-12-30: was "six service databases") via `scripts/backup-db.sh`,
at 02:30 UTC with a ≤5min jitter. `Persistent=true`, so a host that was down at
02:30 runs the backup when it comes back rather than skipping the day.

Installed 2026-08-06, after finding production had been running **11 days with no
backup at all** — the previous dumps were from a single manual run on 2026-07-26.
There was no cron entry, no timer, and nothing in CI: the backup script existed
and worked, it was simply never scheduled.

> **Host-specific:** these templates target the original host (`/home/ubuntu` checkout, snap Docker, key at
> `/home/ubuntu/bliss-backup-key.txt`). On any other host use `infra/systemd/install-backup-timers.sh` (dry run
> by default) which renders correct paths and checks the key file. See `docs/operations/INCIDENTS_AND_HARDENING.md` (backup and restore audit).

```sh
sudo cp infra/systemd/blisswork-backup.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-backup.timer

systemctl list-timers blisswork-backup.timer   # when it next runs
sudo journalctl -u blisswork-backup.service    # what happened last time
sudo systemctl start blisswork-backup.service  # run one now
```

Two host-specific details that are easy to get wrong, both of which silently
break every scheduled run:

- Docker here is the **snap**, so the dependency is `snap.docker.dockerd.service`.
  `Requires=docker.service` makes the unit unstartable — there is no such unit.
- systemd's default `PATH` excludes `/snap/bin`, so `docker` is not found unless
  the unit sets `PATH` explicitly.

### Configuration

| Env | Default | Meaning |
|---|---|---|
| `BACKUP_DIR` | `/var/backups/blisswork` | Destination (0700, root). Deliberately outside the repo tree. |
| `BACKUP_KEEP_DAYS` | `14` | Retention. Pruning runs only after a fully successful backup, so a bad day never deletes the last good dumps. |

The passphrase is read from `/home/ubuntu/bliss-backup-key.txt` (0600) at run
time and never written into the unit file, which is world-readable.

### Signed manifests and restore evidence (subscription deletion gate)

`backup-db.sh` also writes `bk-<ts>-<id>.manifest.json` + `.sig`, and `blisswork-restore-test.service` (timer 03:30 UTC, after the 02:30 backup)
restores the newest set into a throw-away Postgres and writes `<backup_id>.restore-test.json` + `.sig`. Both are signed with an Ed25519 key that
exists **only on the backup host**; auth-svc holds the public key. Nothing here enables deletion.

| Env | Default | Meaning |
|---|---|---|
| `BACKUP_MANIFEST_SIGNING_KEY` | `/etc/blisswork/backup-signing/manifest-ed25519.pem` | Private key (root, 0600). Create once with `scripts/backup-keygen.sh`; never copy it into a container. Without it a backup still runs but writes **no manifest** (exit 3) and deletion stays blocked. |
| `BACKUP_READ_GID` | `10099` | Group given read access (files 0640, directory 0750) so auth-svc (uid 10001, `group_add`) can read the set through a **read-only** mount. |

Full procedure, field reference, exit codes and the limitations: [`docs/BACKUPS.md`](../../docs/BACKUPS.md#backup-and-restore-verification-runbook-subscription-deletion-gate).
Not installed or enabled by this repository change; the restore-test timer must be enabled by an operator.

## blisswork-gc-attachments.{service,timer}

Daily reap of chat attachments that were uploaded but never sent, via
`scripts/gc-attachments.sh`, at 04:00 UTC with a ≤5min jitter.

**Why the job has to exist at all:** a message references its attachments by ids
embedded in the message body, and bodies are encrypted at rest
(`messages.body_enc`). The server cannot read a message to learn what it points
at, so it can never decide "is this blob still reachable?" by inspection.
Uploads are therefore expiring-by-default (`expires_at = now() +
MEDIA_UPLOAD_TTL`) and made permanent only when the client commits them after
the message is accepted. Someone who attaches a 90 MB video and closes the tab
leaves a row that lapses — and, without this, a blob nothing will ever reference.

**Why 04:00 and not 02:30:** deliberately after the backup. This job DELETES
data, so the most recent dump should predate it. If the reaper ever removed
something it shouldn't, there is a backup from before it ran rather than one
taken afterwards that faithfully records the loss.

```sh
sudo cp infra/systemd/blisswork-gc-attachments.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-gc-attachments.timer

GC_DRY_RUN=1 bash scripts/gc-attachments.sh   # report only, delete nothing
sudo journalctl -u blisswork-gc-attachments.service
```

Installed 2026-08-07, with the media-sharing feature.

Beyond the two host traps above (snap Docker dependency, explicit `PATH`), one
more specific to running a container command from a unit:

- The snap Docker CLI **re-parents itself into its own transient scope**
  (`snap.docker.docker-<uuid>.scope`), so anything `docker compose exec` writes
  is attributed to that scope, not to the calling unit. `journalctl -u
  blisswork-gc-attachments.service` showed only "Started" and "Finished" — none
  of the reaper's own log lines, which is exactly what you want when a nightly
  run misbehaves. The script now captures the output and echoes it from bash, so
  the writer is back in the service's cgroup.

| Env | Default | Meaning |
|---|---|---|
| `GC_DRY_RUN` | unset | Any value: report what would be reclaimed, delete nothing. |
| `GC_BATCH_SIZE` | `500` | Rows per pass; the job loops until a short batch. |

## blisswork-vm-memory.{service,timer}

Every minute, via `scripts/vm-memory-monitor.sh`: MemAvailable, swap, PSI pressure,
kernel OOM kills, virtio-balloon activity, RAM-backed tmpfs and per-container memory.
Alerts to journald (`journalctl -t blisswork-vm-memory`) and writes Prometheus textfile
metrics. Thresholds (warn <16 GiB, critical <8 GiB, emergency = OOM kill / sustained
pressure) live in `/etc/default/blisswork-vm-memory`. Unlike the units above it does not
depend on a `/home/ubuntu` checkout: the script is installed to `/usr/local/sbin`.
Full detail, install and rollback: `docs/operations/memory-reservations.md` (VM memory monitor).

## blisswork-media-disk.{service,timer}

Hourly check of free space on the filesystem backing the `media_blobs` volume,
via `scripts/check-media-disk.sh`. **Emails** when it gets tight.

**Why it emails rather than logs:** when this unit was written (2026-08) Prometheus and Alertmanager existed only under the dev `observability` profile, so production ran neither, and `journalctl` is not an alert. (Corrected 2026-12-30: `docker-compose.prod.yml` now defines prometheus, alertmanager, grafana, loki and tempo and `infra/observability/prometheus/rules/` holds alert rules; whether they are running on the production host is **Unverified** from here.) SMTP is already configured and proven (it
sends the invite mail), so it is the one channel that reaches a person.

**Why it matters:** Postgres enforces its own limits; a filesystem does not.
`MEDIA_ORG_DAILY_BYTES` caps how fast ONE org can upload, not the total, and the
volume shares a filesystem with the database. A volume that fills does not
merely stop uploads — it takes Postgres down with it.

**Why hourly:** a disk does not fill gradually. One upload burst can cross the
threshold in minutes, and a daily check could notice up to 24h late. The check
is a `df` in a throwaway container, so polling is free.

**It will not spam you.** State is kept between runs in
`/var/lib/blisswork-alerts/media-disk.state`; mail is sent only when the level
CHANGES (including a RESOLVED notice on recovery), or once per
`ALERT_REPEAT_HOURS` while it stays bad. A send that FAILS is deliberately not
recorded, so it retries next hour rather than being suppressed as "already told
them" — a swallowed alert is indistinguishable from a healthy system.

```sh
sudo cp infra/systemd/blisswork-media-disk.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-media-disk.timer

ALERT_FORCE=1 bash scripts/check-media-disk.sh   # prove the mail path works
sudo journalctl -u blisswork-media-disk.service
```

Installed 2026-08-07. Only CRIT fails the unit, so `systemctl --failed` stays a
list of things needing hands rather than a list of warnings.

| Env | Default | Meaning |
|---|---|---|
| `DISK_WARN_PERCENT` | `80` | Warning threshold. |
| `DISK_CRIT_PERCENT` | `90` | Critical; also fails the unit. |
| `ALERT_EMAIL_TO` | `SMTP_FROM` from `.env.prod` | Recipient. Set in the unit to redirect. |
| `ALERT_REPEAT_HOURS` | `24` | Re-send cadence while the condition persists. |
| `MEDIA_VOLUME` | `task-board-prod_media_blobs` | Volume to measure. |

`scripts/send-alert.py` is the mail sender — stdlib-only on purpose, since an
alerting path that breaks when a dependency moves is not an alerting path. It
takes everything via the environment so no secret appears in `ps`.

## Off-host copy

The unit runs `scripts/backup-offsite.sh` immediately after a successful local
backup, rsyncing the verified dumps to a second machine over SSH. The files are
ciphertext before they leave, so the target stores the data without being
trusted with it.

**To finish setting it up** — one line plus one key:

1. Install this host's dedicated public key on the target, ideally restricted:

   ```
   # in the target's ~/.ssh/authorized_keys
   restrict,command="rsync --server -logDtpre.iLsfxCIvu . /srv/blisswork/" ssh-ed25519 AAAA... blisswork-backup@vps-5ac6bf98
   ```

   The public key is `/root/.ssh/blisswork-backup.pub` on this host. The private
   half is root-only and was generated here — it is not the GitHub key.

2. Set the destination in `/etc/blisswork-backup.env` (0600, not in git — it
   names a private host):

   ```
   BACKUP_REMOTE=backup@your-host.example.com:/srv/blisswork
   ```

3. `sudo systemctl start blisswork-backup.service` and check the journal.

Until `BACKUP_REMOTE` is set **the unit fails on purpose**, every day. The local
dumps still get written and verified first — only the shipping stage fails. That
is deliberate: an off-host backup that quietly isn't happening is the exact
failure this was added to prevent, and a red unit is a reminder where silence
isn't. Set `OFFSITE_REQUIRED=0` to accept local-only without the red mark.

`rsync` runs **without `--delete`**. The remote is not a mirror: if this host is
compromised or its disk wipes, a mirroring rsync would faithfully propagate that
and destroy the last surviving copy. The remote grows instead — ~800KB/day, a few
hundred MB a year — and should be pruned there, on its own schedule.

After shipping, the script re-stats every dump from the last 24h on the far end
and compares sizes. rsync exiting 0 is not proof the bytes landed.

### Known gaps

- **No alerting.** A failed run marks the unit failed and logs to the journal,
  but nothing pages anyone. `OnFailure=` pointing at a notifier is the fix.
- **The passphrase is on the same host as the dumps.** Lose the disk and you lose
  both the backups and the only key that opens them. It belongs in a password
  manager too — without it the dumps are unrecoverable, by design. Copying it to
  the *backup target* would defeat the encryption, so put it somewhere else
  entirely.

## blisswork-restore-test.{service,timer}

Daily proof that the previous night's backup set actually restores, via
`scripts/restore-test.sh`, at 03:30 UTC (after the 02:30 backup) with a
≤5min jitter.

**Why this exists.** `blisswork-backup.service` verifies each dump decrypts
and looks like a real `pg_dump`/tar output at backup time — necessary, not
sufficient. Nothing exercised whether a dump actually *loads*, and there was
no evidence a restore had ever been run since the backup timer was installed.
An untested backup is not a backup; this makes "it restores" a fact checked
every night instead of an assumption discovered wrong during an incident.

**What it does, and does not, touch.** Everything happens inside a disposable
scratch Postgres container — unpublished, no host port, torn down
unconditionally on exit via a trap. It never touches the real stack, the real
`postgres` container, or any live volume. It restores all nine databases (`DBS` in `scripts/restore-test.sh`; corrected 2026-12-30: was "seven service databases") from the latest same-timestamp backup set, confirms each one has a
nonzero table count and a nonzero total row count (a schema-only or empty
restore exits 0 from `psql` just as cleanly as a real one — those checks are
the actual test), extracts the media tar and counts what came out, and fails
loudly — unit goes red, and an alert email fires via the same
`scripts/send-alert.py` path `blisswork-media-disk` uses — on anything short
of a full pass.

```sh
sudo cp infra/systemd/blisswork-restore-test.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-restore-test.timer

sudo systemctl start blisswork-restore-test.service   # run one now
sudo journalctl -u blisswork-restore-test.service
```

| Env | Default | Meaning |
|---|---|---|
| `BACKUP_DIR` | `/var/backups/blisswork` | Same directory the backup unit writes to. |
| `RESTORE_TEST_PG_IMAGE` | `postgres:17-alpine` | Scratch container image. Not pinned to the exact prod digest (`docker-compose.prod.yml`'s `postgres` service) — this is a disposable integrity check, not a security-sensitive pull, but keep the major version in step with prod. |

Reuses `blisswork-backup.service`'s `BACKUP_ENCRYPTION_KEY` file and
`/etc/blisswork-backup.env`'s `SMTP_*`/`ALERT_EMAIL_TO` — no new secret
material to provision. `After=blisswork-backup.service` orders it behind the
backup without `Requires=`: a failed backup run shouldn't also block
restore-testing whatever the last *successful* set was.

### Known gap

**Does not yet verify PITR/WAL-archive restore** — only the nightly logical
(`pg_dump`) backups `blisswork-backup.service` produces. If WAL archiving/PITR
(`docs/BACKUPS.md`) is wired up, this job's scratch-restore-and-verify pattern
is the natural place to extend, not a reason to write a second script.

## blisswork-refresh-token-prune.{service,timer}

Deletes refresh-token rows past their expiry, via
`scripts/refresh-token-prune.sh` → `python -m app.jobs.prune_refresh_tokens`
inside `auth-svc`. **Hourly** at **:17 UTC**, `Persistent=true`.

**Hourly, unlike everything else here, and that is the point.** The other jobs
clear data that accumulates with USE. `refresh_tokens` gains a row every time an
access token expires — for every logged-in session, whether or not anyone
touched the product — because refresh ROTATES: a new row in, the old one
revoked. Until this job existed, nothing ever deleted either. Nightly would
leave the table that the login path depends on at its largest for most of the
day.

**It deletes on EXPIRY, not on `revoked`.** A revoked row is evidence rather
than litter: replaying a rotated-away token finds it, sees it revoked, and tears
down the whole family — that is the theft detection. Deleting revoked rows early
would make an identical replay read as an unknown token, still refused but no
longer recognised as theft, leaving the rest of the attacker's family working.
Past `expires_at` the replay is refused anyway, so the row has nothing left to
prove. There is also a 24h grace past expiry, purely so a session that failed
moments ago is still visible to an investigation.

Batched — 10k rows per transaction with a commit and a short sleep between them.
A single `DELETE` on a table this size would hold locks for minutes on the table
serving every login; bounded batches compete for milliseconds instead. If a run
hits its batch ceiling it logs `refresh_prune_hit_batch_ceiling` and the next
run continues, so a long-neglected backlog drains over several hours rather than
in one long transaction.

```
sudo cp infra/systemd/blisswork-refresh-token-prune.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-refresh-token-prune.timer

PRUNE_DRY_RUN=1 bash scripts/refresh-token-prune.sh   # count only, delete nothing
sudo journalctl -u blisswork-refresh-token-prune.service
```

## blisswork-redact-expired-secrets.{service,timer}

Strips the raw secret URL from outbox rows once their token has expired, via
`scripts/redact-expired-secrets.sh` → `python -m app.jobs.redact_expired_secrets`
inside `auth-svc`. Every **15 minutes**, `Persistent=true`.

**Why this exists.** Three event types — `password.reset.requested`,
`email.verification.requested`, `invite.created` — carry a raw single-use
secret (a reset/verify/invite URL) in `outbox.payload`. The outbox poller
already strips that field before publishing to Kafka (email-worker pulls it
back via an authenticated internal call instead — see
`docs/AUTH_AUTHZ_REMEDIATION_PLAN.md`, Phase 3), but the STORED row was
untouched by that change and would otherwise carry the secret for the
outbox's full multi-day retention window
(`blisswork-prune-event-tables.{service,timer}`), long after the token itself
stopped being useful. This job closes that gap on its own schedule: once a
row's `expiresAt` has passed, the URL fields are nulled. It never deletes the
row — `prune_event_tables.py` still owns that.

**Why every 15 minutes and not hourly/nightly like everything else here.**
This is a security-hygiene bound, not disk cleanup — password-reset and
email-verification tokens expire in 30-60 minutes, and the point is to keep
the row's exposure window close to the token's own lifetime rather than to
the outbox's multi-day retention.

**Why no batching.** Every other job here batches because it deletes from a
table that grows with platform-wide use over the deployment's entire
lifetime. This one only ever touches rows for three event types in the
narrow window between "pending or just-published" and "past its own
expiresAt" — a handful at any moment, not a backlog. A single `UPDATE` is the
right size for that.

```sh
sudo cp infra/systemd/blisswork-redact-expired-secrets.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-redact-expired-secrets.timer

PRUNE_DRY_RUN=1 bash scripts/redact-expired-secrets.sh   # count only, redact nothing
sudo journalctl -u blisswork-redact-expired-secrets.service
```

## blisswork-org-purge.{service,timer}

Destroys organizations whose deletion grace period has elapsed, via
`scripts/purge-orgs.sh` → `python -m app.jobs.purge_orgs` inside `auth-svc`.
Daily at **05:00 UTC**, `Persistent=true`.

**This is the most destructive job on the host.** It erases an organization
across seven databases and the blob volume. Two properties are load-bearing:

- **It runs last.** After the 02:30 backup, the 04:00 attachment GC and the
  04:30 telemetry prune. The backup ordering is the point — if a deletion was
  requested in error and nobody cancelled it in time, the most recent dump
  predates the loss rather than faithfully recording it.
- **Failure is loud.** Non-zero exit turns the unit red and it should stay red
  until someone looks. A swallowed failure here is indistinguishable from
  "nothing was due", and the difference is whether an erasure request was
  actually honoured.

Only the auth-svc half runs here: the crypto-shred (deleting the org's
`org_keys` row, which makes every encrypted column in every service unreadable
in O(1)) and the auth-side row deletion. The other services erase themselves on
the `org.deleted` event this emits. That asynchrony is deliberate — the
guarantee is the shred, which does not depend on any consumer being up.

```bash
sudo cp infra/systemd/blisswork-org-purge.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-org-purge.timer

systemctl list-timers blisswork-org-purge.timer
sudo journalctl -u blisswork-org-purge.service

# See what WOULD be purged, without deleting anything:
PURGE_DRY_RUN=1 bash scripts/purge-orgs.sh
```

| Env | Default | Meaning |
| --- | --- | --- |
| `PURGE_DRY_RUN` | unset | Report the due orgs and delete nothing. |
| `ORG_DELETE_GRACE_DAYS` | `7` | Read by auth-svc when a deletion is REQUESTED, not by this job — changing it does not move an already-scheduled purge. |

## Units not described elsewhere in this file

Added 2026-12-30 from the unit files themselves (descriptions and schedules are read from the units; install state on the host is **Unverified**):

| Unit | What it does (from the unit file) | Schedule |
|---|---|---|
| `blisswork-backup-freshness.{service,timer}` | `scripts/backup-notify.sh --freshness`: dead-man's switch that checks a fresh signed backup manifest exists | hourly |
| `blisswork-backup-notify@.service` | template instantiated by `OnFailure=` (`blisswork-onfailure.conf`); `scripts/backup-notify.sh %i` announces the failure of the named unit | on failure |
| `blisswork-db-firewall.service` | runs `infra/host/db-docker-user-rules.sh apply --ipv6` (allow-list from `DB_ALLOW`) to gate the host-published PostgreSQL port in DOCKER-USER; after `docker.service` | at boot |
| `blisswork-telemetry-rollup.{service,timer}` | `scripts/telemetry-rollup.sh` — daily member-activity rollup | 01:30 UTC daily |
| `blisswork-telemetry-prune.{service,timer}` | `scripts/telemetry-prune.sh` — drops expired raw telemetry partitions | 04:30 UTC daily |
| `blisswork-prune-event-tables.{service,timer}` | `scripts/prune-event-tables.sh` — outbox/idempotency retention (`docs/architecture/OUTBOX_AND_EVENT_PUBLISHING.md`) | 02:05 UTC daily |

The telemetry units still hard-code the original host's `/home/ubuntu/BlissWork/Bliss-Work/scripts/...` path and the snap Docker dependency (`snap.docker.dockerd.service`); render host-correct copies before installing. `install-backup-timers.sh` renders only the backup and restore-test units; `install-reconcile-timers.sh` installs only `blisswork-billing-sync.{service,timer}`.

## blisswork-billing-sync.{service,timer}

The subscription lifecycle tick + AEIV reconciliation: `scripts/billing-sync.sh` →
`docker compose exec auth-svc python -m app.jobs.billing_sync`, every 15 minutes (UTC
calendar slots, `Persistent=true`, plus a run 2 min after boot). **Without this timer
nothing writes `organization_subscriptions.subscription_status` after the fact**:
entitlement is still correct (it is derived on read), but trial/period end, the recovery
window, suspension, deletion scheduling and their notices only happen when someone
happens to touch the org. The in-service publisher then turns stored status into the
Redis suspension flags within ~20 s (the job also nudges it).

Each run: takes a Postgres advisory lock (a second run exits at once), retries stuck AEIV
events, pulls missed events/snapshots, runs `billing/scheduler.tick()` (every
transition goes through `lifecycle.recompute`; deletion is only SCHEDULED in
`organization_deletion_jobs`, never performed — `blisswork-org-purge` is the separate,
independently-installed job that does that), and writes one row to `billing_sync_runs`
(`ok` / `degraded` / `failed` / `abandoned`, with counts). Live complimentary grants are
re-confirmed every run. With no AEIV credentials configured the AEIV steps are skipped
and reported as `aeiv: not_configured` (not a failure).

```bash
sudo cp infra/systemd/blisswork-billing-sync.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-billing-sync.timer

systemctl list-timers blisswork-billing-sync.timer
sudo journalctl -u blisswork-billing-sync.service -n 50
# Health: exit 0 iff a run completed its tick in the last 45 minutes (3 missed slots)
sudo docker exec task-board-prod-auth-svc-1 python -m app.jobs.billing_sync --check
```

Pushgateway metrics (job `blisswork_billing_sync`, best effort):
`blisswork_billing_sync_last_tick_timestamp_seconds` (alert when `time() - x > 2700`),
`..._last_run_ok`, `..._duration_seconds`, `..._updated`, `..._suspensions`,
`..._errors`, `..._complimentary_protected`. Rollback: `systemctl disable --now
blisswork-billing-sync.timer` — stored status then goes stale again, nothing is lost.

Other units in this directory that are **not** installed on this host as of 2026-11-23
(installation is manual, which is how this one was missed): `blisswork-org-purge`,
`blisswork-redact-expired-secrets` (billing notices carry recipient emails until it
runs), `blisswork-prune-event-tables`, `blisswork-refresh-token-prune`,
`blisswork-restore-test`.

## blisswork-billing-reconciliation-staging.{service,timer}

**Not production infrastructure — this unit targets the isolated
`billing-staging` profile of `docker-compose.yml`, not `docker-compose.prod.yml`.**
**billing-svc is decommissioned (2026-12-07; legacy prepaid-credit ledger — source retained, not built or deployed; see `docs/architecture/SERVICE_ARCHITECTURE.md` §1), so this unit and the text below are kept for history only and must not be enabled.** billing-svc never had an entry in the production compose file (it was in
Razorpay test-mode verification); these files are prepared here so the
convention exists and can be reviewed, not because they have been installed
or enabled on this host. Do not `cp`/`enable` them against a production
compose file — there is no production billing-svc service for them to target.

Reconciles stale `pending` credit_purchases rows against Razorpay (a lost
webhook recovery path), via `scripts/run-billing-reconciliation.sh` →
`python -m app.jobs.run_reconciliation` inside the `billing-svc-staging`
container. Every 10 minutes, `Persistent=true` — see
`services/billing-svc/app/jobs/run_reconciliation.py`'s docstring for why
5-10 minutes (frequent enough to catch a lost webhook promptly, infrequent
enough not to hammer Razorpay's API for what should be a rare case) and
`app/reconciliation.py` for the state machine (idempotent, safe to run
concurrently with live webhook traffic, never double-grants credit).

**To enable, once an operator has decided this host should run the billing
staging stack persistently** (otherwise just run
`bash scripts/run-billing-reconciliation.sh` by hand, or leave it to CI/manual
verification sessions — a persistent timer is not required to verify Razorpay
test-mode end to end):

```bash
# Bring the staging stack up first (see the header above billing-staging-postgres in
# docker-compose.yml for the full procedure; its variables live in .env) — the timer's
# job is a no-op, loudly (non-zero exit), if billing-svc-staging is not running.
# Name the service so the rest of the dev stack does not come up with it.
docker compose --profile billing-staging up -d billing-svc-staging

sudo cp infra/systemd/blisswork-billing-reconciliation-staging.* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now blisswork-billing-reconciliation-staging.timer

systemctl list-timers blisswork-billing-reconciliation-staging.timer
sudo journalctl -u blisswork-billing-reconciliation-staging.service

# See what WOULD be reconciled, without writing anything:
RECONCILE_DRY_RUN=1 bash scripts/run-billing-reconciliation.sh
```

| Env | Default | Meaning |
| --- | --- | --- |
| `COMPOSE_FILE` | `docker-compose.yml` | Which compose file to exec into (the script also sets `COMPOSE_PROFILES=billing-staging`). Change this (and `SERVICE_NAME`) once billing-svc has a production compose entry — never point it at a production file before that service exists there. |
| `SERVICE_NAME` | `billing-svc-staging` | The compose service to `exec` the job inside. |
| `RECONCILE_DRY_RUN` | unset | Report what would be reconciled; write nothing. |
| `RECONCILE_MAX_AGE_MINUTES` | job default (`15`) | Forwarded to `--max-age-minutes`. |
| `RECONCILE_LIMIT` | job default (`50`) | Forwarded to `--limit`. |

### Detecting stuck/ambiguous purchases and double-captures (no new monitoring dependency)

billing-svc exposes no `/metrics` endpoint and is not wired into
`infra/observability/prometheus.yml` (it is not yet in any compose file
Prometheus scrapes) — adding Prometheus instrumentation for a staging-only
service would be new infrastructure this task does not justify. Both
conditions below are already fully detectable through the **structured JSON
logs every run already emits** (`services/billing-svc/app/logging_setup.py`,
the same stdout-JSON convention as every other Python service here):

- **Long-lived ambiguous attempts** (an authorized-but-not-yet-captured
  payment, or an order with zero payment attempts) log as
  `reconciliation_outcome` with `action: "left_pending"` on every run that
  still finds them. The same `purchase_id` recurring across multiple runs
  is the "long-lived" signal — it requires this job to actually be
  scheduled (above) to be observable at all.

  ```bash
  # Count how many times each purchase has shown up as still-ambiguous:
  sudo journalctl -u blisswork-billing-reconciliation-staging.service --output=cat \
    | grep '"event":"reconciliation_outcome"' \
    | grep '"action":"left_pending"' \
    | grep -o '"purchase_id":"[^"]*"' | sort | uniq -c | sort -rn
  ```

- **Double-captures** (the customer was genuinely charged twice on two
  different Razorpay orders for the same purchase — never double-granted,
  the existing `FINAL_STATUSES` guard in `purchase_settlement.py` prevents
  that, but a human needs to know to issue a manual refund) log a
  standalone **ERROR**, `purchase_double_capture_detected`, from
  `app/purchase_attempts.py:log_double_capture` — see that function's
  docstring, which already documents this limitation.

  ```bash
  sudo journalctl -u blisswork-billing-reconciliation-staging.service --output=cat \
    | grep '"event":"purchase_double_capture_detected"'
  ```

  A double-capture is rare enough, and consequential enough, that this
  should eventually page a human rather than wait to be grepped — that is a
  real monitoring-pipeline addition (e.g. a log-based alert once this
  service has a log aggregator, or a Prometheus counter once it is wired
  into `infra/observability/`), which is deployment infrastructure this
  task does not have standing to add. Until then, grepping the above after
  every staging verification session is the manual equivalent.
