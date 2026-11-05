-- 0027_owner_invariants — the Owner invariant, enforced by the database.
--
-- For every LIVE org (deleted_at IS NULL) whose owner_user_id is set:
--     the owner exists, belongs to that org, is 'active', and holds org_admin.
--
-- Application checks (routes/rbac_policy.py) are the friendly first line; these
-- triggers are what holds when a route is missing, an older replica is still
-- serving, or somebody has a SQL prompt. They refuse the changes that would
-- break the invariant. There is NO setting, flag or role switch that disables
-- them for ordinary sessions. The only exemption is a STATE the data must be in:
--   * the org is already purged (deleted_at set) — and deleted_at itself can only
--     be set after a requested deletion whose grace period has elapsed;
--   * ownership has already moved off the user — the in-product transfer changes
--     orgs.owner_user_id FIRST, so the former owner is an ordinary admin by the
--     time they are demoted.
--
-- Not covered (accepted, documented in docs/OWNER_GOVERNANCE_*): a superuser or
-- the table owner can DISABLE TRIGGER / set session_replication_role=replica;
-- TRUNCATE is not guarded.
--
-- Concurrency. Each guard re-reads committed state with a fresh VOLATILE
-- statement after the DML has taken its row lock, and the owner-eligibility
-- check takes FOR SHARE on the candidate's users + user_roles rows. So of two
-- racing transactions (e.g. "make X owner" vs "delete X's admin role"), whichever
-- takes the row lock second waits, re-reads, and is refused. Lock order is
-- orgs -> users -> user_roles everywhere.
--
-- Existing data is not validated here; see the org_owner_review view (0026).
-- Idempotent.

-- ── orgs ────────────────────────────────────────────────────────────────────
CREATE OR REPLACE FUNCTION orgs_owner_guard() RETURNS trigger AS $fn$
BEGIN
    IF NEW.owner_user_id IS NOT DISTINCT FROM OLD.owner_user_id THEN
        RETURN NEW;
    END IF;
    IF NEW.owner_user_id IS NULL THEN
        RAISE EXCEPTION 'organization owner cannot be cleared; transfer ownership instead'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM 1
    FROM users u
    JOIN user_roles ur ON ur.user_id = u.id AND ur.org_id = NEW.id
    JOIN roles r ON r.id = ur.role_id
    WHERE u.id = NEW.owner_user_id
      AND u.org_id = NEW.id
      AND u.status = 'active'
      AND r.name = 'org_admin'
    FOR SHARE OF u, ur;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'organization owner must be an active org_admin of that organization'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS orgs_owner_guard ON orgs;
CREATE TRIGGER orgs_owner_guard
    BEFORE UPDATE OF owner_user_id ON orgs
    FOR EACH ROW EXECUTE FUNCTION orgs_owner_guard();

-- An owner cannot be validated at INSERT (the user row does not exist yet), so
-- it may not be set there at all: create the org, create the user + role, then
-- UPDATE. Closes "INSERT an org naming an arbitrary uuid as owner".
CREATE OR REPLACE FUNCTION orgs_owner_insert_guard() RETURNS trigger AS $fn$
BEGIN
    IF NEW.owner_user_id IS NOT NULL THEN
        RAISE EXCEPTION 'organization owner must be assigned after the owner exists (UPDATE), not at INSERT'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS orgs_owner_insert_guard ON orgs;
CREATE TRIGGER orgs_owner_insert_guard
    BEFORE INSERT ON orgs
    FOR EACH ROW EXECUTE FUNCTION orgs_owner_insert_guard();

-- deleted_at is the one-way door that lifts every guard below, so it is itself
-- guarded: never reversible, and never before a requested deletion's grace
-- period has elapsed.
CREATE OR REPLACE FUNCTION orgs_deleted_guard() RETURNS trigger AS $fn$
BEGIN
    IF NEW.deleted_at IS NOT DISTINCT FROM OLD.deleted_at THEN
        RETURN NEW;
    END IF;
    IF OLD.deleted_at IS NOT NULL THEN
        RAISE EXCEPTION 'a deleted organization cannot be restored'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.delete_requested_at IS NULL OR NEW.purge_after IS NULL OR NEW.purge_after > now() THEN
        RAISE EXCEPTION 'an organization can only be marked deleted after a requested deletion''s grace period has elapsed'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS orgs_deleted_guard ON orgs;
CREATE TRIGGER orgs_deleted_guard
    BEFORE UPDATE OF deleted_at ON orgs
    FOR EACH ROW EXECUTE FUNCTION orgs_deleted_guard();

-- ── user_roles ──────────────────────────────────────────────────────────────
CREATE OR REPLACE FUNCTION user_roles_owner_guard() RETURNS trigger AS $fn$
BEGIN
    IF TG_OP = 'UPDATE'
       AND NEW.user_id = OLD.user_id AND NEW.role_id = OLD.role_id AND NEW.org_id = OLD.org_id THEN
        RETURN NEW;
    END IF;
    IF EXISTS (SELECT 1 FROM roles r WHERE r.id = OLD.role_id AND r.name = 'org_admin')
       AND EXISTS (SELECT 1 FROM orgs o WHERE o.owner_user_id = OLD.user_id AND o.deleted_at IS NULL) THEN
        RAISE EXCEPTION 'the organization owner''s admin role cannot be removed or changed; transfer ownership first'
            USING ERRCODE = 'check_violation';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS user_roles_owner_guard ON user_roles;
CREATE TRIGGER user_roles_owner_guard
    BEFORE UPDATE OF user_id, role_id, org_id OR DELETE ON user_roles
    FOR EACH ROW EXECUTE FUNCTION user_roles_owner_guard();

-- ── users ───────────────────────────────────────────────────────────────────
CREATE OR REPLACE FUNCTION users_owner_guard() RETURNS trigger AS $fn$
BEGIN
    IF TG_OP = 'UPDATE'
       AND NEW.id = OLD.id AND NEW.org_id = OLD.org_id AND NEW.status = 'active' THEN
        RETURN NEW;
    END IF;
    IF EXISTS (SELECT 1 FROM orgs o WHERE o.owner_user_id = OLD.id AND o.deleted_at IS NULL) THEN
        RAISE EXCEPTION 'the organization owner cannot be suspended, removed, moved or deleted; transfer ownership first'
            USING ERRCODE = 'check_violation';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS users_owner_guard ON users;
CREATE TRIGGER users_owner_guard
    BEFORE UPDATE OF id, org_id, status OR DELETE ON users
    FOR EACH ROW EXECUTE FUNCTION users_owner_guard();

-- ── append-only records ─────────────────────────────────────────────────────
-- audit_log: tamper-EVIDENT already (hash chain); this makes ordinary sessions
-- unable to rewrite it. DELETE is allowed only for an already-purged org, which
-- is how jobs/purge_orgs.py removes a destroyed org's data.
CREATE OR REPLACE FUNCTION audit_log_append_only() RETURNS trigger AS $fn$
BEGIN
    IF TG_OP = 'DELETE'
       AND EXISTS (SELECT 1 FROM orgs o WHERE o.id = OLD.org_id AND o.deleted_at IS NOT NULL) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'audit_log is append-only'
        USING ERRCODE = 'check_violation';
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS audit_log_append_only ON audit_log;
CREATE TRIGGER audit_log_append_only
    BEFORE UPDATE OR DELETE ON audit_log
    FOR EACH ROW EXECUTE FUNCTION audit_log_append_only();

CREATE OR REPLACE FUNCTION org_owner_assignments_append_only() RETURNS trigger AS $fn$
BEGIN
    RAISE EXCEPTION 'org_owner_assignments is append-only'
        USING ERRCODE = 'check_violation';
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS org_owner_assignments_append_only ON org_owner_assignments;
CREATE TRIGGER org_owner_assignments_append_only
    BEFORE UPDATE OR DELETE ON org_owner_assignments
    FOR EACH ROW EXECUTE FUNCTION org_owner_assignments_append_only();

-- ── pre-flight report ───────────────────────────────────────────────────────
DO $$
DECLARE
    n_none int;
    n_bad  int;
BEGIN
    SELECT count(*) FILTER (WHERE problem = 'no_owner'),
           count(*) FILTER (WHERE problem = 'invalid_owner')
      INTO n_none, n_bad
      FROM org_owner_review;
    RAISE NOTICE 'org_owner_review: % org(s) need an owner assigned, % have an invalid owner (SELECT * FROM org_owner_review)',
        n_none, n_bad;
END;
$$;
