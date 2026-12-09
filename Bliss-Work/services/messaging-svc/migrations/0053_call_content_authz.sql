-- 0053_call_content_authz.sql — GO-01 at the database layer (2026-12-09 audit, round 3).
--
-- PROBLEM. The policies from 0015/0024/0029 admit the WHOLE hosting org to a meeting's
-- row, recording, chat transcript and notes, plus the roster. The application layer was
-- narrowed (GO-01, round 2) but the database still answered "yes" to any direct SQL
-- from the application role — and to any future code path that forgets the predicate.
--
-- RULE ENFORCED HERE. A meeting's CONTENT (call_recordings, call_chat_messages,
-- call_notes) and its call ROW are readable by:
--   * anyone on its roster (call_participants), including a cross-org guest who attended;
--   * its organizer (calls.created_by), even if they are no longer on the roster;
--   * an org_admin of the HOSTING org — carried as the transaction-local setting
--     `app.org_admin = 'on'`, set by trusted server code from VERIFIED JWT claims,
--     and honoured only when the call's org equals app.org_id;
--   * trusted server code under app.bypass_rls = 'on' (workers, webhooks) — unchanged;
--   * for the call ROW only (not its content): a current member of a CHANNEL call's
--     channel, because a channel call admits any channel member without an invite
--     (AuthorizeCallAccess), so they must be able to see and join it.
-- An unrelated member of the hosting org gets nothing.
--
-- WRITES are narrowed by command (they previously rode the same org-wide USING):
--   calls ........... INSERT hosting org only (unchanged); UPDATE needs the row to be
--                     readable under the rule above AND stays org-only on the new row;
--                     DELETE needs the row to be readable.
--   call_recordings . INSERT/UPDATE/DELETE: server (bypass) only — as before for writes,
--                     now also for UPDATE/DELETE, which used to ride the org-wide USING.
--   call_chat_messages, call_notes . INSERT: your own line, on a roster you are on
--                     (unchanged); UPDATE/DELETE: server (bypass) only. The application
--                     never edits or deletes a transcript line under a caller identity.
--
-- NOT CHANGED (documented residual): call_participants. Its policy (org OR own row) must
-- stay free of subqueries — calls' policy subqueries it, and Postgres refuses mutual
-- recursion — so attendance rows (user id, role, join/leave times, NOT titles, chat or
-- recordings) of a hosting org's meetings stay readable to the org via direct SQL. Closing
-- that needs a non-recursive formulation and is a separate migration.
--
-- Idempotent: every policy is dropped by name then recreated; re-running is a no-op.
-- Rollback: rollback/0053_call_content_authz_down.sql (restores the 0015/
-- 0024/0029 policies verbatim).

-- Evaluated with the CALLER's rights (not SECURITY DEFINER), so RLS still applies to the
-- call_participants lookup inside it — which reduces to "was I on this roster".
CREATE OR REPLACE FUNCTION bw_call_reader(p_call uuid, p_host_org uuid, p_organizer uuid)
RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE
AS $fn$
    SELECT current_setting('app.bypass_rls', true) = 'on'
        OR p_organizer = NULLIF(current_setting('app.user_id', true), '')::uuid
        OR (current_setting('app.org_admin', true) = 'on'
            AND p_host_org = NULLIF(current_setting('app.org_id', true), '')::uuid)
        OR EXISTS (
            SELECT 1 FROM call_participants cp
            WHERE cp.call_id = p_call
              AND cp.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid
        )
$fn$;

DO $go01$
DECLARE
    t text;
BEGIN
    -- ── calls ────────────────────────────────────────────────────────────────
    IF EXISTS (SELECT 1 FROM pg_tables WHERE schemaname = current_schema() AND tablename = 'calls') THEN
        DROP POLICY IF EXISTS call_access ON calls;
        DROP POLICY IF EXISTS call_select ON calls;
        DROP POLICY IF EXISTS call_insert ON calls;
        DROP POLICY IF EXISTS call_update ON calls;
        DROP POLICY IF EXISTS call_delete ON calls;

        EXECUTE $pol$
            CREATE POLICY call_select ON calls FOR SELECT
                USING (
                    bw_call_reader(id, org_id, created_by)
                    OR (kind = 'CHANNEL' AND channel_id IS NOT NULL
                        AND EXISTS (
                            SELECT 1 FROM channel_members m
                            WHERE m.channel_id = calls.channel_id
                              AND m.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid))
                )
        $pol$;
        EXECUTE $pol$
            CREATE POLICY call_insert ON calls FOR INSERT
                WITH CHECK (
                    org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                    OR current_setting('app.bypass_rls', true) = 'on'
                )
        $pol$;
        EXECUTE $pol$
            CREATE POLICY call_update ON calls FOR UPDATE
                USING (
                    bw_call_reader(id, org_id, created_by)
                    OR (kind = 'CHANNEL' AND channel_id IS NOT NULL
                        AND EXISTS (
                            SELECT 1 FROM channel_members m
                            WHERE m.channel_id = calls.channel_id
                              AND m.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid))
                )
                WITH CHECK (
                    org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                    OR current_setting('app.bypass_rls', true) = 'on'
                )
        $pol$;
        EXECUTE $pol$
            CREATE POLICY call_delete ON calls FOR DELETE
                USING (bw_call_reader(id, org_id, created_by))
        $pol$;
    END IF;

    -- ── call_recordings ──────────────────────────────────────────────────────
    IF EXISTS (SELECT 1 FROM pg_tables WHERE schemaname = current_schema() AND tablename = 'call_recordings') THEN
        DROP POLICY IF EXISTS call_recording_access ON call_recordings;
        DROP POLICY IF EXISTS call_recording_select ON call_recordings;
        DROP POLICY IF EXISTS call_recording_insert ON call_recordings;
        DROP POLICY IF EXISTS call_recording_update ON call_recordings;
        DROP POLICY IF EXISTS call_recording_delete ON call_recordings;

        EXECUTE $pol$
            CREATE POLICY call_recording_select ON call_recordings FOR SELECT
                USING (
                    -- The recording row carries the HOSTING org and the call id; the
                    -- organizer lives on calls, so it is looked up there (calls' own
                    -- policy applies inside, and is satisfied by the same rule).
                    bw_call_reader(
                        call_id, org_id,
                        (SELECT c.created_by FROM calls c WHERE c.id = call_recordings.call_id))
                )
        $pol$;
        EXECUTE $pol$
            CREATE POLICY call_recording_insert ON call_recordings FOR INSERT
                WITH CHECK (current_setting('app.bypass_rls', true) = 'on')
        $pol$;
        EXECUTE $pol$
            CREATE POLICY call_recording_update ON call_recordings FOR UPDATE
                USING (current_setting('app.bypass_rls', true) = 'on')
                WITH CHECK (current_setting('app.bypass_rls', true) = 'on')
        $pol$;
        EXECUTE $pol$
            CREATE POLICY call_recording_delete ON call_recordings FOR DELETE
                USING (current_setting('app.bypass_rls', true) = 'on')
        $pol$;
    END IF;

    -- ── call_chat_messages / call_notes ──────────────────────────────────────
    FOREACH t IN ARRAY ARRAY['call_chat_messages', 'call_notes'] LOOP
        IF EXISTS (SELECT 1 FROM pg_tables WHERE schemaname = current_schema() AND tablename = t) THEN
            EXECUTE format('DROP POLICY IF EXISTS call_transcript_access ON %I', t);
            EXECUTE format('DROP POLICY IF EXISTS call_transcript_select ON %I', t);
            EXECUTE format('DROP POLICY IF EXISTS call_transcript_insert ON %I', t);
            EXECUTE format('DROP POLICY IF EXISTS call_transcript_update ON %I', t);
            EXECUTE format('DROP POLICY IF EXISTS call_transcript_delete ON %I', t);

            EXECUTE format($pol$
                CREATE POLICY call_transcript_select ON %1$I FOR SELECT
                    USING (
                        bw_call_reader(
                            call_id, org_id,
                            (SELECT c.created_by FROM calls c WHERE c.id = %1$I.call_id))
                    )
            $pol$, t);
            -- Your own line, on a roster you are on. Being the organizer or an admin
            -- who was not in the meeting is deliberately NOT enough to write into it.
            EXECUTE format($pol$
                CREATE POLICY call_transcript_insert ON %1$I FOR INSERT
                    WITH CHECK (
                        (%2$I = NULLIF(current_setting('app.user_id', true), '')::uuid
                         AND EXISTS (
                             SELECT 1 FROM call_participants cp
                             WHERE cp.call_id = %1$I.call_id
                               AND cp.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid))
                        OR current_setting('app.bypass_rls', true) = 'on'
                    )
            $pol$, t, CASE t WHEN 'call_chat_messages' THEN 'sender_id' ELSE 'author_id' END);
            EXECUTE format($pol$
                CREATE POLICY call_transcript_update ON %1$I FOR UPDATE
                    USING (current_setting('app.bypass_rls', true) = 'on')
                    WITH CHECK (current_setting('app.bypass_rls', true) = 'on')
            $pol$, t);
            EXECUTE format($pol$
                CREATE POLICY call_transcript_delete ON %1$I FOR DELETE
                    USING (current_setting('app.bypass_rls', true) = 'on')
            $pol$, t);
        END IF;
    END LOOP;
END
$go01$;
