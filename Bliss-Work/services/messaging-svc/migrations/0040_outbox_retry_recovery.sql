-- 0040_outbox_retry_recovery.sql — retry recoverable events instead of losing them.
--
-- Outbox rows are the durable publication record for already-committed user
-- actions. A transient Kafka outage must not make one of those events
-- permanently unavailable. The publisher now retries failures indefinitely;
-- this migration also releases previously quarantined rows that fit below the
-- safe Kafka payload budget. Oversized historical rows remain quarantined for
-- operator review because the broker cannot accept them unchanged.
--
-- Keep the bound in sync with events.MaxPayloadBytes and kafka.maxPublishBytes:
-- 1 MiB minus 16 KiB reserved for Kafka keys, headers, and record framing.
UPDATE outbox
   SET dead_lettered_at = NULL,
       publish_attempts = 0,
       publish_error = NULL
 WHERE published_at IS NULL
   AND dead_lettered_at IS NOT NULL
   AND octet_length(payload::text) <= 1032192;
