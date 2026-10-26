-- Phase 8 follow-up (pre-staging audit remediation): durable receipts for
-- ambiguous Razorpay order-creation attempts. Additive only; 0001/0007/0008
-- are never rewritten.
--
-- Why: a create-order HTTP call can time out (or the process can crash)
-- after Razorpay has ALREADY created the order remotely but before we
-- persist its id. Without a durable, pre-committed receipt, a later retry
-- would mint a brand-new receipt and risk a second, genuinely duplicate
-- order whose eventual capture could never be discovered. `gateway_order_id`
-- must therefore become nullable (an attempt row can exist BEFORE its
-- Razorpay order id is known), and `pending_receipt` records the value sent
-- to Razorpay so recovery (find_order_by_receipt) and a safe RETRY of
-- create_order with the SAME receipt (Razorpay rejects a duplicate receipt,
-- which is itself used as a safety signal -- see app/razorpay.py) always
-- resolve to the one true order instead of creating another.
--
-- A plain UNIQUE index on a nullable column already permits any number of
-- NULL rows in Postgres (NULL is never considered equal to NULL), so
-- uq_credit_purchase_attempts_order_id (migrations/0008) needs no rebuild.
ALTER TABLE credit_purchase_attempts ALTER COLUMN gateway_order_id DROP NOT NULL;
ALTER TABLE credit_purchase_attempts ADD COLUMN IF NOT EXISTS pending_receipt text;

-- One purchase attempt owns one receipt, globally -- the same uniqueness
-- guarantee Razorpay itself enforces account-wide on `receipt`, mirrored
-- locally so two local rows can never coincidentally reuse one.
CREATE UNIQUE INDEX IF NOT EXISTS uq_credit_purchase_attempts_pending_receipt
    ON credit_purchase_attempts (pending_receipt);
