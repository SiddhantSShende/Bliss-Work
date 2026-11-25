-- 0036_donation_handover_tokens — hand-over tokens for AEIV-hosted DONATIONS.
--
-- A donation hand-over token is the same artefact as a checkout/manage one (same
-- signer, same key set), plus the donation it is for. We record every minted token's
-- `jti` here, so an operator can answer "which tokens were issued for donation X, by
-- whom, when" and so one jti is provably tied to exactly one donation (a jti is a fresh
-- random id per mint, and `donation_id` is written with it, never updated).
--
-- Additive and backward compatible: a replica still running the previous release only
-- ever writes purpose 'checkout'/'manage' with no donation_id, which every constraint
-- below still accepts. Idempotent: the migration runner and the test harness re-apply
-- files, so each statement tolerates a second run.
--
-- Rollback: rollback/0036_donation_handover_tokens_down.sql (outside migrations/ so the
-- startup runner never executes it).

ALTER TABLE billing_handover_tokens ADD COLUMN IF NOT EXISTS donation_id uuid;

ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_purpose_check
    CHECK (purpose IN ('checkout', 'manage', 'donation'));

-- Purposes never cross: a donation token always names a donation, and no other purpose may.
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_donation_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_donation_purpose_check
    CHECK ((purpose = 'donation') = (donation_id IS NOT NULL));

CREATE INDEX IF NOT EXISTS idx_handover_donation
    ON billing_handover_tokens (donation_id, created_at) WHERE donation_id IS NOT NULL;
