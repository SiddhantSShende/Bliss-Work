from datetime import datetime, timedelta, timezone as tz
from app.billing.state_machine import Facts, Status, resolve

def U(*a):
    return datetime(*a, tzinfo=tz.utc)


def H(n):
    return timedelta(hours=n)


def paid(end, **kw):
    return Facts(trial_ends_at=U(2026, 11, 8), aeiv_subscription_id="sub_1", aeiv_status=kw.pop("st", "active"),
                 period_end=end, verified_payment=kw.pop("verified_payment", True), **kw)


def st(f, now):
    return resolve(f, now).status


def test_worked_example_monthly():
    f = paid(U(2026, 12, 1))
    assert st(f, U(2026, 11, 27, 23)) == Status.ACTIVE
    assert st(f, U(2026, 11, 28)) == Status.RENEWAL_DUE          # 3-day reminder (approved lifecycle)
    assert st(f, U(2026, 12, 1)) == Status.PAYMENT_PENDING        # due, no renewed yet
    assert st(f, U(2026, 12, 2, 23)) == Status.PAYMENT_PENDING    # recovery, access kept
    assert resolve(f, U(2026, 12, 2, 23)).access
    assert st(f, U(2026, 12, 3)) == Status.SUSPENDED              # 3 Dec
    assert not resolve(f, U(2026, 12, 3)).access
    assert st(f, U(2026, 12, 6, 23)) == Status.SUSPENDED
    assert st(f, U(2026, 12, 7)) == Status.DELETION_PENDING       # 7 Dec warning
    r = resolve(f, U(2026, 12, 7))
    assert r.delete_at == U(2026, 12, 8) and r.suspend_at == U(2026, 12, 3)


def test_renewal_restores_exactly():
    f = paid(U(2026, 12, 1))
    assert st(f, U(2026, 12, 5)) == Status.SUSPENDED
    renewed = paid(U(2027, 1, 1))  # renewed event moved period_end forward
    assert st(renewed, U(2026, 12, 5)) == Status.ACTIVE
    assert st(renewed, U(2026, 12, 7, 12)) == Status.ACTIVE  # even in DELETION_PENDING window


def test_trial_lifecycle():
    f = Facts(trial_ends_at=U(2026, 11, 19))
    assert st(f, U(2026, 11, 18, 23)) == Status.TRIAL_ACTIVE
    assert st(f, U(2026, 11, 19)) == Status.TRIAL_EXPIRED and resolve(f, U(2026, 11, 19)).access
    assert st(f, U(2026, 11, 21)) == Status.SUSPENDED
    assert st(f, U(2026, 11, 25)) == Status.DELETION_PENDING
    assert resolve(f, U(2026, 11, 26)).delete_at == U(2026, 11, 26)


def test_payment_failed_past_due_then_suspend():
    f = paid(U(2026, 12, 1), st="past_due")
    assert st(f, U(2026, 11, 28)) == Status.PAST_DUE and resolve(f, U(2026, 11, 28)).access
    h = paid(U(2026, 12, 1), st="halted")
    assert st(h, U(2026, 12, 2)) == Status.PAST_DUE
    assert st(h, U(2026, 12, 3)) == Status.SUSPENDED


def test_cancellation_keeps_paid_period():
    f = paid(U(2026, 12, 1), cancel_at_period_end=True)
    assert st(f, U(2026, 11, 28)) == Status.ACTIVE           # no renewal reminder, still active
    assert st(f, U(2026, 12, 1)) == Status.CANCELLED and resolve(f, U(2026, 12, 1)).access
    assert st(f, U(2026, 12, 3)) == Status.SUSPENDED
    c = paid(U(2026, 12, 1), st="cancelled")
    assert resolve(c, U(2026, 11, 20)).access and st(c, U(2026, 11, 20)) == Status.ACTIVE
    assert st(paid(U(2026, 12, 1), st="expired"), U(2026, 12, 1)) == Status.CANCELLED
    assert st(paid(U(2026, 12, 1), st="deleted"), U(2026, 12, 4)) == Status.SUSPENDED


def test_deleted_is_terminal_and_naive_times_are_utc():
    f = Facts(trial_ends_at=U(2026, 1, 1), deleted=True)
    assert st(f, U(2030, 1, 1)) == Status.DELETED and not resolve(f, U(2030, 1, 1)).access
    naive = Facts(trial_ends_at=datetime(2026, 11, 19))
    assert st(naive, U(2026, 11, 18, 23)) == Status.TRIAL_ACTIVE


def test_upgrade_during_trial_and_missing_trial_fail_safe():
    f = Facts(trial_ends_at=U(2026, 11, 19), aeiv_subscription_id="sub_1", aeiv_status="active",
              period_end=U(2026, 12, 19), verified_payment=True)
    assert st(f, U(2026, 11, 20)) == Status.ACTIVE
    assert resolve(Facts(trial_ends_at=None), U(2026, 11, 20)).access


# ── complimentary grants ─────────────────────────────────────────────────────

def comp(end, **kw):
    # The free trial ENDED long ago; only the grant keeps the org alive.
    return Facts(trial_ends_at=U(2026, 11, 27), period_end=end, complimentary=True, **kw)


def test_complimentary_is_active_for_its_whole_year_even_after_the_trial_date():
    f = comp(U(2027, 11, 23))
    assert st(f, U(2026, 11, 23)) == Status.ACTIVE
    assert st(f, U(2026, 11, 28)) == Status.ACTIVE      # trial_ends_at has passed: must not matter
    assert st(f, U(2026, 12, 10)) == Status.ACTIVE      # past the trial's 7-day deletion horizon
    assert st(f, U(2027, 11, 22, 23)) == Status.ACTIVE
    assert resolve(f, U(2027, 6, 1)).access


def test_complimentary_never_asks_for_a_renewal_or_a_payment():
    f = comp(U(2027, 11, 23))
    # A paid plan shows RENEWAL_DUE inside its last 7 days; nobody renews a grant.
    assert st(f, U(2027, 11, 20)) == Status.ACTIVE
    assert st(f, U(2027, 11, 22, 23)) == Status.ACTIVE
    # ...and when it runs out it is simply over, never "awaiting payment".
    assert st(f, U(2027, 11, 23)) == Status.CANCELLED
    assert resolve(f, U(2027, 11, 24)).access           # the usual 48 h recovery window


def test_complimentary_expiry_is_enforced_like_any_ended_plan():
    f = comp(U(2027, 11, 23))
    assert st(f, U(2027, 11, 25)) == Status.SUSPENDED and not resolve(f, U(2027, 11, 25)).access
    assert st(f, U(2027, 11, 30)) == Status.DELETION_PENDING


def test_a_trial_without_a_grant_is_unchanged():
    f = Facts(trial_ends_at=U(2026, 11, 27))
    assert st(f, U(2026, 11, 28)) == Status.TRIAL_EXPIRED
    assert st(f, U(2026, 12, 5)) == Status.DELETION_PENDING


# ── a paid period needs verified payment; AEIV's own flags can only take access away ─────────────────────

def test_an_unverified_subscription_confers_no_paid_period_whatever_its_dates():
    f = paid(U(2027, 12, 1), verified_payment=False)         # a year away, status "active", but nobody verified a payment
    assert st(f, U(2026, 11, 9)) == Status.TRIAL_EXPIRED and resolve(f, U(2026, 11, 9)).access   # only the trial's own recovery window
    assert st(f, U(2026, 11, 11)) == Status.SUSPENDED and not resolve(f, U(2026, 11, 11)).access
    assert st(f, U(2026, 12, 4)) == Status.DELETION_PENDING
    assert st(paid(U(2027, 12, 1)), U(2026, 12, 4)) == Status.ACTIVE     # the same dates, verified, are paid time


def test_unverified_is_the_safe_default_of_the_dataclass():
    assert Facts(trial_ends_at=None).verified_payment is False


def test_aeiv_withdrawing_access_on_a_verified_subscription_is_treated_like_a_failing_payment():
    f = paid(U(2026, 12, 1), aeiv_grants_access=False)
    assert st(f, U(2026, 11, 10)) == Status.PAST_DUE and resolve(f, U(2026, 11, 10)).access      # the paid time still counts
    assert st(f, U(2026, 12, 2)) == Status.PAST_DUE                                             # recovery window
    assert st(f, U(2026, 12, 3)) == Status.SUSPENDED and not resolve(f, U(2026, 12, 3)).access
    assert st(paid(U(2026, 12, 1), aeiv_grants_access=True), U(2026, 11, 10)) == Status.ACTIVE


def test_complimentary_is_unaffected_by_the_payment_flags():
    f = Facts(trial_ends_at=U(2026, 11, 27), period_end=U(2027, 1, 1), complimentary=True)
    assert st(f, U(2026, 12, 1)) == Status.ACTIVE and resolve(f, U(2026, 12, 1)).access
