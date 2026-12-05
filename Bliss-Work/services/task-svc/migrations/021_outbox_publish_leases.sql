-- Lease/fencing state for outbox publishers. Existing workers ignore these
-- nullable columns, so the migration is backward-compatible during rollout.
ALTER TABLE outbox ADD COLUMN IF NOT EXISTS lease_owner text;
ALTER TABLE outbox ADD COLUMN IF NOT EXISTS lease_until timestamptz;
CREATE INDEX IF NOT EXISTS idx_outbox_lease_recovery
    ON outbox (lease_until, created_at)
    WHERE published_at IS NULL AND dead_lettered_at IS NULL;
