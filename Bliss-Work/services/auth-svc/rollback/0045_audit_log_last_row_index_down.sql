-- Rollback of 0045_audit_log_last_row_index (never run at startup; outside migrations/).
-- Safe: it only drops a redundant-for-correctness index. Afterwards the audit "last row" lookup goes back to a
-- scan of the org's audit rows (correct, slower). On a large table prefer DROP INDEX CONCURRENTLY out of band.
DROP INDEX IF EXISTS audit_log_org_seq_desc;
DELETE FROM schema_migrations WHERE filename = '0045_audit_log_last_row_index.sql';
