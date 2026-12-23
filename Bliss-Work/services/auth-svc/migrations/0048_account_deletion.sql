-- 0048_account_deletion — self-service account deletion (Microsoft Store audit finding MSA-10).
--
-- Deleting an account ANONYMISES it in place; it never deletes a `users` row. Messages, tasks, channel rows and audit
-- entries in other services all reference users.id and must keep rendering ("Deleted user"), so the row stays and every
-- personal field on it (and on the shared `identities` credential) is replaced by a non-identifying tombstone by
-- app/routes/account_deletion_service.py, in ONE transaction. This migration only adds the two markers that make the state
-- explicit and queryable, plus a database guard so an anonymised membership can never be reactivated.
--
-- Additive and idempotent. Rollback: rollback/0048_account_deletion_down.sql (outside migrations/, never run by the startup runner).

ALTER TABLE identities ADD COLUMN IF NOT EXISTS deleted_at   timestamptz;
ALTER TABLE users      ADD COLUMN IF NOT EXISTS anonymised_at timestamptz;

-- An anonymised membership has no credential, no e-mail and no name: reactivating it would only seat (and bill) a ghost.
-- `POST /auth/members/{id}/reactivate` refuses it in the application (members_service.set_status_tx); this is the net under it.
CREATE OR REPLACE FUNCTION users_anonymised_guard() RETURNS trigger AS $fn$
BEGIN
    IF OLD.anonymised_at IS NOT NULL AND NEW.status = 'active' THEN
        RAISE EXCEPTION 'an anonymised (deleted) account cannot be reactivated'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$fn$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS users_anonymised_guard ON users;
CREATE TRIGGER users_anonymised_guard
    BEFORE UPDATE OF status ON users
    FOR EACH ROW EXECUTE FUNCTION users_anonymised_guard();
