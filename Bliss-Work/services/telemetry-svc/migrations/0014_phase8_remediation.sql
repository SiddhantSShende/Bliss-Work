-- 0014_phase8_remediation — server-authoritative meetings, and what follows from it.
--
-- Additive, like 0013. Nothing here rewrites or drops an existing row or column.

-- ── Meeting stints: the SERVER's record of who was in which call ─────────────
-- Copied from messaging-svc's call_participant_stints (its migration 0045, written by
-- a trigger on the call roster — never by a client) by the periodic pull in
-- app/meeting_sync.py. Meeting time used to be something a client CLAIMED (a MEETING
-- interval); a member could declare an hour of meetings, and a real meeting with the
-- client closed was invisible. The reconciler now takes meeting time from this table
-- only (app/reconcile.py), and refuses MEETING from clients.
--
-- org_id is the PARTICIPANT's org: a cross-org guest's meeting time belongs to the
-- guest's own organisation's record, not the host's.
CREATE TABLE IF NOT EXISTS meeting_stints (
    stint_id           uuid PRIMARY KEY,
    org_id             uuid NOT NULL,
    user_id            uuid NOT NULL,
    call_id            uuid NOT NULL,
    joined_at          timestamptz NOT NULL,
    -- NULL while the person is still in the call (as of the last successful sync).
    left_at            timestamptz,
    -- messaging-svc's updated_at for this revision: an older revision never overwrites a newer.
    source_updated_at  timestamptz NOT NULL,
    origin             text NOT NULL DEFAULT 'trigger' CHECK (origin IN ('trigger', 'backfill')),
    synced_at          timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT meeting_stint_order CHECK (left_at IS NULL OR left_at >= joined_at)
);
CREATE INDEX IF NOT EXISTS idx_meeting_stints_user_time ON meeting_stints (org_id, user_id, joined_at);
CREATE INDEX IF NOT EXISTS idx_meeting_stints_call ON meeting_stints (call_id);
SELECT apply_org_isolation('meeting_stints');

-- Where the pull has got to, and when it LAST CONFIRMED the feed. An open stint is only
-- trusted up to last_ok_at: if messaging-svc is unreachable we must not keep extending a
-- meeting we can no longer see the end of. One row; system-owned, read and written under
-- the service's bypass, so no org policy applies.
CREATE TABLE IF NOT EXISTS meeting_sync_state (
    id                smallint PRIMARY KEY CHECK (id = 1),
    after_updated_at  timestamptz NOT NULL DEFAULT 'epoch',
    after_id          uuid        NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000',
    last_ok_at        timestamptz,
    last_error        text,
    last_error_at     timestamptz,
    stints_total      bigint NOT NULL DEFAULT 0
);
INSERT INTO meeting_sync_state (id) VALUES (1) ON CONFLICT (id) DO NOTHING;

-- ── Resistance to fabricated activity ───────────────────────────────────────
-- A client's activity is a CLAIM. Nothing here can prove a person was present; what the server
-- can do is bound what a claim can be worth, bind it to something the server itself checked, and
-- surface patterns that deserve a human look. (See docs: client-reported activity is never
-- "verified presence".)

-- The auth session (the token's `sid`) that submitted each interval: the server-verified identity
-- behind the claim, so a claim can be traced to a sign-in the member's Sessions tab also lists.
ALTER TABLE activity_intervals ADD COLUMN IF NOT EXISTS auth_session_id uuid;

-- Devices a person has reported from. device_id is a random per-install id the CLIENT chooses, so it
-- identifies nothing by itself; registering it per (org, user) lets the server cap how many one person
-- can mint, and notice a device id shared between people (legitimate on a shared computer, worth knowing).
CREATE TABLE IF NOT EXISTS activity_devices (
    org_id          uuid NOT NULL,
    user_id         uuid NOT NULL,
    device_id       uuid NOT NULL,
    first_seen_at   timestamptz NOT NULL DEFAULT now(),
    last_seen_at    timestamptz NOT NULL DEFAULT now(),
    platform        text,
    PRIMARY KEY (org_id, user_id, device_id)
);
CREATE INDEX IF NOT EXISTS idx_activity_devices_device ON activity_devices (org_id, device_id);
CREATE INDEX IF NOT EXISTS idx_activity_devices_recent ON activity_devices (org_id, user_id, last_seen_at);
SELECT apply_org_isolation('activity_devices');

-- What the server accepted and refused per person per day. A client that sends mostly garbage, or keeps
-- hitting the daily quota, is visible here even though none of it was stored.
CREATE TABLE IF NOT EXISTS activity_ingest_counters (
    org_id      uuid NOT NULL,
    user_id     uuid NOT NULL,
    day         date NOT NULL,
    accepted    integer NOT NULL DEFAULT 0,
    rejected    integer NOT NULL DEFAULT 0,
    quota_hits  integer NOT NULL DEFAULT 0,
    PRIMARY KEY (org_id, user_id, day)
);
SELECT apply_org_isolation('activity_ingest_counters');

-- Indicators computed when a day is reconciled (app/anomaly.py): [{code, level, value}], where level is
-- 'info' or 'review'. Statistical flags about the DATA, never findings about a person.
ALTER TABLE activity_daily ADD COLUMN IF NOT EXISTS rec_anomalies jsonb;
