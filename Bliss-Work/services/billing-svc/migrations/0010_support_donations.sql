-- Donations share billing-svc's Razorpay gateway without creating credit
-- purchases or granting credits to the donor's organization.
CREATE TABLE support_donations (
    id                  uuid PRIMARY KEY,
    user_id             uuid NOT NULL,
    org_id              uuid NOT NULL,
    amount_usd          numeric(12, 2) NOT NULL,
    amount_inr_paise    bigint NOT NULL,
    fx_rate             numeric(18, 8) NOT NULL,
    status              text NOT NULL DEFAULT 'pending',
    idempotency_key     text NOT NULL,
    receipt             text NOT NULL UNIQUE,
    gateway_order_id    text UNIQUE,
    gateway_payment_id  text UNIQUE,
    created_at          timestamptz NOT NULL DEFAULT now(),
    completed_at        timestamptz,
    CONSTRAINT support_donations_amount_usd_positive CHECK (amount_usd >= 1),
    CONSTRAINT support_donations_amount_inr_positive CHECK (amount_inr_paise > 0),
    CONSTRAINT support_donations_status_check CHECK (status IN ('pending', 'completed', 'failed')),
    CONSTRAINT support_donations_user_idempotency UNIQUE (org_id, user_id, idempotency_key)
);
CREATE INDEX idx_support_donations_org_created ON support_donations (org_id, created_at);
