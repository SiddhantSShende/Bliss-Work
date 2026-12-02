# Database audit

## Inventory

PostgreSQL migrations exist under service directories and Rust crates, with auth migrations covering sessions, organizations, billing, ownership, audit and outbox concerns. SQL contains primary keys, unique constraints, foreign keys, partial indexes and row-level-isolation commentary. Redis is used for rate limiting/caches and Kafka/outbox tables support asynchronous delivery.

## Findings

| ID | Severity | Status | Evidence / verification |
|---|---|---|---|
| DB-01 | High | NOT VERIFIED | Python/Rust migration and parity compatibility cannot be run because PostgreSQL and cargo are unavailable. Run migration checks on empty and representative upgraded databases. |
| DB-02 | High | LIKELY | Tenant isolation is distributed across org-scoped queries, authz middleware, migrations, and service implementations. Static presence of RLS/isolation tests is positive, but cross-tenant negative tests must run for every service. |
| DB-03 | Medium | POTENTIAL | Event, refresh-token, billing, outbox, and timeline queries are concurrency-sensitive. Use representative `EXPLAIN (ANALYZE, BUFFERS)` and lock/deadlock tests; do not infer missing indexes without those plans. |
| DB-04 | Medium | CONFIRMED | Data lifecycle includes soft deletion, organization purge/deletion jobs, event retention, and backup scripts. Deletion ordering and restore completeness require a disposable restore test. |
| DB-05 | Medium | NOT VERIFIED | Connection pool limits, transaction isolation, lock wait time, autovacuum, replication, and failover settings require live PostgreSQL inspection. |

No destructive SQL or database state changes were performed.
