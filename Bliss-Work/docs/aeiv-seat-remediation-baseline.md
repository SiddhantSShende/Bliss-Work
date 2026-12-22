# AEIV add-seats remediation: baseline before editing (Phase 0)

Date: 2026-12-22, ~09:45 UTC. Written before any edit of this remediation.

## Repository state

- Repository: BlissWork, working copy `/home/blisswork/projects/Bliss-Work/Bliss-Work` (git root one level up). Branch `Prod-Sid`, HEAD `c5bc9849`. Running prod auth-svc containers use image `task-board/auth-svc:c5bc9849` (read from `docker ps`).
- 118 modified or untracked paths. Not mine and left alone: about 100 UI files (`packages/app/src/features`, `routes`, `packages/ui`, locales, `docs/UI_GEOMETRY_REFINEMENT.md`) and `CODING_PRACTICES_CLAUDE.md`.
- Mine from the earlier seat sessions (all uncommitted): `services/auth-svc/app/{billing/events.py, billing/snapshot_rules.py, config.py, routes/billing.py, routes/aeiv_webhook.py}`, migration `0046` and its rollback, seat tests and `tests/fixtures/aeiv_seat_contract_vectors.json`, `packages/app/src/lib/billingHandover*.ts`, seat docs under `docs/aeiv-seat-*.md`.
- `AEIV_SEAT_CONTRACT_SOURCE.zip` is untracked at the repo root: must not be committed.

## AEIV source: NOT the implemented version

The only AEIV source on this machine is that zip (extracted outside the repo; sha256 of the zip `4b9aa884…bcdb`). Its manifest says: base commit `6834b84`, uncommitted working tree, archived 2026-12-22 07:56. It predates AEIV's add-seats implementation of `checkout_request_id`, `additional_qty` in `change_payment`, `period_start/period_end` in `change_payment`, and header-aware dispatch (grep finds none of them). AEIV is on another VM. **Nothing on the AEIV side can be verified or changed from here**, and this remediation does not pretend otherwise.

## Defects at baseline (BlissWork side)

| ID | Defect |
|---|---|
| B-1 | `X-BlissWork-Event-Status` uses `processed|stale|conflict|orphaned|failed|received`; `processed` is returned both when seats were applied and when nothing was granted; there is no `duplicate` or `applied`. |
| B-2 | A `conflict` / `orphaned` / `failed` event is terminal in practice: a redelivery of the same event id is deduplicated and never re-evaluated; there is no operator reprocess; no attempt history. |
| B-3 | No feature flag for add-seats. |
| B-4 | `change_payment` carries no `period_start/period_end`; a deferred emission could attach a later period (R-7). |
| B-5 | `test_billing_sync_job.py::test_a_renewal_restores…` fails from 2026-12-22 09:00 UTC (hard-coded Nov 22 + 30 d period). |
| B-6 | Header tests missing for orphaned, failed, received, empty; thin concurrency coverage. |

## Operational facts found (read-only)

- This host has only `blisswork-vm-memory.timer` installed (`/etc/systemd/system`). `blisswork-billing-sync.{service,timer}` exist only in `infra/systemd/` and are not installed.
- Those unit files hard-code `/home/ubuntu/BlissWork/Bliss-Work/...` (WorkingDirectory, ExecStart, Documentation) and `After/Requires=snap.docker.dockerd.service`. The real path here is `/home/blisswork/projects/Bliss-Work/Bliss-Work`. The units would fail as written.
- `scripts/billing-sync.sh` finds a healthy auth-svc container and `docker exec`s the job; the job takes an advisory lock, so overlapping runs are safe.
- `.env.prod` now contains the names `AEIV_API_SECRETS`, `AEIV_EVENT_SECRETS`, `AEIV_BILLING_ORIGIN`, `AEIV_BILLING_PAGE_URL`, `BLISSWORK_APP_URL` (names only checked; values never read). Earlier documents said these were absent; they are not now.
- `scripts/prune-event-tables.sh` prunes only the auth-svc `outbox`, published rows older than 7 days. It does **not** touch `billing_events`, so a conflicted event is never pruned.
- Env reaches auth-svc through `env_file: .env.prod` (x-svc-defaults), so a new setting needs no compose change.
