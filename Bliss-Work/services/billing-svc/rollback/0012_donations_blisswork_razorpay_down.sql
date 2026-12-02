-- Rollback for 0012_donations_blisswork_razorpay. Run manually, then:
--   DELETE FROM schema_migrations WHERE filename = '0012_donations_blisswork_razorpay.sql';
--
-- ONLY safe while no donation has been created through the BlissWork Razorpay flow
-- (payment_provider = 'razorpay_usd'): afterwards the new tables and columns hold the only record of what
-- Razorpay reported (refunds, disputes, provider events, audit detail). Check first:
--   SELECT count(*) FROM support_donations WHERE payment_provider = 'razorpay_usd';   -- must be 0
-- If it is not 0, do NOT roll back; fix forward (the previous release ignores the new columns and tables).
-- Rows from the earlier flows ('razorpay', 'aeiv') are untouched by this script.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM support_donations WHERE payment_provider = 'razorpay_usd') THEN
        RAISE EXCEPTION 'refusing to roll back 0012: BlissWork-Razorpay donations exist';
    END IF;
    IF EXISTS (SELECT 1 FROM support_donations WHERE status IN ('processing', 'cancelled')) THEN
        RAISE EXCEPTION 'refusing to roll back 0012: donations in processing/cancelled exist';
    END IF;
END $$;

DROP TABLE IF EXISTS support_donation_provider_events;
DROP TABLE IF EXISTS support_donation_disputes;
DROP TABLE IF EXISTS support_donation_refunds;

DROP INDEX IF EXISTS idx_support_donation_transitions_event;
ALTER TABLE support_donation_transitions DROP CONSTRAINT IF EXISTS support_donation_transitions_trigger_check;
-- Audit rows written with the new triggers would violate the old CHECK: keep them, mapped to the nearest old value.
UPDATE support_donation_transitions SET trigger = 'event' WHERE trigger NOT IN ('event', 'pull');
ALTER TABLE support_donation_transitions
    ADD CONSTRAINT support_donation_transitions_trigger_check CHECK (trigger IN ('event', 'pull')),
    DROP COLUMN note, DROP COLUMN actor_user_id, DROP COLUMN provider_status, DROP COLUMN razorpay_payment_id;

DROP INDEX IF EXISTS idx_support_donations_settled_recent;
DROP INDEX IF EXISTS idx_support_donations_abandoned;
DROP INDEX IF EXISTS idx_support_donations_recon;
ALTER TABLE support_donations DROP CONSTRAINT IF EXISTS support_donations_dispute_status_check;
ALTER TABLE support_donations DROP CONSTRAINT IF EXISTS support_donations_razorpay_usd_check;
ALTER TABLE support_donations
    DROP COLUMN anomaly, DROP COLUMN reconcile_attempts, DROP COLUMN last_reconciled_at,
    DROP COLUMN status_before_dispute, DROP COLUMN dispute_status, DROP COLUMN failure_reason,
    DROP COLUMN failure_code, DROP COLUMN payment_method, DROP COLUMN provider_payment_status,
    DROP COLUMN provider_order_status, DROP COLUMN order_created_at;

ALTER TABLE support_donations DROP CONSTRAINT support_donations_status_check;
ALTER TABLE support_donations
    ADD CONSTRAINT support_donations_status_check CHECK (
        status IN ('pending', 'completed', 'failed', 'refunded', 'partially_refunded', 'disputed')
    );
ALTER TABLE support_donations DROP CONSTRAINT support_donations_provider_check;
ALTER TABLE support_donations
    ADD CONSTRAINT support_donations_provider_check CHECK (payment_provider IN ('razorpay', 'aeiv'));
