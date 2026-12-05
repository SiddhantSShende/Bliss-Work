# Backups & Point-in-Time Recovery

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `infra/postgres/PGBACKREST-SETUP.md` | [Activating WAL archiving / PITR (A7) — prepared, not yet applied](#merged-record-activating-wal-archiving--pitr-a7--prepared-not-yet-applied) | `fdb2d710b0ca66a7` |
>
> **Folded in 2026-12-05** (integrated by subject, not verbatim): the three former files `BLISSWORK_REMEDIATION/AEIV/BLISSWORK_BACKUP_RESTORE_VERIFICATION_RUNBOOK.md`, `…_BACKUP_INFRASTRUCTURE_IMPLEMENTATION_REPORT.md` and `…_ORGANISATION_RECOVERY_DESIGN.md` now live in [Backup and restore-verification runbook](#backup-and-restore-verification-runbook-subscription-deletion-gate) (the runbook), [Organisation-level recovery](#organisation-level-recovery-option-b) (the design) and [Backup infrastructure: verification evidence and status](#backup-infrastructure-verification-evidence-and-status-2026-12-04) (the implementation report). Code, units and alert rules that cite the old file names mean these sections.
>
> **Last verified 2026-12-05 (static, read-only):** the scripts, units, compose wiring, metrics, 14 `backup.yml` alerts and 20 verifier block reasons named below were checked to exist in the source tree. Nothing was executed and no host was queried; production state is **Unknown** unless a statement says otherwise.


## Encrypted logical backups (any environment)

`scripts/backup-db.sh` dumps every service database and streams each through
AES-256-CBC so plaintext never lands on disk:

```sh
BACKUP_ENCRYPTION_KEY='<strong-passphrase>' ./scripts/backup-db.sh
# -> backups/<db>-<UTC-ts>.sql.enc  for all nine databases (authdb taskdb messagingdb notificationdb emaildb
#    integrationsdb telemetrydb stickydb billingdb), plus globals-<ts>.sql.enc (roles), media-<ts>.tar.enc
#    (chat attachment volume) and a signed bk-<ts>-<8hex>.manifest.json(+.sig) — see the runbook below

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

**PITR itself is documented above, not deployed.** The only mechanism is the
nightly logical-dump path (`blisswork-backup.timer`, below) —
`archive_mode`/`archive_command` are not set on the `postgres` service
(`docker-compose.prod.yml` still pins the stock `postgres:17-alpine` image, checked
2026-12-05), so RPO is bounded by the nightly backup window (~24h), not continuous.
**Where the timer runs is host-specific:** `infra/systemd/README.md` records it as
installed on the original production VPS on 2026-08-06 (not re-checked). On the VM this
repository is checked out on, the 2026-11-26 audit
([operations/INCIDENTS_AND_HARDENING.md](operations/INCIDENTS_AND_HARDENING.md) §3) found **no scheduled backup of
anything**, and `systemctl list-timers 'blisswork-*'` on 2026-12-05 shows only
`blisswork-vm-memory.timer`. Install with `infra/systemd/install-backup-timers.sh` (dry run by default; see
"One-time provisioning"). `/var/backups/blisswork` is root-only and was not readable for this check.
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

### Signed manifests and restore evidence (schema 2) — what "proven recoverable" means

`backup-db.sh` now ends every successful run with `bk-<UTC-ts>-<8hex>.manifest.json` (identity, coverage of all nine databases + `globals`
+ media, size and SHA-256 of every artifact) and an Ed25519 detached signature `<manifest>.sig`. `restore-test.sh` writes
`<backup_id>.restore-test.json` + `.sig`, bound to the manifest's SHA-256: it records the databases restored, the media extraction, the integrity
checks, and per-organisation recovery (`organisations.requested/recovered/failed`). A manifest is **not** proof of recovery; only restore evidence
with `status: success` that lists the organisation is. Subscription deletion (auth-svc `BackupVerifier`) accepts nothing less.

* Key: `scripts/backup-keygen.sh` once, on the backup host (private key root-only 0600, never leaves it). Public key to `./keys/backup-manifest-ed25519.pub.pem`.
* auth-svc mounts the backup directory **read-only** and reads it through group `BACKUP_READ_GID` (default 10099): `docker-compose.prod.yml`
  (`group_add`, `BILLING_BACKUP_MANIFEST_DIR=/backups`). It can verify, never forge or alter.
* Metrics (`blisswork_backup_*`, `blisswork_restore_test_*`) and alerts: `infra/observability/prometheus/rules/backup.yml`.
* Retention: `BACKUP_KEEP_DAYS` (14) governs artifacts, manifests, signatures and restore evidence alike.
* Procedures, field reference, failure handling: [Backup and restore-verification runbook](#backup-and-restore-verification-runbook-subscription-deletion-gate) below.
  Organisation-level recovery (Option B: restore the cluster, extract the organisation): [Organisation-level recovery](#organisation-level-recovery-option-b) below.
* Self-test on disposable infrastructure: `bash scripts/ci/backup-restore-selftest.sh` (about 6-10 minutes; needs Docker, openssl, python3; not wired into CI as of 2026-12-05).

**What the nightly restore test does (tree, 2026-12-05):** selects the newest signed manifest, verifies its signature and every artifact's size/SHA-256,
starts a scratch Postgres (`RESTORE_TEST_PG_IMAGE`, default `postgres:17-alpine`; `--network none`, 2 GiB memory limit, no host mounts), applies the globals and checks all nine
service roles exist, restores the nine databases (fails on zero tables, zero total rows, or any unvalidated **foreign key**; unvalidated CHECK constraints such as auth-svc 0041's deliberate `NOT VALID`
check are only noted in the evidence), extracts the media tar to a 0700 temp directory, then proves per-organisation recovery. Details and exit codes: runbook below.

**Not in any backup** (see [operations/INCIDENTS_AND_HARDENING.md](operations/INCIDENTS_AND_HARDENING.md) §3.5): Redis, Kafka, `.env`/`.env.prod`, `keys/` (JWT pair),
`infra/postgres/certs`, `caddy_data`, `livekit.yaml`. `DATA_MASTER_PASSPHRASE`/`DATA_MASTER_SALT` unlock the encrypted columns — a database restore without them is unreadable, and so is
every backup if `BACKUP_ENCRYPTION_KEY` is lost (keep a copy off the host). Plain table restore: `scripts/restore-db.sh <file.sql.enc> <targetdb>` (single transaction, rolls back on error).

## Backup and restore-verification runbook (subscription-deletion gate)

Audience: the engineer operating the backup host, and whoever decides whether a subscription deletion may proceed. **Status: Implemented/verified on disposable infrastructure only (2026-12-04); not installed, enabled or deployed on any production host.** Permanent deletion stays disabled and unscheduled (`scripts/billing-deletion.sh` is "NOT installed by anything"; no `infra/systemd` unit exists for it). Cited as "the runbook" by `docker-compose.prod.yml`, `infra/systemd/README.md`, `infra/observability/prometheus/rules/backup.yml`, `infra/observability/tests/rules/backup_rules.test.yml` and `services/auth-svc/app/billing/backup_verification.py`.

### Principles

1. A manifest is not proof of recovery, and a successful backup command is not proof of recovery. Only a **signed restore-test evidence file** with `status: success`, bound to the exact manifest, that lists the organisation under `organisations.recovered`, is.
2. The backup host signs; auth-svc only verifies. The Ed25519 private key lives on the backup host (root, 0600). auth-svc has the public key and a **read-only** view of the backup directory: it cannot forge, alter or delete evidence.
3. Every failure fails closed. No evidence means no deletion. Stale evidence for a backup is deleted before it is re-tested, so "no evidence" is the worst case, never a leftover pass.
4. There is no off-switch and no bypass flag; restore evidence is mandatory. Gate order is unchanged: eligibility, AEIV, backup (`BackupVerifier`), then a re-check **inside** the destructive transaction (evidence replaced or expired between check and purge blocks it: `backup_invalid_before_purge`, `backup_evidence_expired`).

### Moving parts

| Component | File | Runs | Produces |
|---|---|---|---|
| Backup | `scripts/backup-db.sh` (`blisswork-backup.service`, timer 02:30 UTC ±5 min) | nightly | `<db>-<ts>.sql.enc` x9, `globals-<ts>.sql.enc`, `media-<ts>.tar.enc`, `bk-<ts>-<8hex>.manifest.json` + `.sig` |
| Off-host copy | `scripts/backup-offsite.sh` (second `ExecStart` of the backup unit) | after a successful backup | rsync (no `--delete`) of `*.sql.enc`, `*.tar.enc`, manifests, signatures and restore evidence |
| Restore test | `scripts/restore-test.sh` (`blisswork-restore-test.service`, timer 03:30 UTC) | nightly, `After=` the backup, no `Requires=` | `<backup_id>.restore-test.json` + `.sig` |
| Org recovery SQL | `scripts/sql/org_recovery.sql` | inside the restore test only (scratch DB) | per-organisation extract and merge-rehearsal verdicts |
| Helpers | `scripts/lib/backup_evidence.py`, `scripts/lib/backup-trust.sh` | both scripts | manifest/evidence assembly, size + SHA-256, sign/verify, Pushgateway push |
| Key generation | `scripts/backup-keygen.sh` | once | Ed25519 key pair (refuses to overwrite) |
| Verifier | `services/auth-svc/app/billing/backup_verification.py` | every deletion check | `BackupEvidence` or a `backup_*` block reason |
| Self-test | `scripts/ci/backup-restore-selftest.sh` | on demand | pass/fail for the whole chain on disposable infrastructure |

Freshness and retention (existing policy, no new values): `BACKUP_KEEP_DAYS=14`; backup freshness 26 h (`BILLING_BACKUP_MAX_AGE_HOURS`); restore-test age 192 h (`BILLING_BACKUP_RESTORE_TEST_MAX_AGE_HOURS`); verification timeout 600 s (`BILLING_BACKUP_VERIFY_TIMEOUT_SECONDS`); evidence TTL 300 s (`BILLING_BACKUP_EVIDENCE_TTL_SECONDS`); all UTC. Pruning runs only after a fully successful backup (never after exit 1 or 3): artifacts by file mtime older than the window, and a manifest together with its `.sig` and restore evidence once the manifest is older than the window.

### One-time provisioning (backup host) — **[AUTH] not done in production**

```bash
# [WRITE] on the backup host, as root
mkdir -p /etc/blisswork/backup-signing && chmod 0700 /etc/blisswork/backup-signing
scripts/backup-keygen.sh /etc/blisswork/backup-signing      # private manifest-ed25519.pem 0600; public manifest-ed25519.pub.pem 0644
groupadd -g 10099 blisswork-backup-read                       # numeric gid must equal BACKUP_READ_GID
install -m 0644 /etc/blisswork/backup-signing/manifest-ed25519.pub.pem <repo>/keys/backup-manifest-ed25519.pub.pem
```

* Back the private key up **offline**. It cannot be regenerated: a new key invalidates all earlier evidence, which is safe (deletion blocks until a new backup + restore test exist).
* Rotation: generate a new pair, install the new public key, run a backup and a restore test, then retire the old key. During the gap deletion is blocked (`backup_manifest_untrusted`).
* The units already carry `BACKUP_MANIFEST_SIGNING_KEY=/etc/blisswork/backup-signing/manifest-ed25519.pem` and `BACKUP_READ_GID=10099`; `backup-db.sh` then applies the group (`chgrp`, files 0640, directory 0750).
* Timers: `infra/systemd/install-backup-timers.sh` (dry run unless `--apply`; needs `--offsite-remote user@host:/path` or `--local-only`) renders host-correct copies of the four units and checks the **encryption** key file (`/etc/blisswork/backup.key`, root 0600, >= 32 bytes). It does **not** create or check the signing key or the read group, so do the block above first. The `*.pub.pem` is gitignored (`keys/*.pem`); `keys/` currently holds only the JWT pair in this checkout, so the public key is absent here.
* **Consequence of a missing/unreadable signing key** (tree reading, not run): `backup-db.sh` exits 3 after the dumps succeeded, and because the backup unit is a `oneshot` with `backup-offsite.sh` as the next `ExecStart`, the off-host copy is skipped for that run; the restore test exits 4.

### auth-svc wiring (compose, not `.env`)

`docker-compose.prod.yml`, service `auth-svc` (present in the tree, **not applied**): `BILLING_BACKUP_MANIFEST_DIR=/backups`, `BILLING_BACKUP_MANIFEST_PUBKEY_FILE=/keys/backup-manifest-ed25519.pub.pem` (via the existing `./keys:/keys:ro` mount), `group_add: ["${BACKUP_READ_GID:-10099}"]` (auth-svc runs as uid 10001 and joins that group only), and a bind mount of `${BACKUP_DIR:-/var/backups/blisswork}` to `/backups` with `read_only: true`.

A missing or unreadable mount, missing key or unreadable key makes the verifier raise `backup_missing` / `backup_signing_key_not_configured` / `backup_signing_key_unreadable`; the deletion is blocked and nothing is deleted. Setting these variables does **not** enable deletion (that needs the executor flag and a timer that are deliberately absent). Deploy precondition: the host directory must exist and be group-readable before auth-svc is (re)created, otherwise Docker creates an empty root-owned directory and the gate reports `backup_missing` (safe, but alerting; auth-svc still starts).

### Manifest and evidence field reference

**`bk-<UTC ts>-<8hex>.manifest.json` (schema 2) + `.sig`**

| Field | Meaning |
|---|---|
| `schema` | `2`; the verifier rejects any other value |
| `backup_id` | `bk-<ts>-<8hex>`; equals the file stem |
| `status` | `success`. A failed run writes **no** manifest |
| `type`, `scope` | `logical_dump`, `full_cluster`. An organisation-scoped manifest is accepted only if it lists the organisation (`org_ids`) |
| `created_at`, `completed_at` | UTC ISO-8601, consistency checked; `completed_at` must postdate the organisation's suspension |
| `artifacts[]` | one per database (9), `globals`, and `media` when included: `database`, `type`, `path` (must carry this set's timestamp), `bytes`, `sha256`, `created_at` (inside the run), `verification` |
| `media` | `included` or `not_applicable`. `not_applicable` only when messaging-svc is running and no `blobs/` tree exists; a stopped messaging-svc fails the backup |
| `retention_days` | the configured `BACKUP_KEEP_DAYS` |
| `tool` | `backup-db.sh`, versions of `pg_dump` and `openssl` |

`.sig` is base64 of the Ed25519 signature over the **exact bytes** of the manifest (signature file is renamed into place before the manifest, so a manifest never appears without its signature).

**`<backup_id>.restore-test.json` (schema 1) + `.sig`**

| Field | Meaning |
|---|---|
| `backup_id`, `manifest_sha256` | binds the evidence to one manifest; any change to the manifest breaks the binding |
| `status` | `success` or `failed`. `failed` is written whenever possible and is itself a block (`backup_restore_failed`) |
| `environment` | `isolated: true`, `network: none`, `production_credentials: false` (the verifier requires all three) |
| `globals_applied`, `databases_restored[]` | all nine databases and the globals must be present |
| `media` | `not_applicable` or `{restored, files, bytes}`; must agree with the manifest |
| `integrity` | `tables`, `rows`, `checks[]` (`manifest_signature_and_artifact_checksums`, `cluster_globals_applied`, `row_counts`, `constraints_validated`, `media_restored`/`media_not_applicable`, `organisation_recovery`); every check must be ok |
| `organisations` | `requested[]`, `recovered[]`, `failed[]`, `detail`; the organisation must be in `recovered` |
| `failures[]` | must be empty for success |

### Verifier block reasons (20; every failure test asserts nothing was deleted)

* Manifest: signature `backup_manifest_untrusted`; parse/schema `backup_manifest_corrupt`; status `backup_failed`; scope `backup_wrong_organisation`; age > 26 h `backup_stale`; completed before suspension `backup_predates_suspension`; databases + globals + media coverage `backup_incomplete`; artifact absent `backup_unretrievable`; size/SHA-256 mismatch `backup_corrupt`.
* Restore evidence: absent, unsigned, unbound, older than the backup, or older than 192 h `backup_restore_unverified`; status `backup_restore_failed`; organisation not in `recovered` `backup_organisation_not_recovered`.
* Operational: `backup_verification_not_configured`, `backup_signing_key_not_configured`, `backup_signing_key_unreadable`, `backup_missing` (also a missing mount), `backup_verification_timeout`, `backup_verification_unavailable`.
* Inside the deleting transaction: `backup_invalid_before_purge`, `backup_evidence_expired`.

### Procedures

**Take a backup now** [WRITE]: `sudo systemctl start blisswork-backup.service`, then `journalctl -u blisswork-backup -n 60`, and confirm `bk-*.manifest.json` + `.sig` exist. Exit codes: 0 ok; 3 manifest/signing problem (artifacts kept, no manifest); 1 a database, globals or media leg failed. On exit 1 no manifest is written and `.part` files are removed, but artifacts of legs that did verify stay on disk, unmanifested (ignored by the restore test and verifier, pruned by age) — the source documents' "no partial set" means "no usable set".

**Prove it restores** [WRITE]: `sudo systemctl start blisswork-restore-test.service`. Exit codes: **0** passed; **1** failed (a signed `failed` evidence file is written when possible); **4** key/signing problem (no evidence is better than a false one); **5** restore OK but some organisations were not recoverable (evidence `success`, organisation under `organisations.failed`, alert `OrganisationRecoveryFailing`). Ad hoc organisation: `RESTORE_TEST_ORGS="<uuid>" scripts/restore-test.sh`. Other knobs: `RESTORE_TEST_SAMPLE` (2), `RESTORE_TEST_MAX_ORGS` (50), `RESTORE_TEST_TMP` (`/var/tmp`), `PUSHGATEWAY_URL`, `SMTP_*`/`ALERT_EMAIL_TO` (failure mail; that alert path has not been exercised).

**Read the verdict** (read-only):
```bash
python3 -m json.tool /var/backups/blisswork/bk-*.restore-test.json | less
openssl pkeyutl -verify -pubin -inkey keys/backup-manifest-ed25519.pub.pem -rawin -in <file> -sigfile <(base64 -d <file>.sig)
```

**A restore test failed:** (1) `journalctl -u blisswork-restore-test` — the first `FAILED[<step>]` line names the cause (`restore_<db>`, `globals`, `media_restore`, `artifact_integrity`, `manifest_untrusted`, ...). (2) Do **not** make deletion pass by editing evidence: it is signed and bound; an edited file is `backup_manifest_untrusted`. (3) [WRITE] fix the cause (key, disk, corrupted artifact, image); take a new backup if an artifact is damaged, then re-run the restore test. Deletion unblocks by itself on the next executor run (which is not scheduled today).

**Disk full / storage low** (`BackupStorageLow`): a write failure fails the run and removes the partial `.part` files but frees nothing. [WRITE] prune off-host-confirmed old sets or extend the volume; never delete the newest manifest + evidence pair.

**Real recovery of an organisation:** see "Organisation-level recovery" below; always on a separate host or cluster first.

### Monitoring

Metrics are pushed (best effort) to the Pushgateway (`127.0.0.1:9099`, jobs `blisswork_backup` and `blisswork_restore_test`); `*_last_success_timestamp_seconds` is pushed only on success: `blisswork_backup_{last_run_ok,artifacts_ok,manifest_ok,duration_seconds,last_success_timestamp_seconds,manifest_last_success_timestamp_seconds,dir_free_bytes,dir_size_bytes,dir_used_bytes}`, `blisswork_restore_test_{last_run_ok,evidence_written,duration_seconds,organisations_recovered,organisation_recovery_failures,last_success_timestamp_seconds}`, and from the deletion job `blisswork_billing_deletion_backup_verification_{failures,seconds_max,attempts}`. No label carries an organisation or tenant identifier (asserted by promtool tests).

| Alert (`prometheus/rules/backup.yml` unless noted) | Severity | Meaning / first action |
|---|---|---|
| BackupFailed | critical | last run non-zero: read the journal |
| BackupManifestNotWritten | critical | artifacts ok, no signed manifest: signing key |
| BackupStale / BackupManifestStale | critical | > 26 h without success; deletion blocked `backup_stale` |
| BackupNeverReported / RestoreTestNeverReported | warning | nothing ever pushed (the state wherever the units are not installed), `for: 30h` |
| BackupStorageLow | warning | < 10 GiB or < 10 % free |
| BackupRunSlow / RestoreTestSlow | warning | > 3 h / > 2 h |
| RestoreTestFailed | critical | restore failed: see "A restore test failed" |
| RestoreTestEvidenceNotWritten | critical | passed but unsigned: key / write access |
| RestoreTestStale | critical | > 192 h without a passing test |
| OrganisationRecoveryFailing | critical | an organisation could not be recovered (exit 5) |
| RestoreTestRecoveredNoOrganisations | warning | nothing proved organisation-level recovery |
| BillingDeletionBackupVerificationFailing (`billing_deletion.yml`) | warning | deletion blocked by a `backup_*` reason, including a missing mount |
| BillingDeletionBackupVerificationSlow (`billing_deletion.yml`) | warning | verification > 5 min (timeout 10 min) |

The rules are covered by promtool tests (`infra/observability/tests/rules/backup_rules.test.yml`, `billing_deletion_rules.test.yml`; promtool 2.55.1 passed on 2026-12-04, and `.github/workflows/infra-policy.yml` runs `promtool check/test rules` over these directories). **Loading the rules into a running production Prometheus and routing the alerts is not done** (the compose Prometheus mounts `infra/observability/prometheus/rules/`, but whether the observability stack runs in production is Unknown).

### Known limitations

* The self-test and unit tests prove the scripts and verifier on **disposable** infrastructure with seeded data. They are not production evidence: the production signing key, mount, units and timers do not exist, and production backups were deliberately not read.
* No AEIV test environment exists, so deletion gate 2 (AEIV) was exercised only against the repository's simulator.
* `org_keys` live inside the backup: an organisation recovered from a backup is readable only while that backup (and `BACKUP_ENCRYPTION_KEY`, the root of trust for it) exists; crypto-shredding takes effect for backups only after the retention window.
* The restore test's organisation selection is "pending deletion + named + sample"; an organisation outside it is not proven by that night's run. Other limits: "Organisation-level recovery" below.

## Organisation-level recovery (Option B)

**Status: Implemented/verified on disposable infrastructure only; not deployed.** Question answered: how can BlissWork prove, before an irreversible permanent organisation deletion, that **one organisation** can be recovered from a backup taken after its suspension? Not to be confused with *Owner* recovery (dead-Owner handover), which is [operations/OWNER_GOVERNANCE.md](operations/OWNER_GOVERNANCE.md) §8.

### Data layout that constrains the design

* Nine service databases in one PostgreSQL cluster (`authdb taskdb messagingdb notificationdb emaildb integrationsdb telemetrydb stickydb billingdb`); backup = one `pg_dump` per database + `pg_dumpall --globals-only`, each encrypted, + one tar of the messaging media volume.
* An organisation has **no database of its own**. Its rows are spread across all databases, tagged by `org_id` (nearly every table) and rooted at the `orgs` row in `authdb`; the foreign-key closure outside `org_id`-tagged tables is small (shared parents such as identities/roles, dependents of extracted parents).
* Media: attachment *metadata* is in `messagingdb`; bytes are files under `blobs/<org>/...` on the messaging volume. Metadata without blobs is not a recovered organisation.
* Cross-database references (e.g. a message's user id living in `authdb`) carry no foreign key.

### Decision: Option B (full-cluster restore, then extract the organisation) — chosen

**Option A (per-organisation backup artifacts) rejected:** no per-organisation schema, so it needs custom export code (a row filter over ~all tables + the FK closure; `pg_dump` has no `--where`) kept in lock-step with every migration (a missed table is silent data loss); cost grows linearly with tenants; it still needs a restore to prove anything; and it multiplies sensitive copies. **Option B:** prove the operation that would actually be performed in an incident, on the backup that already exists (already encrypted and shipped off-site), with no second artifact class that could drift. If a future change makes extraction impossible (a table the procedure cannot extract, an unhandled multi-column FK), `org_recovery.extract` returns not-ok and **deletion of that organisation stays blocked** — the intended fail-safe.

### How the restore test proves it

1. Restore all nine databases, globals and media into a disposable scratch Postgres (`--network none`, scratch password, no host mounts, media in a 0700 temp directory wiped on exit).
2. Organisation set: every organisation with a deletion job in status `scheduled`, `failed` or `running` in the restored `authdb.organization_deletion_jobs`, plus any in `RESTORE_TEST_ORGS`, plus a sample (default 2, `RESTORE_TEST_SAMPLE`) of non-deleted organisations, capped at `RESTORE_TEST_MAX_ORGS` (50). **Tree vs design:** the design calls the sample "random"; the script takes the first N non-deleted organisations `ORDER BY id`, i.e. deterministic and the same ones each night unless the set changes.
3. In each of the nine databases, `scripts/sql/org_recovery.sql` (installed only into the scratch cluster):
   * `org_recovery.extract(org)` copies the organisation's rows (org_id-scoped tables, the `orgs` root, then an FK closure to a fixed point, at most 12 rounds) into schema `recovered`, then **proves** the extract: primary keys unique, every single-column FK satisfied inside the extract, non-empty `orgs` row in `authdb`. Multi-column FKs and types without equality (json) are reported as errors (result not-ok), never silently skipped.
   * `org_recovery.rehearse_merge(org, other)` loads *another* organisation's extract into an occupied target schema, merges the recovered organisation with `ON CONFLICT DO NOTHING`, and proves nothing of the other organisation or any shared row changed and every recovered row is present and identical. It never overwrites. **Tree finding:** when the backup holds only one organisation there is no `other`, and the script records `merge: ok (skipped: no other organisation exists in this backup)` — the merge rehearsal is then not performed, yet the organisation can still be marked recovered.
4. Media: every `attachments.storage_path` of the recovered organisation is checked against the restored media tree (file exists, size matches, path lies under that organisation's own `blobs/` tree; an escaping path is a failure).
5. Write the signed evidence with `organisations{requested, recovered, failed, detail}`. An organisation is `recovered` only if every database line and the media line is ok. A per-organisation failure (exit 5) does **not** invalidate the backup: evidence stays `success`, the organisation is listed under `failed`, its deletion is blocked (`backup_organisation_not_recovered`). A failure of the restore itself is `status: failed` and blocks every deletion (`backup_restore_failed`).

### Production recovery procedure (an actual incident; never run by the executor; not rehearsed end to end on production data)

1. [AUTH] Declare the incident; stop writes for the organisation if still reachable. Do not run the deletion executor.
2. [WRITE] On a **separate** host or disposable cluster, restore the newest set per the runbook: verify the manifest signature and checksums, restore globals and the nine databases, extract the media tar.
3. [WRITE] `SELECT org_recovery.extract('<org uuid>');` in each database; require `ok: true` in all of them.
4. Review the `recovered` schema counts against the evidence file's `organisations.detail`.
5. [AUTH][WRITE] Merge into the target with the same `ON CONFLICT DO NOTHING` semantics as `rehearse_merge`, per database, in a transaction, after a snapshot of the target; copy the organisation's blobs (only paths under `blobs/<org>/`).
6. Re-run application-level checks (login, a workspace list, a message with an attachment), then reopen writes.

This is a manual, supervised procedure, not an automated tool; it is rehearsed nightly in disposable form (extract + merge rehearsal) by `restore-test.sh` where installed. No per-organisation export is produced for customers or direct re-import.

### Limitations (stated, not hidden)

1. Cross-database references are not verified (a recovered message's author id is not checked against the recovered `authdb`).
2. `outbox`, `consumed_events`, `idempotency_keys` and similar event plumbing carry no organisation FK and are neither extracted nor claimed (regenerated by the system).
3. A non-identical primary-key conflict (a recovered row vs a *different* live row with the same key) cannot be constructed from one consistent backup: no-overwrite, no-disturbance and idempotency are proven; that conflict is documented, not tested.
4. Media: the archive is plaintext inside its encryption layer and is extracted to a 0700 temp directory during the test. S3/object-store media is **not covered** (messaging volume only).
5. Sampling: organisations other than pending-deletion ones are sampled, not exhaustively proven each night.
6. The proof is "recoverable as of the dump", not "as of the instant of deletion"; the gate requires the backup to postdate the suspension and be within the freshness window. Restore time and production-sized behaviour are unmeasured.

## Backup infrastructure: verification evidence and status (2026-12-04)

**Verdict: PARTIALLY COMPLETE** (source-only; branch `Prod-Sid`, base `736ed31b`; nothing deployed, installed, enabled, committed or pushed). The full chain works end to end **on disposable infrastructure**: real backup script, signed manifest, real isolated restore, organisation extraction and merge rehearsal, signed evidence, auth-svc (uid 10001, read-only mount) verifies it, and the deletion executor accepts valid evidence and rejects every invalid case. It is **not** production-verified because: nothing is installed on a production host (no signing key, manifest, evidence, mount, `BILLING_BACKUP_MANIFEST_DIR`, or enabled restore-test timer; `/var/backups/blisswork` is root-only and was not read); the self-test is a rehearsal with seeded data, not proof that production data restores; no AEIV test environment exists; and the limitations above are unmeasured at production size. Every due deletion is therefore still blocked (`backup_verification_not_configured`, or `backup_missing`/`backup_restore_unverified` once a mount exists without evidence).

**Self-test** (`bash scripts/ci/backup-restore-selftest.sh`, 2026-12-04, final run **45 passed, 0 failed**): throw-away cluster (nine databases, real migrations, two seeded organisations with foreign keys and real blobs), real `backup-db.sh` and `restore-test.sh`, then auth-svc's tests against the real artifacts as uid 10001 through a read-only mount. It showed: keys (0600, never overwritten, signature verifies with the public key alone); manifest identity/coverage and recomputed size + SHA-256; the verifier **refuses** a manifest before any restore test; evidence bound to the manifest hash and isolated; organisations A (pending deletion) and B (sampled) accepted, an unrecovered one refused; every injected backup failure (missing database, media service down, write failure, manifest failure = exit 3, interrupt) leaves no manifest; every injected restore failure (corrupt artifact, wrong key, corrupt media tar with valid checksum, missing roles, orphan-FK rows) writes FAILED evidence, never success; unknown organisation gives exit 5 with evidence `success`; retention prunes sets older than 14 days; the 7 real-artifact executor tests (valid evidence gives `would_delete`/deleted on the disposable DB, invalid gives blocked, nothing deleted).

**Defects the self-test found in the shipped scripts (fixed in source):** migration 0041's deliberate `NOT VALID` CHECK failed the restore (now only unvalidated foreign keys fail); `df -P` with `--output` aborted the restore; under `set -e`/`pipefail` a trailing `[ ... ] && echo` aborted `finalize()` before cleanup and returned 1 instead of 5 (now `set +e` in `finalize` and in `backup-db.sh`'s EXIT handler).

**Regression (2026-12-04, `tools/dev/python-svc-sandbox.sh`):** auth-svc unit 773 passed; integration 798 passed, 7 skipped, 1 pre-existing unrelated error (`test_admin_success_paths.py::test_platform_breakdown_marks_android_unavailable_never_fabricates_zero`, no Docker socket in the sandbox); `tests/test_backup_verification.py` 47 passed; promtool 2.55.1 and ruff 0.8.6 clean. Unit and integration suites run separately (two test files share the basename `test_super_admin_login.py`). Tree check 2026-12-05: the alerts, block reasons and metric names above exist as described; the self-test was **not re-run**.

**Remaining actions before staging verification (none performed)** — owner decisions U-1, U-3, U-4, U-5, U-6 and U-7 are in [billing/AEIV_SUBSCRIPTION_INTEGRATION.md](billing/AEIV_SUBSCRIPTION_INTEGRATION.md#receiver-gaps-found-by-the-reconciliation-probes-in-a-scratch-copy-2026-12-04-and-tree-status) (G-01, backup verification, remains a production blocker there):
1. [AUTH] Provision the signing key (`scripts/backup-keygen.sh`) and install the public key where auth-svc mounts it.
2. [AUTH] Review and apply the compose change (read-only mount, `group_add`); install and enable the restore-test timer; confirm real backups produce a manifest.
3. [AUTH][WRITE] Run one real backup and restore test on the production host **outside** the deletion path, and check the evidence with the dry run of `python -m app.jobs.billing_deletion` (expect `would_delete` only for a genuinely recovered organisation).
4. Load `backup.yml` and `billing_deletion.yml` into Prometheus and route them.
5. Exercise the AEIV gate against a real AEIV test environment (does not exist).
6. Only then consider an authorised, reviewed deletion timer, dry-run first.

**Documentation discrepancies found 2026-12-05 (unresolved, owners of those files to fix):** `infra/systemd/README.md` says the backup covers "all six service databases" and the restore test "all seven" — the scripts cover nine; `docs/operations/INCIDENTS_AND_HARDENING.md` §3.3 says `infra/postgres/PGBACKREST-SETUP.md` is missing (it was merged into this file on 2026-11-26) and `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` row "Backups, PITR, restore tests" still cites that missing file; `INCIDENTS_AND_HARDENING.md` §3.7 restore procedure and §3.4 end-to-end run pre-date the signed-manifest chain and do not mention manifest/evidence verification (consistent otherwise: nine databases, globals, media, install via `install-backup-timers.sh`, no scheduled backups on this VM at 2026-11-26).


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
