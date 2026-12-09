"""Argon2id password hashing with constant-time dummy verify.

── Why every public function here has an async twin ─────────────────────────
Argon2id is deliberately expensive: that slowness is the security property, and
raising the cost parameters is how you keep it ahead of the hardware an attacker
has. It is also, for the same reason, the single most CPU-expensive thing this
service does.

The route handlers are `async def`, and this service runs uvicorn with ONE
worker — one event loop per pod. A synchronous Argon2 call from a handler
therefore does not merely make that request slow, it blocks the event loop for
its entire duration, stalling every other request the pod is serving: health
probes, token refreshes, directory reads, all of them, queued behind a password
hash. Worse, the login endpoint is unauthenticated, so it hands anyone a way to
consume the pod's only core.

So the work is pushed to a thread. `asyncio.to_thread` is the right tool
precisely because Argon2 is CPU-bound C code that releases the GIL — the thread
genuinely runs in parallel rather than fighting the interpreter for it.

── The guard, and why it raises ─────────────────────────────────────────────
The synchronous functions REFUSE to run on an event loop. That is deliberate and
slightly unusual, so it is worth saying why: the failure this prevents is
invisible. A sync call from a handler is not a crash or an error, it is a pod
that quietly serves a fraction of the traffic it should, and no metric points at
the cause. Raising turns a silent, diffuse performance loss into an immediate,
obvious error at the one call site responsible.

The sync forms remain the API for anything genuinely off the loop — tests,
scripts, and the worker threads the async wrappers dispatch to.
"""
from __future__ import annotations

import asyncio
import re
import time
import weakref
from concurrent.futures import ThreadPoolExecutor
from typing import Callable, TypeVar

from argon2 import PasswordHasher
from argon2.exceptions import VerifyMismatchError, VerificationError, InvalidHashError

from prometheus_client import Counter, Gauge, Histogram

from ..config import settings

_T = TypeVar("_T")


def _build_hasher() -> PasswordHasher:
    """Argon2id hasher. Cost params are env-tunable (0 = argon2-cffi default) so a
    deployment can raise them as hardware allows without a code change. verify()
    transparently re-checks against whatever params a stored hash was made with,
    so raising these never breaks existing logins."""
    kw: dict[str, int] = {}
    if settings.argon2_time_cost > 0:
        kw["time_cost"] = settings.argon2_time_cost
    if settings.argon2_memory_kib > 0:
        kw["memory_cost"] = settings.argon2_memory_kib
    if settings.argon2_parallelism > 0:
        kw["parallelism"] = settings.argon2_parallelism
    return PasswordHasher(**kw)


_hasher = _build_hasher()

# Password policy (mirrored client-side in lib/password.ts): >= 10 chars with a
# letter, a digit AND a special character, and not on a small blocklist of
# passwords that pass the character-class check but top every breach corpus.
# The server is the source of truth — the client meter mirrors it for UX only.
MIN_PASSWORD_LENGTH = 10
_SPECIAL_RE = re.compile(r"""[!@#$%^&*()_+\-=\[\]{};':"\\|,.<>/?`~]""")
_LETTER_RE = re.compile(r"[A-Za-z]")
_DIGIT_RE = re.compile(r"[0-9]")
PASSWORD_POLICY_MESSAGE = (
    "Password must be at least 10 characters and include a letter, a number, "
    "and a special character."
)

# Lowercased exact-match blocklist: passwords that satisfy the class rule but are
# trivially guessable (top breach entries + obvious app-name variants). Kept small
# and embedded; a full breached-password (HIBP k-anonymity) check is a later add.
_COMMON_PASSWORDS = frozenset(
    {
        "password1!", "password1@", "password12!", "password123!", "password!1",
        "passw0rd!", "p@ssw0rd1", "p@ssword1!", "qwerty123!", "qwerty1234!",
        "welcome123!", "welcome1234", "admin12345!", "letmein123!", "iloveyou1!",
        "abc123456!", "changeme12!", "blisswork1!", "blisswork123", "trustno1!",
    }
)


def password_meets_policy(password: str) -> bool:
    pw = password or ""
    if len(pw) < MIN_PASSWORD_LENGTH:
        return False
    if not (_LETTER_RE.search(pw) and _DIGIT_RE.search(pw) and _SPECIAL_RE.search(pw)):
        return False
    return pw.lower() not in _COMMON_PASSWORDS

# Precomputed hash of a random secret, used to spend ~equal time on misses so
# login does not leak whether a user exists (enumeration defense).
_DUMMY_HASH = _hasher.hash("dummy-password-for-constant-time-verify")


def _refuse_on_event_loop(fn: str) -> None:
    """Raise if called from a coroutine. See the module docstring.

    `get_running_loop` raises RuntimeError when there is no loop, which is the
    ordinary case for a test, a script, or the worker thread that
    `asyncio.to_thread` dispatches to — so the check is a no-op everywhere it
    should be.
    """
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return
    raise RuntimeError(
        f"{fn}() was called on the event loop. Argon2 is CPU-bound and this "
        f"service runs one worker, so a synchronous call here blocks every "
        f"other request the pod is serving. Use {fn}_async() instead."
    )


def hash_password(password: str) -> str:
    _refuse_on_event_loop("hash_password")
    return _hasher.hash(password)


def verify_password(stored_hash: str, password: str) -> bool:
    _refuse_on_event_loop("verify_password")
    try:
        return _hasher.verify(stored_hash, password)
    except (VerifyMismatchError, VerificationError, InvalidHashError):
        return False


def dummy_verify() -> None:
    """Burn equivalent CPU when the user/org is not found."""
    _refuse_on_event_loop("dummy_verify")
    try:
        _hasher.verify(_DUMMY_HASH, "wrong-password")
    except (VerifyMismatchError, VerificationError, InvalidHashError):
        pass


# ── The bulkhead every async form goes through ──────────────────────────────
#
# Before this, the async forms used `asyncio.to_thread`, i.e. the process-wide DEFAULT executor with no
# bound on how many hashes were in flight. Measured: past ~8 logins/s per replica the executor filled with
# 64 MiB hashes, p95 went from 0.4 s to 11 s, and everything else that shares that executor or the event loop
# degraded with it - the cause of "a login surge starves unrelated endpoints".
#
# The bulkhead gives password hashing its own small thread pool and three bounds:
#   running  <= argon2_max_concurrent   (the pool size; also bounds memory: N x 64 MiB)
#   waiting  <= argon2_max_queue        (anything beyond is refused immediately)
#   a waiter waits at most argon2_queue_wait_s, then is refused
# A refusal raises PasswordHashingBusy, which the API turns into 503 + Retry-After. It is raised BEFORE any
# hash starts and carries no information about the credentials, so it is not an account oracle, and it never
# touches the failed-login counters (a surge must not lock accounts out).
#
# The Argon2 cost parameters are NOT touched here: each verify costs exactly what it did.

_OP_SECONDS = Histogram(
    "argon2_operation_seconds",
    "Wall time of one Argon2 hash/verify on the worker pool (excludes queue wait).",
    ["op"],
    buckets=(0.025, 0.05, 0.1, 0.15, 0.25, 0.4, 0.6, 1.0, 2.0, 5.0),
)
_QUEUE_WAIT_SECONDS = Histogram(
    "argon2_queue_wait_seconds",
    "Time an Argon2 operation waited for a worker before it started.",
    buckets=(0.001, 0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0),
)
_ACTIVE = Gauge("argon2_active_operations", "Argon2 operations currently running on the worker pool.", multiprocess_mode="livesum")
_QUEUED = Gauge("argon2_queue_depth", "Argon2 operations waiting for a worker.", multiprocess_mode="livesum")
_REJECTED = Counter(
    "argon2_admission_rejected_total",
    "Argon2 operations refused by the bulkhead.",
    ["reason"],  # queue_full | wait_timeout
)


class PasswordHashingBusy(Exception):
    """Hashing capacity is exhausted and the bounded queue is full (or the wait expired). Retryable."""

    retry_after = 1

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


class _Ticket:
    __slots__ = ("_b", "_held")

    def __init__(self, bulkhead: "_Bulkhead") -> None:
        self._b, self._held = bulkhead, True

    def release(self) -> None:
        if self._held:  # idempotent: a double release must not free someone else's place
            self._held = False
            self._b.admitted -= 1


_BULKHEADS: "weakref.WeakSet[_Bulkhead]" = weakref.WeakSet()


def _publish_gauges() -> None:
    """The two gauges describe the whole process, so they are the SUM over every bulkhead (login and signup pools
    would otherwise overwrite each other's value)."""
    _ACTIVE.set(sum(b.running for b in _BULKHEADS))
    _QUEUED.set(sum(b.waiting for b in _BULKHEADS))


class _Bulkhead:
    def __init__(self, workers: int, max_queue: int, max_wait: float, *, reason_prefix: str = "") -> None:
        # `reason_prefix` namespaces the refusal reasons of a secondary pool ("signup_queue_full") so that an
        # operator can tell WHICH admission class refused; the primary (login) pool keeps its original names.
        self._prefix = reason_prefix
        self.workers = max(1, workers)
        self.max_queue = max(0, max_queue)
        self.max_wait = max_wait
        self._pool = ThreadPoolExecutor(max_workers=self.workers, thread_name_prefix="argon2")
        self._sem: asyncio.Semaphore | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self.running = 0
        self.waiting = 0
        # Tickets handed out by `admit()` (see below). Plain int: only touched on the event loop.
        self.admitted = 0
        _BULKHEADS.add(self)

    @property
    def capacity(self) -> int:
        """Hashes that may be running or waiting at once."""
        return self.workers + self.max_queue

    def admit(self) -> "_Ticket":
        """Reserve one of ``capacity`` places BEFORE doing anything expensive for a password check.

        The hash itself is bounded by ``run()``, but a login takes a pooled DB connection first and only
        then reaches the hash. Without an earlier gate, every login in a surge sits on that connection
        (or queues for one, up to the pool timeout) and the other endpoints, which need the same pool,
        queue behind them. A ticket is taken before the connection, so a request with no place is refused
        at once, holding nothing. Release it (``ticket.release()``) when the request is done.
        """
        if self.admitted >= self.capacity:
            _REJECTED.labels(self._prefix + "queue_full").inc()
            raise PasswordHashingBusy(self._prefix + "queue_full")
        self.admitted += 1
        return _Ticket(self)

    def _semaphore(self) -> asyncio.Semaphore:
        loop = asyncio.get_running_loop()
        if self._sem is None or self._loop is not loop:  # first use, or a new loop (tests)
            self._sem, self._loop = asyncio.Semaphore(self.workers), loop
            self.running = self.waiting = 0
        return self._sem

    async def run(self, op: str, fn: Callable[[], _T]) -> _T:
        sem = self._semaphore()
        if sem.locked() and self.waiting >= self.max_queue:
            _REJECTED.labels(self._prefix + "queue_full").inc()
            raise PasswordHashingBusy(self._prefix + "queue_full")
        queued_at = time.monotonic()
        self.waiting += 1
        _publish_gauges()
        try:
            try:
                await asyncio.wait_for(sem.acquire(), self.max_wait)
            except asyncio.TimeoutError:
                _REJECTED.labels(self._prefix + "wait_timeout").inc()
                raise PasswordHashingBusy(self._prefix + "wait_timeout") from None
        finally:
            self.waiting -= 1
            _publish_gauges()
        _QUEUE_WAIT_SECONDS.observe(time.monotonic() - queued_at)

        loop = asyncio.get_running_loop()
        self.running += 1
        _publish_gauges()

        def timed() -> _T:
            t0 = time.monotonic()
            try:
                return fn()
            finally:
                _OP_SECONDS.labels(op).observe(time.monotonic() - t0)

        try:
            cf = self._pool.submit(timed)
        except BaseException:
            self.running -= 1
            _publish_gauges()
            sem.release()
            raise

        def _finished(_f) -> None:
            # Runs on the worker thread when the hash really ends. The permit is returned HERE, not when
            # the awaiting request finishes, so a client that disconnects mid-hash cannot let more than
            # `workers` hashes run at once.
            def _release() -> None:
                self.running -= 1
                _publish_gauges()
                sem.release()

            try:
                loop.call_soon_threadsafe(_release)
            except RuntimeError:  # loop closed during shutdown
                pass

        cf.add_done_callback(_finished)
        return await asyncio.wrap_future(cf)


_bulkhead = _Bulkhead(settings.argon2_max_concurrent, settings.argon2_max_queue, settings.argon2_queue_wait_s)

# A SEPARATE admission class for workspace creation (`POST /auth/orgs`). It has its own hash thread(s) and its own
# bounded queue, so (a) a burst of sign-ups cannot take the login pool's threads or queue places and (b) logins
# cannot refuse a sign-up. It is bounded exactly like the login pool - running <= workers, waiting <= max_queue,
# a waiter is refused after `max_wait` - so it is NOT an unbounded queue; it is a second, smaller bulkhead.
# Callers must hash BEFORE they hold a database connection (see routes.auth.create_org); otherwise a deeper queue
# would just be a deeper pile of pooled connections.
_signup_bulkhead = _Bulkhead(
    settings.argon2_signup_max_concurrent,
    settings.argon2_signup_max_queue,
    settings.argon2_signup_queue_wait_s,
    reason_prefix="signup_",
)


async def password_hashing_admission():
    """FastAPI dependency for endpoints whose handler holds a DB connection across a password check.

    ``dependencies=[Depends(password_hashing_admission)]`` takes a place before the handler (and so before
    its pooled connection) and gives it back when the request ends, however it ends.
    """
    ticket = _bulkhead.admit()
    try:
        yield
    finally:
        ticket.release()


# ── Async forms: what request handlers use ───────────────────────────────────
#
# Named distinctly rather than shadowing the sync versions, and that choice is
# load-bearing. If `verify_password` were simply made async, a call site that
# lost its `await` would return a coroutine object — which is TRUTHY — so
# `if not verify_password(...)` would silently evaluate to False and accept any
# password. A separate name means a missed conversion keeps the old blocking
# behaviour and trips the guard above, which is loud and harmless, rather than
# opening an authentication bypass.


async def hash_password_async(password: str) -> str:
    return await _bulkhead.run("hash", lambda: _hasher.hash(password))


async def hash_password_signup_async(password: str) -> str:
    """Hash for a NEW workspace owner on the sign-up bulkhead (own thread, own bounded queue)."""
    return await _signup_bulkhead.run("hash", lambda: _hasher.hash(password))


async def verify_password_async(stored_hash: str, password: str) -> bool:
    def _verify() -> bool:
        try:
            return _hasher.verify(stored_hash, password)
        except (VerifyMismatchError, VerificationError, InvalidHashError):
            return False

    return await _bulkhead.run("verify", _verify)


async def dummy_verify_async() -> None:
    """Burn equivalent CPU when the user/org is not found.

    Offloaded like the others: this exists to make a miss cost the same as a hit,
    so running it on the loop while the hit runs on a thread would defeat the
    point twice over — it would block, AND the timings would no longer match.
    """

    def _burn() -> None:
        try:
            _hasher.verify(_DUMMY_HASH, "wrong-password")
        except (VerifyMismatchError, VerificationError, InvalidHashError):
            pass

    await _bulkhead.run("dummy_verify", _burn)
