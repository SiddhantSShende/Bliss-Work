-- Auditable history of RE-PROCESSING attempts of stored AEIV billing events (docs/aeiv-seat-final-remediation.md, section 7).
--
-- A billing event that was refused (`conflict`), could not be matched (`orphaned`) or crashed (`failed`) used to be final: AEIV re-delivering
-- the same event id was deduplicated and never looked at again. It can now be RE-EVALUATED, against the ORIGINAL stored payload (the verified
-- payment evidence is never replaced by anything a later delivery says), either by an operator (`python -m app.jobs.billing_event_recovery`)
-- or by AEIV re-delivering the same event id. Every such attempt is recorded here, with why it was needed and what it produced.
-- The business operation stays idempotent through its own keys (payment reference, operation_id, request status), not through this table.
--
-- Additive and idempotent. Retained when an organisation is purged, like billing_events itself.

CREATE TABLE IF NOT EXISTS billing_event_attempts (
    id               bigserial   PRIMARY KEY,
    event_id         text        NOT NULL REFERENCES billing_events (event_id) ON DELETE CASCADE,
    org_id           uuid,
    attempt_no       integer     NOT NULL CHECK (attempt_no >= 1),
    source           text        NOT NULL CHECK (source IN ('operator', 'redelivery')),
    actor            text        NOT NULL,
    reason           text        NOT NULL,
    previous_status  text        NOT NULL,
    previous_error   text,
    result_status    text,        -- NULL while the attempt is unfinished (e.g. the process died mid-attempt)
    result_detail    text,
    started_at       timestamptz NOT NULL DEFAULT now(),
    finished_at      timestamptz,
    UNIQUE (event_id, attempt_no)
);
CREATE INDEX IF NOT EXISTS idx_billing_event_attempts_event ON billing_event_attempts (event_id, attempt_no);
SELECT apply_org_isolation('billing_event_attempts');
