"""Regression tests for concurrent DEK rotation across replicas (Phase 3D /
Phase 3D.1).

Phase 3D finding: `Cryptor.rotate_dek`'s `asyncio.Lock` is process-local. Two
replicas rotating the same org at the same moment could each read "current
version N" and both try to insert version N+1, colliding on org_keys'
(org_id, key_version) primary key — or worse, both succeeding with mismatched
retire/insert pairs. The fix adds a transaction-scoped `pg_advisory_xact_lock`
keyed by org_id (see crypto.py's rotate_dek docstring), which serializes
correctly across replicas because it lives in Postgres, not in either pod's
memory.

Phase 3D.1 closes two more gaps found in review of that fix:
  * `_generate_dek` (an org's lazily-created FIRST key, reached from
    `_current_dek`/`encrypt()`) did not take that same lock, so a brand-new
    org's first encrypt on one replica could race an explicit `rotate_dek`
    bootstrap for the same org on another — both targeting key_version=1.
  * `rotate_dek` published the new (dek, version) to `_current`/`_dek_cache`
    the moment it ran, before its caller's transaction committed. A later
    rollback left the cache pointing at a key_version that was never durably
    written.

Tests that must prove the DB lock — not the in-process one — is doing the
work use TWO independent `Cryptor` instances (`build_cryptor`) rather than the
shared `cryptor()` singleton, so each has its OWN `asyncio.Lock` object,
mirroring two separate replica processes. If the in-process lock were what
serialized them, these tests would have passed on the old, buggy code too.
"""
from __future__ import annotations

import asyncio

import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG_SAME = "99999999-0000-0000-0000-000000000001"
ORG_ROLLBACK = "99999999-0000-0000-0000-000000000002"
ORG_X = "99999999-0000-0000-0000-000000000003"
ORG_Y = "99999999-0000-0000-0000-000000000004"
ORG_DECRYPT = "99999999-0000-0000-0000-000000000005"
ORG_CACHE = "99999999-0000-0000-0000-000000000006"
ORG_BOOTSTRAP = "99999999-0000-0000-0000-000000000007"
ORG_CACHE_ROLLBACK = "99999999-0000-0000-0000-000000000008"


async def _bypass(conn) -> None:
    await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))


async def _org_key_rows(org_id: str):
    from app.db import get_engine

    async with get_engine().begin() as conn:
        await _bypass(conn)
        return (
            await conn.execute(
                text(
                    "SELECT key_version, retired_at FROM org_keys "
                    "WHERE org_id = :o ORDER BY key_version"
                ),
                {"o": org_id},
            )
        ).all()


async def test_concurrent_rotations_same_org_serialize_without_pk_conflict(db_app):
    """Two 'replicas' (independent Cryptor instances) rotating the SAME org at
    the same time must not collide on (org_id, key_version), and the result
    must be a valid serialized outcome: versions 1->2 then 2->3, never two
    transactions both computing 1->2."""
    from app.config import settings
    from app.db import get_engine
    from crypto import build_cryptor, cryptor

    replica_a = cryptor()
    replica_b = build_cryptor(settings)

    async with get_engine().begin() as conn:
        await _bypass(conn)
        await replica_a._current_dek(conn, ORG_SAME)  # seed version 1

    async def rotate(replica):
        async with get_engine().begin() as conn:
            await _bypass(conn)
            return await replica.rotate_dek(conn, ORG_SAME)

    results = await asyncio.gather(rotate(replica_a), rotate(replica_b))

    old_versions = sorted(r[0] for r in results)
    new_versions = sorted(r[1] for r in results)
    assert old_versions == [1, 2]
    assert new_versions == [2, 3]

    rows = await _org_key_rows(ORG_SAME)
    assert [r.key_version for r in rows] == [1, 2, 3]
    assert rows[0].retired_at is not None
    assert rows[1].retired_at is not None
    assert rows[2].retired_at is None  # exactly one current generation


async def test_failed_rotation_rolls_back_cleanly(db_app):
    """A rotation whose surrounding transaction later fails must leave no
    trace: no new key row, no retired flag flipped on the old one."""
    from app.db import get_engine
    from crypto import cryptor

    async with get_engine().begin() as conn:
        await _bypass(conn)
        await cryptor()._current_dek(conn, ORG_ROLLBACK)  # seed version 1

    with pytest.raises(Exception):
        async with get_engine().begin() as conn:
            await _bypass(conn)
            await cryptor().rotate_dek(conn, ORG_ROLLBACK)
            # Force the whole transaction to abort AFTER rotate_dek's INSERT
            # and UPDATE have run, proving they are not durable except as
            # part of this transaction.
            await conn.execute(text("SELECT 1/0"))

    rows = await _org_key_rows(ORG_ROLLBACK)
    assert [r.key_version for r in rows] == [1]
    assert rows[0].retired_at is None


async def test_different_orgs_do_not_block_each_other(db_app):
    """The advisory lock is keyed by org_id — holding it for one org must not
    stall a rotation for a different org."""
    from app.db import get_engine
    from crypto import cryptor

    async def seed(org_id: str) -> None:
        async with get_engine().begin() as conn:
            await _bypass(conn)
            await cryptor()._current_dek(conn, org_id)

    await seed(ORG_X)
    await seed(ORG_Y)

    holding = asyncio.Event()
    release = asyncio.Event()

    async def hold_lock_on_x():
        async with get_engine().begin() as conn:
            await _bypass(conn)
            await conn.execute(
                text("SELECT pg_advisory_xact_lock(hashtext(:k))"),
                {"k": f"org_dek_rotate:{ORG_X}"},
            )
            holding.set()
            await release.wait()

    holder = asyncio.create_task(hold_lock_on_x())
    try:
        await holding.wait()
        async with get_engine().begin() as conn:
            await _bypass(conn)
            # If org-level locks interfered, this would hang until the holder
            # releases ORG_X's lock, which never happens before the timeout.
            result = await asyncio.wait_for(cryptor().rotate_dek(conn, ORG_Y), timeout=5)
        assert result == (1, 2)
    finally:
        release.set()
        await holder


async def test_old_ciphertext_remains_decryptable_after_rotation(db_app):
    """Lazy rotation: a blob encrypted under the pre-rotation DEK must still
    decrypt correctly afterward via its embedded key_version."""
    from app.db import get_engine
    from crypto import cryptor

    async with get_engine().begin() as conn:
        await _bypass(conn)
        blob = await cryptor().encrypt(conn, ORG_DECRYPT, "pre-rotation secret")
        old_version, new_version = await cryptor().rotate_dek(conn, ORG_DECRYPT)

    assert new_version == old_version + 1
    assert cryptor().peek_version(blob) == old_version

    async with get_engine().begin() as conn:
        await _bypass(conn)
        plaintext = await cryptor().decrypt(conn, ORG_DECRYPT, blob)
    assert plaintext == "pre-rotation secret"


async def test_cache_updates_only_after_commit_not_eagerly(db_app):
    """Cache publication for a rotation is deferred to commit (via
    `_keep_until_commit`, same mechanism `_generate_dek` uses) rather than
    happening the instant `rotate_dek` returns. Mid-transaction, `_current`
    must still reflect the OLD version — which is still what's actually true
    in the database at that point — and only flip once the transaction
    commits. The NEXT encrypt() afterward must pick up the new generation."""
    from app.db import get_engine
    from crypto import cryptor

    async with get_engine().begin() as conn:
        await _bypass(conn)
        await cryptor()._current_dek(conn, ORG_CACHE)  # seed + warm cache, version 1

    async with get_engine().begin() as conn:
        await _bypass(conn)
        old_version, new_version = await cryptor().rotate_dek(conn, ORG_CACHE)
        # Not committed yet: the cache must still show the OLD version.
        assert cryptor()._current[ORG_CACHE][1] == old_version

    # Committed: the cache now reflects the new version.
    assert cryptor()._current[ORG_CACHE][1] == new_version

    async with get_engine().begin() as conn:
        await _bypass(conn)
        blob = await cryptor().encrypt(conn, ORG_CACHE, "post-rotation value")
    assert cryptor().peek_version(blob) == new_version
    assert new_version != old_version


async def test_concurrent_bootstrap_encrypt_and_explicit_rotate_do_not_collide(db_app):
    """A brand-new org (zero DEK rows) getting its first-ever encrypt() on one
    replica, concurrently with a different replica calling an explicit
    rotate_dek() for that SAME org, must not collide: `_generate_dek` (encrypt's
    lazy bootstrap) and `rotate_dek`'s own bootstrap case (`cur is None`) both
    target key_version=1. Only one may win it; the other must observe that and
    proceed correctly rather than raising a duplicate-key error."""
    from app.config import settings
    from app.db import get_engine
    from crypto import build_cryptor, cryptor

    replica_a = cryptor()
    replica_b = build_cryptor(settings)

    async def encrypt_first_write():
        async with get_engine().begin() as conn:
            await _bypass(conn)
            return await replica_a.encrypt(conn, ORG_BOOTSTRAP, "first ever value")

    async def explicit_rotate():
        async with get_engine().begin() as conn:
            await _bypass(conn)
            return await replica_b.rotate_dek(conn, ORG_BOOTSTRAP)

    blob, _rotate_result = await asyncio.gather(encrypt_first_write(), explicit_rotate())

    rows = await _org_key_rows(ORG_BOOTSTRAP)
    versions = [r.key_version for r in rows]
    assert versions == sorted(versions)
    assert len(versions) == len(set(versions))  # no duplicate key_version rows
    assert versions[0] == 1
    assert sum(1 for r in rows if r.retired_at is None) == 1  # exactly one current

    async with get_engine().begin() as conn:
        await _bypass(conn)
        plaintext = await replica_a.decrypt(conn, ORG_BOOTSTRAP, blob)
    assert plaintext == "first ever value"


async def test_rollback_leaves_no_stale_cache_entry_for_uncommitted_version(db_app):
    """A rotation whose surrounding transaction rolls back must not leave the
    in-process cache referencing the never-committed new version, and the org
    must still encrypt/decrypt correctly afterward using the still-current key."""
    from app.db import get_engine
    from crypto import cryptor

    async with get_engine().begin() as conn:
        await _bypass(conn)
        await cryptor()._current_dek(conn, ORG_CACHE_ROLLBACK)  # seed version 1

    with pytest.raises(Exception):
        async with get_engine().begin() as conn:
            await _bypass(conn)
            old_version, new_version = await cryptor().rotate_dek(conn, ORG_CACHE_ROLLBACK)
            await conn.execute(text("SELECT 1/0"))  # force the transaction to abort

    assert (ORG_CACHE_ROLLBACK, new_version) not in cryptor()._dek_cache
    cached_current = cryptor()._current.get(ORG_CACHE_ROLLBACK)
    if cached_current is not None:
        assert cached_current[1] == old_version  # never flipped to the rolled-back version

    async with get_engine().begin() as conn:
        await _bypass(conn)
        blob = await cryptor().encrypt(conn, ORG_CACHE_ROLLBACK, "after rollback")
    assert cryptor().peek_version(blob) == old_version

    async with get_engine().begin() as conn:
        await _bypass(conn)
        plaintext = await cryptor().decrypt(conn, ORG_CACHE_ROLLBACK, blob)
    assert plaintext == "after rollback"
