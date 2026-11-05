-- Undo scripts/provision-audit-roles.sql: give audit_log and its functions back to the
-- application role. Deliberate and manual — it removes the privilege separation.
--
--   psql -U <superuser> -d authdb -v app_role=auth_user -f scripts/provision-audit-roles-revert.sql
\set ON_ERROR_STOP on
ALTER TABLE audit_log OWNER TO :"app_role";
ALTER FUNCTION audit_log_chain_guard() OWNER TO :"app_role";
ALTER FUNCTION audit_log_append_only() OWNER TO :"app_role";
ALTER FUNCTION audit_append(uuid, uuid, uuid, text, text, jsonb, timestamptz, bigint, bytea, bytea) OWNER TO :"app_role";
ALTER FUNCTION audit_append(uuid, uuid, uuid, text, text, jsonb, timestamptz, bigint, bytea, bytea) SECURITY INVOKER RESET search_path;
ALTER FUNCTION audit_purge_org(uuid) OWNER TO :"app_role";
ALTER FUNCTION audit_purge_org(uuid) SECURITY INVOKER RESET search_path;
GRANT ALL ON audit_log TO :"app_role";
