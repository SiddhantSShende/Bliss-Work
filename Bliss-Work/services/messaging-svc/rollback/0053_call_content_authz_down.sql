-- Rollback of 0053_call_content_authz (never run at startup; outside migrations/).
--
-- Restores the 0015 / 0024 / 0029 policies VERBATIM (org-wide read for the hosting org plus the roster) and drops the
-- 0053 per-command policies and the bw_call_reader() helper. No data is touched. After running it, also clear the ledger
-- row (the last statement) so a later redeploy of 0053 is not skipped.
--
-- ORDER OF OPERATIONS. Roll the APPLICATION back first (or at the same time): the application of the 0053 release sets
-- `app.org_admin` and reads OnCallUserIDs under bypass; both are harmless against the old policies. Running this file
-- while the new application is up is safe — it only WIDENS database-level access back to what the application layer
-- (callReaderSQL) already narrows. It is NOT safe to run if you rely on the database to be the only barrier.
DROP POLICY IF EXISTS call_select ON calls;
DROP POLICY IF EXISTS call_insert ON calls;
DROP POLICY IF EXISTS call_update ON calls;
DROP POLICY IF EXISTS call_delete ON calls;
DROP POLICY IF EXISTS call_access ON calls;
CREATE POLICY call_access ON calls
    USING (
        org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
        OR EXISTS (
            SELECT 1 FROM call_participants cp
            WHERE cp.call_id = calls.id
              AND cp.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid
        )
        OR current_setting('app.bypass_rls', true) = 'on'
    )
    WITH CHECK (
        org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
        OR current_setting('app.bypass_rls', true) = 'on'
    );

DROP POLICY IF EXISTS call_recording_select ON call_recordings;
DROP POLICY IF EXISTS call_recording_insert ON call_recordings;
DROP POLICY IF EXISTS call_recording_update ON call_recordings;
DROP POLICY IF EXISTS call_recording_delete ON call_recordings;
DROP POLICY IF EXISTS call_recording_access ON call_recordings;
CREATE POLICY call_recording_access ON call_recordings
    USING (
        org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
        OR EXISTS (
            SELECT 1 FROM call_participants cp
            WHERE cp.call_id = call_recordings.call_id
              AND cp.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid
        )
        OR current_setting('app.bypass_rls', true) = 'on'
    )
    WITH CHECK (current_setting('app.bypass_rls', true) = 'on');

DO $down$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['call_chat_messages', 'call_notes'] LOOP
        EXECUTE format('DROP POLICY IF EXISTS call_transcript_select ON %I', t);
        EXECUTE format('DROP POLICY IF EXISTS call_transcript_insert ON %I', t);
        EXECUTE format('DROP POLICY IF EXISTS call_transcript_update ON %I', t);
        EXECUTE format('DROP POLICY IF EXISTS call_transcript_delete ON %I', t);
        EXECUTE format('DROP POLICY IF EXISTS call_transcript_access ON %I', t);
        EXECUTE format($pol$
            CREATE POLICY call_transcript_access ON %1$I
                USING (
                    org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                    OR EXISTS (
                        SELECT 1 FROM call_participants cp
                        WHERE cp.call_id = %1$I.call_id
                          AND cp.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid
                    )
                    OR current_setting('app.bypass_rls', true) = 'on'
                )
                WITH CHECK (
                    (%2$I = NULLIF(current_setting('app.user_id', true), '')::uuid
                     AND EXISTS (
                         SELECT 1 FROM call_participants cp
                         WHERE cp.call_id = %1$I.call_id
                           AND cp.user_id = NULLIF(current_setting('app.user_id', true), '')::uuid
                     ))
                    OR current_setting('app.bypass_rls', true) = 'on'
                )
        $pol$, t, CASE t WHEN 'call_chat_messages' THEN 'sender_id' ELSE 'author_id' END);
    END LOOP;
END
$down$;

DROP FUNCTION IF EXISTS bw_call_reader(uuid, uuid, uuid);
DELETE FROM schema_migrations WHERE filename = '0053_call_content_authz.sql';
