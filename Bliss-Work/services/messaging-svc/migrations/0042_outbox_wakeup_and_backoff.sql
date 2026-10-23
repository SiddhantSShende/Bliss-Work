-- 0042_outbox_wakeup_and_backoff.sql — lower outbox publish latency, and keep a
-- row that cannot be published from starving the rest.
--
-- 1. WAKE-ON-COMMIT. The publisher used to find new rows only by polling every
--    500 ms, so every event waited uniformly 0-500 ms before it even reached
--    Kafka (measured 2026-10-23: p50 159 ms, p95 425 ms, max 482 ms). A statement
--    level trigger now sends NOTIFY outbox_wake after any INSERT; Postgres
--    delivers it when the inserting transaction COMMITS, so the publisher wakes
--    the moment the row is visible. It is a HINT, never the record: the outbox
--    table stays the source of truth, a missed or coalesced notification costs
--    only the periodic poll that still runs, and a publisher that cannot LISTEN
--    behaves exactly as before. The trigger lives on the table (not in the
--    application) so every writer is covered, including a replica still running
--    the previous version during a rolling deploy.
--
-- 2. next_attempt_at. A row Kafka REJECTS for a reason about the row itself (a
--    topic that does not exist, a policy violation) used to be re-claimed first on
--    every tick, because the claim is ordered by created_at. Enough of them fill
--    the whole claim window and nothing behind them publishes. Such a row is now
--    deferred with exponential backoff (1 s doubling to ~4 min). It is still
--    retried forever and never quarantined, so nothing is stranded; it just stops
--    blocking the events behind it. NULL means "eligible now".
--
-- Additive and idempotent: a nullable column with no default (metadata-only, no
-- table rewrite), and CREATE OR REPLACE / DROP IF EXISTS for the rest. The
-- previous application version ignores both, so old and new replicas can run
-- side by side while this is rolled out.

-- ALTER TABLE and CREATE TRIGGER need locks on a table every message send writes
-- to. If the publisher is mid-claim (it holds row locks across a Kafka write), a
-- waiting ALTER would queue every new INSERT behind it. Fail fast instead: the
-- service exits, restarts, and tries again a moment later, rather than stalling
-- message sends for as long as a broker call takes. Reset at the end of the file
-- so later migrations in the same boot are not subject to it.
SET LOCAL lock_timeout = '3s';

ALTER TABLE outbox ADD COLUMN IF NOT EXISTS next_attempt_at timestamptz;

CREATE OR REPLACE FUNCTION outbox_wake() RETURNS trigger LANGUAGE plpgsql AS $fn$
BEGIN
    PERFORM pg_notify('outbox_wake', '');
    RETURN NULL;
END
$fn$;

DROP TRIGGER IF EXISTS outbox_wake_after_insert ON outbox;
CREATE TRIGGER outbox_wake_after_insert
    AFTER INSERT ON outbox
    FOR EACH STATEMENT EXECUTE FUNCTION outbox_wake();

RESET lock_timeout;
