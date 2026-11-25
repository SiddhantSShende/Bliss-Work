-- Rollback for 0038_aeiv_feed_replay_state. Run manually, then:
--   DELETE FROM schema_migrations WHERE filename = '0038_aeiv_feed_replay_state.sql';
-- The previous release restarts every replay at the anchor and ignores this table.
DROP TABLE IF EXISTS billing_feed_replay;
