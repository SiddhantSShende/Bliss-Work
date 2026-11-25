-- Donations are paid on AEIV International's hosted checkout ("Design 1"): BlissWork records the
-- donation and signs its amount into a hand-over token; AEIV takes the payment and reports the
-- verified outcome with signed events, which auth-svc stores and forwards here. billing-svc holds no
-- Razorpay credential and no AEIV secret for donations, and never decides that a payment succeeded:
-- it only records what AEIV reports (app/donation_sync.py).
--
-- Additive and backward compatible: a replica still running the previous release keeps working
-- during a rolling deploy (it writes only the original columns and statuses; every new column has a
-- default or is generated). Rows created before this migration keep payment_provider = 'razorpay'
-- (the earlier direct integration) and are never touched by AEIV events.
--
-- Rollback: rollback/0011_donations_via_aeiv_down.sql (outside migrations/, never run at startup).

ALTER TABLE support_donations
    ADD COLUMN payment_provider        text        NOT NULL DEFAULT 'razorpay',
    ADD COLUMN currency                text        NOT NULL DEFAULT 'USD',
    -- Integer minor units (cents). Generated from the USD amount so no writer can let the two
    -- disagree; this is the amount signed into the hand-over token and checked against every snapshot.
    ADD COLUMN amount_minor            bigint      GENERATED ALWAYS AS ((amount_usd * 100)::bigint) STORED,
    ADD COLUMN aeiv_order_id           text        UNIQUE,
    -- Highest AEIV snapshot version applied. AEIV numbers every status change 1, 2, 3 ... per donation,
    -- so an older or repeated one can never overwrite a newer state.
    ADD COLUMN aeiv_version            integer     NOT NULL DEFAULT 0,
    -- Razorpay's payment id as AEIV reports it: a reference for the donor's receipt, nothing more.
    ADD COLUMN payment_reference       text,
    -- Cumulative amount returned to the donor. AEIV's total never decreases, so neither may ours.
    ADD COLUMN amount_refunded_minor   bigint      NOT NULL DEFAULT 0,
    ADD COLUMN updated_at              timestamptz NOT NULL DEFAULT now(),
    ADD COLUMN last_synced_at          timestamptz;

-- The INR conversion belonged to the direct Razorpay flow; AEIV charges the USD amount.
ALTER TABLE support_donations
    ALTER COLUMN amount_inr_paise DROP NOT NULL,
    ALTER COLUMN fx_rate DROP NOT NULL;

-- 'failed' stays valid only for rows the direct flow already wrote; AEIV announces no failure
-- (a failed attempt is not final), so nothing new ever enters it.
ALTER TABLE support_donations DROP CONSTRAINT support_donations_status_check;
ALTER TABLE support_donations
    ADD CONSTRAINT support_donations_status_check CHECK (
        status IN ('pending', 'completed', 'failed', 'refunded', 'partially_refunded', 'disputed')
    ),
    ADD CONSTRAINT support_donations_provider_check CHECK (payment_provider IN ('razorpay', 'aeiv')),
    ADD CONSTRAINT support_donations_currency_check CHECK (payment_provider = 'razorpay' OR currency = 'USD'),
    ADD CONSTRAINT support_donations_refund_check CHECK (
        amount_refunded_minor >= 0 AND amount_refunded_minor <= amount_minor
    );

-- "My donations" (newest first, keyset-paged) and the reconciliation list of stale pending ones.
CREATE INDEX idx_support_donations_user_history
    ON support_donations (org_id, user_id, created_at DESC, id DESC);
CREATE INDEX idx_support_donations_pending
    ON support_donations (created_at) WHERE status = 'pending' AND payment_provider = 'aeiv';

-- Audit trail: every status or refund change, what caused it, and the AEIV version it came from.
CREATE TABLE support_donation_transitions (
    id                      bigserial   PRIMARY KEY,
    donation_id             uuid        NOT NULL REFERENCES support_donations (id),
    from_status             text,
    to_status               text        NOT NULL,
    amount_refunded_minor   bigint      NOT NULL DEFAULT 0,
    trigger                 text        NOT NULL CHECK (trigger IN ('event', 'pull')),
    event_id                text,
    aeiv_version            integer,
    at                      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX idx_support_donation_transitions_donation
    ON support_donation_transitions (donation_id, at);
