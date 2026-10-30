from __future__ import annotations

from sqlalchemy.exc import IntegrityError

from app.db_errors import is_unique_violation


class _FakeDriverExc(Exception):
    def __init__(self, sqlstate: str, constraint_name: str | None) -> None:
        super().__init__("fake driver error")
        self.sqlstate = sqlstate
        self.constraint_name = constraint_name


def _fake_integrity_error(sqlstate: str, constraint_name: str | None) -> IntegrityError:
    driver_exc = _FakeDriverExc(sqlstate, constraint_name)
    # Mirror asyncpg's dialect: the real driver exception (with constraint_name)
    # survives only as __cause__ on the rebuilt `orig`.
    orig = _FakeDriverExc(sqlstate, None)
    orig.__cause__ = driver_exc
    return IntegrityError("statement", {}, orig)


def test_is_unique_violation_true_for_matching_constraint():
    exc = _fake_integrity_error("23505", "idempotency_keys_pkey")
    assert is_unique_violation(exc, "idempotency_keys_pkey") is True


def test_is_unique_violation_false_for_different_constraint():
    exc = _fake_integrity_error("23505", "some_other_constraint")
    assert is_unique_violation(exc, "idempotency_keys_pkey") is False


def test_is_unique_violation_false_for_not_null_violation():
    # sqlstate 23502 = NOT NULL violation — must never be treated as the
    # benign duplicate-key race.
    exc = _fake_integrity_error("23502", None)
    assert is_unique_violation(exc, "idempotency_keys_pkey") is False


def test_is_unique_violation_false_for_foreign_key_violation():
    exc = _fake_integrity_error("23503", "some_fk")
    assert is_unique_violation(exc, "idempotency_keys_pkey") is False
