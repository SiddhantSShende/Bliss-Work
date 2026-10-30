"""`_claim`'s IntegrityError handling: only the expected consumed_events_pkey
race is swallowed as "already seen" — anything else must propagate so the
outer dispatch loop's catch-all logs it and lets Kafka redeliver, rather than
silently marking a genuine failure "duplicate". See consumer.py's
`_is_claim_race`.

Pure-logic: no real Kafka, no real DB — a fake session raises a crafted
IntegrityError.
"""
from __future__ import annotations

import pytest
from sqlalchemy.exc import IntegrityError

consumer_mod = pytest.importorskip(
    "app.consumer",
    reason="sticky-svc deps (aiokafka) not installed locally; CI installs requirements.txt.",
)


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


class _FakeDb:
    def __init__(self, exc: IntegrityError | None) -> None:
        self._exc = exc
        self.rolled_back = False

    async def execute(self, *a, **kw):
        if self._exc is not None:
            raise self._exc

    async def rollback(self) -> None:
        self.rolled_back = True


@pytest.mark.asyncio
async def test_claim_swallows_the_expected_pk_race():
    db = _FakeDb(_fake_integrity_error("23505", "consumed_events_pkey"))
    claimed = await consumer_mod._claim(db, "evt-1")
    assert claimed is False
    assert db.rolled_back is True


@pytest.mark.asyncio
async def test_claim_propagates_an_unrelated_integrity_error():
    db = _FakeDb(_fake_integrity_error("23502", None))  # NOT NULL violation
    with pytest.raises(IntegrityError):
        await consumer_mod._claim(db, "evt-1")
    assert db.rolled_back is True


@pytest.mark.asyncio
async def test_claim_returns_true_on_success():
    db = _FakeDb(None)
    assert await consumer_mod._claim(db, "evt-1") is True
