-- Separate the power to WRITE the audit log from the application's own database role.
--
--   psql -U <superuser> -d authdb -v app_role=auth_user -f scripts/provision-audit-roles.sql
--
-- Run by an OPERATOR with a superuser connection, once per environment, after
-- migration 0031 has been applied. The application never runs this and cannot:
-- it needs rights the application role does not have.
--
-- BEFORE: `auth_user` owns audit_log, so it can UPDATE/DELETE rows, DISABLE the
-- append-only and chain triggers, or DROP them. The triggers raise the bar for
-- bugs and for old replicas; they do not constrain the owner.
-- AFTER:  `audit_owner` (NOLOGIN: nobody connects as it) owns audit_log and its
-- functions. `auth_user` can SELECT rows and EXECUTE audit_append() /
-- audit_purge_org() — nothing else. It cannot insert directly, update, delete,
-- truncate, or alter/disable/drop a trigger. A chain violation is rejected by the
-- trigger even though audit_append() runs with the owner's rights.
--
-- NOT PROTECTED: a database superuser, or anyone who can become audit_owner, can
-- still change anything. That is what the external archive (app/audit_archive.py,
-- infra/postgres/audit/archive-init.sql) is for: it holds a copy under different
-- credentials, and a mismatch is detected by app/jobs/audit_reconcile.py.
--
-- Idempotent. Roll back with scripts/provision-audit-roles-revert.sql (a recorded,
-- deliberate act).
\set ON_ERROR_STOP on
\if :{?app_role}
\else
  \echo 'pass -v app_role=<the application login role>'
  \quit 1
\endif

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'audit_owner') THEN
        CREATE ROLE audit_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
    END IF;
END $$;

GRANT USAGE ON SCHEMA public TO audit_owner;
-- audit_append()/the triggers read orgs (the "org is purged" test) and write audit_log;
-- both tables are row-level-secured by the caller's app.org_id / app.bypass_rls settings,
-- which a SECURITY DEFINER function inherits from the session.
GRANT SELECT ON orgs TO audit_owner;

ALTER TABLE audit_log OWNER TO audit_owner;
ALTER FUNCTION audit_log_chain_guard() OWNER TO audit_owner;
ALTER FUNCTION audit_log_append_only() OWNER TO audit_owner;

ALTER FUNCTION audit_append(uuid, uuid, uuid, text, text, jsonb, timestamptz, bigint, bytea, bytea) OWNER TO audit_owner;
ALTER FUNCTION audit_append(uuid, uuid, uuid, text, text, jsonb, timestamptz, bigint, bytea, bytea)
    SECURITY DEFINER SET search_path = public, pg_temp;
ALTER FUNCTION audit_purge_org(uuid) OWNER TO audit_owner;
ALTER FUNCTION audit_purge_org(uuid) SECURITY DEFINER SET search_path = public, pg_temp;

REVOKE ALL ON audit_log FROM PUBLIC;
REVOKE ALL ON audit_log FROM :"app_role";
GRANT SELECT ON audit_log TO :"app_role";

REVOKE ALL ON FUNCTION audit_append(uuid, uuid, uuid, text, text, jsonb, timestamptz, bigint, bytea, bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION audit_append(uuid, uuid, uuid, text, text, jsonb, timestamptz, bigint, bytea, bytea) TO :"app_role";
REVOKE ALL ON FUNCTION audit_purge_org(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION audit_purge_org(uuid) TO :"app_role";

\echo 'audit_log is now owned by audit_owner; :app_role can SELECT and call audit_append()/audit_purge_org() only.'
