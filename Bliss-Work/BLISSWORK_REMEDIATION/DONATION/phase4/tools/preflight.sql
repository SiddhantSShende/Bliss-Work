-- billing-svc migration 0012 PREFLIGHT: strictly READ-ONLY. Prepared 2026-12-04; NOT run against production.
--   psql -v ON_ERROR_STOP=1 -v expected_checksum=<sha256 of the candidate 0012 file> -v expected_checksum_0011=<sha256 of 0011> -d billingdb -f preflight.sql
-- It opens a READ ONLY transaction with short timeouts, runs only SELECTs, and ends with ROLLBACK. It prints no credentials,
-- no donor identifiers (only counts), and does not touch schema_migrations. Output: one STATE row, then evidence.
\set ON_ERROR_STOP on
\pset pager off
BEGIN TRANSACTION READ ONLY;
SET LOCAL statement_timeout = '5s';
SET LOCAL lock_timeout = '1s';

\echo '== 0. identity (database, schema, server)'
SELECT current_database() AS database, current_schema() AS schema, current_setting('server_version') AS server_version,
       pg_is_in_recovery() AS in_recovery;

\echo '== 1. migration ledger (public.schema_migrations)'
SELECT filename, left(checksum, 12) AS checksum12, applied_at FROM public.schema_migrations ORDER BY filename DESC LIMIT 6;
SELECT count(*) AS ledger_rows,
       bool_or(filename = '0012_donations_blisswork_razorpay.sql') AS has_0012,
       bool_or(filename > '0012_donations_blisswork_razorpay.sql') AS has_anything_after_0012,
       bool_or(filename LIKE '0013%') AS has_0013
  FROM public.schema_migrations;

SELECT filename AS earlier_migration, (checksum = :'expected_checksum_0011') AS checksum_matches_repo
  FROM public.schema_migrations WHERE filename = '0011_donations_via_aeiv.sql';

\echo '== 2. objects 0012 creates: present / missing (kind, name)'
WITH exp(kind, obj) AS (VALUES
  ('column','support_donations.order_created_at'),('column','support_donations.provider_order_status'),
  ('column','support_donations.provider_payment_status'),('column','support_donations.payment_method'),
  ('column','support_donations.failure_code'),('column','support_donations.failure_reason'),
  ('column','support_donations.dispute_status'),('column','support_donations.status_before_dispute'),
  ('column','support_donations.last_reconciled_at'),('column','support_donations.reconcile_attempts'),
  ('column','support_donations.anomaly'),
  ('column','support_donation_transitions.razorpay_payment_id'),('column','support_donation_transitions.provider_status'),
  ('column','support_donation_transitions.actor_user_id'),('column','support_donation_transitions.note'),
  ('table','support_donation_refunds'),('table','support_donation_disputes'),('table','support_donation_provider_events'),
  ('index','idx_support_donations_recon'),('index','idx_support_donations_abandoned'),('index','idx_support_donations_settled_recent'),
  ('index','idx_support_donation_transitions_event'),('index','idx_support_donation_refunds_donation'),
  ('index','idx_support_donation_disputes_donation'),('index','idx_support_donation_provider_events_donation'),
  ('index','idx_support_donation_provider_events_open'),
  ('constraint','support_donations_razorpay_usd_check'),('constraint','support_donations_dispute_status_check'),
  ('constraint','support_donation_refunds_idem')
), have AS (
  SELECT 'column' AS kind, table_name || '.' || column_name AS obj FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name IN ('support_donations','support_donation_transitions')
  UNION ALL SELECT 'table', table_name FROM information_schema.tables WHERE table_schema = 'public'
  UNION ALL SELECT 'index', indexname FROM pg_indexes WHERE schemaname = 'public'
  UNION ALL SELECT 'constraint', c.conname FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace WHERE n.nspname = 'public'
)
SELECT e.kind, e.obj, (h.obj IS NOT NULL) AS present FROM exp e LEFT JOIN have h ON h.kind = e.kind AND h.obj = e.obj
 ORDER BY present, e.kind, e.obj;

\echo '== 3. definitions 0012 widens (old definition lacks the new word)'
SELECT 'support_donations_provider_check allows razorpay_usd' AS check_name,
       COALESCE((SELECT pg_get_constraintdef(oid) LIKE '%razorpay_usd%' FROM pg_constraint WHERE conname = 'support_donations_provider_check'), false) AS ok
UNION ALL SELECT 'support_donations_status_check allows processing',
       COALESCE((SELECT pg_get_constraintdef(oid) LIKE '%processing%' FROM pg_constraint WHERE conname = 'support_donations_status_check'), false)
UNION ALL SELECT 'transitions trigger check allows refund',
       COALESCE((SELECT pg_get_constraintdef(oid) LIKE '%refund%' FROM pg_constraint WHERE conname = 'support_donation_transitions_trigger_check'), false);

\echo '== 4. ownership of the donation tables (must be the billing role, which also runs the service)'
SELECT c.relname AS table_name, pg_get_userbyid(c.relowner) AS owner_role
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE n.nspname = 'public' AND c.relkind = 'r' AND c.relname LIKE 'support_donation%' ORDER BY 1;

\echo '== 5. baseline of donation rows: COUNTS only (no ids, no amounts)'
SELECT payment_provider, status, count(*) AS rows FROM public.support_donations GROUP BY 1, 2 ORDER BY 1, 2;

\echo '== 6. STATE'
WITH exp(kind, obj) AS (VALUES
  ('column','support_donations.order_created_at'),('column','support_donations.provider_order_status'),
  ('column','support_donations.provider_payment_status'),('column','support_donations.payment_method'),
  ('column','support_donations.failure_code'),('column','support_donations.failure_reason'),
  ('column','support_donations.dispute_status'),('column','support_donations.status_before_dispute'),
  ('column','support_donations.last_reconciled_at'),('column','support_donations.reconcile_attempts'),
  ('column','support_donations.anomaly'),
  ('column','support_donation_transitions.razorpay_payment_id'),('column','support_donation_transitions.provider_status'),
  ('column','support_donation_transitions.actor_user_id'),('column','support_donation_transitions.note'),
  ('table','support_donation_refunds'),('table','support_donation_disputes'),('table','support_donation_provider_events'),
  ('index','idx_support_donations_recon'),('index','idx_support_donations_abandoned'),('index','idx_support_donations_settled_recent'),
  ('index','idx_support_donation_transitions_event'),('index','idx_support_donation_refunds_donation'),
  ('index','idx_support_donation_disputes_donation'),('index','idx_support_donation_provider_events_donation'),
  ('index','idx_support_donation_provider_events_open'),
  ('constraint','support_donations_razorpay_usd_check'),('constraint','support_donations_dispute_status_check'),
  ('constraint','support_donation_refunds_idem')
), have AS (
  SELECT 'column' AS kind, table_name || '.' || column_name AS obj FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name IN ('support_donations','support_donation_transitions')
  UNION ALL SELECT 'table', table_name FROM information_schema.tables WHERE table_schema = 'public'
  UNION ALL SELECT 'index', indexname FROM pg_indexes WHERE schemaname = 'public'
  UNION ALL SELECT 'constraint', c.conname FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace WHERE n.nspname = 'public'
), obj AS (
  SELECT count(*) AS expected, count(h.obj) AS present
    FROM exp e LEFT JOIN have h ON h.kind = e.kind AND h.obj = e.obj
), sem AS (
  SELECT COALESCE((SELECT pg_get_constraintdef(oid) LIKE '%razorpay_usd%' FROM pg_constraint WHERE conname = 'support_donations_provider_check'), false)
     AND COALESCE((SELECT pg_get_constraintdef(oid) LIKE '%processing%' FROM pg_constraint WHERE conname = 'support_donations_status_check'), false) AS widened
), led AS (
  SELECT (SELECT checksum FROM public.schema_migrations WHERE filename = '0012_donations_blisswork_razorpay.sql') AS checksum,
         EXISTS (SELECT 1 FROM public.schema_migrations WHERE filename = '0012_donations_blisswork_razorpay.sql') AS has_row,
         EXISTS (SELECT 1 FROM public.schema_migrations WHERE filename LIKE '0013%') AS has_0013
)
SELECT CASE
         WHEN NOT led.has_row AND obj.present = 0 AND NOT sem.widened                          THEN 'NOT_APPLIED'
         WHEN led.has_row AND obj.present = obj.expected AND sem.widened AND led.checksum = :'expected_checksum' THEN 'APPLIED_COMPLETE'
         WHEN led.has_row AND obj.present = obj.expected AND sem.widened                       THEN 'APPLIED_DIFFERENT_CHECKSUM'
         WHEN led.has_row                                                                      THEN 'LEDGER_WITHOUT_ALL_OBJECTS'
         WHEN obj.present = obj.expected AND sem.widened                                       THEN 'COMPLETE_BUT_NOT_IN_LEDGER'
         ELSE 'PARTIAL_OUTSIDE_RUNNER'
       END AS state,
       obj.present || '/' || obj.expected AS objects_present,
       sem.widened AS constraints_widened,
       led.has_row AS ledger_row, led.has_0013 AS ledger_has_0013
  FROM obj, sem, led;
ROLLBACK;
\echo 'STATE meanings: NOT_APPLIED = safe to apply; APPLIED_COMPLETE = skip the migration step; anything else = STOP and investigate (do not apply, do not roll back).'
