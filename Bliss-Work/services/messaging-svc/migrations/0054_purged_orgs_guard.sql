-- 0054_purged_orgs_guard — a deleted organization stays deleted.
--
-- Organization deletion is asynchronous: auth-svc destroys the org, then each service drops its own rows when
-- it consumes `org.deleted`. Events, background jobs and a stale access token (valid up to JWT_ACCESS_TTL after
-- the purge) can still arrive for the org AFTER that purge, and without a guard they would quietly recreate
-- rows for an organization that no longer exists (a user_projection row from a delayed `user.created`, a
-- re-minted org key, a task from an in-flight request, ...).
--
-- This migration adds (1) `purged_orgs`, a one-row-per-org tombstone written by the purge, and (2) a BEFORE
-- INSERT / UPDATE OF org_id trigger on every table that carries an `org_id` column, which refuses the write
-- with SQLSTATE 23514 (check_violation). 23514 is classified PERMANENT by every consumer in the platform
-- (Go isPermanentDBError, Python _is_permanent_db_error, Rust classify_postgres_error), so a delayed event is
-- skipped, not retried forever. DELETEs are never blocked: the purge itself, and an idempotent re-purge, keep
-- working. The guard lives in the database so that Python, Go and Rust writers are all covered the same way.
--
-- Idempotent. A table created LATER with an org_id column must attach the trigger as well; the test
-- `purged_orgs_guard` (tests in each service) fails when one is missed.
CREATE TABLE IF NOT EXISTS purged_orgs (
    org_id    uuid PRIMARY KEY,
    purged_at timestamptz NOT NULL DEFAULT now()
);

CREATE OR REPLACE FUNCTION reject_purged_org_write() RETURNS trigger
LANGUAGE plpgsql AS $fn$
BEGIN
    IF NEW.org_id IS NOT NULL AND EXISTS (SELECT 1 FROM purged_orgs WHERE org_id = NEW.org_id) THEN
        RAISE EXCEPTION 'organization % was deleted; its data cannot be recreated', NEW.org_id
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END
$fn$;

DO $guard$
DECLARE
    t record;
BEGIN
    FOR t IN
        SELECT c.oid::regclass AS tbl
          FROM pg_class c
          JOIN pg_namespace n ON n.oid = c.relnamespace
          JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'org_id' AND NOT a.attisdropped
         WHERE n.nspname = current_schema()
           AND c.relkind IN ('r', 'p')
           AND NOT c.relispartition          -- partitions inherit the parent's trigger
           AND c.relname <> 'purged_orgs'
    LOOP
        EXECUTE format('DROP TRIGGER IF EXISTS zz_purged_org_guard ON %s', t.tbl);
        EXECUTE format(
            'CREATE TRIGGER zz_purged_org_guard BEFORE INSERT OR UPDATE OF org_id ON %s '
            'FOR EACH ROW EXECUTE FUNCTION reject_purged_org_write()', t.tbl);
    END LOOP;
END
$guard$;
