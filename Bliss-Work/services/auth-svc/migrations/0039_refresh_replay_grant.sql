-- A stale refresh token may receive at most one grace replay.  The marker is
-- claimed while the presented token row is already locked FOR UPDATE, so
-- concurrent replays cannot each observe an unused grace window.
ALTER TABLE refresh_tokens
    ADD COLUMN IF NOT EXISTS replay_granted_at timestamptz;
