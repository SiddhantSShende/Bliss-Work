-- Rollback for 0035_billing_sync_runs. Run manually, then:
--   DELETE FROM schema_migrations WHERE filename = '0035_billing_sync_runs.sql';
DROP TABLE IF EXISTS billing_sync_runs;
