"""DEK cache hit/miss metrics (Phase 5.6) — the miss-path half.

test_crypto_metrics.py (services/shared/crypto/tests/) covers every path that
never touches a DB connection (cache hit, provisional hit). A genuine miss —
an org_keys read + KEK unwrap — needs a real Postgres connection, so it lives
here against the same scratch, migrated, RLS-scoped database test_mfa.py and
test_user_dto_batch_decrypt.py already use.

Marked `integration` (needs Docker/Postgres); excluded from the unit gate.
"""
from __future__ import annotations

import uuid

import pytest
from prometheus_client import generate_latest

from app import service

pytestmark = pytest.mark.integration


def _counter_value(name: str) -> float:
    body = generate_latest().decode("utf-8")
    total = 0.0
    for line in body.splitlines():
        if line.startswith(f"{name} "):
            total += float(line.rsplit(" ", 1)[1])
    return total


@pytest.mark.asyncio
async def test_first_decrypt_for_a_new_org_is_a_real_cache_miss(sa_conn):
    """The very first decrypt for a brand-new org must go through org_keys
    and Unwrap — a real cache miss, not a hit — and must still return the
    correct plaintext."""
    from crypto import init_cryptor
    from app.config import settings

    init_cryptor(settings)
    org_id, user_id = str(uuid.uuid4()), str(uuid.uuid4())
    await service.set_bypass_rls(sa_conn)
    from sqlalchemy import text

    await sa_conn.execute(
        text("INSERT INTO orgs (id, name, slug) VALUES (:id, :name, :slug)"),
        {"id": org_id, "name": "Test Org", "slug": f"test-{org_id}"},
    )

    from crypto import cryptor

    c = cryptor()
    misses_before = _counter_value("dek_cache_misses_total")
    hits_before = _counter_value("dek_cache_hits_total")

    blob = await c.encrypt(sa_conn, org_id, "first-write@example.com")

    assert _counter_value("dek_cache_misses_total") == misses_before + 1
    assert _counter_value("dek_cache_hits_total") == hits_before  # unmoved

    # And decrypting it back now hits the just-populated cache.
    hits_before_2 = _counter_value("dek_cache_hits_total")
    plaintext = await c.decrypt(sa_conn, org_id, blob)
    assert plaintext == "first-write@example.com"
    assert _counter_value("dek_cache_hits_total") == hits_before_2 + 1


@pytest.mark.asyncio
async def test_dek_for_version_miss_then_hit_after_rotation(sa_conn):
    """A rotated-away version is a cache miss the first time dekForVersion
    resolves it (even though the ORG's current-version cache is already
    warm), then a hit on the next lookup of that same version."""
    from crypto import init_cryptor, cryptor
    from app.config import settings
    from sqlalchemy import text

    init_cryptor(settings)
    c = cryptor()
    org_id = str(uuid.uuid4())
    await service.set_bypass_rls(sa_conn)
    await sa_conn.execute(
        text("INSERT INTO orgs (id, name, slug) VALUES (:id, :name, :slug)"),
        {"id": org_id, "name": "Test Org", "slug": f"test-{org_id}"},
    )

    old_blob = await c.encrypt(sa_conn, org_id, "pre-rotation@example.com")
    await c.rotate_dek(sa_conn, org_id)
    # Force the rotated-away version's cache entry out so decrypting the old
    # blob is a genuine miss, not incidentally still warm from encrypt()
    # above having populated _current (a different cache key: _current is
    # per-org "latest," _dek_cache is per (org, version) — rotation does not
    # touch the old version's _dek_cache entry, so pop it explicitly to make
    # the intent of this test unambiguous rather than relying on that).
    old_version = c.peek_version(old_blob)
    c._dek_cache.pop((org_id, old_version), None)

    misses_before = _counter_value("dek_cache_misses_total")
    plaintext = await c.decrypt(sa_conn, org_id, old_blob)
    assert plaintext == "pre-rotation@example.com"
    assert _counter_value("dek_cache_misses_total") == misses_before + 1

    hits_before = _counter_value("dek_cache_hits_total")
    plaintext_again = await c.decrypt(sa_conn, org_id, old_blob)
    assert plaintext_again == "pre-rotation@example.com"
    assert _counter_value("dek_cache_hits_total") == hits_before + 1


@pytest.mark.asyncio
async def test_crypto_shredded_org_miss_still_fails_closed_and_is_counted(sa_conn):
    """dekForVersion's existing fail-closed behavior (no DEK for this
    org/version) must be unchanged, and still counts as a miss — a failed
    attempt is still an attempt."""
    from crypto import init_cryptor, cryptor, CryptoError
    from app.config import settings

    init_cryptor(settings)
    c = cryptor()

    misses_before = _counter_value("dek_cache_misses_total")
    with pytest.raises(CryptoError):
        await c._dek_for_version(sa_conn, str(uuid.uuid4()), 1)
    assert _counter_value("dek_cache_misses_total") == misses_before + 1
