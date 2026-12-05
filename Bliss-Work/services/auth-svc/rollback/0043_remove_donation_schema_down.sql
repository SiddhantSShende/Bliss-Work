-- Rollback of 0043_remove_donation_schema (never run at startup; outside migrations/).
--
-- LIMITATION: structure only. Historical donation hand-over tokens and billing_events donation rows come back only from the
-- donation archive (tools/donation-archive/donation_archive.py restore).
ALTER TABLE billing_handover_tokens ADD COLUMN IF NOT EXISTS donation_id uuid;
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_purpose_check
    CHECK (purpose IN ('checkout', 'manage', 'donation'));
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_donation_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_donation_purpose_check
    CHECK ((purpose = 'donation') = (donation_id IS NOT NULL));
CREATE INDEX IF NOT EXISTS idx_handover_donation
    ON billing_handover_tokens (donation_id, created_at) WHERE donation_id IS NOT NULL;
DELETE FROM schema_migrations WHERE filename = '0043_remove_donation_schema.sql';
