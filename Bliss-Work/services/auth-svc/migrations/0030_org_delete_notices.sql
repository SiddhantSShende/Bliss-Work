-- 0030_org_delete_notices — one expiry warning per scheduled deletion.
--
-- The nightly job (app/jobs/purge_orgs.py) emits org.delete_expiring for every
-- organization whose grace period ends within 48 h and has not been warned yet.
-- Stamping `delete_warned_at` in the same transaction as the outbox event makes
-- "warn at most once per scheduled deletion" exact; cancelling a deletion clears
-- it, so a later re-request warns again. Informational only: nothing reads this
-- column to decide whether a deletion may proceed. Idempotent.
ALTER TABLE orgs ADD COLUMN IF NOT EXISTS delete_warned_at timestamptz;
