-- Rollback for 0036_donation_handover_tokens. Run manually, then:
--   DELETE FROM schema_migrations WHERE filename = '0036_donation_handover_tokens.sql';
-- Loses only the audit rows of donation tokens (the tokens themselves expire in 10 minutes).
DROP INDEX IF EXISTS idx_handover_donation;
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_donation_purpose_check;
DELETE FROM billing_handover_tokens WHERE purpose = 'donation';
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_purpose_check
    CHECK (purpose IN ('checkout', 'manage'));
ALTER TABLE billing_handover_tokens DROP COLUMN IF EXISTS donation_id;
