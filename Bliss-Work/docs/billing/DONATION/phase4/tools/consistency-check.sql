-- READ-ONLY donation consistency counts (the same checks as GET /admin/donations/reconciliation, without needing a user token). Counts only.
-- psql -X -At -F'|' -d billingdb -f consistency-check.sql   ->  lines "name|severity|count"
BEGIN TRANSACTION READ ONLY;
SET LOCAL statement_timeout = '5s';
SELECT 'settled_without_payment|critical|' || count(*) FROM support_donations
 WHERE payment_provider='razorpay_usd' AND status IN ('completed','partially_refunded','refunded','disputed') AND gateway_payment_id IS NULL;
SELECT 'refund_total_mismatch|critical|' || count(*) FROM support_donations d
 WHERE payment_provider='razorpay_usd' AND status IN ('completed','partially_refunded','refunded','disputed')
   AND (amount_refunded_minor > amount_minor OR amount_refunded_minor <> COALESCE((SELECT sum(r.amount_minor) FROM support_donation_refunds r WHERE r.donation_id=d.id AND r.status='processed'),0));
SELECT 'provider_anomaly|critical|' || count(*) FROM support_donations WHERE payment_provider='razorpay_usd' AND anomaly IS NOT NULL;
SELECT 'stuck_processing|warning|' || count(*) FROM support_donations WHERE payment_provider='razorpay_usd' AND status='processing' AND updated_at < now() - interval '30 minutes';
SELECT 'orphaned_orders|warning|' || count(*) FROM support_donations WHERE payment_provider='razorpay_usd' AND gateway_order_id IS NOT NULL AND gateway_payment_id IS NULL
   AND status IN ('processing','failed','cancelled','pending') AND created_at < now() - interval '24 hours';
SELECT 'refunds_unresolved|warning|' || count(*) FROM support_donation_refunds WHERE status IN ('requested','pending') AND created_at < now() - interval '5 minutes';
SELECT 'events_unprocessed|warning|' || count(*) FROM support_donation_provider_events WHERE status IN ('received','retry') AND received_at < now() - interval '5 minutes';
SELECT 'events_failed|critical|' || count(*) FROM support_donation_provider_events WHERE status='failed';
ROLLBACK;
