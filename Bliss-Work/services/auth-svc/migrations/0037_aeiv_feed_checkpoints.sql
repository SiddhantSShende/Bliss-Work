-- 0037_aeiv_feed_checkpoints — where the AEIV events-feed PULL has got to, kept apart from the inbox.
--
-- Until now the pull cursor was "the highest event id in billing_events", and billing_events also holds
-- every event that arrived by WEBHOOK. A delivered event 3 therefore moved the cursor past a missed
-- event 2, and the feed was never asked for 2 again (a lost refund or dispute stayed lost). The inbox
-- exists to deduplicate and apply events; it must not say how far the feed has been read.
--
-- One row is appended per pulled page, in the same transaction that stores the page's events: the
-- cursor is AEIV's own opaque id of the last event it served, and it only ever comes from the feed.
-- The newest row is where the next pull resumes. An older row (the newest one at least
-- AEIV_FEED_LOOKBACK_MINUTES old) is where the bounded replay starts, which is how an event that
-- AEIV committed AFTER a higher id was already served is still found. The job prunes rows older than
-- that anchor, so the table stays a handful of rows. It holds no organisation data (no RLS), like
-- billing_sync_runs.
--
-- Additive and idempotent. An empty table means "read the feed from its beginning once": every event
-- is deduplicated by id, so that is harmless.
--
-- Rollback: rollback/0037_aeiv_feed_checkpoints_down.sql

CREATE TABLE IF NOT EXISTS billing_feed_checkpoints (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    cursor      text NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_billing_feed_checkpoints_recorded ON billing_feed_checkpoints (recorded_at, id);
