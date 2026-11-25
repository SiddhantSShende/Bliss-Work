# bliss-outbox

Reusable SQLx primitives for BlissWork's transactional outbox tables.

The crate owns database mechanics only:

- advisory-lock coordination
- `FOR UPDATE SKIP LOCKED` batch claiming
- publish-state updates
- oversized-payload quarantine
- publish-attempt/dead-letter transitions
- bounded exponential backoff values
- explicit transaction and row-lock ownership

It deliberately does not own tenant policy or Kafka publishing. Callers begin the
appropriate tenant or system transaction and provide the Kafka producer.

Outbox delivery is at-least-once: a row is marked published only after broker
acknowledgement. Database crashes, transaction rollbacks and broker outages leave
the row unpublished for a later drain. Per-key ordering is preserved by each
service's existing partition/key behavior.
