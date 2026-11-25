-- 0038_aeiv_feed_replay_state — where the LATE-REPLAY pass over the AEIV events feed has got to.
--
-- The replay re-reads the window between the checkpoint from AEIV_FEED_LOOKBACK_MINUTES ago and the head the
-- pass started from. It is budgeted per run (REPLAY_MAX_PAGES), and until now it remembered nothing: every run
-- restarted at the same anchor, so an event deeper than the budget was never reached. This table makes a pass
-- resumable: one row = one pass in progress, advanced page by page in the SAME transaction that stores the page's
-- events, and deleted in the transaction that stores the pass's last page.
--
-- It is deliberately NOT part of billing_feed_checkpoints (the FORWARD read's progress): neither can move the
-- other, so a replay can never make the forward read skip an event, nor the reverse. Both hold only AEIV event
-- ids that AEIV itself served; a webhook never writes either. No organisation data, so no RLS.
--
-- Additive and idempotent. No row = no pass in progress; the next run starts one if there is a window to re-read.
--
-- Rollback: rollback/0038_aeiv_feed_replay_state_down.sql

CREATE TABLE IF NOT EXISTS billing_feed_replay (
    singleton   boolean PRIMARY KEY DEFAULT true CHECK (singleton),   -- at most one pass at a time
    anchor      text,                    -- event id the pass started after; NULL = the feed's beginning
    position    text,                    -- last event id the pass has read; NULL = nothing read yet
    target      text NOT NULL,           -- the head the pass started from: reading it ends the pass
    pages_read  integer NOT NULL DEFAULT 0,
    late_found  integer NOT NULL DEFAULT 0,   -- events this pass stored that the forward read had not
    started_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);
