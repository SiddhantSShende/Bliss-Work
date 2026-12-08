"""Application-layer at-rest column encryption (server-readable, transparent).

The service holds the keys and decrypts in-process, so search / previews /
notifications / offline-email all keep working — this is NOT client-side E2E.

Design (see the security plan):
  * AES-256-GCM with a random 96-bit nonce per encryption; AAD = org_id (a row
    copied into another org won't decrypt).
  * Envelope encryption: a per-ORG 32-byte Data Encryption Key (DEK), wrapped by
    a Key Encryption Key (KEK) and stored (wrapped) in the per-service `org_keys`
    table. Per-org DEKs enable crypto-shredding (delete the row -> unreadable).
  * Self-describing ciphertext: ``0x01 || key_version(uint16 BE) || nonce(12) ||
    AES-GCM(ct||tag)``. Embedding key_version makes DEK rotation lazy.
  * KEK provider is pluggable: DEV derives the KEK from a passphrase via Argon2id
    (honoring "use Argon2" as the KDF — Argon2 is not a cipher); PROD uses a
    KMS/Vault interface.
  * Blind index: ``HMAC-SHA256(static_key, lower(strip(value)))`` for equality
    lookup on encrypted columns (e.g. login by email) — matches citext semantics.

Shared across every Python service that encrypts columns at rest (``auth-svc``,
``task-svc``, ``integrations-svc``, ``telemetry-svc``) as a local package — see
``pyproject.toml`` in this directory — rather than copied. Each service keeps
its OWN ``org_keys`` table and its OWN DEKs: this package is the shared
algorithm, not shared key material or shared ciphertext. messaging-svc (Go)
implements the same on-disk format independently in
``services/messaging-svc/internal/crypto``.
"""
from __future__ import annotations

import asyncio
import base64
import hashlib
import hmac
import os
import struct
import time
import weakref
from typing import Mapping, Protocol

from argon2.low_level import Type, hash_secret_raw
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from prometheus_client import Counter, Histogram
from sqlalchemy import event, text
from sqlalchemy.ext.asyncio import AsyncConnection
from sqlalchemy.orm import Session

# DEK cache hit/miss metrics (Phase 5.6) — see
# services/messaging-svc/internal/crypto/metrics.go for the Go sibling;
# same names, same semantics, same single "outcome" label (hit/miss). No
# org_id/user_id/version label on any of these: org_id is unbounded and
# ever-growing, and Prometheus's own job/instance labels already distinguish
# which service process a sample came from, so there is no "service" label
# either. Only _current_dek/_dek_for_version are instrumented — the two
# functions a cache miss can ever originate from — mirroring exactly which
# two functions metrics.go instruments on the Go side.
_DEK_CACHE_HITS_TOTAL = Counter(
    "dek_cache_hits_total",
    "DEK cache lookups resolved from the in-process cache, with no org_keys read or KEK unwrap.",
)
_DEK_CACHE_MISSES_TOTAL = Counter(
    "dek_cache_misses_total",
    "DEK cache lookups that required an org_keys read and a KEK unwrap.",
)
_DEK_CACHE_LOOKUP_DURATION = Histogram(
    "dek_cache_lookup_duration_seconds",
    "Time spent resolving one DEK (_current_dek or _dek_for_version), from entry to a usable key. "
    "outcome=hit: dict lookup only. outcome=miss: includes the org_keys read and KEK unwrap.",
    ["outcome"],
    buckets=(.0001, .00025, .0005, .001, .0025, .005, .01, .025, .05, .1, .25, .5, 1, 2.5, 5, 10),
)


# Pre-bound children: `.labels(outcome=...)` builds and hashes a label tuple on every call, and this runs once
# per decrypted field (profiled at ~11% of /auth/directory CPU with the per-call form).
_LOOKUP_DURATION_BY_OUTCOME = {
    "hit": _DEK_CACHE_LOOKUP_DURATION.labels(outcome="hit"),
    "miss": _DEK_CACHE_LOOKUP_DURATION.labels(outcome="miss"),
}


def _record_cache_lookup(hit: bool, start: float) -> None:
    """Record one _current_dek/_dek_for_version call. Called unconditionally
    — including on the exception path (see both call sites' try/finally) —
    so lookup duration still reflects a failed miss rather than silently
    excluding it. Mirrors Go's recordCacheLookup exactly."""
    (_DEK_CACHE_HITS_TOTAL if hit else _DEK_CACHE_MISSES_TOTAL).inc()
    _LOOKUP_DURATION_BY_OUTCOME["hit" if hit else "miss"].observe(time.monotonic() - start)


_FMT_V1 = 0x01
_NONCE_LEN = 12
_HEADER = struct.Struct(">BH")  # format byte + key_version (uint16 BE)

# Argon2id KDF parameters for the DEV master KEK. Pinned (and mirrored in the Go
# services) so a passphrase deterministically yields the same KEK across restarts
# and languages. DEV/TEST only — prod wraps DEKs via KMS/Vault.
_KDF_TIME_COST = 3
_KDF_MEMORY_KIB = 64 * 1024  # 64 MiB
_KDF_PARALLELISM = 4
_KDF_LEN = 32


class CryptoError(Exception):
    """Raised on a decrypt/unwrap failure (fail closed — never return plaintext)."""


# ── KEK providers ────────────────────────────────────────────────────────────
class KEKProvider(Protocol):
    """Wraps/unwraps a per-org DEK. ``version`` lets the KEK itself rotate.

    ``blocking`` declares whether wrap/unwrap perform NETWORK I/O. It exists so
    the Cryptor can push a provider that does off the event loop — see
    ``Cryptor._wrap``/``_unwrap``. Getting it wrong in the False direction
    stalls every request the pod is serving; in the True direction it costs a
    pointless thread hop, so the safe default for a new provider is True.
    """

    blocking: bool

    def wrap(self, org_id: str, dek: bytes) -> tuple[bytes, int]: ...
    def unwrap(self, org_id: str, wrapped: bytes, version: int) -> bytes: ...


class DevKEKProvider:
    """Local/dev KEK: a single master key derived from a passphrase via Argon2id.

    The wrapped DEK is ``nonce(12) || AES-256-GCM(dek)`` under the master KEK, with
    AAD = org_id. NOT for production — prod uses KMSKEKProvider.
    """

    # Pure CPU: an AES-GCM operation on 32 bytes, measured in microseconds. It
    # would cost more to hand to a thread than to run inline.
    blocking = False

    def __init__(self, passphrase: str, salt: bytes, version: int = 1) -> None:
        if not passphrase or len(salt) < 16:
            raise CryptoError("DATA_MASTER_PASSPHRASE/SALT not configured")
        self._kek = hash_secret_raw(
            passphrase.encode("utf-8"),
            salt,
            time_cost=_KDF_TIME_COST,
            memory_cost=_KDF_MEMORY_KIB,
            parallelism=_KDF_PARALLELISM,
            hash_len=_KDF_LEN,
            type=Type.ID,
        )
        self._version = version

    def wrap(self, org_id: str, dek: bytes) -> tuple[bytes, int]:
        nonce = os.urandom(_NONCE_LEN)
        ct = AESGCM(self._kek).encrypt(nonce, dek, org_id.encode("utf-8"))
        return nonce + ct, self._version

    def unwrap(self, org_id: str, wrapped: bytes, version: int) -> bytes:
        try:
            nonce, ct = wrapped[:_NONCE_LEN], wrapped[_NONCE_LEN:]
            return AESGCM(self._kek).decrypt(nonce, ct, org_id.encode("utf-8"))
        except Exception as exc:  # noqa: BLE001 — fail closed
            raise CryptoError("DEK unwrap failed") from exc


class KMSKEKProvider:
    """Production KEK via an external KMS. Backend ``vault-transit`` is WIRED
    (HashiCorp Vault Transit secrets engine — the master key never leaves Vault);
    ``aws-kms``/``gcp-kms`` raise NotImplemented until wired.

    The wrapped DEK we store is Vault's self-describing ``vault:vN:...`` ciphertext
    string, so a Vault-side KEK rotation is transparent on decrypt.

    The HTTP call is synchronous, and the per-org DEK cache means it runs only on
    a cache miss / rotation rather than per query — but "rare" is not "safe" on a
    single-worker event loop. A pod serving many orgs misses regularly, and a
    Vault that is merely SLOW then blocks the loop for up to the timeout on each
    miss, stalling every unrelated request the pod is handling. That is why
    ``blocking`` is set and the Cryptor dispatches these to a thread.
    """

    def __init__(
        self,
        backend: str,
        key_id: str,
        vault_addr: str = "",
        vault_token: str = "",
        version: int = 1,
    ) -> None:
        if not key_id:
            raise CryptoError("DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms")
        if backend != "vault-transit":
            raise CryptoError(
                f"KMS backend {backend!r} not wired — use vault-transit "
                "(or implement aws-kms/gcp-kms)"
            )
        if not vault_addr or not vault_token:
            raise CryptoError("VAULT_ADDR and VAULT_TOKEN are required for vault-transit")
        self._key = key_id
        self._addr = vault_addr.rstrip("/")
        self._token = vault_token
        self._version = version

    # Network I/O. The Cryptor runs wrap/unwrap on a worker thread because of
    # this flag; see Cryptor._unwrap for why that matters more than it looks.
    blocking = True

    def _client(self):
        """One pooled client for the process, built on first use.

        `httpx.post` (the module-level helper) opens a NEW connection, does a
        TLS handshake and closes it, every single call. Against Vault that is
        an extra round trip plus a handshake on the path that a DEK cache miss
        already makes a user wait for. A shared Client keeps the connection
        alive between calls.

        Built lazily and cached on the instance: importing httpx at module
        scope would load it for every deployment, and only the KMS path needs
        it. `httpx.Client` is thread-safe, which is the precondition for
        handing it to `asyncio.to_thread` from several requests at once.
        """
        client = getattr(self, "_http", None)
        if client is None:
            import httpx  # lazy: only imported when KMS is actually selected

            client = httpx.Client(
                timeout=5.0,
                # Small: this is only touched on a DEK cache miss, and an
                # unbounded pool against a KEK service is a way to turn a Vault
                # slowdown into a connection storm.
                limits=httpx.Limits(max_connections=10, max_keepalive_connections=5),
            )
            self._http = client
        return client

    def _transit(self, op: str, payload: dict) -> dict:
        """One Vault Transit call. SYNCHRONOUS BY DESIGN — see the class note.

        This must only ever be reached from a worker thread (Cryptor dispatches
        via asyncio.to_thread when `blocking` is set). Calling it directly from
        a coroutine blocks the event loop for up to the 5s timeout, which on a
        one-worker uvicorn stalls every other in-flight request on the pod —
        turning a slow Vault into a total outage of unrelated traffic.
        """
        try:
            resp = self._client().post(
                f"{self._addr}/v1/transit/{op}/{self._key}",
                json=payload,
                headers={"X-Vault-Token": self._token},
            )
            resp.raise_for_status()
            return resp.json()["data"]
        except Exception as exc:  # noqa: BLE001 — fail closed; never leak token/DEK
            raise CryptoError(f"vault transit/{op} failed") from exc

    def wrap(self, org_id: str, dek: bytes) -> tuple[bytes, int]:
        data = self._transit("encrypt", {"plaintext": base64.b64encode(dek).decode("ascii")})
        return data["ciphertext"].encode("utf-8"), self._version

    def unwrap(self, org_id: str, wrapped: bytes, version: int) -> bytes:
        data = self._transit("decrypt", {"ciphertext": bytes(wrapped).decode("utf-8")})
        return base64.b64decode(data["plaintext"])


# ── Cryptor ──────────────────────────────────────────────────────────────────
def _transaction_of(conn):
    """The SQLAlchemy object whose commit/rollback events say how the caller's
    transaction ended: the sync Session behind an AsyncSession, or the sync
    Connection behind an AsyncConnection. None when `conn` is neither."""
    return getattr(conn, "sync_session", None) or getattr(conn, "sync_connection", None)


class Cryptor:
    """Transparent column encryptor. Methods take the active DB ``conn`` so the
    per-org DEK can be loaded/created from ``org_keys`` (cached after first use).
    """

    def __init__(self, kek: KEKProvider, blind_index_key: bytes, cache_ttl: float = 300.0) -> None:
        if len(blind_index_key) < 32:
            raise CryptoError("DATA_BLIND_INDEX_KEY must be >= 32 bytes")
        self._kek = kek
        self._bidx_key = blind_index_key
        self._ttl = cache_ttl
        self._dek_cache: dict[tuple[str, int], tuple[bytes, float]] = {}
        self._current: dict[str, tuple[bytes, int, float]] = {}  # org -> (dek, version, expiry)
        self._locks: dict[str, asyncio.Lock] = {}
        # A DEK generated inside a caller's transaction that has not ended yet:
        # org -> (weakref to that transaction's SQLAlchemy object, dek, version).
        # See _keep_until_commit.
        self._provisional: dict[str, tuple[weakref.ref, bytes, int]] = {}

    # blind index is pure (no DB / no DEK) so it's usable pre-org-context (login).
    def blind_index(self, value: str) -> bytes:
        norm = value.strip().lower().encode("utf-8")
        return hmac.new(self._bidx_key, norm, hashlib.sha256).digest()

    # ── Keeping KEK I/O off the event loop ───────────────────────────────────
    #
    # These services run ONE uvicorn worker, so there is one event loop per pod.
    # A synchronous HTTP call from a coroutine does not merely make that request
    # slow — it stalls every other in-flight request on the pod: health probes,
    # token refreshes, unrelated reads, all of them queued behind a Vault round
    # trip. If Vault is slow rather than down, each DEK cache miss blocks for up
    # to the 5s timeout, which is enough to make a pod serve nothing at all. A
    # degraded dependency becomes a total outage of unrelated traffic.
    #
    # `asyncio.to_thread` is the same tool the Argon2 hashing already uses, for
    # the same reason and with the same shape. The dispatch is conditional on
    # the provider declaring `blocking`, so the dev provider — a microsecond of
    # AES-GCM — stays inline rather than paying a thread hop it does not need.
    #
    # LATENT UNTIL KMS IS TURNED ON: DATA_KEK_PROVIDER defaults to `dev`, so
    # this path does not run today. It is fixed now precisely because it would
    # otherwise be discovered by enabling KMS in production.

    async def _wrap(self, org_id: str, dek: bytes) -> tuple[bytes, int]:
        if getattr(self._kek, "blocking", True):
            return await asyncio.to_thread(self._kek.wrap, org_id, dek)
        return self._kek.wrap(org_id, dek)

    async def _unwrap(self, org_id: str, wrapped: bytes, version: int) -> bytes:
        if getattr(self._kek, "blocking", True):
            return await asyncio.to_thread(self._kek.unwrap, org_id, wrapped, version)
        return self._kek.unwrap(org_id, wrapped, version)

    async def encrypt(self, conn: AsyncConnection, org_id: str, plaintext: str | None) -> bytes | None:
        if plaintext is None:
            return None
        dek, version = await self._current_dek(conn, org_id)
        # The header stores key_version in two bytes (see _HEADER). A version
        # outside 0..65535 would make struct.pack raise a bare struct.error
        # below instead of our own fail-closed CryptoError, and -- worse --
        # a version that silently wrapped would stamp the WRONG version into
        # the ciphertext, so a later decrypt would reach for a key that never
        # encrypted it. Unreachable today (version is always a small int from
        # _current_dek/_generate_dek/rotate_dek), kept explicit for the same
        # reason crypto.go's Encrypt() already checks this (see its comment).
        if not 0 <= version <= 0xFFFF:
            raise CryptoError(f"key version {version} does not fit the ciphertext header")
        nonce = os.urandom(_NONCE_LEN)
        ct = AESGCM(dek).encrypt(nonce, plaintext.encode("utf-8"), org_id.encode("utf-8"))
        return _HEADER.pack(_FMT_V1, version) + nonce + ct

    async def decrypt(self, conn: AsyncConnection, org_id: str, blob: bytes | None) -> str | None:
        if blob is None:
            return None
        if isinstance(blob, memoryview):
            blob = bytes(blob)
        if len(blob) < _HEADER.size + _NONCE_LEN:
            raise CryptoError("ciphertext too short")
        fmt, version = _HEADER.unpack(blob[: _HEADER.size])
        if fmt != _FMT_V1:
            raise CryptoError(f"unknown ciphertext format {fmt}")
        nonce = blob[_HEADER.size : _HEADER.size + _NONCE_LEN]
        ct = blob[_HEADER.size + _NONCE_LEN :]
        dek = await self._dek_for_version(conn, org_id, version)
        try:
            return AESGCM(dek).decrypt(nonce, ct, org_id.encode("utf-8")).decode("utf-8")
        except Exception as exc:  # noqa: BLE001 — fail closed
            raise CryptoError("decrypt failed") from exc

    # ── Batch decrypt (no per-item event-loop suspension) ───────────────────
    #
    # decrypt() awaits _dek_for_version() on every call, but on a warm cache
    # that await never actually suspends (a dict lookup, returned immediately)
    # — so a caller decrypting N rows in a `for` loop runs N calls back-to-back
    # with no opportunity for the event loop to interleave any OTHER pending
    # coroutine for the whole duration. On a single-uvicorn-worker service (the
    # default here — see services/task-svc/app/routes/tasks_read.py, which
    # decrypts up to 100 fields per /tasks/inbox request) that means one
    # request's decrypt loop blocks every other in-flight request on the pod.
    #
    # These two methods split decrypt() into its two genuinely different parts:
    # the DB-touching part (peek_version + warm_dek_versions, needs `conn`,
    # already-cached after the first call per org) and the pure-CPU part
    # (decrypt_batch_cached, no `conn`, no `await`, safe to run in exactly ONE
    # `asyncio.to_thread` hop for a whole batch instead of one hop per item).
    # Callers release their DB connection between the two steps — see
    # tasks_read.py for the intended shape.
    def peek_version(self, blob: bytes | None) -> int | None:
        """Read the key_version embedded in a ciphertext's header without
        decrypting it. None for a null blob. Used to know which DEK versions a
        batch needs before warming them — see warm_dek_versions."""
        if blob is None:
            return None
        if isinstance(blob, memoryview):
            blob = bytes(blob)
        if len(blob) < _HEADER.size + _NONCE_LEN:
            raise CryptoError("ciphertext too short")
        fmt, version = _HEADER.unpack(blob[: _HEADER.size])
        if fmt != _FMT_V1:
            raise CryptoError(f"unknown ciphertext format {fmt}")
        return version

    async def warm_dek_versions(
        self, conn: AsyncConnection, org_id: str, versions: set[int]
    ) -> dict[int, bytes]:
        """Ensure every DEK version in `versions` is in the in-process cache
        (fetching + unwrapping from org_keys for whichever aren't). Call this
        BEFORE releasing `conn` if you intend to call decrypt_batch_cached
        afterward — that method never touches the database and requires every
        version it sees to already be warm.

        Returns the resolved ``{version: dek}``. Pass it to ``decrypt_batch_cached(deks=...)``: the cache
        entries carry a TTL and the batch decrypt runs later, on a worker thread, so under load an entry
        could expire in that gap and fail an otherwise good request with "DEK ... is not warm". Decrypting
        with the keys resolved here removes that race instead of narrowing it."""
        return {version: await self._dek_for_version(conn, org_id, version) for version in versions}

    def decrypt_batch_cached(
        self,
        org_id: str,
        blobs: list[bytes | None],
        deks: Mapping[int, bytes] | None = None,
    ) -> list[str | None]:
        """Synchronous, connection-free batch decrypt for one org. Every DEK
        version referenced by `blobs` MUST already be warm (see
        warm_dek_versions) — this fails closed with CryptoError on a cache miss
        rather than reaching for the database, since the point of splitting
        this out from decrypt() is to run with no open connection at all.

        Preserves decrypt()'s exact format, key selection (per-blob embedded
        version, so a batch spanning a DEK rotation still resolves each blob
        against its own version), AAD, error type, and plaintext encoding —
        this is the same per-item logic, just without the per-item `await`.
        Designed to be called via `asyncio.to_thread` ONCE for a whole batch
        (see class docstring above), not once per item.

        ``deks`` is the mapping returned by ``warm_dek_versions``; when given, a version found in it is
        used directly and the shared cache (and its TTL) is not consulted for that version.
        """
        out: list[str | None] = [None] * len(blobs)
        now = time.monotonic()
        for i, blob in enumerate(blobs):
            if blob is None:
                continue
            if isinstance(blob, memoryview):
                blob = bytes(blob)
            if len(blob) < _HEADER.size + _NONCE_LEN:
                raise CryptoError("ciphertext too short")
            fmt, version = _HEADER.unpack(blob[: _HEADER.size])
            if fmt != _FMT_V1:
                raise CryptoError(f"unknown ciphertext format {fmt}")
            key = deks.get(version) if deks is not None else None
            if key is None:
                hit = self._dek_cache.get((org_id, version))
                if hit is None or hit[1] <= now:
                    raise CryptoError(
                        f"decrypt_batch_cached: DEK for org {org_id} version {version} "
                        "is not warm — call warm_dek_versions() first while a "
                        "connection is still open"
                    )
                key = hit[0]
            nonce = blob[_HEADER.size : _HEADER.size + _NONCE_LEN]
            ct = blob[_HEADER.size + _NONCE_LEN :]
            try:
                out[i] = AESGCM(key).decrypt(nonce, ct, org_id.encode("utf-8")).decode("utf-8")
            except Exception as exc:  # noqa: BLE001 — fail closed
                raise CryptoError("decrypt failed") from exc
        return out

    # ── DEK management (org_keys) ────────────────────────────────────────────
    def _lock(self, org_id: str) -> asyncio.Lock:
        lk = self._locks.get(org_id)
        if lk is None:
            lk = self._locks[org_id] = asyncio.Lock()
        return lk

    async def _current_dek(self, conn: AsyncConnection, org_id: str) -> tuple[bytes, int]:
        lookup_start = time.monotonic()
        now = lookup_start
        cached = self._current.get(org_id)
        if cached and cached[2] > now:
            _record_cache_lookup(True, lookup_start)
            return cached[0], cached[1]
        # A key THIS transaction created a moment ago (the title, then the
        # description, of an org's first write) is not committed, so it is not in
        # the caches — see _keep_until_commit. No org_keys read or Unwrap happens
        # on this path either, so it counts as a hit for this metric too.
        provisional = self._provisional_for(conn, org_id)
        if provisional is not None:
            _record_cache_lookup(True, lookup_start)
            return provisional
        async with self._lock(org_id):  # single-flight: avoid a cold-cache stampede
            cached = self._current.get(org_id)
            if cached and cached[2] > time.monotonic():
                _record_cache_lookup(True, lookup_start)
                return cached[0], cached[1]
            # Genuine miss from here: recorded in `finally` so the duration
            # covers the org_keys read + Unwrap regardless of which return
            # below fires, and still records a failed attempt on exception.
            try:
                row = (
                    await conn.execute(
                        text(
                            "SELECT key_version, wrapped_dek FROM org_keys "
                            "WHERE org_id = :o AND retired_at IS NULL "
                            "ORDER BY key_version DESC LIMIT 1"
                        ),
                        {"o": org_id},
                    )
                ).first()
                if row is None:
                    dek, version = await self._generate_dek(conn, org_id)
                    self._keep_until_commit(conn, org_id, dek, version)
                    return dek, version
                version = int(row.key_version)
                dek = await self._unwrap(org_id, bytes(row.wrapped_dek), version)
                expiry = time.monotonic() + self._ttl
                self._current[org_id] = (dek, version, expiry)
                self._dek_cache[(org_id, version)] = (dek, expiry)
                return dek, version
            finally:
                _record_cache_lookup(False, lookup_start)

    async def _dek_for_version(self, conn: AsyncConnection, org_id: str, version: int) -> bytes:
        lookup_start = time.monotonic()
        hit = self._dek_cache.get((org_id, version))
        if hit and hit[1] > lookup_start:
            _record_cache_lookup(True, lookup_start)
            return hit[0]
        provisional = self._provisional_for(conn, org_id, version)
        if provisional is not None:
            _record_cache_lookup(True, lookup_start)
            return provisional[0]
        # Genuine miss from here: see _current_dek's identical comment above.
        try:
            row = (
                await conn.execute(
                    text("SELECT wrapped_dek FROM org_keys WHERE org_id = :o AND key_version = :v"),
                    {"o": org_id, "v": version},
                )
            ).first()
            if row is None:
                raise CryptoError(f"no DEK for org {org_id} version {version} (crypto-shredded?)")
            dek = await self._unwrap(org_id, bytes(row.wrapped_dek), version)
            self._dek_cache[(org_id, version)] = (dek, time.monotonic() + self._ttl)
            return dek
        finally:
            _record_cache_lookup(False, lookup_start)

    def _provisional_for(self, conn, org_id: str, version: int | None = None) -> tuple[bytes, int] | None:
        """The key this very transaction generated and has not yet committed."""
        held = self._provisional.get(org_id)
        owner = _transaction_of(conn)
        if held is None or owner is None or held[0]() is not owner:
            return None
        if version is not None and held[2] != version:
            return None
        return held[1], held[2]

    def _keep_until_commit(self, conn, org_id: str, dek: bytes, version: int) -> None:
        """Hold a DEK this call just generated until the caller's transaction ends.

        The `org_keys` row it goes with is written inside that transaction. Caching
        the key at once (as this used to) meant a rollback removed the row but not
        the key: for the next few minutes every write for the org was encrypted
        under a key that existed nowhere in the database — no row was ever inserted
        for it — and once the cache expired, or another pod read it, that ciphertext
        could not be decrypted. So the key is cached only on COMMIT, and dropped on
        rollback; until then it serves only the transaction that created it.

        When `conn` gives no way to observe how its transaction ends, the key is not
        cached at all: the next call finds the committed row, or creates a new one.

        Safe to call more than once for the same org within ONE transaction (e.g.
        a brand-new org's first `encrypt()` — `_generate_dek` — immediately
        followed by an explicit `rotate_dek` on that same connection): each call
        registers its OWN `settle`, and SQLAlchemy dispatches same-event
        listeners in registration order, so on commit the LAST call's `settle`
        — the most recent generation — runs last and is what `_current[org_id]`
        ends up holding. Earlier calls' `_dek_cache[(org_id, version)]` entries
        are keyed by their own version and are unaffected by a later call, so
        every version generated in the transaction is still independently
        cached once committed.
        """
        owner = _transaction_of(conn)
        if owner is None:
            return
        self._provisional[org_id] = (weakref.ref(owner), dek, version)
        commit_event, rollback_event = (
            ("after_commit", "after_rollback") if isinstance(owner, Session) else ("commit", "rollback")
        )
        settled = False

        def settle(committed: bool) -> None:
            # Whichever of commit/rollback fires first wins; the other listener,
            # if it ever runs (a Session can outlive one transaction), is a no-op.
            nonlocal settled
            if settled:
                return
            settled = True
            held = self._provisional.get(org_id)
            if held is not None and held[0]() is owner:
                del self._provisional[org_id]
            if committed:
                expiry = time.monotonic() + self._ttl
                self._current[org_id] = (dek, version, expiry)
                self._dek_cache[(org_id, version)] = (dek, expiry)

        # once=True, not event.remove() from inside the callback: SQLAlchemy
        # iterates its listener deque while dispatching, and removing one there
        # raises "deque mutated during iteration". The listeners die with `owner`.
        event.listen(owner, commit_event, lambda *_a: settle(True), once=True)
        event.listen(owner, rollback_event, lambda *_a: settle(False), once=True)

    async def _generate_dek(self, conn: AsyncConnection, org_id: str) -> tuple[bytes, int]:
        """Create an org's FIRST DEK (key_version 1). Only reached from
        `_current_dek` when no non-retired row exists yet for the org.

        Takes the SAME `pg_advisory_xact_lock` key `rotate_dek` uses (see that
        method's docstring). Without it, this path and `rotate_dek`'s own
        bootstrap case (an explicit rotate of an org that has never had a key —
        `cur is None` there too) can run on two different replicas at the same
        moment: both see "no key yet" and both try to write key_version=1.
        This path's `ON CONFLICT DO NOTHING` makes IT safe either way, but
        `rotate_dek`'s INSERT is a plain INSERT (deliberately — a real
        rotation must error, not silently no-op, if its computed version
        already exists), so an unlocked race between the two would surface as
        an uncaught IntegrityError there. Taking the lock here serializes the
        two across replicas; within ONE replica they are already mutually
        exclusive because `_current_dek` and `rotate_dek` share this org's
        single `asyncio.Lock` (see `_lock`) before either reaches here.
        """
        await conn.execute(
            text("SELECT pg_advisory_xact_lock(hashtext(:k))"),
            {"k": f"org_dek_rotate:{org_id}"},
        )
        dek = os.urandom(32)
        version = 1
        wrapped, _kek_ver = await self._wrap(org_id, dek)
        await conn.execute(
            text(
                "INSERT INTO org_keys (org_id, key_version, wrapped_dek) "
                "VALUES (:o, :v, :w) ON CONFLICT (org_id, key_version) DO NOTHING"
            ),
            {"o": org_id, "v": version, "w": wrapped},
        )
        # Re-read to win any race: another tx may have inserted the canonical row.
        row = (
            await conn.execute(
                text("SELECT key_version, wrapped_dek FROM org_keys WHERE org_id = :o AND key_version = :v"),
                {"o": org_id, "v": version},
            )
        ).first()
        if row is None:
            return dek, version  # our INSERT is in-flight in this same tx
        return await self._unwrap(org_id, bytes(row.wrapped_dek), int(row.key_version)), int(row.key_version)

    async def rotate_dek(self, conn: AsyncConnection, org_id: str) -> tuple[int, int]:
        """Rotate the org's DEK: create a new generation and retire the current one.
        Rotation is LAZY — existing ciphertext keeps decrypting via its embedded
        key_version (old DEK rows are retained, just marked retired); only NEW writes
        use the new DEK. Returns (old_version, new_version).

        ``self._lock(org_id)`` is an ``asyncio.Lock`` — process-local. It avoids
        redundant work when two coroutines on the SAME pod race, but two
        replicas each hold their own instance of it, so it does nothing to stop
        pod A and pod B from both reading "current version 3" and both computing
        new_version = 4, then colliding on org_keys' (org_id, key_version)
        primary key. The correctness boundary is `pg_advisory_xact_lock`: a
        transaction-scoped, Postgres-side lock keyed by org_id, same idiom as
        `members_service._lock_org_admins` / `admin/exemptions.py`'s
        same-key serialization. It is held for the lifetime of THIS transaction
        (released automatically on commit, rollback, or connection loss — never
        leaked) and is cross-process/cross-replica because it lives in Postgres,
        not in either pod. Acquiring it BEFORE re-reading the current/max
        version closes the race: whichever transaction gets the lock first sees
        the true latest state, and the loser blocks until the winner's
        transaction has ended, then re-reads and proceeds from the winner's
        result rather than its own stale snapshot.

        `_generate_dek` (an org's first-ever key, created lazily from
        `_current_dek`) takes this SAME lock key before it is reached from
        here too — see its docstring — so an explicit rotate of a
        brand-new, keyless org cannot race that path across replicas either.
        """
        async with self._lock(org_id):
            await conn.execute(
                text("SELECT pg_advisory_xact_lock(hashtext(:k))"),
                {"k": f"org_dek_rotate:{org_id}"},
            )
            cur = (
                await conn.execute(
                    text(
                        "SELECT key_version FROM org_keys WHERE org_id = :o "
                        "AND retired_at IS NULL ORDER BY key_version DESC LIMIT 1"
                    ),
                    {"o": org_id},
                )
            ).first()
            max_v = (
                await conn.execute(
                    text("SELECT COALESCE(MAX(key_version), 0) FROM org_keys WHERE org_id = :o"),
                    {"o": org_id},
                )
            ).scalar()
            old_version = int(cur.key_version) if cur is not None else 0
            new_version = int(max_v) + 1
            new_dek = os.urandom(32)
            wrapped, _ = await self._wrap(org_id, new_dek)
            await conn.execute(
                text(
                    "INSERT INTO org_keys (org_id, key_version, wrapped_dek) VALUES (:o, :v, :w)"
                ),
                {"o": org_id, "v": new_version, "w": wrapped},
            )
            if cur is not None:
                await conn.execute(
                    text(
                        "UPDATE org_keys SET retired_at = now() "
                        "WHERE org_id = :o AND key_version = :v AND retired_at IS NULL"
                    ),
                    {"o": org_id, "v": old_version},
                )
            # Defer cache publication to commit (same mechanism _generate_dek
            # uses — see _keep_until_commit). The new row is written inside
            # THIS transaction and is not durable yet: publishing it to
            # _current/_dek_cache eagerly, as this used to, meant a caller
            # whose transaction later rolled back (or simply never committed)
            # left the cache pointing at a key_version that was never written
            # to the database — any encrypt() on another connection in the
            # meantime would embed that version, and it would be unreadable
            # forever once the cache entry expired. Deferring also means a
            # rollback leaves `_current[org_id]` exactly as it was — still
            # correct, since nothing actually changed in the database.
            self._keep_until_commit(conn, org_id, new_dek, new_version)
            return old_version, new_version

    def purge_org(self, org_id: str) -> None:
        """Drop every cached plaintext DEK this process holds for org_id.

        Call this after the org's org_keys rows have been durably deleted
        (crypto-shredded), so the org's keys stop being usable from this
        process's memory immediately rather than lingering in `_current`/
        `_dek_cache` until data_dek_cache_ttl_seconds expires.
        """
        self._current.pop(org_id, None)
        for key in [k for k in self._dek_cache if k[0] == org_id]:
            del self._dek_cache[key]


# ── Process singleton ────────────────────────────────────────────────────────
_cryptor: Cryptor | None = None


def build_cryptor(settings) -> Cryptor:
    """Construct the Cryptor from settings (called once at startup)."""
    if settings.data_kek_provider == "kms":
        kek: KEKProvider = KMSKEKProvider(
            settings.data_kms_backend,
            settings.data_kms_key_id,
            settings.vault_addr,
            settings.vault_token,
            settings.data_kek_version,
        )
    else:
        salt = settings.data_master_salt.encode("utf-8")
        kek = DevKEKProvider(settings.data_master_passphrase, salt, settings.data_kek_version)
    bidx_key = hashlib.sha256(settings.data_blind_index_key.encode("utf-8")).digest()
    return Cryptor(kek, bidx_key, settings.data_dek_cache_ttl_seconds)


def init_cryptor(settings) -> Cryptor:
    global _cryptor
    _cryptor = build_cryptor(settings)
    return _cryptor


def cryptor() -> Cryptor:
    if _cryptor is None:
        raise CryptoError("cryptor not initialized")
    return _cryptor
