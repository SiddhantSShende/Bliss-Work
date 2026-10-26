"""Phase 6 (revised plan): per-membership renewal — trial, grace, suspend."""
from __future__ import annotations

import asyncio
import uuid
from datetime import datetime, timedelta, timezone

import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration


def _id() -> str:
    return str(uuid.uuid4())


def _utc(y, m, d, h=0):
    return datetime(y, m, d, h, tzinfo=timezone.utc)


@pytest.mark.asyncio
async def test_anchor_clamps_on_short_months_and_restores_on_long_ones(db_app):
    from app.renewal import next_period, period_at

    assert period_at(2027, 1, 31) == _utc(2027, 1, 31)
    feb = next_period(_utc(2027, 1, 31), 31)
    assert feb == _utc(2027, 2, 28)
    mar = next_period(feb, 31)
    assert mar == _utc(2027, 3, 31)


async def _seed_membership(db, org, user, *, next_renewal_at, cycle_status, monthly, pending, anchor_day=1, grace_deadline=None):
    await db.execute(
        text(
            "INSERT INTO org_membership_billing "
            "(org_id, user_id, monthly_credits, pending_monthly_credits, status, cycle_status, "
            "anchor_day, next_renewal_at, grace_deadline) "
            "VALUES (:o, :u, :m, :p, 'active', :cs, :a, :n, :gd)"
        ),
        {"o": org, "u": user, "m": monthly, "p": pending, "cs": cycle_status, "a": anchor_day, "n": next_renewal_at, "gd": grace_deadline},
    )


@pytest.mark.asyncio
async def test_not_due_membership_is_skipped(db_app):
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await _seed_membership(db, org, user, next_renewal_at=_utc(2027, 4, 1), cycle_status="active", monthly=2, pending=None)
        await db.commit()

    async with session() as db:
        outcome = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert outcome.status == "skipped"
    assert outcome.reason == "not_due"


@pytest.mark.asyncio
async def test_trial_renewal_charges_pending_and_promotes_to_active(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 10, "test_seed")
        await _seed_membership(db, org, user, next_renewal_at=now, cycle_status="trial", monthly=0, pending=2, anchor_day=1)
        await db.commit()

    async with session() as db:
        outcome = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert (outcome.status, outcome.credits_due) == ("processed", 2)

    async with session() as db:
        balance = (await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})).scalar()
        row = (
            await db.execute(
                text(
                    "SELECT monthly_credits, pending_monthly_credits, cycle_status, next_renewal_at "
                    "FROM org_membership_billing WHERE org_id=:o AND user_id=:u"
                ),
                {"o": org, "u": user},
            )
        ).first()
    assert balance == 8
    assert (row[0], row[1], row[2]) == (2, None, "active")
    assert row[3] == _utc(2027, 4, 1)


@pytest.mark.asyncio
async def test_insufficient_funds_moves_to_grace_without_advancing_anchor(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 1, "test_seed")
        await _seed_membership(db, org, user, next_renewal_at=now, cycle_status="active", monthly=5, pending=None, anchor_day=1)
        await db.commit()

    async with session() as db:
        outcome = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert (outcome.status, outcome.credits_due) == ("insufficient_funds", 5)

    async with session() as db:
        balance = (await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})).scalar()
        row = (
            await db.execute(
                text("SELECT cycle_status, grace_deadline, next_renewal_at FROM org_membership_billing WHERE org_id=:o AND user_id=:u"),
                {"o": org, "u": user},
            )
        ).first()
        outbox = (await db.execute(text("SELECT payload FROM outbox WHERE topic='billing.events.v1'"))).all()
    assert balance == 1
    assert row[0] == "grace"
    assert row[1] is not None
    assert row[2] == now  # untouched
    assert any(o[0].get("kind") == "membership.grace_started" for o in outbox)


@pytest.mark.asyncio
async def test_grace_expiry_with_still_insufficient_funds_suspends(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 1, "test_seed")
        await _seed_membership(
            db, org, user, next_renewal_at=now, cycle_status="grace", monthly=5, pending=None,
            anchor_day=1, grace_deadline=now - timedelta(days=1),
        )
        await db.commit()

    async with session() as db:
        outcome = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert outcome.status == "suspended"

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT cycle_status, suspended_at FROM org_membership_billing WHERE org_id=:o AND user_id=:u"),
                {"o": org, "u": user},
            )
        ).first()
    assert row[0] == "suspended"
    assert row[1] is not None


@pytest.mark.asyncio
async def test_grace_recovery_renews_normally_when_funded(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 10, "test_seed")
        await _seed_membership(
            db, org, user, next_renewal_at=now, cycle_status="grace", monthly=5, pending=None,
            anchor_day=1, grace_deadline=now + timedelta(days=3),
        )
        await db.commit()

    async with session() as db:
        outcome = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert outcome.status == "processed"

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT cycle_status, grace_deadline, monthly_credits FROM org_membership_billing WHERE org_id=:o AND user_id=:u"),
                {"o": org, "u": user},
            )
        ).first()
    assert (row[0], row[1], row[2]) == ("active", None, 5)


@pytest.mark.asyncio
async def test_rerun_on_same_period_is_idempotent_no_double_charge(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 10, "test_seed")
        await _seed_membership(db, org, user, next_renewal_at=now, cycle_status="active", monthly=3, pending=None, anchor_day=1)
        await db.commit()

    async with session() as db:
        first = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert first.status == "processed"

    async with session() as db:
        await db.execute(
            text("UPDATE org_membership_billing SET next_renewal_at = :n WHERE org_id=:o AND user_id=:u"),
            {"n": now, "o": org, "u": user},
        )
        await db.commit()

    async with session() as db:
        second = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert second.status == "skipped"
    assert second.reason == "already_processed"

    async with session() as db:
        balance = (await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})).scalar()
    assert balance == 7  # charged once, not twice


@pytest.mark.asyncio
async def test_concurrent_renewal_attempts_never_double_charge(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 10, "test_seed")
        await _seed_membership(db, org, user, next_renewal_at=now, cycle_status="active", monthly=3, pending=None, anchor_day=1)
        await db.commit()

    async def attempt():
        async with session() as db:
            outcome = await run_renewal_for_membership(db, org, user, now)
            await db.commit()
            return outcome.status

    results = await asyncio.gather(attempt(), attempt())
    assert sorted(results) == ["processed", "skipped"]

    async with session() as db:
        balance = (await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})).scalar()
        runs = (await db.execute(text("SELECT count(*) FROM membership_renewal_runs WHERE org_id=:o"), {"o": org})).scalar()
    assert balance == 7
    assert runs == 1


@pytest.mark.asyncio
async def test_dry_run_changes_nothing(db_app):
    from app.db import session
    from app.renewal import run_due_renewals

    from app import ledger

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 10, "test_seed")
        await _seed_membership(db, org, user, next_renewal_at=now, cycle_status="active", monthly=3, pending=None, anchor_day=1)
        await db.commit()

    outcomes = await run_due_renewals(session, now=now, dry_run=True)
    assert any(o.org_id == org and o.user_id == user and o.credits_due == 3 for o in outcomes)

    async with session() as db:
        balance = (await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})).scalar()
        row = (await db.execute(text("SELECT next_renewal_at FROM org_membership_billing WHERE org_id=:o AND user_id=:u"), {"o": org, "u": user})).first()
        runs = (await db.execute(text("SELECT count(*) FROM membership_renewal_runs WHERE org_id=:o"), {"o": org})).scalar()
    assert balance == 10
    assert row[0] == now
    assert runs == 0


@pytest.mark.asyncio
async def test_grace_expiry_is_not_blocked_by_prior_insufficient_run(db_app):
    """An `insufficient_funds` run row records a failed attempt, not a finished
    period. Grace expiry must still happen for that same period, exactly once.
    """
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 1, "test_seed")
        await _seed_membership(
            db, org, user, next_renewal_at=now, cycle_status="active",
            monthly=5, pending=None, anchor_day=1,
        )
        await db.commit()

    # First failed attempt writes the insufficient_funds run row and starts grace.
    async with session() as db:
        first = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert first.status == "insufficient_funds"

    # Deadline passes with the SAME run row present: must suspend, not skip.
    async with session() as db:
        second = await run_renewal_for_membership(db, org, user, now + timedelta(days=8))
        await db.commit()
    assert second.status == "suspended"

    async with session() as db:
        state = (
            await db.execute(
                text(
                    "SELECT cycle_status, suspended_at, next_renewal_at "
                    "FROM org_membership_billing WHERE org_id=:o AND user_id=:u"
                ),
                {"o": org, "u": user},
            )
        ).first()
        runs = (
            await db.execute(
                text(
                    "SELECT status, count(*) FROM membership_renewal_runs "
                    "WHERE org_id=:o AND user_id=:u GROUP BY status"
                ),
                {"o": org, "u": user},
            )
        ).all()
        suspended_events = (
            await db.execute(
                text(
                    "SELECT count(*) FROM outbox WHERE topic='billing.events.v1' "
                    "AND payload->>'kind'='membership.suspended'"
                )
            )
        ).scalar()
    assert state.cycle_status == "suspended"
    assert state.suspended_at is not None
    assert state.next_renewal_at == now  # still unpaid; date was not advanced
    assert [(r[0], r[1]) for r in runs] == [("insufficient_funds", 1)]
    assert suspended_events == 1

    # Repeated run while still suspended/unfunded is a no-op, not a new event.
    async with session() as db:
        third = await run_renewal_for_membership(db, org, user, now + timedelta(days=9))
        await db.commit()
    assert (third.status, third.reason) == ("skipped", "already_suspended")

    async with session() as db:
        suspended_events_after = (
            await db.execute(
                text(
                    "SELECT count(*) FROM outbox WHERE topic='billing.events.v1' "
                    "AND payload->>'kind'='membership.suspended'"
                )
            )
        ).scalar()
    assert suspended_events_after == 1


@pytest.mark.asyncio
async def test_grace_top_up_recovers_the_outstanding_period(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 1, "test_seed")
        await _seed_membership(
            db, org, user, next_renewal_at=now, cycle_status="active",
            monthly=5, pending=None, anchor_day=1,
        )
        await db.commit()

    async with session() as db:
        first = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert first.status == "insufficient_funds"

    async with session() as db:
        await ledger.grant_credits(db, org, 10, "top_up")
        await db.commit()

    # Same period, same insufficient_funds run row, but now funded: charge once
    # for the outstanding period and return to active.
    async with session() as db:
        recovered = await run_renewal_for_membership(db, org, user, now + timedelta(days=1))
        await db.commit()
    assert recovered.status == "processed"

    async with session() as db:
        row = (
            await db.execute(
                text(
                    "SELECT cycle_status, grace_deadline, suspended_at, next_renewal_at, "
                    "monthly_credits, pending_monthly_credits "
                    "FROM org_membership_billing WHERE org_id=:o AND user_id=:u"
                ),
                {"o": org, "u": user},
            )
        ).first()
        balance = (
            await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})
        ).scalar()
        runs = (
            await db.execute(
                text(
                    "SELECT status, count(*) FROM membership_renewal_runs "
                    "WHERE org_id=:o AND user_id=:u GROUP BY status"
                ),
                {"o": org, "u": user},
            )
        ).all()
    assert row.cycle_status == "active"
    assert row.grace_deadline is None
    assert row.suspended_at is None
    assert row.next_renewal_at == _utc(2027, 4, 1)
    assert (row.monthly_credits, row.pending_monthly_credits) == (5, None)
    assert balance == 6  # 1 seeded + 10 top-up - 5 charged once
    assert [(r[0], r[1]) for r in runs] == [("processed", 1)]

    # A further run in the same period must not charge again.
    async with session() as db:
        again = await run_renewal_for_membership(db, org, user, now + timedelta(days=1))
        await db.commit()
    assert (again.status, again.reason) == ("skipped", "not_due")


@pytest.mark.asyncio
async def test_suspended_top_up_reactivates_and_does_not_duplicate_events(db_app):
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org, 1, "test_seed")
        await _seed_membership(
            db, org, user, next_renewal_at=now, cycle_status="active",
            monthly=5, pending=None, anchor_day=1,
        )
        await db.commit()

    async with session() as db:
        await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    async with session() as db:
        suspended = await run_renewal_for_membership(db, org, user, now + timedelta(days=8))
        await db.commit()
    assert suspended.status == "suspended"

    async with session() as db:
        await ledger.grant_credits(db, org, 10, "top_up")
        await db.commit()

    async with session() as db:
        recovered = await run_renewal_for_membership(db, org, user, now + timedelta(days=8))
        await db.commit()
    assert recovered.status == "processed"

    async with session() as db:
        row = (
            await db.execute(
                text(
                    "SELECT cycle_status, suspended_at, next_renewal_at "
                    "FROM org_membership_billing WHERE org_id=:o AND user_id=:u"
                ),
                {"o": org, "u": user},
            )
        ).first()
        balance = (
            await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})
        ).scalar()
        suspended_events = (
            await db.execute(
                text(
                    "SELECT count(*) FROM outbox WHERE topic='billing.events.v1' "
                    "AND payload->>'kind'='membership.suspended'"
                )
            )
        ).scalar()
    assert row.cycle_status == "active"
    assert row.suspended_at is None
    assert row.next_renewal_at == _utc(2027, 4, 1)
    assert balance == 6
    assert suspended_events == 1


@pytest.mark.asyncio
async def test_long_suspension_recovery_charges_one_period_and_skips_gap(db_app):
    """No back-charge for the gap: a member suspended across several period
    boundaries pays one outstanding period and resumes at the next anchored
    date after now, instead of a burst of catch-up renewals.
    """
    from app import ledger
    from app.db import session
    from app.renewal import run_renewal_for_membership

    org, user = _id(), _id()
    now = _utc(2027, 5, 10)
    async with session() as db:
        await ledger.grant_credits(db, org, 10, "test_seed")
        await _seed_membership(
            db, org, user, next_renewal_at=_utc(2027, 3, 1), cycle_status="suspended",
            monthly=5, pending=None, anchor_day=1,
        )
        await db.commit()

    async with session() as db:
        recovered = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert recovered.status == "processed"

    async with session() as db:
        row = (
            await db.execute(
                text("SELECT cycle_status, next_renewal_at FROM org_membership_billing WHERE org_id=:o AND user_id=:u"),
                {"o": org, "u": user},
            )
        ).first()
        balance = (
            await db.execute(text("SELECT balance FROM billing_accounts WHERE org_id=:o"), {"o": org})
        ).scalar()
        debits = (
            await db.execute(
                text("SELECT count(*) FROM credit_ledger WHERE org_id=:o AND reason='membership_renewal'"),
                {"o": org},
            )
        ).scalar()
    assert row.cycle_status == "active"
    assert row.next_renewal_at == _utc(2027, 6, 1)  # first anchor after `now`
    assert balance == 5
    assert debits == 1

    # Same `now`, immediately re-run: not due again (no catch-up burst).
    async with session() as db:
        again = await run_renewal_for_membership(db, org, user, now)
        await db.commit()
    assert (again.status, again.reason) == ("skipped", "not_due")


@pytest.mark.asyncio
async def test_due_renewals_include_suspended_and_exclude_removed(db_app):
    """Suspended memberships must be picked up by the scheduler for top-up
    recovery; a legacy removed row with a stale due date must not be.
    """
    from app import ledger
    from app.db import session
    from app.renewal import run_due_renewals

    org_active, org_suspended, org_removed = _id(), _id(), _id()
    user_active, user_suspended, user_removed = _id(), _id(), _id()
    now = _utc(2027, 3, 1)
    async with session() as db:
        await ledger.grant_credits(db, org_active, 10, "test_seed")
        await ledger.grant_credits(db, org_suspended, 10, "test_seed")
        await _seed_membership(
            db, org_active, user_active, next_renewal_at=now, cycle_status="active",
            monthly=2, pending=None, anchor_day=1,
        )
        await _seed_membership(
            db, org_suspended, user_suspended, next_renewal_at=now, cycle_status="suspended",
            monthly=2, pending=None, anchor_day=1,
        )
        # The shape old release_membership_commitment left behind: status
        # removed, but cycle_status/renewal date still look due.
        await db.execute(
            text(
                "INSERT INTO org_membership_billing "
                "(org_id, user_id, monthly_credits, pending_monthly_credits, status, "
                "cycle_status, anchor_day, next_renewal_at) "
                "VALUES (:o, :u, 2, 0, 'removed', 'active', 1, :n)"
            ),
            {"o": org_removed, "u": user_removed, "n": now},
        )
        await db.commit()

    outcomes = await run_due_renewals(session, now=now)
    processed = {(o.org_id, o.user_id) for o in outcomes if o.status == "processed"}
    assert (org_active, user_active) in processed
    assert (org_suspended, user_suspended) in processed
    assert all(o.org_id != org_removed for o in outcomes)

    async with session() as db:
        removed_runs = (
            await db.execute(
                text("SELECT count(*) FROM membership_renewal_runs WHERE org_id=:o"),
                {"o": org_removed},
            )
        ).scalar()
        removed_row = (
            await db.execute(
                text(
                    "SELECT pending_monthly_credits, next_renewal_at "
                    "FROM org_membership_billing WHERE org_id=:o AND user_id=:u"
                ),
                {"o": org_removed, "u": user_removed},
            )
        ).first()
    assert removed_runs == 0
    assert (removed_row.pending_monthly_credits, removed_row.next_renewal_at) == (0, now)
