"""Bounded password hashing (app.security.passwords._Bulkhead).

Argon2id is deliberately expensive (~0.5 CPU-seconds per verify). Left unbounded on the shared thread
pool, a login surge starves every other endpoint. These tests pin the properties that make the bound
safe to rely on:

  * never more than `workers` hashes run at once - even after the awaiting request was cancelled;
  * a bounded number of requests wait, for a bounded time; everything else is refused at once with
    the retryable ``PasswordHashingBusy`` (not a credential failure);
  * every outcome (success, error, cancellation, refusal) returns its slot;
  * the Argon2 parameters were not touched to buy throughput.
"""
from __future__ import annotations

import asyncio
import threading
import time

import pytest

pw = pytest.importorskip(
    "app.security.passwords",
    reason="auth-svc deps (argon2/pydantic) not installed locally; CI installs requirements.txt.",
)

pytestmark = pytest.mark.asyncio


class Gate:
    """A job that blocks a worker thread until released, and records peak concurrency."""

    def __init__(self):
        self.release = threading.Event()
        self.lock = threading.Lock()
        self.active = 0
        self.peak = 0
        self.started = 0

    def job(self, value="done"):
        def run():
            with self.lock:
                self.active += 1
                self.started += 1
                self.peak = max(self.peak, self.active)
            try:
                self.release.wait(5)
                return value
            finally:
                with self.lock:
                    self.active -= 1

        return run


async def settle(predicate, timeout=2.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if predicate():
            return
        await asyncio.sleep(0.005)
    raise AssertionError("condition not reached")


async def test_concurrency_never_exceeds_the_worker_count():
    b = pw._Bulkhead(workers=2, max_queue=10, max_wait=5.0)
    g = Gate()
    tasks = [asyncio.create_task(b.run("verify", g.job(i))) for i in range(6)]
    await settle(lambda: g.started == 2)
    await asyncio.sleep(0.05)
    assert g.started == 2 and g.peak == 2  # the other four are waiting, not running
    g.release.set()
    assert sorted(await asyncio.gather(*tasks)) == [0, 1, 2, 3, 4, 5]
    assert g.peak == 2


async def test_queue_overflow_is_refused_immediately_and_is_retryable():
    b = pw._Bulkhead(workers=1, max_queue=2, max_wait=5.0)
    g = Gate()
    running = asyncio.create_task(b.run("verify", g.job()))
    await settle(lambda: g.started == 1)
    queued = [asyncio.create_task(b.run("verify", g.job())) for _ in range(2)]
    await settle(lambda: b.waiting == 2)

    t0 = time.perf_counter()
    with pytest.raises(pw.PasswordHashingBusy) as ei:
        await b.run("verify", g.job())
    assert time.perf_counter() - t0 < 0.05
    assert ei.value.reason == "queue_full"
    assert ei.value.retry_after == 1

    g.release.set()
    await asyncio.gather(running, *queued)
    assert b.running == 0 and b.waiting == 0


async def test_waiting_is_bounded_in_time():
    b = pw._Bulkhead(workers=1, max_queue=5, max_wait=0.1)
    g = Gate()
    running = asyncio.create_task(b.run("verify", g.job()))
    await settle(lambda: g.started == 1)
    t0 = time.perf_counter()
    with pytest.raises(pw.PasswordHashingBusy) as ei:
        await b.run("verify", g.job())
    assert 0.09 < time.perf_counter() - t0 < 0.5
    assert ei.value.reason == "wait_timeout"
    assert b.waiting == 0  # the abandoned waiter does not leak a queue slot
    g.release.set()
    await running


async def test_cancelled_request_cannot_let_more_hashes_run_than_workers():
    b = pw._Bulkhead(workers=1, max_queue=5, max_wait=5.0)
    g = Gate()
    first = asyncio.create_task(b.run("verify", g.job()))
    await settle(lambda: g.started == 1)
    first.cancel()  # the client went away while its hash is still running on the thread
    with pytest.raises(asyncio.CancelledError):
        await first

    second = asyncio.create_task(b.run("verify", g.job()))
    await asyncio.sleep(0.1)
    assert g.started == 1  # the abandoned hash still owns the only permit
    g.release.set()
    assert await second == "done"
    assert g.peak == 1


async def test_a_failing_job_returns_its_slot_and_propagates_the_error():
    b = pw._Bulkhead(workers=1, max_queue=1, max_wait=1.0)

    def bad():
        raise ValueError("boom")

    for _ in range(3):
        with pytest.raises(ValueError):
            await b.run("verify", bad)
    assert await b.run("verify", lambda: 7) == 7
    await settle(lambda: b.running == 0)


async def test_a_refusal_does_not_consume_capacity():
    b = pw._Bulkhead(workers=1, max_queue=0, max_wait=1.0)
    g = Gate()
    running = asyncio.create_task(b.run("verify", g.job()))
    await settle(lambda: g.started == 1)
    for _ in range(50):
        with pytest.raises(pw.PasswordHashingBusy):
            await b.run("verify", g.job())
    assert g.started == 1 and b.waiting == 0
    g.release.set()
    await running
    assert await b.run("verify", lambda: "again") == "again"


async def test_the_event_loop_stays_responsive_while_hashing_is_saturated():
    b = pw._Bulkhead(workers=1, max_queue=1, max_wait=5.0)
    g = Gate()
    tasks = [asyncio.create_task(b.run("verify", g.job())) for _ in range(2)]
    await settle(lambda: g.started == 1)
    t0 = time.perf_counter()
    await asyncio.sleep(0)  # other coroutines (other endpoints) still get scheduled immediately
    assert time.perf_counter() - t0 < 0.05
    g.release.set()
    await asyncio.gather(*tasks)


# ── The real Argon2 functions through the bulkhead ───────────────────────────


async def test_async_hash_and_verify_roundtrip_and_reject_wrong_password():
    h = await pw.hash_password_async("S3cret!pass-async")
    assert h.startswith("$argon2id$")
    assert await pw.verify_password_async(h, "S3cret!pass-async") is True
    assert await pw.verify_password_async(h, "wrong") is False
    assert await pw.verify_password_async("not-a-hash", "x") is False
    await pw.dummy_verify_async()


async def test_a_busy_bulkhead_is_never_reported_as_a_wrong_password(monkeypatch):
    """Overload must surface as the exception, not as `False` (which would count as a failed login)."""
    h = await pw.hash_password_async("S3cret!pass-busy")
    b = pw._Bulkhead(workers=1, max_queue=0, max_wait=0.05)
    monkeypatch.setattr(pw, "_bulkhead", b)
    g = Gate()
    running = asyncio.create_task(b.run("verify", g.job()))
    await settle(lambda: g.started == 1)
    with pytest.raises(pw.PasswordHashingBusy):
        await pw.verify_password_async(h, "S3cret!pass-busy")
    g.release.set()
    await running


def test_argon2_cost_parameters_are_not_below_the_owasp_minimum():
    """Throughput must never be bought by weakening the hash.

    The floor is the OWASP Password Storage Cheat Sheet minimum for Argon2id (m=19 MiB, t=2, p=1), which is
    what production runs (.env.prod.example). It is deliberately NOT the argon2-cffi library default
    (64 MiB, t=3, p=4): asserting that would encode a stricter profile than production uses and hide the
    difference. Raising a parameter always passes; lowering one below the floor fails.
    """
    p = pw._hasher._parameters
    assert p.type.name == "ID"
    assert p.memory_cost >= 19456
    assert p.time_cost >= 2
    assert p.parallelism >= 1


# ── Admission tickets: bound the requests that may hold a DB connection while they hash ──────────────


def test_tickets_are_limited_to_running_plus_queue_and_released_exactly_once():
    b = pw._Bulkhead(workers=2, max_queue=2, max_wait=1.0)
    t = [b.admit() for _ in range(4)]
    with pytest.raises(pw.PasswordHashingBusy) as ei:
        b.admit()
    assert ei.value.reason == "queue_full"
    t[0].release()
    t[0].release()  # double release must not free a second place
    again = b.admit()
    with pytest.raises(pw.PasswordHashingBusy):
        b.admit()
    for x in t[1:] + [again]:
        x.release()
    assert b.admitted == 0


async def test_the_admission_dependency_releases_on_success_error_and_cancellation(monkeypatch):
    b = pw._Bulkhead(workers=1, max_queue=0, max_wait=1.0)
    monkeypatch.setattr(pw, "_bulkhead", b)

    gen = pw.password_hashing_admission()
    await gen.__anext__()
    assert b.admitted == 1
    with pytest.raises(pw.PasswordHashingBusy):
        await pw.password_hashing_admission().__anext__()  # no place left: refused before any work
    with pytest.raises(StopAsyncIteration):
        await gen.__anext__()
    assert b.admitted == 0

    gen = pw.password_hashing_admission()
    await gen.__anext__()
    with pytest.raises(RuntimeError):
        await gen.athrow(RuntimeError("handler failed"))
    assert b.admitted == 0

    gen = pw.password_hashing_admission()
    await gen.__anext__()
    with pytest.raises(asyncio.CancelledError):
        await gen.athrow(asyncio.CancelledError())
    assert b.admitted == 0


# ── Sign-up admission class (POST /auth/orgs) ────────────────────────────────

async def test_signup_pool_is_separate_from_the_login_pool():
    """Saturating the sign-up pool must not use a login hash thread or a login queue place, and vice versa."""
    login = pw._Bulkhead(workers=2, max_queue=2, max_wait=5.0)
    signup = pw._Bulkhead(workers=1, max_queue=3, max_wait=5.0, reason_prefix="signup_")
    gs, gl = Gate(), Gate()
    su = [asyncio.create_task(signup.run("hash", gs.job(i))) for i in range(4)]  # 1 running + 3 waiting = full
    await settle(lambda: gs.started == 1 and signup.waiting == 3)
    with pytest.raises(pw.PasswordHashingBusy) as ei:  # the fifth sign-up is refused ...
        await signup.run("hash", gs.job())
    assert ei.value.reason == "signup_queue_full"  # ... and says WHICH class refused it
    # a login is untouched: it runs immediately on its own pool, and its own queue is still empty
    lg = asyncio.create_task(login.run("verify", gl.job("login")))
    await settle(lambda: gl.started == 1)
    assert login.running == 1 and login.waiting == 0
    gl.release.set()
    assert await lg == "login"
    gs.release.set()
    assert sorted(await asyncio.gather(*su)) == [0, 1, 2, 3]


async def test_signup_burst_is_bounded_in_memory_and_in_time():
    """Never more than `workers` hashes run, however many sign-ups arrive; the surplus is refused, not queued."""
    signup = pw._Bulkhead(workers=1, max_queue=8, max_wait=5.0, reason_prefix="signup_")
    g = Gate()
    tasks = [asyncio.create_task(signup.run("hash", g.job(i))) for i in range(20)]
    await settle(lambda: g.started == 1 and signup.waiting == 8)
    await asyncio.sleep(0.05)
    assert g.peak == 1 and signup.running == 1 and signup.waiting == 8
    g.release.set()
    outcomes = await asyncio.gather(*tasks, return_exceptions=True)
    ok = [o for o in outcomes if not isinstance(o, Exception)]
    refused = [o for o in outcomes if isinstance(o, pw.PasswordHashingBusy)]
    assert len(ok) == 9 and len(refused) == 11 and len(ok) + len(refused) == 20  # 1 running + 8 queued: the constructor values above, not the production default
    assert g.peak == 1


async def test_process_gauges_are_the_sum_over_both_pools():
    login = pw._Bulkhead(workers=1, max_queue=1, max_wait=5.0)
    signup = pw._Bulkhead(workers=1, max_queue=1, max_wait=5.0, reason_prefix="signup_")
    g = Gate()
    tasks = [asyncio.create_task(login.run("verify", g.job())), asyncio.create_task(signup.run("hash", g.job()))]
    await settle(lambda: g.started == 2)
    assert pw._ACTIVE._value.get() >= 2  # both pools' running hashes are counted, not just the last writer's
    g.release.set()
    await asyncio.gather(*tasks)


async def test_prehash_hashes_for_a_new_identity_and_not_for_an_existing_one(monkeypatch):
    from contextlib import asynccontextmanager

    from app import service

    class _Res:
        def __init__(self, row):
            self._row = row

        def first(self):
            return self._row

    state = {"row": None, "hashed": [], "conn_open_during_hash": None, "open": 0}

    class _Conn:
        async def execute(self, *_a, **_k):
            return _Res(state["row"])

    class _Engine:
        @asynccontextmanager
        async def connect(self):
            state["open"] += 1
            try:
                yield _Conn()
            finally:
                state["open"] -= 1

    async def fake_hash(pw_):
        state["conn_open_during_hash"] = state["open"]  # must be 0: no pooled connection while hashing
        state["hashed"].append(pw_)
        return "HASH"

    monkeypatch.setattr(service, "engine", _Engine())
    monkeypatch.setattr(service, "hash_password_signup_async", fake_hash)
    monkeypatch.setattr(service, "cryptor", lambda: type("C", (), {"blind_index": staticmethod(lambda v: v.encode())})())

    assert await service.prehash_for_new_identity("new@example.com", "Secret-12345!") == "HASH"
    assert state["hashed"] == ["Secret-12345!"] and state["conn_open_during_hash"] == 0
    state["row"] = object()  # the identity exists: nothing is hashed (the transaction will verify instead)
    assert await service.prehash_for_new_identity("old@example.com", "Secret-12345!") is None
    assert state["hashed"] == ["Secret-12345!"]
