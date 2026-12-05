"""Quarantine for outbox rows that can never be published.

── Why this exists ──────────────────────────────────────────────────────────
Every outbox poller in the platform claimed `ORDER BY created_at LIMIT n` and
re-claimed the identical rows on the next tick whenever the produce failed.
That is exactly right for a transient failure — a broker restart, a leader
election — and catastrophic for a permanent one, because the claim is ordered:
a row the broker will never accept sits at the head of the queue and every
event behind it stops with it, for every organisation, indefinitely. Nothing
counted the retries and nothing alerted, so the only symptom was "events
stopped" pointing at whichever service consumed them.

The distinction the old code could not make is transient vs permanent, so this
module makes it two ways:

  * SIZE is checked before the row is ever offered to the producer. It is
    knowable from the payload's length, so there is no reason to learn it from
    failed round trips — and, decisively, a producer rejects the whole batch on
    one oversized message, so an unfiltered row would also block the healthy
    rows travelling with it.

  * EVERYTHING ELSE gets an attempt counter. A row that has failed
    MAX_PUBLISH_ATTEMPTS times is set aside so the queue can move, with the
    error recorded so a human can see what happened.

Rows are marked, never deleted: an event that failed to publish is the only
remaining copy of something a consumer was supposed to receive.
"""
from __future__ import annotations

from contextlib import asynccontextmanager
from uuid import uuid4

from sqlalchemy import text
from prometheus_client import Counter

# Mirrors messaging-svc's `messaging_outbox_dead_lettered_total` (Go,
# services/messaging-svc/internal/metrics/metrics.go) for the five Python
# services that share this module. One counter, labelled by the calling
# service and the dead-letter reason, rather than five near-identical
# per-service metrics — `eventpipeline.yml` already has to know only one
# name to alert on all of them.
#
# Labels are bounded by construction: `service` is one of a handful of
# compile-time-known service names passed by each caller, `reason` is one of
# the two literals below. Never widen either to anything caller-supplied
# (an event id, a topic, an error string) — that is unbounded cardinality
# and a secret/PII leak risk in label values a scrape exposes in plaintext.
OUTBOX_DEAD_LETTERED_TOTAL = Counter(
    "outbox_dead_lettered_total",
    "Outbox rows quarantined as permanently unpublishable. Any increase is silent event loss.",
    ["service", "reason"],
)

# Reason labels. "oversize": payload exceeds MAX_PUBLISH_BYTES, caught before
# ever reaching the producer. "poison": ran out of MAX_PUBLISH_ATTEMPTS on a
# producer that keeps rejecting it (bad broker config, malformed row, etc).
REASON_OVERSIZE = "oversize"
REASON_POISON = "poison"

# The largest single event any poller will attempt.
#
# Kafka's default `message.max.bytes` is ~1 MiB and the broker rejects the
# produce request rather than the message, so this must stay at or below
# whatever the brokers are configured with. It is stated here rather than
# inherited from a client default so that raising the broker limit is a
# deliberate two-line change instead of a silent mismatch between what we
# accept from users and what the broker will take.
MAX_PUBLISH_BYTES = 1 << 20

# How many failed drains before a row is set aside. At one tick every 500 ms
# this is roughly five minutes of continuous failure — far longer than a broker
# restart, so a genuine outage drains normally once it clears.
MAX_PUBLISH_ATTEMPTS = 600
LEASE_SECONDS = 30

# Truncation for the recorded reason: this lands in a text column a human
# reads, and a broker error can carry a very long message.
_MAX_REASON = 500

# `:limit` is CAST to bigint: in `text || $n || text` Postgres infers $n as
# text (even through CAST(... AS text)), and asyncpg refuses to bind a Python
# int to a text parameter — so the bare form raised on every call and an
# oversized row blocked the outbox. A bigint parameter binds the int natively
# and `text || bigint` concatenates fine.
_QUARANTINE_OVERSIZE = text(
    """
    UPDATE outbox
       SET dead_lettered_at = now(),
           publish_error = 'payload ' || octet_length(payload::text) ||
                           ' bytes exceeds the ' || CAST(:limit AS bigint) || ' byte publish limit'
     WHERE id = ANY(:ids)
    """
)

# ONE UPDATE per row, deciding both things at once via CASE.
#
# This was a two-CTE form — bump in the first, quarantine in the second —
# and it silently did nothing: Postgres will not modify the same row twice
# in a single statement, so the second UPDATE matched rows the first had
# already touched and skipped every one. The counter climbed forever and
# NOTHING was ever quarantined, which is the retry-forever wedge this module
# exists to end. Verified against Postgres 17; the two-CTE form reports 0.
#
# RETURNING sees the NEW row, so the count comes back from the same
# statement, and the outer SELECT only READS the CTE — nothing is written
# twice.
_RECORD_FAILURE = text(
    """
    WITH bumped AS (
        UPDATE outbox
           SET publish_attempts = publish_attempts + 1,
               publish_error    = :reason,
               dead_lettered_at = CASE
                   WHEN publish_attempts + 1 >= :max_attempts THEN now()
                   ELSE dead_lettered_at
               END
         WHERE id = ANY(:ids)
           AND published_at IS NULL
           AND dead_lettered_at IS NULL
     RETURNING dead_lettered_at
    )
    SELECT count(*) FROM bumped WHERE dead_lettered_at IS NOT NULL
    """
)

# Per-key order: while ANOTHER row of a key is still leased (e.g. by a crashed worker), nothing newer of that key may overtake it.
# Only that key waits for the lease to expire; every other key keeps flowing. The live-leased keys are materialised once (a small
# set) and hash-anti-joined, so the claim stays linear however large the backlog is.
_CLAIM_ROWS = text(
    """
    WITH live AS MATERIALIZED (
        SELECT DISTINCT kafka_key FROM outbox
         WHERE lease_until > now() AND published_at IS NULL AND dead_lettered_at IS NULL
    )
    SELECT id, topic, kafka_key, payload FROM outbox
     WHERE published_at IS NULL
       AND dead_lettered_at IS NULL
       AND (lease_until IS NULL OR lease_until <= now())
       AND NOT EXISTS (SELECT 1 FROM live WHERE live.kafka_key = outbox.kafka_key)
     ORDER BY created_at LIMIT :limit FOR UPDATE SKIP LOCKED
    """
)


@asynccontextmanager
async def drain_lock(connect, key: str):
    """Serialise outbox drains across replicas for the WHOLE cycle (B-AUTH-16: per-key publish order).

    `connect` returns an async context manager yielding an AsyncConnection (e.g. ``lambda: engine.connect()``).
    The lock is a SESSION-level advisory lock held on a dedicated AUTOCOMMIT connection, so no transaction (and no
    row lock) is ever open across the Kafka publish; the claim and completion transactions are separate and short.
    A dead process or connection drops the lock by itself. Yields True when this replica holds the lock; False means
    another replica is draining — skip this cycle and poll again.

    Leases (claim_rows) still protect against a crashed worker's rows; this lock protects ORDER: SKIP LOCKED alone
    would let replica B publish the newer rows of a key while replica A is still sending or retrying its older ones.
    """
    async with connect() as conn:
        conn = await conn.execution_options(isolation_level="AUTOCOMMIT")
        got = bool((await conn.execute(text("SELECT pg_try_advisory_lock(hashtext(:k)::bigint)"), {"k": key})).scalar_one())
        try:
            yield got
        finally:
            if got:
                try:
                    await conn.execute(text("SELECT pg_advisory_unlock(hashtext(:k)::bigint)"), {"k": key})
                except Exception:  # noqa: BLE001 - never return a connection that may still hold the lock to the pool
                    await conn.invalidate()


_depth_samplers: dict = {}


async def _sample_queue_depth(conn, service: str) -> None:
    """Refresh worker_queue_depth for `service` (bounded, rate-limited, never raises).

    Runs inside a SAVEPOINT so a failed count cannot abort the caller's claim
    transaction; see worker_metrics.PENDING_SQL for the definition.
    """
    from worker_metrics import PendingDepthSampler, count_pending

    sampler = _depth_samplers.get(service)
    if sampler is None:
        sampler = _depth_samplers[service] = PendingDepthSampler(service, "outbox")
    if not sampler.due():
        return

    async def _count(cap: int) -> int:
        async with conn.begin_nested():
            return await count_pending(conn, cap)

    await sampler.maybe_sample(_count)


async def claim_rows(conn, limit: int, *, service: str | None = None) -> tuple[str, list]:
    """Claim a batch in one short transaction and return its fencing token.

    The caller must commit immediately after this function returns, before any
    Kafka/network await. Expired leases are recoverable by the next worker.

    `service` (optional) also refreshes the worker_queue_depth gauge for that
    service from this same connection, at most every few seconds.
    """
    owner = str(uuid4())
    if service:
        await _sample_queue_depth(conn, service)
    rows = (await conn.execute(_CLAIM_ROWS, {"limit": limit})).all()
    if not rows:
        return owner, []
    ids = [row.id for row in rows]
    await conn.execute(
        text(
            "UPDATE outbox SET lease_owner = :owner, "
            "lease_until = now() + (:seconds * interval '1 second') "
            "WHERE id = ANY(:ids) AND published_at IS NULL AND dead_lettered_at IS NULL"
        ),
        {"owner": owner, "seconds": LEASE_SECONDS, "ids": ids},
    )
    return owner, rows


async def complete_rows(conn, ids: list, owner: str) -> int:
    """Acknowledge only rows still fenced by this worker."""
    if not ids:
        return 0
    result = await conn.execute(
        text(
            "UPDATE outbox SET published_at = now(), lease_owner = NULL, lease_until = NULL "
            "WHERE id = ANY(:ids) AND lease_owner = :owner "
            "AND published_at IS NULL AND dead_lettered_at IS NULL"
        ),
        {"ids": ids, "owner": owner},
    )
    return result.rowcount or 0


async def release_failed_rows(conn, ids: list, owner: str, cause: BaseException, *, service: str) -> int:
    """Record failure and clear only this worker's lease."""
    if not ids:
        return 0
    result = await conn.execute(
        text(
            "WITH bumped AS (UPDATE outbox SET publish_attempts = publish_attempts + 1, "
            "publish_error = :reason, lease_owner = NULL, lease_until = NULL, "
            "dead_lettered_at = CASE WHEN publish_attempts + 1 >= :max_attempts THEN now() ELSE dead_lettered_at END "
            "WHERE id = ANY(:ids) AND lease_owner = :owner AND published_at IS NULL AND dead_lettered_at IS NULL "
            "RETURNING dead_lettered_at) SELECT count(*) FROM bumped WHERE dead_lettered_at IS NOT NULL"
        ),
        {
            "ids": ids,
            "owner": owner,
            "reason": str(cause)[:_MAX_REASON],
            "max_attempts": MAX_PUBLISH_ATTEMPTS,
        },
    )
    row = result.first()
    quarantined = int(row[0]) if row else 0
    if quarantined:
        OUTBOX_DEAD_LETTERED_TOTAL.labels(service=service, reason=REASON_POISON).inc(quarantined)
    # The publish loop stops at the first failure, so the rest of this claim was never attempted. Release THEIR leases
    # now (fenced by the same owner token, which is unique per claim, and without charging an attempt): otherwise one
    # failing row stalls every row behind it for LEASE_SECONDS per failure instead of the next poll.
    await conn.execute(
        text(
            "UPDATE outbox SET lease_owner = NULL, lease_until = NULL "
            "WHERE lease_owner = :owner AND published_at IS NULL AND dead_lettered_at IS NULL"
        ),
        {"owner": owner},
    )
    return quarantined


LEASE_RENEW_INTERVAL_SECONDS = LEASE_SECONDS / 3   # three renewal chances inside one lease
LEASE_RENEW_MAX_SECONDS = 300.0                     # a publish is bounded by the producer timeouts; never renew forever


async def renew_lease(conn, owner: str) -> int:
    """Extend, by LEASE_SECONDS from now, the lease of every still-unpublished row held by ``owner``. Owner-fenced: rows that
    were released or reclaimed (a different owner token) are not touched, so a stale worker cannot keep a lease it lost.
    Returns how many rows were renewed (0 = the claim is gone)."""
    result = await conn.execute(
        text(
            "UPDATE outbox SET lease_until = now() + (:seconds * interval '1 second') "
            "WHERE lease_owner = :owner AND published_at IS NULL AND dead_lettered_at IS NULL"
        ),
        {"owner": owner, "seconds": LEASE_SECONDS},
    )
    return result.rowcount or 0


def start_lease_renewal(session_factory, owner: str, *, prepare=None, commit: bool = True,
                        interval: float = LEASE_RENEW_INTERVAL_SECONDS, max_seconds: float = LEASE_RENEW_MAX_SECONDS):
    """Keep a claim's lease alive while its batch is being published (a publish may outlast LEASE_SECONDS).

    Each renewal is its OWN short transaction on a fresh connection — nothing is held open across the Kafka send. The task
    ends by itself when the claim is gone (completed, released or reclaimed by another owner) or after ``max_seconds``;
    callers cancel it as soon as the publish loop ends. A failed renewal is retried on the next tick (the lease still protects
    the rows until it expires). At-least-once is unchanged: renewal only delays reclaim, it never publishes or completes."""
    import asyncio
    import time

    async def _loop() -> None:
        deadline = time.monotonic() + max_seconds
        while time.monotonic() < deadline:
            await asyncio.sleep(interval)
            try:
                async with session_factory() as db:
                    if prepare is not None:
                        await prepare(db)
                    renewed = await renew_lease(db, owner)
                    if commit:
                        await db.commit()
            except asyncio.CancelledError:
                raise
            except Exception:  # noqa: BLE001
                continue
            if renewed == 0:
                return

    return asyncio.get_running_loop().create_task(_loop())


async def release_claim(conn, owner: str) -> int:
    """Hand back every still-unpublished row leased to ``owner`` WITHOUT charging an attempt.

    For cancellation/shutdown: that is not a broker verdict, so it must not count toward the dead-letter threshold, and
    waiting for the lease to expire (LEASE_SECONDS) would stall the replacement worker. Fenced by the owner token, which is
    unique per claim. The row that was in flight may already be on the broker; it is republished (at-least-once)."""
    result = await conn.execute(
        text(
            "UPDATE outbox SET lease_owner = NULL, lease_until = NULL "
            "WHERE lease_owner = :owner AND published_at IS NULL AND dead_lettered_at IS NULL"
        ),
        {"owner": owner},
    )
    return result.rowcount or 0


async def release_on_cancel(session_factory, owner: str, published_ids: list, *, prepare=None, commit: bool = True) -> bool:
    """Cancellation/shutdown while a batch is being published: on a fresh connection, mark the rows the broker already
    acknowledged as published, then hand every other row of the claim back (no attempt charged, owner-fenced).

    ``session_factory`` is the service's own ``session`` (commit=True) or ``engine.begin`` (commit=False). Best effort: returns
    False when the release itself failed — the lease expiry still recovers the rows. Call it shielded from the cancellation."""
    try:
        async with session_factory() as db:
            if prepare is not None:
                await prepare(db)
            if published_ids:
                await complete_rows(db, published_ids, owner)
            await release_claim(db, owner)
            if commit:
                await db.commit()
        return True
    except Exception:  # noqa: BLE001
        return False


def payload_bytes(payload: object) -> int:
    """Size of a row's payload as the producer will send it.

    Measured on the ENCODED form, not on the Python object, because bytes are
    what the broker counts. A dict that looks small can serialise large.
    """
    import json

    if isinstance(payload, (bytes, bytearray)):
        return len(payload)
    if isinstance(payload, str):
        return len(payload.encode("utf-8"))
    return len(json.dumps(payload).encode("utf-8"))


async def quarantine_oversize(conn, ids: list, *, service: str) -> int:
    """Set aside rows too large to publish. Returns how many.

    `service` is the caller's own name (e.g. "task-svc") for the shared
    `outbox_dead_lettered_total` metric — see its definition above for why
    it must stay a small fixed label, never anything derived from the row.
    """
    if not ids:
        return 0
    await conn.execute(_QUARANTINE_OVERSIZE, {"ids": ids, "limit": MAX_PUBLISH_BYTES})
    # Every id passed here is quarantined unconditionally by the UPDATE
    # above (no WHERE guard narrowing which ones land), so the metric can
    # count the batch directly instead of re-deriving it from a RETURNING
    # clause the way record_publish_failure must.
    OUTBOX_DEAD_LETTERED_TOTAL.labels(service=service, reason=REASON_OVERSIZE).inc(len(ids))
    return len(ids)


async def record_publish_failure(conn, ids: list, cause: BaseException, *, service: str) -> int:
    """Count a failed publish and quarantine anything that has run out of tries.

    Returns how many rows this call quarantined.

    MUST run on a connection whose transaction will COMMIT. A counter written
    inside the rolled-back claim transaction would be discarded, leaving the row
    retrying forever with a permanently zero attempt count — which is the bug
    this module exists to remove, restored quietly.

    `service` is the caller's own name for the shared `outbox_dead_lettered_total`
    metric (see its definition above).
    """
    if not ids:
        return 0
    reason = str(cause)[:_MAX_REASON]
    result = await conn.execute(
        _RECORD_FAILURE,
        {"ids": ids, "reason": reason, "max_attempts": MAX_PUBLISH_ATTEMPTS},
    )
    row = result.first()
    quarantined = int(row[0]) if row else 0
    # _RECORD_FAILURE's RETURNING already filters to rows THIS call newly
    # dead-lettered (published_at IS NULL AND dead_lettered_at IS NULL at
    # claim time), so `quarantined` is never a re-count of a row already
    # dead-lettered by an earlier tick — the increment fires exactly once
    # per row, on the call that actually set dead_lettered_at, not once per
    # retry attempt that merely bumped publish_attempts.
    if quarantined:
        OUTBOX_DEAD_LETTERED_TOTAL.labels(service=service, reason=REASON_POISON).inc(quarantined)
    return quarantined
