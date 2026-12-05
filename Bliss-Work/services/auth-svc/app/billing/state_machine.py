"""Subscription state machine (spec section 4) as ONE pure resolver.

Status is derived from stored FACTS + the clock, never from "the last event we
saw". That is what makes delayed / duplicated / out-of-order AEIV events
converge: whatever order they arrive in, the same facts give the same state.

All times are timezone-aware UTC. Every lifecycle date derives from
`period_end` (paid or complimentary) or `trial_ends_at` (trial); nothing is a
calendar constant.
`DELETED` is terminal and only ever set by the deletion job after its pre-checks.
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from enum import StrEnum


class Status(StrEnum):
    TRIAL_ACTIVE = "TRIAL_ACTIVE"
    TRIAL_EXPIRED = "TRIAL_EXPIRED"
    ACTIVE = "ACTIVE"
    RENEWAL_DUE = "RENEWAL_DUE"
    PAYMENT_PENDING = "PAYMENT_PENDING"
    PAST_DUE = "PAST_DUE"
    SUSPENDED = "SUSPENDED"
    CANCELLED = "CANCELLED"
    DELETION_PENDING = "DELETION_PENDING"
    DELETED = "DELETED"


# Members may use the product in these states (suspension = everything else).
ACCESS_STATES = frozenset({
    Status.TRIAL_ACTIVE, Status.TRIAL_EXPIRED, Status.ACTIVE, Status.RENEWAL_DUE,
    Status.PAYMENT_PENDING, Status.PAST_DUE, Status.CANCELLED,
})
BLOCKED_STATES = frozenset({Status.SUSPENDED, Status.DELETION_PENDING, Status.DELETED})

# AEIV statuses that mean "the subscription is over once the paid period ends".
ENDED_AEIV = frozenset({"cancelled", "expired", "deleted"})
FAILING_AEIV = frozenset({"past_due", "halted"})


@dataclass(frozen=True)
class Policy:
    """Policy values are configuration, not code (app.config)."""
    trial_days: int = 7
    trial_member_limit: int = 9
    renewal_reminder_days: int = 3  # approved lifecycle: the administrator is told exactly three days before expiry
    recovery_hours: int = 48
    deletion_days: int = 7
    deletion_warning_hours: int = 24


@dataclass(frozen=True)
class Facts:
    trial_ends_at: datetime | None
    aeiv_subscription_id: str | None = None
    aeiv_status: str | None = None
    period_end: datetime | None = None
    cancel_at_period_end: bool = False
    deleted: bool = False  # terminal flag set by the deletion job
    # An owner-authorized grant (app/billing/complimentary.py). `period_end` is its
    # expiry. It never renews and nobody pays, so it skips the renewal-reminder and
    # payment-pending states; when it runs out it ends like a cancelled plan.
    complimentary: bool = False
    # BlissWork's own record that THIS subscription was paid for (payment evidence from a signed event/pull was
    # stored, see snapshot_rules.py / organization_subscriptions.payment_verified_subscription_id). An AEIV
    # subscription without it confers NO paid period, however far in the future its `period_end` lies. Safe default.
    verified_payment: bool = False
    # AEIV's own statement that the subscription currently grants access. False can never create access; for a
    # verified subscription it is treated like a failing payment (access only to the end of the paid time + recovery).
    aeiv_grants_access: bool = True


@dataclass(frozen=True)
class Resolution:
    status: Status
    access: bool
    suspend_at: datetime | None
    delete_at: datetime | None
    ends_at: datetime | None  # the anchor: period_end (paid) or trial_ends_at
    # Next instant at which the resolution can change on its own (for schedulers).
    next_change_at: datetime | None = None

    @property
    def writable(self) -> bool:
        return self.access


def utc(dt: datetime) -> datetime:
    return dt if dt.tzinfo else dt.replace(tzinfo=timezone.utc)


def has_period(f: Facts) -> bool:
    """A subscription period (paid by AEIV, or granted) is on record. While one is,
    the free-trial date is irrelevant: an expired trial cannot end a live period."""
    paid = bool(f.aeiv_subscription_id) and f.verified_payment
    return bool((paid or f.complimentary) and f.period_end)


def anchor(f: Facts) -> datetime | None:
    if has_period(f):
        return utc(f.period_end)
    return utc(f.trial_ends_at) if f.trial_ends_at else None


def resolve(f: Facts, now: datetime, p: Policy = Policy()) -> Resolution:
    now = utc(now)
    if f.deleted:
        return Resolution(Status.DELETED, False, None, None, anchor(f))
    end = anchor(f)
    if end is None:  # no trial recorded: fail safe to "in trial" rather than lock out
        return Resolution(Status.TRIAL_ACTIVE, True, None, None, None)

    recovery = timedelta(hours=p.recovery_hours)
    suspend_at = end + recovery
    delete_at = end + timedelta(days=p.deletion_days)
    warn_at = delete_at - timedelta(hours=p.deletion_warning_hours)
    paid = has_period(f)
    # An AEIV `deleted` status is NOT a failing payment: BlissWork's own stored paid period still runs, and the normal
    # expiry -> grace -> suspension -> deletion clock follows it (approved lifecycle; see BLISSWORK_SUBSCRIPTION_LIFECYCLE_SPEC.md).
    failing = f.aeiv_status in FAILING_AEIV or (not f.aeiv_grants_access and f.aeiv_status != "deleted")

    def res(status: Status, nxt: datetime | None) -> Resolution:
        return Resolution(status, status in ACCESS_STATES, suspend_at, delete_at, end, nxt)

    if now < end:
        if not paid:
            return res(Status.TRIAL_ACTIVE, end)
        if f.complimentary:
            return res(Status.ACTIVE, end)
        if failing:
            return res(Status.PAST_DUE, end)
        remind = end - timedelta(days=p.renewal_reminder_days)
        # A subscription set to stop is not "due for renewal": no reminder state.
        if f.cancel_at_period_end or f.aeiv_status in ENDED_AEIV:
            return res(Status.ACTIVE, end)
        if now >= remind:
            return res(Status.RENEWAL_DUE, end)
        return res(Status.ACTIVE, remind)

    # Period / trial has ended and nothing renewed it.
    if now < suspend_at:
        if not paid:
            return res(Status.TRIAL_EXPIRED, suspend_at)
        if f.complimentary or f.cancel_at_period_end or f.aeiv_status in ENDED_AEIV:
            return res(Status.CANCELLED, suspend_at)
        if failing:
            return res(Status.PAST_DUE, suspend_at)
        return res(Status.PAYMENT_PENDING, suspend_at)
    if now < warn_at:
        return res(Status.SUSPENDED, warn_at)
    return res(Status.DELETION_PENDING, delete_at)
