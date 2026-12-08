-- Rollback of 0052_task_discussions_rls (never run at startup; outside migrations/).
--
-- Removes ONLY the policy and the RLS flags from task_discussions, returning it to its 0035 state (application-layer
-- gating via withOrg and the org_id predicates). No data is touched. After running it, also run the last statement so the
-- ledger no longer records 0052 as applied; otherwise a later redeploy of this migration would be skipped.
--
-- Operational note: roll the application back FIRST only if the application version in question reads this table outside
-- withOrg (none does today). Rolling this file back while the new application is running is safe: it only widens access to
-- what the store layer already scopes.
DROP POLICY IF EXISTS org_isolation ON task_discussions;
ALTER TABLE task_discussions NO FORCE ROW LEVEL SECURITY;
ALTER TABLE task_discussions DISABLE ROW LEVEL SECURITY;
DELETE FROM schema_migrations WHERE filename = '0052_task_discussions_rls.sql';
