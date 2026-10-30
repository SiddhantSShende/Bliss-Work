"""Helper for distinguishing an expected unique-key race from a genuine
integrity failure (NOT NULL, FK, check-constraint violations).

SQLAlchemy's asyncpg dialect rebuilds the driver error from a formatted
string before raising it as `exc.orig`, copying `sqlstate` but dropping
`constraint_name` — the real asyncpg error (which has it) survives only as
`exc.orig.__cause__`. A bare `except IntegrityError` on an INSERT guarded by
more than one constraint can silently treat an unrelated failure as the
benign duplicate-key case. Mirrors auth-svc's `service.unique_violation_constraint`
— duplicated rather than shared across services, see errors.py's docstring
for why.
"""
from __future__ import annotations

from sqlalchemy.exc import IntegrityError


def is_unique_violation(exc: IntegrityError, constraint_name: str) -> bool:
    """True only if `exc` is the expected unique-violation on `constraint_name`."""
    orig = getattr(exc, "orig", None)
    if orig is None or getattr(orig, "sqlstate", None) != "23505":
        return False
    driver_exc = getattr(orig, "__cause__", None) or orig
    return getattr(driver_exc, "constraint_name", None) == constraint_name
