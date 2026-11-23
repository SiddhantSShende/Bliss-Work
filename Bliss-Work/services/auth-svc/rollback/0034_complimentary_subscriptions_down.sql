-- Rollback for 0034_complimentary_subscriptions. Run manually, then DELETE the
-- ledger row so a later re-apply works:
--   DELETE FROM schema_migrations WHERE filename = '0034_complimentary_subscriptions.sql';
--
-- BEFORE running this, an organization on a complimentary grant must be moved off
-- it (the revoke CLI does that), otherwise dropping the column silently turns it
-- back into a trial row and it loses its seats and its year.
ALTER TABLE organization_subscriptions DROP COLUMN IF EXISTS complimentary_grant_id;
DROP TABLE IF EXISTS complimentary_grants;
