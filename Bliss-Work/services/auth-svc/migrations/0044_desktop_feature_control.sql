-- 0044_desktop_feature_control -- versioned, append-only remote configuration (feature flags, emergency kill
-- switches, desktop version policy, approved UI settings) served to the desktop client.
--
-- ONE table. Each row is an immutable REVISION of the whole configuration document for ONE scope:
--     scope_type = 'global'        org_id IS NULL      -- applies to every organisation
--     scope_type = 'organization'  org_id = <orgs.id>  -- overrides for a single organisation
-- The CURRENT configuration of a scope is its highest `version`. A rollback is a NEW revision that copies an older
-- document (change_type = 'rollback'), so history only ever grows and `version` is monotonic per scope.
--
-- The document is DATA ONLY: app/feature_control/schema.py validates every key against an in-code catalogue of
-- registered feature ids before a revision can be written, and the desktop client re-validates what it receives.
-- Nothing in this table is executable, and nothing here replaces RBAC: backend routes keep enforcing permissions.
--
-- Not an org-data table: rows are written ONLY by the platform-admin API (require_super_admin; every write also
-- appends to the hash-chained admin_audit_log, whose id is stored in audit_id). RLS still applies as defence in
-- depth so that an ordinary org session can never read another organisation's overrides even if a query is wrong:
--     SELECT  global rows, OR the row's org_id = app.org_id, OR app.bypass_rls = 'on'
--     WRITE   only with app.bypass_rls = 'on' (trusted admin code)
--
-- Additive only: no existing table is touched. Rollback: rollback/0044_desktop_feature_control_down.sql.

CREATE TABLE IF NOT EXISTS feature_config_revisions (
    id             uuid PRIMARY KEY,
    scope_type     text        NOT NULL CHECK (scope_type IN ('global', 'organization')),
    org_id         uuid,
    version        bigint      NOT NULL CHECK (version > 0),
    schema_version integer     NOT NULL CHECK (schema_version > 0),
    document       jsonb       NOT NULL,
    change_type    text        NOT NULL CHECK (change_type IN ('publish', 'kill_switch', 'rollback')),
    changes        jsonb       NOT NULL DEFAULT '[]'::jsonb,
    reason         text        NOT NULL CHECK (length(reason) BETWEEN 1 AND 500),
    rolled_back_to bigint,
    actor_id       text        NOT NULL,
    actor_email    text,
    audit_id       uuid,
    created_at     timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT feature_config_scope_org CHECK (
        (scope_type = 'global' AND org_id IS NULL)
     OR (scope_type = 'organization' AND org_id IS NOT NULL)
    ),
    CONSTRAINT feature_config_rollback_target CHECK (
        (change_type = 'rollback') = (rolled_back_to IS NOT NULL)
    ),
    CONSTRAINT feature_config_document_object CHECK (jsonb_typeof(document) = 'object')
);

-- One revision number per scope. NULL org_id (global) must still collide, so the key is on a COALESCEd value.
CREATE UNIQUE INDEX IF NOT EXISTS feature_config_scope_version
    ON feature_config_revisions (scope_type, COALESCE(org_id, '00000000-0000-0000-0000-000000000000'::uuid), version);
CREATE INDEX IF NOT EXISTS feature_config_org_latest
    ON feature_config_revisions (org_id, version DESC) WHERE org_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS feature_config_created
    ON feature_config_revisions (created_at DESC);

-- Append-only, enforced by the database for every writer (an older replica, a psql session, a bug).
-- Test cleanup is the one legitimate exception, via session_replication_role = replica (superuser only).
CREATE OR REPLACE FUNCTION feature_config_revisions_immutable() RETURNS trigger AS $fn$
BEGIN
    RAISE EXCEPTION 'feature_config_revisions is append-only (% refused)', TG_OP
        USING ERRCODE = 'check_violation';
END;
$fn$ LANGUAGE plpgsql;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgname = 'feature_config_revisions_immutable'
           AND tgrelid = 'feature_config_revisions'::regclass
    ) THEN
        CREATE TRIGGER feature_config_revisions_immutable
            BEFORE UPDATE OR DELETE ON feature_config_revisions
            FOR EACH ROW EXECUTE FUNCTION feature_config_revisions_immutable();
    END IF;
END $$;

ALTER TABLE feature_config_revisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE feature_config_revisions FORCE ROW LEVEL SECURITY;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_policies
         WHERE schemaname = current_schema()
           AND tablename = 'feature_config_revisions'
           AND policyname = 'feature_config_visibility'
    ) THEN
        CREATE POLICY feature_config_visibility ON feature_config_revisions
            USING (scope_type = 'global'
                   OR org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                   OR current_setting('app.bypass_rls', true) = 'on')
            WITH CHECK (current_setting('app.bypass_rls', true) = 'on');
    END IF;
END $$;
