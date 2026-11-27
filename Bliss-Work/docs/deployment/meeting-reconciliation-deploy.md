# Meeting participant reconciliation: production preparation

**Status: not deployed. This runbook is preparatory; no production container was restarted and migration 0049 was not run.**

## Scope and compatibility

This rollout is for the **Go `messaging-svc`** only. The already deployed Go meeting-lifecycle fix must remain in the candidate
image. Do not replace it with Rust as part of this rollout: the Rust messaging service has independent parity/deployment blockers
documented in [rust-messaging-svc-meeting-lifecycle.md](./rust-messaging-svc-meeting-lifecycle.md).

Go `Store.Migrate` applies numbered SQL files in lexical order, under one transaction and an advisory lock, before the service starts
serving. It runs with transaction-local RLS bypass as the service role. Migration 0049 is therefore applied by starting the reviewed
Go image; there is no separate production `psql` step or supported standalone migration binary. If migration startup fails, that
instance must not be considered healthy. The 3-second table lock timeout makes a blocked DDL attempt fail rather than queue normal
call traffic behind it.

The new Go image and the existing Go image are schema-compatible in either order: 0049 only adds a nullable column with no default,
and older binaries do not refer to it. Do not roll back by dropping the column.

## 1. Release gates

Run repository commands from the `Bliss-Work/` project directory inside the
outer Git worktree. Docker build paths and Makefile targets are relative to
that project directory.

Before any authorized production rollout:

1. Review the isolated `meeting-reconciliation-review-2026-11-26` worktree. The original source worktree remains mixed with
   concurrent edits; the isolated candidate contains the Go release changes, migration, tests, and this runbook, but is uncommitted
   and is not deployment-ready until the remaining database and integration gates pass.
2. Commit/release from the approved clean `Prod-Sid` tree. Use an immutable commit/image tag, not `latest` or a dirty-tree tag.
3. Confirm the new image includes the deployed Go lifecycle fix, the reviewed reconciliation implementation, and migration 0049.
4. Confirm the production rollback image is the **verified Go image that already contains the lifecycle fix**. The read-only
   inventory on 2026-11-26 showed both healthy replicas running
   `task-board/messaging-svc:3d28c0ce-meetfix1`, image ID
   `sha256:a9243123af378de0f71cf1a735623cdde42aedb8f0e7f3da7a880b659c000709`, matching the deployed `3d28c0ce` source prefix.
   Recheck and record the tag and immutable digest immediately before any authorized rollout; do not assume the previous deployment
   marker identifies it.
5. Confirm the messaging database role has the table ownership/ALTER rights required by the existing Go migration runner and that
   its normal table grants permit the reconciler's column updates. Do not elevate the service role to superuser or `BYPASSRLS`.
6. Read the migration ledger and column metadata before rollout. The expected state is 0048 as the latest ledger entry and no
   `sfu_missing_since` column. If a column already exists, stop and verify its type/nullability/default and ledger state. Migration
   0049 deliberately fails on an unledgered column instead of silently accepting unexpected schema drift.
7. Confirm the production database backup/restore point and operational approval. No backup or live-database access was performed
   during this preparation.

## 2. Migration 0049 snapshot gate

The migration test must use an **isolated disposable copy** of a production-shaped database at migration 0048, with a populated
ledger and at least 100 `call_participants` rows. It must connect as the unprivileged messaging service role. Never point either
test URL at production. Restoring a snapshot and then running this test executes 0049 against that disposable database; that was
intentionally not done in this task.

The Go test checks fail-fast lock behavior and transaction rollback, nullable/no-default schema, unchanged existing rows/indexes/
RLS/policies/triggers/grants/owner, service-role update access, trigger behavior, ledger checksum, idempotency, and an `EXPLAIN`
plan. The Rust snapshot test can then verify that its migration runner accepts the same Go-written ledger without reapplying 0049.

After explicit approval to run the snapshot test, use separate, non-production snapshot URLs:

```bash
cd Bliss-Work/services/messaging-svc
MESSAGING_SNAPSHOT_DATABASE_URL='postgres://messaging_user:...@snapshot-host/messaging_snapshot' \
  go test ./internal/store -run '^TestMigrate0049Snapshot$' -count=1 -v
```

For the Rust ledger-compatibility check, use a snapshot **already migrated by the Go test**, the exact same migration directory, and
the test's isolated PostgreSQL harness/environment:

```bash
cd Bliss-Work/rust-services
MSG_PG_SNAPSHOT_URL='postgres://messaging_user:...@snapshot-host/messaging_snapshot' \
MSG_PG_MIGRATIONS='../services/messaging-svc/migrations' \
MSG_PG_EXPECT_ALREADY_APPLIED=1 \
  cargo test -p messaging-svc --features pg-tests --test meeting_pg \
    migration_runner_agrees_with_the_go_ledger_on_a_production_snapshot -- --ignored --exact
```

Do not run either command until the snapshot and test owner confirm it is disposable. The Rust test checks Go/Rust checksum agreement
and that no file is re-applied; it is not permission to deploy Rust.

## 3. Image build

Build from the `Bliss-Work/` project root because the Go Dockerfile uses
sibling shared modules:

```bash
cd Bliss-Work
IMAGE_TAG="<immutable-commit-tag>" # replace with the reviewed commit tag
docker build -f services/messaging-svc/Dockerfile \
  -t "task-board/messaging-svc:${IMAGE_TAG}" .
docker image inspect "task-board/messaging-svc:${IMAGE_TAG}"
```

The Dockerfile builds the server and its operator binaries. Record the image ID/digest alongside the reviewed commit. Production's
normal release pipeline may build/publish it instead. Use an approved isolated builder; do not build through a Docker daemon attached
to production or build a release from the original mixed worktree.

## 4. Environment and deployment sequence

`docker-compose.prod.yml` loads `.env.prod` for messaging-svc. The Go and Rust
code defaults are enabled for parity, so the release environment must explicitly
set reconciliation to `false` before startup. Keep the existing production
LiveKit URL/key/secret and database URL; do not copy secrets into a command,
report, or source file. Set:

```dotenv
CALL_RECONNECT_GRACE_SECONDS=90
CALL_PRESENCE_RECONCILE=false
```

The store enforces a 90-second minimum for reconciliation even if a shorter value is supplied; a larger configured grace is honored.
The kill switch is explicit during the schema rollout. It disables reconciliation, **not** Go's startup migrations.

After the release and rollback gates above are approved:

1. Verify the candidate still selects Go for `messaging-svc` (`make prod-rust-status` and the effective Compose configuration); do
   not opt this service into a Rust rollout.
2. Apply the `.env.prod` setting with reconciliation disabled, then use the normal approved production release process with the
   immutable candidate tag. From the clean, approved `Prod-Sid` release checkout, that process is:

   ```bash
   cd Bliss-Work
   IMAGE_TAG="<immutable-commit-tag>" # replace with the approved release tag
   make prod-deploy IMAGE_TAG="${IMAGE_TAG}"
   ```

   It runs the standard full release and is not a service-only deploy. The new Go instance runs `Store.Migrate`; the migration
   runner serializes concurrent starts. Do not run the SQL manually or target the migration test at production.
3. Wait for the Go service to become healthy. Verify all instances run the intended Go image, `/readyz` succeeds, migration 0049
   appears in `schema_migrations`, and the column has type `timestamp with time zone`, `is_nullable = YES`, and no default. These
   are read-only checks.
4. Only after those checks pass, set `CALL_PRESENCE_RECONCILE=true` in `.env.prod` and recreate messaging-svc using the approved
   process. When separately authorized, the service-scoped command is:

   ```bash
   IMAGE_TAG="<immutable-commit-tag>" # replace with the approved release tag
   make prod-up env=prod service=messaging-svc IMAGE_TAG="${IMAGE_TAG}"
   ```

   Do not restart or deploy production without the required authorization.
5. Run the existing controlled meeting validation in
   [meeting-lifecycle-validation.md](../operations/meeting-lifecycle-validation.md). Use real, consenting testers. Do not simulate
   lost webhooks or block LiveKit on production.

The normal Makefile production deploy requires a clean `Prod-Sid` checkout, an immutable release tag, and a verified rollback
release. Follow [DEPLOY.md](../DEPLOY.md) and its gates. A targeted service recreation is appropriate only after the release owner
has approved the candidate tag and verified the effective Compose definition.

## 5. Health and post-deployment checks

- `make prod-health` and `make prod-smoke` must pass under the approved release process.
- Confirm each messaging replica is healthy and runs the approved Go image; `/readyz` checks database readiness.
- Read-only DB check:

  ```sql
  SELECT data_type, is_nullable, column_default
  FROM information_schema.columns
  WHERE table_schema = current_schema()
    AND table_name = 'call_participants'
    AND column_name = 'sfu_missing_since';

  SELECT filename, checksum, applied_at
  FROM schema_migrations
  WHERE filename = '0049_call_participant_sfu_missing.sql';
  ```

- Check `messaging_meeting_cleanup_operations_total` for `rule="reconcile"`: no unexpected `sfu_error` increase, and `marked`,
  `confirmed`, and `closed` behavior agrees with the fresh SFU listing. An unknown LiveKit state or failed listing must produce no
  participant-row changes.
- Confirm no unexpected meeting termination or lifecycle-transition failures. Reconciliation may close a participant row only;
  the existing empty-call rule remains solely responsible for ending an empty meeting after its own additional grace.
- For the safe production validation, keep a real meeting occupied and confirm the reconciler closes no listed participant. The
  destructive/lost-webhook and SFU-outage scenarios belong in staging only.

## 6. Rollback

If reconciliation behaves incorrectly, first set `CALL_PRESENCE_RECONCILE=false`, then recreate messaging-svc using the last verified
Go image tag that already contains the deployed lifecycle fix. The last read-only inventory found
`task-board/messaging-svc:3d28c0ce-meetfix1` at
`sha256:a9243123af378de0f71cf1a735623cdde42aedb8f0e7f3da7a880b659c000709`; verify that it is still the active, healthy image
before rollback. Do not guess from `.deploy/last-good`. When separately authorized:

```bash
ROLLBACK_TAG="<verified-Go-lifecycle-fix-tag>" # replace from the live image inventory
make prod-up env=prod service=messaging-svc IMAGE_TAG="${ROLLBACK_TAG}"
```

The schema change is additive and has no down migration. Leave `sfu_missing_since` in place: the old Go image ignores it, and later
joins clear the marker. Never drop the column as part of an application rollback. If the normal release's health gate fails, use its
verified automatic rollback path and verify the restored image is the Go lifecycle-fix image.

After rollback, confirm all messaging replicas are healthy, meetings still use the already deployed lifecycle fix, reconciliation is
off, no production process is attempting to run Rust messaging-svc, and no new unexpected terminations are recorded. Re-enable
reconciliation only after a separately reviewed fix and release.

## 7. Current validation and remaining risks

The 0049 snapshot and PostgreSQL integration tests are opt-in and were not run because no approved disposable snapshot/database was
available. They must never target production. The historical empty-database migration concern is not reproduced by static review:
`Store.Migrate` sets `app.bypass_rls=on` before its migration loop, 0012 restores the previous value, and 0020 checks for `on`.
However, the fresh-database migration path still needs a real disposable-PostgreSQL test before release. Skipped database tests are
not passing evidence.

This runbook does not certify the Rust service for production, attest a live production configuration, or authorize a deployment.
