"""outbox.py's FOR UPDATE SKIP LOCKED lock must survive an oversize quarantine.

_drain_once claims a batch with `FOR UPDATE SKIP LOCKED` specifically so a
second replica claims a different batch rather than racing this one (see the
comment at the SELECT). Two ways to get the quarantine wrong:

  * Committing the claiming session to quarantine an oversized row releases the
    lock on EVERY row in the batch (and the drain advisory lock), letting a
    second replica double-publish rows still queued below.
  * Quarantining on a SECOND session self-deadlocks: that session's UPDATE waits
    on the row locks the claiming session holds, until statement_timeout, so the
    row is never quarantined and every tick errors.

The fix quarantines on the claiming session and commits the claim before
publishing. The whole-cycle advisory lock remains held while the publish loop
runs, without keeping a transaction or row locks open across Kafka.
"""
from __future__ import annotations

from contextlib import asynccontextmanager

import pytest

from app import outbox_drain as outbox_module
from app.outbox_drain import drain_once


class _FakeResult:
    def __init__(self, rows: list) -> None:
        self._rows = rows
        self.rowcount = 0

    def all(self):
        return self._rows

    def scalar_one(self):
        return self._rows[0]


class _Row:
    def __init__(self, id_: str, topic: str, kafka_key: str, payload: dict) -> None:
        self.id = id_
        self.topic = topic
        self.kafka_key = kafka_key
        self.payload = payload


class _FakeDb:
    def __init__(self, select_rows: list | None = None) -> None:
        self.executed: list[tuple[str, dict | None]] = []
        self.committed = False
        self._select_rows = select_rows or []

    async def execute(self, stmt, params=None):
        sql = str(stmt)
        self.executed.append((sql, params))
        if "pg_try_advisory_xact_lock" in sql:
            return _FakeResult([True])  # the drain lock is free
        if sql.strip().upper().startswith(("SELECT", "WITH")):
            return _FakeResult(self._select_rows)
        return _FakeResult([])

    async def commit(self) -> None:
        self.committed = True

    async def rollback(self) -> None:
        pass


class _FakeSessionCtx:
    def __init__(self, db: _FakeDb) -> None:
        self._db = db

    async def __aenter__(self) -> _FakeDb:
        return self._db

    async def __aexit__(self, *_exc) -> bool:
        return False


class _FakeProducer:
    def __init__(self) -> None:
        self.sent: list[str] = []

    async def send_and_wait(self, topic, value=None, key=None, headers=None):
        self.sent.append(key)


async def _noop(*_a, **_kw) -> None:
    return None


@pytest.fixture(autouse=True)
def _bypass_rls(monkeypatch):
    monkeypatch.setattr(outbox_module, "set_bypass_rls", _noop)

    @asynccontextmanager
    async def _drain_lock(_connect, _key):
        yield True

    monkeypatch.setattr(outbox_module, "drain_lock", _drain_lock)


async def test_oversize_quarantine_rides_the_claiming_session_and_commits_after_sends(monkeypatch):
    good = _Row("good-1", "topic.a", "k1", {"small": True})
    bad = _Row("bad-1", "topic.a", "k2", {"huge": True})

    main_db = _FakeDb(select_rows=[bad, good])
    completion_db = _FakeDb()
    sessions_created: list[_FakeDb] = []
    events: list[str] = []

    def _session_factory():
        db = main_db if not sessions_created else completion_db
        sessions_created.append(db)
        return _FakeSessionCtx(db)

    async def _complete(conn, ids, owner):
        assert conn is completion_db
        assert ids == ["good-1"]
        assert main_db.committed
        events.append("complete")
        return 1

    async def _quarantine(conn, ids, *, service):
        assert conn is main_db  # the connection that holds the row locks
        assert service == "integrations-svc"
        events.append(f"quarantine:{ids}")

    async def _commit() -> None:
        events.append("claim_commit")
        main_db.committed = True

    async def _complete_commit() -> None:
        events.append("completion_commit")
        completion_db.committed = True

    main_db.commit = _commit
    completion_db.commit = _complete_commit
    producer = _FakeProducer()
    orig_send = producer.send_and_wait

    async def _send(*a, **kw):
        assert main_db.committed
        events.append("send")
        await orig_send(*a, **kw)

    producer.send_and_wait = _send
    monkeypatch.setattr(outbox_module, "session", _session_factory)
    monkeypatch.setattr(outbox_module, "complete_rows", _complete)
    monkeypatch.setattr(outbox_module, "payload_bytes", lambda p: 10**9 if p.get("huge") else 10)
    monkeypatch.setattr(outbox_module, "quarantine_oversize", _quarantine)

    async def _ensure_producer():
        return producer

    published, _failed_ids, _send_failed = await drain_once(_ensure_producer)

    assert published == 1  # only the non-oversized row
    assert len(sessions_created) == 2  # claim/quarantine, then publish completion
    assert events == [
        "quarantine:['bad-1']",
        "claim_commit",
        "send",
        "complete",
        "completion_commit",
    ]
    assert producer.sent == ["k1"]


async def test_a_batch_that_is_only_oversize_still_commits_the_quarantine(monkeypatch):
    bad = _Row("bad-1", "topic.a", "k2", {"huge": True})
    main_db = _FakeDb(select_rows=[bad])
    quarantined: list = []
    sessions_created = []

    def _session_factory():
        sessions_created.append(main_db)
        return _FakeSessionCtx(main_db)

    async def _quarantine(conn, ids, *, service):
        assert service == "integrations-svc"
        quarantined.append((conn, ids))

    monkeypatch.setattr(outbox_module, "session", _session_factory)
    monkeypatch.setattr(outbox_module, "payload_bytes", lambda p: 10**9)
    monkeypatch.setattr(outbox_module, "quarantine_oversize", _quarantine)

    async def _ensure_producer():
        return _FakeProducer()

    published, _failed_ids, _send_failed = await drain_once(_ensure_producer)
    assert published == 0
    assert quarantined == [(main_db, ["bad-1"])]
    # No completion transaction is needed when every claimed row was quarantined.
    assert main_db.committed is True
    assert len(sessions_created) == 1
