-- Donations are paid through BlissWork's OWN Razorpay USD orders (created by billing-svc); AEIV remains the single
-- registered Razorpay webhook and forwards signed, sanitised events that only TRIGGER an independent Razorpay
-- fetch here (app/donation_service.py). This supersedes the AEIV-hosted checkout of 0011 for NEW donations.
--
-- Additive and backward compatible (a replica still on the previous release keeps working through a rolling
-- deploy; it never writes the new statuses). Nothing is dropped or rewritten:
--   * rows from the earlier direct INR flow (payment_provider = 'razorpay') and any AEIV-hosted rows ('aeiv')
--     keep their provider, status and history untouched -- the two legacy pending rows stay pending until
--     provider evidence exists (they have no gateway order, so reconciliation never selects them);
--   * the already-existing gateway_order_id / gateway_payment_id (both UNIQUE) hold the Razorpay order and
--     payment ids of the new flow, so no id can be attached to two donations.
-- Money is integer minor units: support_donations.amount_minor (generated from amount_usd, 0011) is the only
-- amount that is ever sent to Razorpay or compared with a Razorpay payment.
--
-- Rollback: rollback/0012_donations_blisswork_razorpay_down.sql (outside migrations/, never run at startup).

-- 1. New provider value and the full status vocabulary ----------------------------------------------------
ALTER TABLE support_donations DROP CONSTRAINT support_donations_provider_check;
ALTER TABLE support_donations
    ADD CONSTRAINT support_donations_provider_check
    CHECK (payment_provider IN ('razorpay', 'aeiv', 'razorpay_usd'));

ALTER TABLE support_donations DROP CONSTRAINT support_donations_status_check;
ALTER TABLE support_donations
    ADD CONSTRAINT support_donations_status_check CHECK (
        status IN ('pending', 'processing', 'completed', 'failed', 'cancelled',
                   'partially_refunded', 'refunded', 'disputed')
    );

-- 2. Provider facts on the donation (what Razorpay last told us, never what the browser said) --------------
ALTER TABLE support_donations
    ADD COLUMN order_created_at        timestamptz,
    ADD COLUMN provider_order_status   text,     -- Razorpay order.status: created | attempted | paid
    ADD COLUMN provider_payment_status text,     -- Razorpay payment.status of the settled/latest attempt
    ADD COLUMN payment_method          text,
    ADD COLUMN failure_code            text,     -- sanitised, short; shown to the donor as a reason
    ADD COLUMN failure_reason          text,
    ADD COLUMN dispute_status          text,     -- open | won | lost | closed (summary of the disputes table)
    ADD COLUMN status_before_dispute   text,     -- restored if the dispute is won / closed
    ADD COLUMN last_reconciled_at      timestamptz,
    ADD COLUMN reconcile_attempts      integer   NOT NULL DEFAULT 0,
    ADD COLUMN anomaly                 text;     -- amount/currency/order mismatch or duplicate capture: needs a person

ALTER TABLE support_donations
    ADD CONSTRAINT support_donations_razorpay_usd_check CHECK (
        payment_provider <> 'razorpay_usd' OR (currency = 'USD' AND amount_minor >= 100)
    ),
    ADD CONSTRAINT support_donations_dispute_status_check CHECK (
        dispute_status IS NULL OR dispute_status IN ('open', 'won', 'lost', 'closed')
    );

-- Reconciliation work list: unsettled donations that have a provider order, least recently checked first.
CREATE INDEX idx_support_donations_recon
    ON support_donations (last_reconciled_at NULLS FIRST, created_at)
    WHERE payment_provider = 'razorpay_usd' AND gateway_order_id IS NOT NULL
      AND status IN ('processing', 'failed', 'cancelled', 'pending');
-- Abandoned-before-checkout sweep (no order was ever created).
CREATE INDEX idx_support_donations_abandoned
    ON support_donations (created_at)
    WHERE payment_provider = 'razorpay_usd' AND gateway_order_id IS NULL AND status = 'pending';
-- Recently settled donations re-checked for refund / dispute drift.
CREATE INDEX idx_support_donations_settled_recent
    ON support_donations (completed_at)
    WHERE payment_provider = 'razorpay_usd' AND status IN ('completed', 'partially_refunded', 'disputed');

-- 3. Audit trail: more triggers + the provider facts behind every change -----------------------------------
ALTER TABLE support_donation_transitions DROP CONSTRAINT IF EXISTS support_donation_transitions_trigger_check;
ALTER TABLE support_donation_transitions
    ADD CONSTRAINT support_donation_transitions_trigger_check CHECK (
        trigger IN ('event', 'pull', 'checkout', 'verify', 'refresh', 'cancel', 'reconcile', 'refund', 'operator')
    ),
    ADD COLUMN razorpay_payment_id text,
    ADD COLUMN provider_status     text,
    ADD COLUMN actor_user_id       uuid,
    ADD COLUMN note                text;
CREATE INDEX idx_support_donation_transitions_event
    ON support_donation_transitions (event_id) WHERE event_id IS NOT NULL;

-- 4. Refunds: one row per provider refund, tied to the original donation ----------------------------------
CREATE TABLE support_donation_refunds (
    id                  bigserial   PRIMARY KEY,
    donation_id         uuid        NOT NULL REFERENCES support_donations (id),
    razorpay_refund_id  text        UNIQUE,                -- NULL only while a request has not reached Razorpay
    razorpay_payment_id text        NOT NULL,              -- the ORIGINAL payment, preserved
    amount_minor        bigint      NOT NULL CHECK (amount_minor > 0),
    -- Razorpay's own refund status. A refund counts only once it is `processed`; a request that was merely
    -- submitted ('requested') or is 'pending' at the provider is never treated as completed.
    status              text        NOT NULL CHECK (status IN ('requested', 'pending', 'processed', 'failed')),
    source              text        NOT NULL CHECK (source IN ('operator', 'provider')),
    idempotency_key     text,
    requested_by        uuid,
    reason              text,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    processed_at        timestamptz,
    CONSTRAINT support_donation_refunds_idem UNIQUE (donation_id, idempotency_key)
);
CREATE INDEX idx_support_donation_refunds_donation ON support_donation_refunds (donation_id);

-- 5. Disputes ----------------------------------------------------------------------------------------------
CREATE TABLE support_donation_disputes (
    id                  bigserial   PRIMARY KEY,
    donation_id         uuid        NOT NULL REFERENCES support_donations (id),
    razorpay_dispute_id text        NOT NULL UNIQUE,
    razorpay_payment_id text        NOT NULL,
    status              text        NOT NULL CHECK (status IN ('open', 'won', 'lost', 'closed')),
    provider_status     text,                              -- Razorpay's own word (open, under_review, won, lost, closed, ...)
    amount_minor        bigint      CHECK (amount_minor IS NULL OR amount_minor > 0),
    reason_code         text,
    phase               text,
    opened_at           timestamptz NOT NULL DEFAULT now(),
    closed_at           timestamptz,
    last_event_id       text,
    updated_at          timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX idx_support_donation_disputes_donation ON support_donation_disputes (donation_id);

-- 6. Provider events (AEIV -> auth-svc -> here): application-level idempotency + what each event did -----------
-- An event is a HINT. This table records that it arrived, which Razorpay ids it named and what the
-- independent verification concluded, so a duplicate or replayed delivery is a no-op and an unprocessed
-- one is never silently dropped (status 'retry' until it is verified or declared 'ignored').
CREATE TABLE support_donation_provider_events (
    event_id            text        PRIMARY KEY,           -- the AEIV envelope id, exactly as delivered
    source              text        NOT NULL DEFAULT 'aeiv',
    event_type          text        NOT NULL,
    status              text        NOT NULL DEFAULT 'received'
                        CHECK (status IN ('received', 'processed', 'ignored', 'retry', 'failed')),
    donation_id         uuid        REFERENCES support_donations (id),
    razorpay_order_id   text,
    razorpay_payment_id text,
    hints               jsonb       NOT NULL DEFAULT '{}'::jsonb,
    outcome             text,
    last_error          text,
    attempts            integer     NOT NULL DEFAULT 0,
    received_at         timestamptz NOT NULL DEFAULT now(),
    processed_at        timestamptz
);
CREATE INDEX idx_support_donation_provider_events_donation
    ON support_donation_provider_events (donation_id) WHERE donation_id IS NOT NULL;
CREATE INDEX idx_support_donation_provider_events_open
    ON support_donation_provider_events (received_at) WHERE status IN ('received', 'retry');
