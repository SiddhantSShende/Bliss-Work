"""`_claim_send`'s IntegrityError handling: only the expected `{table}_pkey`
duplicate-claim race is swallowed — anything else (e.g. a NOT NULL violation
on org_id) must propagate as a genuine error rather than being silently
treated as "another attempt owns this". See routes/internal_claims.py's
`_is_pk_violation`.

Pure-logic unit tests: no real DB — a fake session raises a crafted
IntegrityError.
"""
from __future__ import annotations

import pytest
from sqlalchemy.exc import IntegrityError

from app.routes.internal_claims import _claim_send, _is_pk_violation


class _FakeDriverExc(Exception):
    def __init__(self, sqlstate: str, constraint_name: str | None) -> None:
        super().__init__("fake driver error")
        self.sqlstate = sqlstate
        self.constraint_name = constraint_name


def _fake_integrity_error(sqlstate: str, constraint_name: str | None) -> IntegrityError:
    driver_exc = _FakeDriverExc(sqlstate, constraint_name)
    orig = _FakeDriverExc(sqlstate, None)
    orig.__cause__ = driver_exc
    return IntegrityError("statement", {}, orig)


def test_is_pk_violation_true_for_matching_pkey():
    exc = _fake_integrity_error("23505", "message_send_attempts_pkey")
    assert _is_pk_violation(exc, "message_send_attempts") is True


def test_is_pk_violation_false_for_not_null_violation():
    exc = _fake_integrity_error("23502", None)
    assert _is_pk_violation(exc, "message_send_attempts") is False


def test_is_pk_violation_false_for_different_table():
    exc = _fake_integrity_error("23505", "mail_send_attempts_pkey")
    assert _is_pk_violation(exc, "message_send_attempts") is False


class _FakeDb:
    def __init__(self, exc: IntegrityError | None) -> None:
        self._exc = exc
        self.rolled_back = False
        self.committed = False

    async def execute(self, *a, **kw):
        if self._exc is not None:
            raise self._exc

    async def commit(self) -> None:
        self.committed = True

    async def rollback(self) -> None:
        self.rolled_back = True


@pytest.mark.asyncio
async def test_claim_send_propagates_an_unrelated_integrity_error(monkeypatch):
    import app.routes.internal_claims as internal_claims

    monkeypatch.setattr(internal_claims, "set_org_context", _noop_set_org_context)
    db = _FakeDb(_fake_integrity_error("23502", None))  # NOT NULL violation
    with pytest.raises(IntegrityError):
        await _claim_send(db, "message_send_attempts", "message_id", "evt-1", "org-1")
    assert db.rolled_back is True


async def _noop_set_org_context(*a, **kw) -> None:
    return None
