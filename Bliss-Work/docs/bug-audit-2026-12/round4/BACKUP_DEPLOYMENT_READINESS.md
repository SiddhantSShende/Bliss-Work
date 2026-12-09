# Backup / disaster-recovery deployment readiness

Status: **CONFIRMED, NOT FIXED — BLOCKED BY EXTERNAL DEPENDENCY.** **No production backup exists. This document does not claim one does.** On this host there is no dump in `/var/backups/blisswork`, no installed `blisswork-backup*` timer, no `/etc/blisswork/backup.key` and no offsite SSH key. Everything below is readiness evidence from isolated runs.

## 1. Evidence obtained this round (isolated)

| Check | Result |
|---|---|
| `bash scripts/ci/backup-restore-selftest.sh` (throw-away cluster, real migrations, two seeded orgs, signed manifests, deletion-executor gate, real auth-svc artifacts under uid 10001 and a read-only mount) | **45 passed, 0 failed** (re-run at the end of Round 4) |
| `infra/systemd/install-backup-timers.sh` dry run (default; nothing changed) | 0 problems, **2 warnings that would block `--apply`**: `/etc/blisswork/backup.key` missing; `/root/.ssh/blisswork-backup` missing. Units render host-correct (no `/home/ubuntu`, no snap paths), `systemd-analyze verify` clean. Offsite target shown is the placeholder `backup@offsite.invalid:/srv/blisswork`. Schedule: backup 02:30 UTC (+≤5 min), restore-test 03:30 UTC, both `Persistent=true`. |
| Failure notification | `scripts/backup-notify.sh` (journal CRIT, `/run` flag file, optional webhook; URL is a secret, never printed). **The installer does not wire it**: units lack `OnFailure=`. Proposed drop-in `infra/systemd/blisswork-onfailure.conf` (not installed). |
| Documentation errors | Plan 3 named `scripts/install-backup-timers.sh` (does not exist; real path `infra/systemd/install-backup-timers.sh`) — corrected. |
| Restore time (RTO) | **Not measured on production-sized data.** The self-test restores a tiny cluster only. |

## 2. Readiness checklist (each item: state → who decides → how it is verified)

| # | Requirement | State | Owner / approval | Verification when done |
|---|---|---|---|---|
| 1 | **Offsite target** (host, user, path, capacity, retention, **independent** of this VM/hypervisor and of its storage account) | Placeholder only | Infrastructure owner | `backup-offsite.sh` pushes; a *different* machine lists and decrypts a file |
| 2 | **Offsite SSH key** (`/root/.ssh/blisswork-backup`, restricted to the target, ideally append-only/`rrsync`) | Missing | Infra owner | Unit passes with `OFFSITE_REQUIRED=1` |
| 3 | **`BACKUP_ENCRYPTION_KEY`** (`/etc/blisswork/backup.key`, 0600 root) with a **copy off this host** held by a named custodian | Missing | Owner (custody decision) | Independent decrypt on another machine using only the escrowed copy |
| 4 | **`DATA_MASTER_PASSPHRASE` / `DATA_MASTER_SALT`** (unlocks encrypted columns; a DB restore without them is unreadable) | Required by the application; location and **escrow state not inspected / unknown** | Owner; at least two custodians | Restore into a lab with only the escrowed values; decrypt a sample column |
| 5 | **Manifest signing key** (`/etc/blisswork/backup-signing/manifest-ed25519.pem`, read by the deletion-executor gate) | Not present on this host | Owner | Signed manifest verifies with the public key off-host |
| 6 | **Alert webhook** (`BACKUP_ALERT_WEBHOOK` in `/etc/blisswork-backup.env`) and **OnFailure drop-ins** | Not configured | Owner picks channel | Failure drill: make the unit fail, observe the alert on a human-read channel |
| 7 | **Schedules** (backup 02:30, restore-test 03:30 UTC) and freshness checker | Rendered, not installed | Owner approves window | `systemctl list-timers`; one scheduled cycle observed |
| 8 | **Retention** (`BACKUP_KEEP_DAYS=14` local; offsite policy undefined) | Local default only | Owner (legal/retention) | Prune run leaves ≥ N restorable copies |
| 9 | **Integrity** (signed manifest + checksums) | Mechanism verified in self-test | — | `restore-test.sh` verifies signature + sha before restore |
| 10 | **Restore proof** (signed `restore-test` evidence) | Self-test only | Owner | First production restore-test passes in a non-prod target |
| 11 | **RPO / RTO** | RPO ≈ 24 h (nightly logical dump, no WAL archiving); RTO **unmeasured** | Owner sets targets | Timed restore of the first real backup |
| 12 | **Independent storage-failure scenarios** (see §3) | Not exercised | Owner | Tabletop + one real drill |
| 13 | **Media / uploaded files, Kafka, LiveKit/Caddy state** (`caddy_data`, `infra/postgres/certs`, `livekit.yaml`) | Dump covers databases; media tar covered by `backup-db.sh`; others per `docs/BACKUPS.md` | Owner | Included in the restore drill |

## 3. Independent-failure scenarios to rehearse

| Failure | Does the design survive? | Needs |
|---|---|---|
| Local disk / VM lost, offsite alive | Yes **if** keys escrowed (items 3–5) | Escrow |
| Offsite unreachable for days | Local 14-day copies cover; freshness alert fires after 26 h | Alert route (6) |
| Offsite and local both on the same hypervisor/storage | **No** — not independent | Different failure domain (1) |
| Encryption key only on the lost host | **No** — backups undecryptable | Escrow (3) |
| `DATA_MASTER_*` lost | **No** for encrypted columns, even with a good dump | Escrow (4) |
| Backup job silently stops | Detected only with the OnFailure drop-in + freshness unit | (6)(7) |
| Ransomware/mass-delete reaching the offsite key | Risk if the key allows delete | Append-only key (2) |

## 4. Order of operations after approval (each its own authorised production change)

1. Owner supplies offsite target and key custody (1–5). 2. Create keys and escrow copies; verify the escrow by decrypting elsewhere. 3. `infra/systemd/install-backup-timers.sh` (dry run again) then `--apply` from a **release copy** (units execute whatever the checkout holds). 4. Install `blisswork-onfailure.conf` for backup and restore-test units, notify/freshness units, set the webhook. 5. First run by hand; **gates G1–G5** from `round3/PLAN_3`: first backup, signed restore test, independent decrypt, offsite copy, one scheduled cycle + failure drill. 6. Measure RTO.

Rollback of the installation: `systemctl disable --now blisswork-backup.timer blisswork-restore-test.timer`; remove the drop-ins; units and artifacts are additive, nothing existing is modified.

## 5. Classification

Backups: **CONFIRMED, NOT FIXED — BLOCKED BY EXTERNAL DEPENDENCY.** Toolchain and notifier: **FIXED AND VERIFIED in isolation** (45/0), **not deployed**. This is a production recovery blocker and keeps the verdict at NOT READY.
