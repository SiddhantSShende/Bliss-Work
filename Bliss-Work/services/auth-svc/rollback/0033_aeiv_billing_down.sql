-- Rollback for 0033_aeiv_billing. Run manually, then DELETE the ledger row so a
-- later re-apply works:
--   DELETE FROM schema_migrations WHERE filename = '0033_aeiv_billing.sql';
-- Drops all AEIV billing state; the trial backfill is regenerated on re-apply.
DROP TABLE IF EXISTS subscription_transitions;
DROP TABLE IF EXISTS billing_handover_tokens;
DROP TABLE IF EXISTS billing_notifications;
DROP TABLE IF EXISTS organization_deletion_jobs;
DROP TABLE IF EXISTS billing_events;
DROP TABLE IF EXISTS organization_subscriptions;
