"""Message-send idempotency claim/resolve helpers.

Split out of `internal.py` to keep that module focused on the transport
helpers and the `internal_send` route itself. `_claim_send`/`_resolve_send`
are the generic (table, id_column) mechanics; `_claim_message_send`/
`_resolve_message_send` are the message-send-specific shapes `internal_send`
calls.
"""
from __future__ import annotations

import asyncio

from sqlalchemy import text
from sqlalchemy.exc import IntegrityError

from ..db import set_org_context
from ..logging_setup import log


def _is_pk_violation(exc: IntegrityError, table: str) -> bool:
    """True only for the expected `{table}_pkey` duplicate-key race.

    SQLAlchemy's asyncpg dialect rebuilds the driver error from a formatted
    string before raising it as `exc.orig`, copying `sqlstate` but dropping
    `constraint_name` — the real asyncpg error (which has it) survives only
    as `exc.orig.__cause__`. Without this check, a bare `except
    IntegrityError` here would also swallow a NOT NULL violation on org_id
    (23502) or any other integrity failure as if it were the benign claim
    race, same bug class auth-svc's Cluster D fixed via
    `service.unique_violation_constraint`.
    """
    orig = getattr(exc, "orig", None)
    if orig is None or getattr(orig, "sqlstate", None) != "23505":
        return False
    driver_exc = getattr(orig, "__cause__", None) or orig
    return getattr(driver_exc, "constraint_name", None) == f"{table}_pkey"


async def _claim_send(db, table: str, id_column: str, entity_id: str, org_id: str) -> str:
    """Atomically claim the right to actually call the provider for `entity_id`.

    Shared mechanics behind both _claim_message_send and _claim_mail_send
    (see 0015_message_send_idempotency.sql / 0013_mail_send_idempotency.sql)
    — they differ only in which table/column backs the claim, so this is the
    one implementation both call.

    Returns "claimed" (this call owns the send — proceed), "sent" (a prior
    attempt already succeeded — replay that result, never call the provider
    again) or "in_progress" (another attempt currently owns this entity_id —
    the caller answers 409 so the ORIGINAL requester retries later through its
    normal redelivery path, instead of a second real send racing the first).

    Insert-first-then-resolve-the-conflict, not a check-then-insert: two
    callers racing the same entity_id both attempt the INSERT, the unique
    primary key lets exactly one of them commit it, and the loser sees
    IntegrityError and reads back whichever row actually won — the same shape
    task-svc's create_task uses for its own idempotency key.

    `table`/`id_column` are fixed literals passed by our own call sites below
    (never user input), so building the SQL text with them is safe
    identifier formatting, not concatenation of untrusted values.
    """
    try:
        await db.execute(
            text(f"INSERT INTO {table} ({id_column}, org_id) VALUES (:e, :o)"),
            {"e": entity_id, "o": org_id},
        )
        await db.commit()
        return "claimed"
    except IntegrityError as exc:
        if not _is_pk_violation(exc, table):
            await db.rollback()
            raise
        await db.rollback()

    # The rollback above clears the transaction-local app.org_id GUC.
    await set_org_context(db, org_id)
    existing = (
        await db.execute(
            text(f"SELECT status FROM {table} WHERE {id_column} = :e"),
            {"e": entity_id},
        )
    ).one_or_none()
    if existing is None:
        # Nothing deletes these rows, so this should be unreachable — but fail
        # closed (retry later) rather than assume either outcome.
        return "in_progress"
    if existing.status == "sent":
        return "sent"
    if existing.status != "failed":
        return "in_progress"  # 'sending': another attempt owns this right now

    # 'failed': a definitive prior attempt, safe to retry — but only for
    # whichever caller actually wins this transition, in case two retries of
    # the same failed entity race each other too.
    reclaimed = await db.execute(
        text(
            f"UPDATE {table} SET status = 'sending', updated_at = now() "
            f"WHERE {id_column} = :e AND status = 'failed'"
        ),
        {"e": entity_id},
    )
    await db.commit()
    return "claimed" if reclaimed.rowcount == 1 else "in_progress"


async def _resolve_send(
    db, table: str, id_column: str, entity_id: str, org_id: str, outcome: str, log_event: str
) -> None:
    """Record the terminal outcome ('sent' or 'failed') of a claimed attempt.

    Shared mechanics behind both _resolve_message_send and _resolve_mail_send
    — they differ only in which table/column backs the claim and which
    structured-log event a persistent failure emits.

    Never called for the ambiguous case — see internal_send's and
    internal_send_mail's handling of a network fault on the provider call
    itself, both of which leave the row 'sending' on purpose rather than
    guessing.

    By the time this runs, the provider call it follows has already happened
    — successfully or definitively not — so retrying the UPDATE below can
    never cause a duplicate send; it can only fail to record an outcome that
    is already final. Retried a few times to absorb a transient DB hiccup,
    same backoff as relay_consumer.py's _mark_sent/_read_transport on the
    email-worker side of this same idempotency feature, since a lost write
    here still leaves the row stranded in 'sending', which per the owning
    migration's docstring needs a manual SQL fix, and for a 'failed' outcome
    makes an otherwise safe-to-retry send permanently un-retryable.

    Unlike _mark_sent, exhausting retries here re-raises rather than
    swallowing: _mark_sent's caller always advances the Kafka offset
    regardless, so swallowing there only risks a lost cache entry. Here the
    caller's response (a replayed "sent", or a definitive 400/502) IS a claim
    about what got persisted — swallowing would let that response go out
    unchanged while the row silently stayed 'sending', hiding exactly the
    failure an operator needs to see.

    `table`/`id_column` are fixed literals passed by our own call sites below
    (never user input), so building the SQL text with them is safe
    identifier formatting, not concatenation of untrusted values.
    """
    for attempt in range(3):
        try:
            await set_org_context(db, org_id)
            await db.execute(
                text(f"UPDATE {table} SET status = :s, updated_at = now() WHERE {id_column} = :e"),
                {"s": outcome, "e": entity_id},
            )
            await db.commit()
            return
        except Exception as exc:  # noqa: BLE001 - retried, then re-raised below
            await db.rollback()
            if attempt == 2:
                log.error(log_event, **{id_column: entity_id, "org": org_id,
                                         "outcome": outcome, "error": str(exc)})
                raise
            await asyncio.sleep(0.5 * (2**attempt))


async def _claim_message_send(db, message_id: str, org_id: str) -> str:
    """Claim shape for the message-send idempotency path — see _claim_send."""
    return await _claim_send(db, "message_send_attempts", "message_id", message_id, org_id)


async def _resolve_message_send(db, message_id: str, org_id: str, outcome: str) -> None:
    """Resolve shape for the message-send idempotency path — see _resolve_send."""
    await _resolve_send(
        db, "message_send_attempts", "message_id", message_id, org_id, outcome,
        "message_send_resolve_failed",
    )
