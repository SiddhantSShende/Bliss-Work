-- 0045_call_participant_stints.sql — every CONTINUOUS stretch a person spent in a call.
--
-- This migration is IDEMPOTENT. Store.Migrate re-Execs every file on EVERY boot,
-- so every statement below guards re-execution.
--
-- ── Why this exists ──────────────────────────────────────────────────────────
-- call_participants holds ONE row per (call_id, user_id). A person who leaves and
-- rejoins reuses that row: left_at is cleared and joined_at keeps the FIRST join
-- (see MarkJoined's `joined_at = COALESCE(cp.joined_at, now())`). The row can say
-- "present now" and "first joined at 09:00", but not "was in 09:00-09:20 and again
-- 09:45-10:30". Activity measurement needs exactly that: it must count the time a
-- person was actually in the room, once, and not the gap they were out of it.
--
-- So a ledger of stints, maintained by a trigger on the PRESENCE TRANSITION
-- (joined_at IS NOT NULL AND left_at IS NULL — the same definition every reader in
-- this service already uses). A trigger, not code in each writer, because there
-- are ~20 statements that write call_participants (joins, rejoins, leaves, host
-- end-for-all, the abandoned-call sweeper, series edits, org purge); one rule at
-- the table cannot miss a path the way a list of call sites can.
--
-- Same-user overlap (two devices) is one participant row, hence one stint; the
-- consumer unions stints anyway.

CREATE TABLE IF NOT EXISTS call_participant_stints (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    call_id     uuid NOT NULL,
    user_id     uuid NOT NULL,
    -- The PARTICIPANT's org (a cross-org guest's own org), like call_participants.org_id.
    org_id      uuid NOT NULL,
    -- The org that hosts the call.
    call_org_id uuid NOT NULL,
    joined_at   timestamptz NOT NULL,
    -- NULL while the person is still in the call.
    left_at     timestamptz,
    -- Bumped on every change: it is the paging cursor for consumers (updated_at, id).
    updated_at  timestamptz NOT NULL DEFAULT now(),
    -- 'trigger' for stints observed live; 'backfill' for ones reconstructed from the
    -- single call_participants row at migration time (a rejoin gap is NOT visible
    -- there, so a backfilled stint may span time the person was out).
    origin      text NOT NULL DEFAULT 'trigger' CHECK (origin IN ('trigger', 'backfill')),
    CONSTRAINT call_stint_order CHECK (left_at IS NULL OR left_at >= joined_at)
);

-- At most one OPEN stint per person per call: a second "join" while already present
-- is not a new stint.
CREATE UNIQUE INDEX IF NOT EXISTS call_stints_one_open
    ON call_participant_stints (call_id, user_id) WHERE left_at IS NULL;
CREATE INDEX IF NOT EXISTS call_stints_sync ON call_participant_stints (updated_at, id);

DO $do$
BEGIN
    ALTER TABLE call_participant_stints ENABLE ROW LEVEL SECURITY;
    ALTER TABLE call_participant_stints FORCE ROW LEVEL SECURITY;

    IF NOT EXISTS (SELECT 1 FROM pg_policies
                   WHERE policyname = 'stint_access' AND tablename = 'call_participant_stints'
                     AND schemaname = current_schema()) THEN
        EXECUTE $pol$
            CREATE POLICY stint_access ON call_participant_stints
                USING (
                    org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                    OR call_org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                    OR current_setting('app.bypass_rls', true) = 'on'
                )
                -- Written ONLY by the trigger below, which raises the bypass for the
                -- duration of its own statements. No request-path code inserts here.
                WITH CHECK (current_setting('app.bypass_rls', true) = 'on')
        $pol$;
    END IF;
END
$do$;

CREATE OR REPLACE FUNCTION call_participant_stints_track() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    was_in  boolean := false;
    is_in   boolean := false;
    prev    text;
    host    uuid;
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        was_in := OLD.joined_at IS NOT NULL AND OLD.left_at IS NULL;
    END IF;
    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        is_in := NEW.joined_at IS NOT NULL AND NEW.left_at IS NULL;
    END IF;
    IF was_in = is_in THEN
        RETURN COALESCE(NEW, OLD);   -- no presence transition: nothing to record
    END IF;

    -- The ledger is system-written; raise the bypass for exactly these statements and
    -- put it back (the same save/restore beginBypassGUC does in Go).
    prev := COALESCE(current_setting('app.bypass_rls', true), '');
    PERFORM set_config('app.bypass_rls', 'on', true);

    IF is_in THEN
        SELECT org_id INTO host FROM calls WHERE id = NEW.call_id;
        -- now(), not NEW.joined_at: a RE-entry keeps the first join time on the row,
        -- but the new stint started when they came back.
        INSERT INTO call_participant_stints (call_id, user_id, org_id, call_org_id, joined_at)
        VALUES (NEW.call_id, NEW.user_id, NEW.org_id, COALESCE(host, NEW.org_id), now())
        ON CONFLICT (call_id, user_id) WHERE left_at IS NULL DO NOTHING;
    ELSE
        UPDATE call_participant_stints
           SET left_at    = GREATEST(joined_at, COALESCE(CASE WHEN TG_OP = 'UPDATE' THEN NEW.left_at END, now())),
               updated_at = now()
         WHERE call_id = OLD.call_id AND user_id = OLD.user_id AND left_at IS NULL;
    END IF;

    PERFORM set_config('app.bypass_rls', prev, true);
    RETURN COALESCE(NEW, OLD);
END
$fn$;

DO $do$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgname = 'call_participants_stints'
                   AND tgrelid = 'call_participants'::regclass) THEN
        CREATE TRIGGER call_participants_stints
            AFTER INSERT OR UPDATE OR DELETE ON call_participants
            FOR EACH ROW EXECUTE FUNCTION call_participant_stints_track();
    END IF;
END
$do$;

-- One-time backfill from the single roster row, bounded to what a consumer could still
-- want. Idempotent: only people with NO stint at all are reconstructed, so a re-run (and
-- every later boot) adds nothing. Labelled 'backfill' because it cannot see rejoin gaps.
DO $do$
DECLARE prev text := COALESCE(current_setting('app.bypass_rls', true), '');
BEGIN
    PERFORM set_config('app.bypass_rls', 'on', true);
    INSERT INTO call_participant_stints (call_id, user_id, org_id, call_org_id, joined_at, left_at, origin)
    SELECT cp.call_id, cp.user_id, cp.org_id, COALESCE(c.org_id, cp.org_id), cp.joined_at,
           cp.left_at, 'backfill'
      FROM call_participants cp
      LEFT JOIN calls c ON c.id = cp.call_id
     WHERE cp.joined_at IS NOT NULL
       AND (cp.left_at IS NULL OR cp.left_at > now() - interval '35 days')
       AND (cp.left_at IS NULL OR cp.left_at >= cp.joined_at)
       AND NOT EXISTS (SELECT 1 FROM call_participant_stints s
                        WHERE s.call_id = cp.call_id AND s.user_id = cp.user_id)
    ON CONFLICT DO NOTHING;
    PERFORM set_config('app.bypass_rls', prev, true);
END
$do$;
