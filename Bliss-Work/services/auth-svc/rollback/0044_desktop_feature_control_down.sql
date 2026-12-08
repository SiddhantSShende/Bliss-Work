-- Rollback of 0044_desktop_feature_control (never run at startup; outside migrations/).
--
-- LIMITATION: this DROPS the configuration history (all revisions of every scope). Export first if the audit trail
-- must be kept: the same facts are also recorded in admin_audit_log (action 'feature_control.*'), which this file
-- does NOT touch. Dropping the table means desktop clients receive a safe-default configuration (every registered
-- feature at its catalogue default) once the routes are also removed, or HTTP 503 from /config/client if they are not.
DROP TABLE IF EXISTS feature_config_revisions;
DROP FUNCTION IF EXISTS feature_config_revisions_immutable();
DELETE FROM schema_migrations WHERE filename = '0044_desktop_feature_control.sql';
