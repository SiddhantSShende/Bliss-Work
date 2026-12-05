-- Rollback of 0042. Run by hand, never by the startup runner. Dropping the table loses any notice not yet delivered to AEIV:
-- first confirm `SELECT count(*) FROM aeiv_deletion_notices WHERE status <> 'delivered'` is 0 (or tell AEIV by hand).
DROP TABLE IF EXISTS aeiv_deletion_notices;
