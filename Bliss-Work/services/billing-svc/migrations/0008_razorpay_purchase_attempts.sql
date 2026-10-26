-- Phase 8 (Razorpay migration): durable mapping from every Razorpay order
-- ID ever created for a purchase -> that purchase, including orders
-- superseded by a retry. Additive only; 0001/0007 are never rewritten.
--
-- Why this table exists: Razorpay requires a NEW order per retry attempt
-- (reusing an order_id after a failed attempt is rejected by their API), so
-- credit_purchases.gateway_order_id can only ever hold the CURRENT attempt.
-- Without this table, a delayed webhook/reconciliation result for a
-- superseded (overwritten) order id would fail to resolve to its purchase
-- and a real captured payment could go undiscovered. Every lookup by
-- gateway order id goes through this table first, then locks
-- credit_purchases by id exactly as before.
CREATE TABLE IF NOT EXISTS credit_purchase_attempts (
    -- App-generated (uuid6), matching every other id in this schema -- no
    -- DB-side default, consistent with credit_purchases.id etc.
    id               uuid PRIMARY KEY,
    purchase_id      uuid NOT NULL REFERENCES credit_purchases(id),
    gateway_order_id text NOT NULL,
    status           text NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending', 'captured', 'failed', 'superseded')),
    created_at       timestamptz NOT NULL DEFAULT now(),
    superseded_at    timestamptz
);

-- One attempt row owns one Razorpay order id, globally (not just per purchase) --
-- this is what makes "resolve order id -> purchase" a safe, unambiguous lookup.
CREATE UNIQUE INDEX IF NOT EXISTS uq_credit_purchase_attempts_order_id
    ON credit_purchase_attempts (gateway_order_id);

-- Reconciliation and the retry claim need "all attempts for this purchase,
-- newest first" cheaply.
CREATE INDEX IF NOT EXISTS idx_credit_purchase_attempts_purchase_id
    ON credit_purchase_attempts (purchase_id, created_at DESC);
