-- 0041_consumer_dead_letters.sql — a durable parking place for Kafka events a
-- consumer could not apply.
--
-- Until now an event that kept failing was either retried forever (wedging its
-- partition behind it — the task-inbox projector sat on one for 21+ hours) or,
-- for the narrow "can never succeed" classes, skipped with only an ERROR log and a
-- counter as evidence. Neither leaves anything to repair from once Kafka's
-- retention window passes.
--
-- Now a consumer retries a failing event a bounded number of times, writes it
-- HERE (original bytes, partition, offset, reason, attempts), and only then
-- commits past it. Nothing is discarded: a row stays until an operator re-drives
-- it (cmd/redrive-dead-letters) or marks it resolved.
--
-- The payload is a task/message event and can carry titles and descriptions, so
-- it is stored as ciphertext under the org DEK, exactly like mail_messages. When
-- the org cannot be determined (an unparseable event) there is nothing to
-- encrypt under; those rows keep only coordinates, a hash and the reason, and the
-- original is recoverable from Kafka by (topic, partition, offset) for as long as
-- retention allows.
--
-- IDEMPOTENT: Store.Migrate applies each file once (ledger keyed on filename +
-- checksum), and every statement here also guards re-execution.

CREATE TABLE IF NOT EXISTS consumer_dead_letters (
    id               uuid        PRIMARY KEY,
    consumer         text        NOT NULL,           -- e.g. 'task_projector'
    topic            text        NOT NULL,
    kafka_partition  integer     NOT NULL,
    kafka_offset     bigint      NOT NULL,
    org_id           uuid,                           -- NULL when the event was unparseable
    event_id         text,
    event_type       text,
    reason           text        NOT NULL,           -- stable code, e.g. 'retries_exhausted'
    error            text        NOT NULL,           -- truncated error text, no payload
    attempts         integer     NOT NULL,
    payload_enc      bytea,                          -- org-DEK ciphertext of the original event
    payload_sha256   text        NOT NULL,
    first_failed_at  timestamptz NOT NULL,
    quarantined_at   timestamptz NOT NULL DEFAULT now(),
    resolved_at      timestamptz,
    resolution       text,
    -- One row per source event, however many times it is re-quarantined.
    CONSTRAINT uq_consumer_dead_letters_source UNIQUE (consumer, topic, kafka_partition, kafka_offset)
);

CREATE INDEX IF NOT EXISTS idx_consumer_dead_letters_unresolved
    ON consumer_dead_letters (consumer, quarantined_at)
    WHERE resolved_at IS NULL;

SELECT apply_org_isolation('consumer_dead_letters');
