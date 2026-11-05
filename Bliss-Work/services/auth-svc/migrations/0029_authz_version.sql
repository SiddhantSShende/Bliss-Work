-- 0029_authz_version — a per-user authorization version, bumped by the database.
--
-- Access tokens embed roles for up to their TTL, so a demoted, suspended or
-- removed person keeps their old powers elsewhere until the token expires.
-- `users.authz_version` is a monotonically increasing counter that changes
-- whenever anything a token asserts about the user changes. Tokens carry the
-- value they were minted with (`av` claim); auth-svc publishes the current value
-- to Redis and every service rejects an older one (shared/authz_version,
-- shared/authzver).
--
-- It is bumped by TRIGGERS, not application code, so no route, background job,
-- older replica or SQL session can change a role, a standing or the Owner
-- without invalidating the affected user's tokens:
--   * user_roles  INSERT / UPDATE / DELETE  -> the grant's user
--   * users       status or org change      -> that user
--   * orgs        owner_user_id change      -> the old AND the new Owner
-- Security-sensitive session revocation (admin-ended sessions, sign out
-- everywhere, a deletion request's mass sign-out) calls authz_bump() explicitly.
--
-- Read-order contract for the minter: read authz_version BEFORE the roles it
-- stamps next to it. A change that commits in between then yields a token with
-- the old version and the new roles (rejected as stale, harmless); the reverse
-- order could yield old roles under a new version, which would pass the check.
--
-- Idempotent.
ALTER TABLE users
    ADD COLUMN IF NOT EXISTS authz_version    bigint      NOT NULL DEFAULT 1,
    ADD COLUMN IF NOT EXISTS authz_changed_at timestamptz NOT NULL DEFAULT now();
CREATE INDEX IF NOT EXISTS idx_users_authz_changed_at ON users (authz_changed_at);

CREATE OR REPLACE FUNCTION authz_bump(p_users uuid[]) RETURNS void AS $fn$
    UPDATE users
       SET authz_version = authz_version + 1, authz_changed_at = clock_timestamp()
     WHERE id = ANY(p_users);
$fn$ LANGUAGE sql;

CREATE OR REPLACE FUNCTION authz_bump_user_roles() RETURNS trigger AS $fn$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM authz_bump(ARRAY[OLD.user_id]);
        RETURN OLD;
    END IF;
    PERFORM authz_bump(ARRAY[NEW.user_id]);
    IF TG_OP = 'UPDATE' AND OLD.user_id IS DISTINCT FROM NEW.user_id THEN
        PERFORM authz_bump(ARRAY[OLD.user_id]);
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS user_roles_authz_bump ON user_roles;
CREATE TRIGGER user_roles_authz_bump
    AFTER INSERT OR UPDATE OR DELETE ON user_roles
    FOR EACH ROW EXECUTE FUNCTION authz_bump_user_roles();

CREATE OR REPLACE FUNCTION authz_bump_users() RETURNS trigger AS $fn$
BEGIN
    IF NEW.status IS DISTINCT FROM OLD.status OR NEW.org_id IS DISTINCT FROM OLD.org_id THEN
        PERFORM authz_bump(ARRAY[NEW.id]);
    END IF;
    RETURN NULL;
END;
$fn$ LANGUAGE plpgsql;

-- AFTER and column-scoped: the bump itself updates authz_* columns, which this
-- trigger does not watch, so it cannot recurse.
DROP TRIGGER IF EXISTS users_authz_bump ON users;
CREATE TRIGGER users_authz_bump
    AFTER UPDATE OF status, org_id ON users
    FOR EACH ROW EXECUTE FUNCTION authz_bump_users();

CREATE OR REPLACE FUNCTION authz_bump_owner() RETURNS trigger AS $fn$
BEGIN
    IF NEW.owner_user_id IS DISTINCT FROM OLD.owner_user_id THEN
        PERFORM authz_bump(ARRAY_REMOVE(ARRAY[OLD.owner_user_id, NEW.owner_user_id], NULL));
    END IF;
    RETURN NULL;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS orgs_authz_bump ON orgs;
CREATE TRIGGER orgs_authz_bump
    AFTER UPDATE OF owner_user_id ON orgs
    FOR EACH ROW EXECUTE FUNCTION authz_bump_owner();
