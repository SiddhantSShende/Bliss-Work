-- 0005: delivery status for Owner deletion notices (and a re-drivable 'failed').
--
-- email_consumed already records pending -> sent. A notice that exhausts its
-- retries is dead-lettered; without a row saying so, "the Owner was never
-- emailed" would be visible only in a Kafka topic. 'failed' makes it queryable
-- and lets a re-driven event reclaim its row (EmailWorker._claim).
--   attempts    how many sends were tried (redelivery after a transient failure)
--   last_error  the error CLASS only, address-scrubbed — never a recipient
ALTER TABLE email_consumed DROP CONSTRAINT IF EXISTS email_consumed_state_check;
ALTER TABLE email_consumed
    ADD CONSTRAINT email_consumed_state_check CHECK (state IN ('pending', 'sent', 'failed'));
ALTER TABLE email_consumed ADD COLUMN IF NOT EXISTS attempts   integer NOT NULL DEFAULT 0;
ALTER TABLE email_consumed ADD COLUMN IF NOT EXISTS last_error text;
CREATE INDEX IF NOT EXISTS idx_email_consumed_failed ON email_consumed (consumed_at) WHERE state = 'failed';
