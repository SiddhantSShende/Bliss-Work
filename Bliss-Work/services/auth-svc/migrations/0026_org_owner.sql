-- 0026_org_owner — a single, explicit Owner per organization.
--
-- Until now "who owns this org" was only `orgs.created_by`: the founder, frozen
-- at creation and never consulted by any authorization check. Roles stay exactly
-- as they were — `org_admin` and `member` in roles/user_roles — and the Owner is
-- an org_admin who is ALSO named here. No parallel role system: every existing
-- `org_admin` check keeps working untouched.
--
-- One column on `orgs` makes "at most one Owner" structural. `created_by` is
-- left alone: it remains the founder, as history; a transfer moves
-- `owner_user_id` only. The invariant triggers are in 0027_owner_invariants.sql.
--
-- Ownership is NEVER guessed. The backfill below assigns only the recorded
-- founder, and only while that founder is still an active org_admin of the org.
-- Every other org stays NULL and is listed in `org_owner_review` for a human to
-- decide; `assign_org_owner()` is the recorded way to decide it.
--
-- Idempotent, like every migration here (re-run on checksum change).
ALTER TABLE orgs ADD COLUMN IF NOT EXISTS owner_user_id uuid;

-- Backfill: verified founder only. Touches rows with no owner yet, so re-running
-- never overrides a later transfer. (app/db.py sets app.bypass_rls — see 0015.)
UPDATE orgs o
SET owner_user_id = o.created_by
WHERE o.owner_user_id IS NULL
  AND o.created_by IS NOT NULL
  AND EXISTS (
        SELECT 1
        FROM users u
        JOIN user_roles ur ON ur.user_id = u.id AND ur.org_id = o.id
        JOIN roles r ON r.id = ur.role_id
        WHERE u.id = o.created_by
          AND u.org_id = o.id
          AND u.status = 'active'
          AND r.name = 'org_admin'
  );

-- Every live org that has no Owner, or whose Owner no longer qualifies, with the
-- people a human could choose from. Read-only; nothing here is auto-repaired.
--   problem = 'no_owner'      owner_user_id is NULL
--   problem = 'invalid_owner' owner_user_id names someone who is not an active
--                             org_admin of the org (data from before the
--                             invariant triggers, or a manual edit)
CREATE OR REPLACE VIEW org_owner_review AS
SELECT o.id                                   AS org_id,
       o.name                                 AS org_name,
       o.created_by                           AS founder_id,
       fu.status                              AS founder_status,
       o.owner_user_id                        AS current_owner_id,
       CASE WHEN o.owner_user_id IS NULL THEN 'no_owner' ELSE 'invalid_owner' END AS problem,
       (SELECT array_agg(a.id ORDER BY a.created_at, a.id)
          FROM users a
          JOIN user_roles ur ON ur.user_id = a.id
          JOIN roles r ON r.id = ur.role_id AND r.name = 'org_admin'
         WHERE a.org_id = o.id AND a.status = 'active') AS candidate_admin_ids
FROM orgs o
LEFT JOIN users fu ON fu.id = o.created_by
WHERE o.deleted_at IS NULL
  AND (
        o.owner_user_id IS NULL
        OR NOT EXISTS (
              SELECT 1
              FROM users u
              JOIN user_roles ur ON ur.user_id = u.id AND ur.org_id = o.id
              JOIN roles r ON r.id = ur.role_id
              WHERE u.id = o.owner_user_id
                AND u.org_id = o.id
                AND u.status = 'active'
                AND r.name = 'org_admin')
      );

-- The recorded way for an operator to settle an ownership decision (dead-Owner
-- recovery; docs/operations/OWNER_RECOVERY.md). NOT a replacement for the in-product
-- transfer, which is the only path an Owner uses, and not a way to promote an admin:
--   * TWO different people must be named — who asked and who approved (the same
--     name twice is refused). The database cannot prove they are different humans;
--     it makes "one person did this alone" something that cannot be recorded.
--   * the new owner must be an ACTIVE admin of that org with VERIFIED MFA — enforced
--     by the orgs trigger (0027/0028), not trusted from here;
--   * the former Owner's sessions are revoked (their credentials may be the reason
--     for the recovery) and every outstanding access token of both people is
--     invalidated by the authorization-version trigger (0029);
--   * it runs in the caller's transaction: if anything is refused, nothing at all is
--     recorded or changed;
--   * an org that already has this person as Owner, or that has a deletion pending,
--     is refused (no duplicate record; no re-homing an org that is being destroyed);
--   * the result is append-only evidence (org_owner_assignments, 0027) plus an
--     org.ownership_recovered event on the auth stream.
CREATE TABLE IF NOT EXISTS org_owner_assignments (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    org_id            uuid NOT NULL,
    previous_owner_id uuid,
    new_owner_id      uuid NOT NULL,
    requested_by      text NOT NULL CHECK (length(btrim(requested_by)) > 0),
    approved_by       text NOT NULL CHECK (length(btrim(approved_by)) > 0),
    reason            text NOT NULL CHECK (length(btrim(reason)) > 0),
    assigned_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_org_owner_assignments_org ON org_owner_assignments (org_id, assigned_at);
SELECT apply_org_isolation('org_owner_assignments');

DROP FUNCTION IF EXISTS assign_org_owner(uuid, uuid, text, text);
CREATE OR REPLACE FUNCTION assign_org_owner(
    p_org uuid, p_new_owner uuid, p_requested_by text, p_approved_by text, p_reason text
) RETURNS void AS $fn$
DECLARE
    v_prev    uuid;
    v_pending timestamptz;
BEGIN
    IF lower(btrim(coalesce(p_requested_by, ''))) = lower(btrim(coalesce(p_approved_by, ''))) THEN
        RAISE EXCEPTION 'the person who requested an ownership assignment and the person who approved it must be two different people'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT owner_user_id, delete_requested_at INTO v_prev, v_pending
      FROM orgs WHERE id = p_org AND deleted_at IS NULL FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'unknown or deleted organization %', p_org;
    END IF;
    IF v_pending IS NOT NULL THEN
        RAISE EXCEPTION 'this organization has a deletion pending; cancel it before changing its owner'
            USING ERRCODE = 'check_violation';
    END IF;
    IF v_prev IS NOT DISTINCT FROM p_new_owner THEN
        RAISE EXCEPTION 'that person is already the organization owner' USING ERRCODE = 'check_violation';
    END IF;
    -- The orgs trigger validates the new owner (active admin of this org, verified
    -- MFA); if it refuses, so does this call and nothing is recorded.
    UPDATE orgs SET owner_user_id = p_new_owner WHERE id = p_org;
    IF v_prev IS NOT NULL THEN
        UPDATE refresh_tokens SET revoked = true WHERE user_id = v_prev AND NOT revoked;
    END IF;
    INSERT INTO org_owner_assignments (org_id, previous_owner_id, new_owner_id, requested_by, approved_by, reason)
    VALUES (p_org, v_prev, p_new_owner, p_requested_by, p_approved_by, p_reason);
    INSERT INTO outbox (id, topic, kafka_key, payload)
    VALUES (
        gen_random_uuid(), 'auth.events', p_org::text,
        jsonb_strip_nulls(jsonb_build_object(
            'eventId', gen_random_uuid(), 'orgId', p_org, 'type', 'org.ownership_recovered',
            'occurredAt', to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
            'previousOwnerId', v_prev, 'newOwnerId', p_new_owner
        ))
    );
END;
$fn$ LANGUAGE plpgsql;
