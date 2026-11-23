-- 0034_complimentary_subscriptions — owner-authorized, zero-payment subscriptions.
--
-- A complimentary grant is a SUBSCRIPTION the platform owner gives an organization
-- without a payment. It is deliberately NOT modelled as an AEIV subscription:
-- AEIV never saw a payment, so there is no aeiv_subscription_id, no Razorpay
-- reference and no invoice to invent. The grant lives here, is audited here, and
-- the entitlement resolver (app/billing/state_machine.py) reads it from here.
--
--   * At most ONE active grant per (organization, product) — a duplicate
--     provisioning request cannot create a second active subscription. A grant
--     that ran out or was replaced by a real AEIV subscription is marked
--     'expired', one the owner ended early is 'revoked'.
--   * The CHECK constraints pin the commercial terms to "no payment": a grant row
--     cannot be written with an amount, a payment status other than NOT_REQUIRED,
--     or auto-renewal, whatever the application code does.
--   * organization_subscriptions.complimentary_grant_id is the ONLY new fact on the
--     entitlement row. "Is this org complimentary?" is `grant id IS NOT NULL`;
--     there is no parallel type column that could drift from it.
--
-- Rollback: rollback/0034_complimentary_subscriptions_down.sql (kept out of
-- migrations/ so the startup runner never executes it).

CREATE TABLE IF NOT EXISTS complimentary_grants (
    id                   uuid PRIMARY KEY,
    org_id               uuid NOT NULL,
    product              text NOT NULL DEFAULT 'blisswork' CHECK (product = 'blisswork'),
    plan_type            text NOT NULL CHECK (plan_type IN ('monthly', 'annual')),
    subscription_type    text NOT NULL DEFAULT 'COMPLIMENTARY' CHECK (subscription_type = 'COMPLIMENTARY'),
    status               text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'revoked', 'expired')),
    seats                integer NOT NULL CHECK (seats > 0),
    payment_amount_minor integer NOT NULL DEFAULT 0 CHECK (payment_amount_minor = 0),
    payment_status       text NOT NULL DEFAULT 'NOT_REQUIRED' CHECK (payment_status = 'NOT_REQUIRED'),
    auto_renew           boolean NOT NULL DEFAULT false CHECK (auto_renew = false),
    billing_provider     text NOT NULL DEFAULT 'AEIV Global',
    activated_at         timestamptz NOT NULL,
    expires_at           timestamptz NOT NULL CHECK (expires_at > activated_at),
    granted_by           text NOT NULL,
    reason               text NOT NULL,
    created_at           timestamptz NOT NULL DEFAULT now(),
    revoked_at           timestamptz,
    revoked_by           text,
    revoked_reason       text
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_complimentary_active_per_org
    ON complimentary_grants (org_id, product) WHERE status = 'active';
CREATE INDEX IF NOT EXISTS idx_complimentary_org ON complimentary_grants (org_id, created_at);
SELECT apply_org_isolation('complimentary_grants');

ALTER TABLE organization_subscriptions
    ADD COLUMN IF NOT EXISTS complimentary_grant_id uuid REFERENCES complimentary_grants (id);
CREATE INDEX IF NOT EXISTS idx_org_subs_complimentary
    ON organization_subscriptions (complimentary_grant_id) WHERE complimentary_grant_id IS NOT NULL;
