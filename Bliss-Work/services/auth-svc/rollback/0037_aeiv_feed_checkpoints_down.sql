-- Rollback for 0037_aeiv_feed_checkpoints. Run manually, then:
--   DELETE FROM schema_migrations WHERE filename = '0037_aeiv_feed_checkpoints.sql';
-- The previous release derived its cursor from billing_events and ignores this table.
DROP TABLE IF EXISTS billing_feed_checkpoints;
