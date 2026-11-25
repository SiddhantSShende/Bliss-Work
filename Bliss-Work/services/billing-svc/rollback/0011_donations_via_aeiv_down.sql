-- Rollback for 0011_donations_via_aeiv. Run manually, then:
--   DELETE FROM schema_migrations WHERE filename = '0011_donations_via_aeiv.sql';
--
-- ONLY safe while no donation has been created through AEIV (payment_provider = 'aeiv'): after that,
-- dropping these columns would destroy the only record of what AEIV reported (status, refunds, the
-- AEIV order reference). Check first:
--   SELECT count(*) FROM support_donations WHERE payment_provider = 'aeiv';   -- must be 0
-- If it is not 0, do NOT roll back; fix forward (the old code ignores the new columns, so it keeps working).
-- Rows from the original direct-Razorpay flow are untouched by this script.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM support_donations WHERE payment_provider = 'aeiv') THEN
        RAISE EXCEPTION 'refusing to roll back 0011: AEIV-owned donations exist';
    END IF;
END $$;

DROP TABLE IF EXISTS support_donation_transitions;
DROP INDEX IF EXISTS idx_support_donations_pending;
DROP INDEX IF EXISTS idx_support_donations_user_history;
ALTER TABLE support_donations DROP CONSTRAINT IF EXISTS support_donations_refund_check;
ALTER TABLE support_donations DROP CONSTRAINT IF EXISTS support_donations_currency_check;
ALTER TABLE support_donations DROP CONSTRAINT IF EXISTS support_donations_provider_check;
ALTER TABLE support_donations DROP CONSTRAINT IF EXISTS support_donations_status_check;
ALTER TABLE support_donations
    ADD CONSTRAINT support_donations_status_check CHECK (status IN ('pending', 'completed', 'failed'));
ALTER TABLE support_donations
    DROP COLUMN last_synced_at, DROP COLUMN updated_at, DROP COLUMN amount_refunded_minor,
    DROP COLUMN payment_reference, DROP COLUMN aeiv_version, DROP COLUMN aeiv_order_id,
    DROP COLUMN amount_minor, DROP COLUMN currency, DROP COLUMN payment_provider;
-- amount_inr_paise / fx_rate were relaxed to NULL-able; restoring NOT NULL is only possible if no row
-- lacks them (every row created by the direct flow has them):
ALTER TABLE support_donations ALTER COLUMN amount_inr_paise SET NOT NULL, ALTER COLUMN fx_rate SET NOT NULL;
