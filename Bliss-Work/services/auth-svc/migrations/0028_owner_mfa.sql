-- 0028_owner_mfa — an ownership change needs a successor with verified MFA.
--
-- "Verified MFA" means a COMPLETED enrolment that is still in place: the
-- `mfa_enrolled` flag (set only by TOTP enroll-confirm, and cleared by disable)
-- AND a factor that can actually be challenged — the TOTP secret (WebAuthn was
-- removed in 0020, so TOTP plus its backup codes is the only factor). A
-- half-finished or disabled enrolment fails.
-- It is read from the database; no token claim is ever consulted.
--
-- The orgs trigger (0027) now also requires it. That covers every path that
-- moves the Owner — the in-product transfer, assign_org_owner() (dead-owner
-- recovery) and plain SQL — so no alternative route can hand the organization
-- to someone without MFA. The one exemption is the founder assignment
-- (NULL -> created_by: org creation and the 0026 backfill), because a brand-new
-- organization's creator cannot have enrolled yet.
--
-- Idempotent (CREATE OR REPLACE).
CREATE OR REPLACE FUNCTION user_has_verified_mfa(p_user uuid) RETURNS boolean AS $fn$
    SELECT COALESCE(
        (SELECT u.mfa_enrolled AND u.mfa_totp_secret_enc IS NOT NULL
           FROM users u WHERE u.id = p_user),
        false);
$fn$ LANGUAGE sql STABLE;

-- The Owner must stay MFA-verified: a live org's Owner cannot have enrolment
-- cleared or the TOTP secret removed. (Changing the secret to another non-null
-- value, i.e. re-enrolling, is allowed.) Any writer, including the disable route.
CREATE OR REPLACE FUNCTION users_owner_mfa_guard() RETURNS trigger AS $fn$
BEGIN
    IF (OLD.mfa_enrolled AND OLD.mfa_totp_secret_enc IS NOT NULL)
       AND (NOT NEW.mfa_enrolled OR NEW.mfa_totp_secret_enc IS NULL)
       AND EXISTS (SELECT 1 FROM orgs o WHERE o.owner_user_id = OLD.id AND o.deleted_at IS NULL) THEN
        RAISE EXCEPTION 'the organization owner cannot turn off multi-factor authentication; transfer ownership first'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS users_owner_mfa_guard ON users;
CREATE TRIGGER users_owner_mfa_guard
    BEFORE UPDATE OF mfa_enrolled, mfa_totp_secret_enc ON users
    FOR EACH ROW EXECUTE FUNCTION users_owner_mfa_guard();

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
    -- The row lock above is also what serializes this against a concurrent
    -- "disable MFA" UPDATE of the same user.
    IF NOT (OLD.owner_user_id IS NULL AND NEW.owner_user_id IS NOT DISTINCT FROM NEW.created_by)
       AND NOT user_has_verified_mfa(NEW.owner_user_id) THEN
        RAISE EXCEPTION 'the new organization owner must have verified multi-factor authentication'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;
