-- 0043_outbox_row_rejections.sql — count per-row broker rejections separately
-- from whole-batch publish failures.
--
-- Migration 0042 backs a row off exponentially using outbox.publish_attempts as
-- the exponent. But publish_attempts is ALSO incremented for every row of a batch
-- that failed as a whole (broker unreachable, timeout): after a five-minute Kafka
-- outage a row has ~600 attempts, so the first time the broker rejects THAT ROW
-- specifically it was deferred for the full five-minute cap instead of the
-- normal pace. The backoff must reflect how many times the broker has rejected
-- this row, not how long the broker was down.
--
-- row_rejections is that count. publish_attempts is left exactly as it was (a
-- total of failed attempts, for operators and the optional quarantine threshold).
--
-- Additive and idempotent: a constant-default NOT NULL column is metadata-only
-- (no table rewrite) on Postgres 11+, and the previous application version
-- ignores it, so old and new replicas can run side by side.

SET LOCAL lock_timeout = '3s';

ALTER TABLE outbox ADD COLUMN IF NOT EXISTS row_rejections integer NOT NULL DEFAULT 0;

RESET lock_timeout;
