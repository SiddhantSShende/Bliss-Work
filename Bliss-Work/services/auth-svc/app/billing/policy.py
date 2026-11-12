from __future__ import annotations

from ..config import settings
from .state_machine import Policy


def current_policy() -> Policy:
    return Policy(
        trial_days=settings.billing_trial_days,
        trial_member_limit=settings.billing_trial_member_limit,
        renewal_reminder_days=settings.billing_renewal_reminder_days,
        recovery_hours=settings.billing_recovery_hours,
        deletion_days=settings.billing_deletion_days,
        deletion_warning_hours=settings.billing_deletion_warning_hours,
    )
