-- 0041_subscription_payment_verification -- BlissWork's own record that a subscription was PAID FOR.
--
-- AEIV owns checkout and payment; BlissWork owns entitlement. Until now BlissWork derived access from the snapshot
-- fields alone (a future `current_period_end` was enough). From this migration an AEIV subscription contributes a
-- paid period ONLY after payment evidence (`payment.reference`) from a signed event / signed pull was recorded for
-- it (app/billing/snapshot_rules.py). Pending, unpaid, failed and incomplete snapshots never reach this table.
--
-- Additive and rollback-safe (rollback/0041_subscription_payment_verification_down.sql, outside migrations/).

-- 1. Which subscription id has verified payment evidence on this organisation's row ---------------------------------
ALTER TABLE organization_subscriptions
    ADD COLUMN IF NOT EXISTS payment_verified_subscription_id text;

-- Existing rows: verified only where a payment reference was ALREADY recorded. A row with an AEIV subscription and no
-- payment reference stays unverified (it then confers no paid access) instead of being assumed paid.
UPDATE organization_subscriptions
   SET payment_verified_subscription_id = aeiv_subscription_id
 WHERE aeiv_subscription_id IS NOT NULL
   AND last_payment_reference IS NOT NULL
   AND payment_verified_subscription_id IS NULL;

-- Seat bounds the application already enforces, now also guaranteed by the database.
ALTER TABLE organization_subscriptions
    DROP CONSTRAINT IF EXISTS organization_subscriptions_member_limit_max,
    ADD CONSTRAINT organization_subscriptions_member_limit_max CHECK (member_limit <= 100000) NOT VALID;

-- 2. Verified payments, one row per (subscription, payment reference) ------------------------------------------------
-- Replaying an event, pulling the same snapshot twice or re-delivering a renewal can never record a payment twice.
CREATE TABLE IF NOT EXISTS subscription_payments (
    id                    bigserial   PRIMARY KEY,
    org_id                uuid        NOT NULL,
    aeiv_subscription_id  text        NOT NULL,
    payment_reference     text        NOT NULL,
    event_id              text,
    event_type            text,
    plan_type             text        NOT NULL CHECK (plan_type IN ('monthly', 'annual')),
    quantity              integer     NOT NULL CHECK (quantity >= 1),
    currency              text        CHECK (currency IS NULL OR currency ~ '^[A-Z]{3}$'),
    amount_minor          bigint      CHECK (amount_minor IS NULL OR amount_minor >= 0),
    invoice_number        text,
    period_start          timestamptz NOT NULL,
    period_end            timestamptz NOT NULL CHECK (period_end > period_start),
    verified_at           timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT subscription_payments_ref_unique UNIQUE (aeiv_subscription_id, payment_reference)
);
CREATE INDEX IF NOT EXISTS idx_subscription_payments_org ON subscription_payments (org_id, verified_at DESC);
SELECT apply_org_isolation('subscription_payments');
