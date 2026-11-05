-- External audit archive: a second, independently administered copy of every
-- sequenced audit_log entry. Run by an OPERATOR (superuser), once, against a NEW
-- database — not authdb:
--
--   createdb -U <superuser> auditarchivedb
--   psql -U <superuser> -d auditarchivedb \
--        -v writer_password="'...'" -v admin_password="'...'" \
--        -f infra/postgres/audit/archive-init.sql
--
-- Two roles, deliberately different people/secrets:
--   audit_archive_writer  what auth-svc connects as (AUDIT_ARCHIVE_DATABASE_URL).
--                         INSERT and SELECT on audit_archive. Nothing else: it
--                         cannot update, delete, truncate, drop or alter anything,
--                         so an attacker holding auth-svc's credentials — including
--                         the authdb ones — cannot rewrite what was already archived.
--   audit_archive_admin   owns the table and the retention function. Used by an
--                         operator for retention and nothing else; auth-svc never
--                         has this password.
--
-- Retention: rows can only leave through audit_archive_prune(), which refuses to
-- touch anything younger than the floor below (default 365 days), and only the
-- admin may call it.
--
-- NOT PROTECTED: a Postgres superuser on this same cluster. Independence here is
-- credentials and roles, not hardware. For protection against that threat, ship
-- the daily `audit_reconcile --anchor` digest (the newest entry_hash per org) to
-- storage the database operators cannot write (object-lock bucket, email to the
-- security mailbox, a ticket) — see docs/operations/OWNER_GOVERNANCE.md.
\set ON_ERROR_STOP on

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'audit_archive_admin') THEN
        CREATE ROLE audit_archive_admin LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'audit_archive_writer') THEN
        CREATE ROLE audit_archive_writer LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
    END IF;
END $$;
\if :{?writer_password}
ALTER ROLE audit_archive_writer PASSWORD :writer_password;
\endif
\if :{?admin_password}
ALTER ROLE audit_archive_admin PASSWORD :admin_password;
\endif

DO $$
BEGIN
    EXECUTE format('REVOKE ALL ON DATABASE %I FROM PUBLIC', current_database());
    EXECUTE format('GRANT CONNECT ON DATABASE %I TO audit_archive_writer, audit_archive_admin', current_database());
END $$;
REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO audit_archive_writer, audit_archive_admin;
GRANT CREATE ON SCHEMA public TO audit_archive_admin;

SET ROLE audit_archive_admin;

CREATE TABLE IF NOT EXISTS audit_archive (
    org_id       uuid        NOT NULL,
    seq          bigint      NOT NULL CHECK (seq >= 1),
    entry_id     uuid        NOT NULL,
    actor_id     uuid,
    action       text        NOT NULL,
    target       text,
    meta         jsonb,
    at           timestamptz NOT NULL,
    prev_hash    bytea       NOT NULL CHECK (length(prev_hash) = 32),
    entry_hash   bytea       NOT NULL CHECK (length(entry_hash) = 32),
    archived_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (org_id, seq)
);
CREATE INDEX IF NOT EXISTS audit_archive_at ON audit_archive (at);

-- Append-only for everyone but the retention function.
CREATE OR REPLACE FUNCTION audit_archive_guard() RETURNS trigger AS $fn$
BEGIN
    IF TG_OP = 'DELETE' AND current_setting('audit_archive.prune', true) = 'on' THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'audit_archive is append-only' USING ERRCODE = 'check_violation';
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS audit_archive_no_update_delete ON audit_archive;
CREATE TRIGGER audit_archive_no_update_delete
    BEFORE UPDATE OR DELETE ON audit_archive
    FOR EACH ROW EXECUTE FUNCTION audit_archive_guard();
DROP TRIGGER IF EXISTS audit_archive_no_truncate ON audit_archive;
CREATE TRIGGER audit_archive_no_truncate
    BEFORE TRUNCATE ON audit_archive
    FOR EACH STATEMENT EXECUTE FUNCTION audit_archive_guard();

-- Retention. The floor is part of the function, not a setting anyone can lower.
CREATE OR REPLACE FUNCTION audit_archive_prune(p_before timestamptz) RETURNS bigint AS $fn$
DECLARE
    n bigint;
BEGIN
    IF p_before > now() - interval '365 days' THEN
        RAISE EXCEPTION 'retention floor: only entries older than 365 days may be pruned'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM set_config('audit_archive.prune', 'on', true);
    DELETE FROM audit_archive WHERE at < p_before;
    GET DIAGNOSTICS n = ROW_COUNT;
    RETURN n;
END;
$fn$ LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp;

REVOKE ALL ON audit_archive FROM PUBLIC;
GRANT SELECT, INSERT ON audit_archive TO audit_archive_writer;
REVOKE ALL ON FUNCTION audit_archive_prune(timestamptz) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION audit_archive_prune(timestamptz) TO audit_archive_admin;

RESET ROLE;
