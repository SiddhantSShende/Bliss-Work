-- Additional-seat purchases (AEIV hosted checkout, incremental payment).
--
-- 1. billing_handover_tokens.purpose may now be 'add_seats' (the signed hand-over that asks AEIV for a seat purchase).
-- 2. subscription_seat_requests: one row per add-seats hand-over BlissWork issued. It is BlissWork's own record of
--    "this organisation, on THIS AEIV subscription, asked for N more seats". The request id is the hand-over token's `jti`;
--    AEIV echoes the jti of the request that created the purchase as change_payment.checkout_request_id, so a confirmed payment can be tied to the request that started it.
--    A request is only ever read by the event receiver and the status endpoint; it grants nothing by itself.
-- Idempotent. Tables follow the org-isolation pattern of 0033/0041 and, like them, are retained when an organisation is purged.

ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_purpose_check
    CHECK (purpose IN ('checkout', 'manage', 'add_seats'));

CREATE TABLE IF NOT EXISTS subscription_seat_requests (
    request_id            text        PRIMARY KEY,
    org_id                uuid        NOT NULL,
    admin_id              uuid        NOT NULL,
    aeiv_subscription_id  text        NOT NULL,
    base_quantity         integer     NOT NULL CHECK (base_quantity >= 1),
    requested_seats       integer     NOT NULL CHECK (requested_seats >= 1),
    status                text        NOT NULL DEFAULT 'pending',
    payment_reference     text,
    applied_event_id      text,
    applied_at            timestamptz,
    created_at            timestamptz NOT NULL DEFAULT now()
);
-- The AEIV-side evidence kept for audit when a request is settled (change_payment.operation_id / checkout_reference / paid_at).
ALTER TABLE subscription_seat_requests ADD COLUMN IF NOT EXISTS operation_id       text;
ALTER TABLE subscription_seat_requests ADD COLUMN IF NOT EXISTS checkout_reference text;
ALTER TABLE subscription_seat_requests ADD COLUMN IF NOT EXISTS paid_at            timestamptz;

-- pending -> applied (a confirmed purchase settled it) | superseded (another request of the same subscription settled first:
-- AEIV reuses one open checkout when the admin presses Add seats twice, so only one of the two requests is ever echoed back).
ALTER TABLE subscription_seat_requests DROP CONSTRAINT IF EXISTS subscription_seat_requests_status_check;
ALTER TABLE subscription_seat_requests ADD CONSTRAINT subscription_seat_requests_status_check
    CHECK (status IN ('pending', 'applied', 'superseded'));
ALTER TABLE subscription_seat_requests DROP CONSTRAINT IF EXISTS seat_requests_applied_evidence;
ALTER TABLE subscription_seat_requests ADD CONSTRAINT seat_requests_applied_evidence CHECK (
    (status IN ('pending', 'superseded') AND payment_reference IS NULL AND operation_id IS NULL AND applied_at IS NULL)
    OR (status = 'applied' AND payment_reference IS NOT NULL AND operation_id IS NOT NULL AND applied_at IS NOT NULL));
-- One payment, and one AEIV operation, can settle at most one request, ever.
CREATE UNIQUE INDEX IF NOT EXISTS uq_seat_requests_payment ON subscription_seat_requests (payment_reference)
    WHERE payment_reference IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_seat_requests_operation ON subscription_seat_requests (operation_id)
    WHERE operation_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_seat_requests_org ON subscription_seat_requests (org_id, created_at DESC);
SELECT apply_org_isolation('subscription_seat_requests');
