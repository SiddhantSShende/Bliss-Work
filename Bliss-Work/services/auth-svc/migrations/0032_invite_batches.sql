-- 0032_invite_batches — idempotency record for POST /auth/invites/batch.
--
-- A bulk invite submits up to MAX_BATCH_EMAILS (schemas_invites.py) emails in
-- one request, processed one `create_invite_tx` per email (see
-- routes/invites_batch.py). A client retry of the exact same request (network
-- blip, accidental double-submit) must not re-invite everyone a second time —
-- so the client mints a batchId once and this table remembers it: a second
-- request with the same (org_id, id) returns the FIRST attempt's recorded
-- summary instead of reprocessing.
--
-- Same RLS pattern as `invites` (migration 0003): org-scoped, FORCE ROW LEVEL
-- SECURITY, fails closed when app.org_id is unset.
CREATE TABLE IF NOT EXISTS invite_batches (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL,
    created_by  uuid NOT NULL,
    -- The CreateInviteBatchResponse this batch returned, stored verbatim so a
    -- retry replays the exact result rather than recomputing it from (now
    -- possibly different) invite/member rows.
    result      jsonb NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_invite_batches_org ON invite_batches (org_id);

ALTER TABLE invite_batches ENABLE ROW LEVEL SECURITY;
ALTER TABLE invite_batches FORCE  ROW LEVEL SECURITY;
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_policies
        WHERE policyname = 'org_isolation' AND tablename = 'invite_batches'
    ) THEN
        CREATE POLICY org_isolation ON invite_batches
            USING      (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                        OR current_setting('app.bypass_rls', true) = 'on')
            WITH CHECK (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                        OR current_setting('app.bypass_rls', true) = 'on');
    END IF;
END $$;
