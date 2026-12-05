-- 0015_rec_by_slot — real 30-minute active-time slots for the activity heatmap.
--
-- Additive, like 0013 and 0014: one nullable column, no rewrite, no drop, no default, so it is
-- instant on a table of any size and safe to apply while the old service version is still running.
--
-- activity_daily.rec_by_slot is the sparse jsonb {"<slot index>": active_ms} of the reconciled day,
-- the same convention as rec_by_hour. Slot i of a day covers the REAL instants
-- [window_start + i*30min, window_start + (i+1)*30min), where window_start is the day's start in the
-- rollup zone (00:00 UTC in production, so there are 48 UTC half-hours). The values are overlap
-- durations in milliseconds taken from the reconciled timeline: the slots of a day sum to exactly
-- rec_active_ms. Nothing here is derived from rec_by_hour, which cannot be split into halves.
--
-- NULL means "not measured": every row reconciled before this migration, and every legacy
-- (unreconciled) row. It is never filled by guessing. A day that still has its raw activity_intervals
-- is filled by re-running the idempotent rollup for it (python -m app.jobs.rollup --from=… --to=… /
-- the Rust `rollup` subcommand); the roller also refreshes today, yesterday and late-arriving days.
-- Days whose raw intervals are gone keep NULL and the dashboard says so.
ALTER TABLE activity_daily
    ADD COLUMN IF NOT EXISTS rec_by_slot jsonb;

COMMENT ON COLUMN activity_daily.rec_by_slot IS
    'Reconciled ACTIVE ms per 30-minute slot of the day window, sparse {"<index>": ms}; NULL = not measured (never inferred from rec_by_hour)';
