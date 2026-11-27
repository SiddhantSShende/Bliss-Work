-- 0049: when the SFU first stopped listing a participant the roster still shows as connected.
--
-- Lost-webhook reconciliation (store.ReconcilePresence). A participant's departure normally arrives as
-- an SFU `participant_left` webhook; when that webhook is lost, the roster row stays "connected" for
-- ever (a phantom) and the call it belongs to can never be seen as empty. The reconciler compares the
-- roster with what the SFU reports and needs somewhere to remember, ACROSS replicas and restarts, how
-- long a participant has been continuously absent from the SFU — so that a temporary interruption (a
-- reconnect in flight) is never mistaken for a departure.
--
--   NULL        — no absence observed (the normal state, and what every join clears it back to).
--   timestamptz — the first reconciler pass that did not find them in the SFU room. The row is only
--                 closed once this is older than the reconnect grace AND a fresh listing still does
--                 not show them; any token request, SFU join or confirmation clears it.
--
-- Additive and nullable: no rewrite, no default, no index (the table is ~1 k rows in production and every
-- reader of this column already filters by call_id, which is indexed). Deliberately omit IF NOT EXISTS:
-- the migration ledger handles repeated startup, while an unledgered column is schema drift and must fail
-- instead of being silently accepted. Binaries that predate it never read or write the column, so a rolling
-- deploy in either order is safe.
--
-- lock_timeout, like 0042/0043: ALTER TABLE needs ACCESS EXCLUSIVE on call_participants for an instant, and
-- if a long transaction holds any lock on it the ALTER would QUEUE - and every join/leave/heartbeat query
-- arriving after it would queue behind the ALTER, on the hottest table in the call path. Failing fast
-- instead makes the boot fail and retry (Migrate is one transaction, so nothing is half-applied) rather
-- than stall calls. Reset so the later files in the same migration transaction run as before.
--
-- Once this file has been applied its checksum is recorded in schema_migrations and Store.Migrate refuses
-- to start if the file changes: it must never be edited after the first deploy; add 0050 instead.

SET LOCAL lock_timeout = '3s';

ALTER TABLE call_participants ADD COLUMN sfu_missing_since timestamptz;

RESET lock_timeout;
