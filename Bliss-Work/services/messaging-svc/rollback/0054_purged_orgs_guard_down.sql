-- Rollback of 0054_purged_orgs_guard: remove the deleted-org write guard.
-- After running it, also remove the 0054 row from the migration ledger (as the 0052 rollback explains), or a redeploy would skip the migration.
-- Safe at any time (the guard only refuses writes for purged orgs; dropping it restores the previous behaviour, in which a
-- delayed event could recreate a deleted org's rows). The `purged_orgs` tombstones are DATA about completed deletions: they are
-- dropped here only because the table is; keep a copy first if the guard will be re-applied.
DO $rb$
DECLARE
    t record;
BEGIN
    FOR t IN
        SELECT c.oid::regclass AS tbl
          FROM pg_trigger tg
          JOIN pg_class c ON c.oid = tg.tgrelid
         WHERE tg.tgname = 'zz_purged_org_guard' AND NOT tg.tgisinternal AND NOT c.relispartition
    LOOP
        EXECUTE format('DROP TRIGGER IF EXISTS zz_purged_org_guard ON %s', t.tbl);
    END LOOP;
END
$rb$;
DROP FUNCTION IF EXISTS reject_purged_org_write();
DROP TABLE IF EXISTS purged_orgs;
