-- 0013_activity_intervals — the cursor-primary activity record.
--
-- Until now "how long was this person active" was a COUNTER: each beacon added
-- its claimed activeMs/idleMs to user_sessions, and the rollup summed those
-- counters across sessions. Counters cannot be reconciled — two devices open at
-- once are summed, a legacy tracker and a better one are summed, and a client
-- can claim a whole day on its first beat. This table stores INTERVALS instead:
-- who observed a stretch of time (source), on which device, in what state. The
-- server reconciles them (app/reconcile.py) so each instant of a person's day
-- is counted once, by the most authoritative source that observed it.
--
-- Additive on purpose. Nothing here rewrites or deletes an existing row:
-- user_sessions counters and activity_daily's legacy columns are untouched, and
-- the new rec_* columns are NULL for every day that was never reconciled, so a
-- historical day keeps reading exactly what it always read.
--
-- Not partitioned. activity_events is partitioned because it holds hundreds of
-- rows per person-day and is dropped by whole partition; intervals are
-- transitions (a few dozen per device-day), so a plain table with a retention
-- DELETE (jobs/prune.py) is the proportionate choice.

CREATE TABLE IF NOT EXISTS activity_intervals (
    -- uuid5 over (org, user, device, source, client id): stable across retries,
    -- unforgeable across tenants (two orgs cannot collide on a client's id).
    id              uuid PRIMARY KEY,
    org_id          uuid NOT NULL,
    user_id         uuid NOT NULL,
    -- The install / browser profile that observed it. NULL only for rows derived
    -- from an old client's beacon, which carried no device id.
    device_id       uuid,
    session_id      uuid,
    source          text NOT NULL
        CHECK (source IN ('cursor_primary', 'legacy_os', 'legacy_renderer', 'server_derived')),
    state           text NOT NULL
        CHECK (state IN ('ACTIVE', 'IDLE', 'AWAY', 'MEETING', 'FOCUS', 'DISCONNECTED', 'UNKNOWN')),
    started_at      timestamptz NOT NULL,
    ended_at        timestamptz NOT NULL,
    confidence      smallint NOT NULL CHECK (confidence BETWEEN 0 AND 100),
    -- Tokens naming what the interval rests on ('key', 'os_idle', 'meeting'…).
    -- Never data: no coordinates, no titles, no keystrokes.
    evidence        text[] NOT NULL DEFAULT '{}',
    reason          text CHECK (reason IN ('lock', 'suspend', 'break', 'quit')),
    -- An id, never a title (task titles are encrypted and must stay so).
    task_id         uuid,
    platform        text,
    -- Server clock minus client clock at receipt, when it was large enough to
    -- correct for. Kept so a skew correction is auditable, not silent.
    clock_offset_ms integer NOT NULL DEFAULT 0,
    received_at     timestamptz NOT NULL DEFAULT now(),
    CHECK (ended_at > started_at),
    CHECK ((state = 'AWAY') = (reason IS NOT NULL))
);

-- Rollup / reconcile read one person's day: (org, user, started_at) with the
-- window widened by the maximum interval length (1 h), which bounds the scan.
CREATE INDEX IF NOT EXISTS idx_intervals_user_time
    ON activity_intervals (org_id, user_id, started_at);
-- Org-wide day scans (the nightly rollup) and the retention DELETE.
CREATE INDEX IF NOT EXISTS idx_intervals_org_time
    ON activity_intervals (org_id, started_at);
CREATE INDEX IF NOT EXISTS idx_intervals_received
    ON activity_intervals (received_at);

SELECT apply_org_isolation('activity_intervals');

-- The device a session belongs to, so legacy-derived intervals can be resolved
-- against cursor intervals from the SAME device (precedence is per device).
ALTER TABLE user_sessions ADD COLUMN IF NOT EXISTS device_id uuid;

-- ── Org controls ─────────────────────────────────────────────────────────────
-- One row per org, created on first change. No row means the defaults below,
-- so a freshly migrated database behaves exactly as the code's defaults say.
CREATE TABLE IF NOT EXISTS org_tracking_settings (
    org_id                  uuid PRIMARY KEY,
    -- Master switch for interval tracking: when false, no cursor intervals are
    -- accepted and no legacy intervals are derived for anyone in the org.
    interval_tracking_enabled boolean NOT NULL DEFAULT true,
    -- Applied by every client's engine; bounded so a typo cannot make everyone
    -- permanently idle or permanently active.
    idle_threshold_seconds  integer NOT NULL DEFAULT 300
        CHECK (idle_threshold_seconds BETWEEN 60 AND 3600),
    updated_by              uuid,
    updated_at              timestamptz NOT NULL DEFAULT now()
);

SELECT apply_org_isolation('org_tracking_settings');

-- ── Reconciled daily totals ─────────────────────────────────────────────────
-- NULL = this day was never reconciled (history, or no intervals): readers fall
-- back to the legacy columns. Non-NULL = the numbers below are the authority.
ALTER TABLE activity_daily
    ADD COLUMN IF NOT EXISTS rec_active_ms      bigint,
    ADD COLUMN IF NOT EXISTS rec_idle_ms        bigint,
    ADD COLUMN IF NOT EXISTS rec_away_ms        bigint,
    ADD COLUMN IF NOT EXISTS rec_meeting_ms     bigint,
    ADD COLUMN IF NOT EXISTS rec_task_active_ms bigint,
    ADD COLUMN IF NOT EXISTS rec_unknown_ms     bigint,
    -- Union of every observed instant (the replacement for online_ms, which sums
    -- overlapping sessions): active + idle + away + meeting-at-rest + unknown.
    ADD COLUMN IF NOT EXISTS rec_online_ms      bigint,
    -- {"cursor_primary": {"ACTIVE": ms, "IDLE": ms, …}, "legacy_os": {…}}
    ADD COLUMN IF NOT EXISTS rec_by_source      jsonb,
    -- {"0".."23": active ms}, local to rollup_timezone: the heatmap, reconciled
    ADD COLUMN IF NOT EXISTS rec_by_hour        jsonb,
    -- {"<task id>": active ms}, largest 20
    ADD COLUMN IF NOT EXISTS rec_by_task        jsonb,
    ADD COLUMN IF NOT EXISTS reconciled_at      timestamptz;
