"""Regression coverage for service.user_dto's decrypt correctness (Phase 5.1).

Phase 5.1 investigated replacing user_dto's three sequential
`await cryptor().decrypt()` calls with tasks_read.py's
peek_version/warm_dek_versions/decrypt_batch_cached batching, then measured
it: for a 3-item batch the fixed per-call asyncio.to_thread dispatch cost
dominates and makes it slower, both in isolation and (much more so) under
concurrent calls contending for the thread pool — see
docs/PERFORMANCE_REMEDIATION_STATUS.md (Appendix A, "/auth/me batching
experiment"). The implementation was reverted to the
original sequential decrypt() calls; this file exercises the real Cryptor
(DevKEKProvider) against a real, migrated, RLS-scoped Postgres connection —
the same fixtures test_mfa.py uses — to pin down user_dto's correctness
(including DEK-rotation and fail-closed behavior) independent of whichever
decrypt path implements it, so a future attempt at this optimization has a
correctness safety net to benchmark against.

Marked `integration` (needs Docker/Postgres); excluded from the unit gate.
"""
from __future__ import annotations

import uuid

import pytest
from sqlalchemy import text

from app import service
from app.config import settings

pytestmark = pytest.mark.integration


async def _seed_org_and_user(conn, *, email: str, display_name: str, avatar: str | None = None) -> tuple[str, str]:
    from crypto import cryptor

    org_id, user_id = str(uuid.uuid4()), str(uuid.uuid4())
    await service.set_bypass_rls(conn)
    await conn.execute(
        text("INSERT INTO orgs (id, name, slug) VALUES (:id, :name, :slug)"),
        {"id": org_id, "name": "Test Org", "slug": f"test-{org_id}"},
    )
    c = cryptor()
    email_enc = await c.encrypt(conn, org_id, email)
    name_enc = await c.encrypt(conn, org_id, display_name)
    avatar_enc = await c.encrypt(conn, org_id, avatar) if avatar is not None else None
    await conn.execute(
        text(
            "INSERT INTO users (id, org_id, username, password_hash, email_enc, display_name_enc, avatar_enc) "
            "VALUES (:id, :org, :un, 'x', :email_enc, :name_enc, :avatar_enc)"
        ),
        {
            "id": user_id,
            "org": org_id,
            "un": f"user-{user_id[:8]}",
            "email_enc": email_enc,
            "name_enc": name_enc,
            "avatar_enc": avatar_enc,
        },
    )
    return org_id, user_id


@pytest.mark.asyncio
async def test_user_dto_decrypts_all_three_fields_correctly(sa_conn):
    from crypto import init_cryptor

    init_cryptor(settings)
    org_id, user_id = await _seed_org_and_user(
        sa_conn, email="ada@example.com", display_name="Ada Lovelace", avatar="https://x/avatar.png"
    )
    await service.set_org_guc(sa_conn, org_id)

    dto = await service.user_dto(sa_conn, user_id)

    assert dto is not None
    assert dto.email == "ada@example.com"
    assert dto.displayName == "Ada Lovelace"
    assert dto.avatarUrl == "https://x/avatar.png"
    assert dto.orgId == org_id


@pytest.mark.asyncio
async def test_user_dto_handles_null_avatar(sa_conn):
    """avatar_enc is nullable — decrypt_batch_cached must pass None straight
    through for a null blob exactly like decrypt() did, not raise."""
    from crypto import init_cryptor

    init_cryptor(settings)
    org_id, user_id = await _seed_org_and_user(
        sa_conn, email="grace@example.com", display_name="Grace Hopper", avatar=None
    )
    await service.set_org_guc(sa_conn, org_id)

    dto = await service.user_dto(sa_conn, user_id)

    assert dto is not None
    assert dto.email == "grace@example.com"
    assert dto.avatarUrl is None


@pytest.mark.asyncio
async def test_user_dto_survives_dek_rotation_mixed_versions(sa_conn):
    """email/display_name/avatar can legitimately be encrypted under
    DIFFERENT DEK versions if a rotation happened between profile edits — the
    batch path must warm every version referenced across the three blobs and
    decrypt each against its own embedded version, not just the org's current
    one."""
    from crypto import cryptor, init_cryptor

    init_cryptor(settings)
    c = cryptor()
    org_id, user_id = str(uuid.uuid4()), str(uuid.uuid4())
    await service.set_bypass_rls(sa_conn)
    await sa_conn.execute(
        text("INSERT INTO orgs (id, name, slug) VALUES (:id, :name, :slug)"),
        {"id": org_id, "name": "Test Org", "slug": f"test-{org_id}"},
    )
    # Encrypt the email under the pre-rotation DEK, then rotate, then encrypt
    # display_name/avatar under the new one — exactly the shape a real
    # rotation-while-profile-fields-exist scenario produces.
    email_enc = await c.encrypt(sa_conn, org_id, "old-key-era@example.com")
    await c.rotate_dek(sa_conn, org_id)
    name_enc = await c.encrypt(sa_conn, org_id, "Post Rotation")
    avatar_enc = await c.encrypt(sa_conn, org_id, "https://x/new.png")
    await sa_conn.execute(
        text(
            "INSERT INTO users (id, org_id, username, password_hash, email_enc, display_name_enc, avatar_enc) "
            "VALUES (:id, :org, :un, 'x', :email_enc, :name_enc, :avatar_enc)"
        ),
        {
            "id": user_id,
            "org": org_id,
            "un": f"user-{user_id[:8]}",
            "email_enc": email_enc,
            "name_enc": name_enc,
            "avatar_enc": avatar_enc,
        },
    )
    await service.set_org_guc(sa_conn, org_id)

    dto = await service.user_dto(sa_conn, user_id)

    assert dto is not None
    assert dto.email == "old-key-era@example.com"
    assert dto.displayName == "Post Rotation"
    assert dto.avatarUrl == "https://x/new.png"


@pytest.mark.asyncio
async def test_user_dto_fails_closed_on_corrupted_ciphertext(sa_conn):
    """A corrupted/truncated ciphertext must raise CryptoError (fail closed)
    rather than return a partially-populated or silently-wrong UserDTO —
    decrypt_batch_cached must preserve decrypt()'s exact error semantics."""
    from crypto import CryptoError, cryptor, init_cryptor

    init_cryptor(settings)
    c = cryptor()
    org_id, user_id = str(uuid.uuid4()), str(uuid.uuid4())
    await service.set_bypass_rls(sa_conn)
    await sa_conn.execute(
        text("INSERT INTO orgs (id, name, slug) VALUES (:id, :name, :slug)"),
        {"id": org_id, "name": "Test Org", "slug": f"test-{org_id}"},
    )
    email_enc = await c.encrypt(sa_conn, org_id, "victim@example.com")
    corrupted = email_enc[:-1] + bytes([email_enc[-1] ^ 0xFF])  # flip the last tag byte
    name_enc = await c.encrypt(sa_conn, org_id, "Victim Name")
    await sa_conn.execute(
        text(
            "INSERT INTO users (id, org_id, username, password_hash, email_enc, display_name_enc) "
            "VALUES (:id, :org, :un, 'x', :email_enc, :name_enc)"
        ),
        {"id": user_id, "org": org_id, "un": f"user-{user_id[:8]}", "email_enc": corrupted, "name_enc": name_enc},
    )
    await service.set_org_guc(sa_conn, org_id)

    with pytest.raises(CryptoError):
        await service.user_dto(sa_conn, user_id)


@pytest.mark.asyncio
async def test_user_dto_concurrent_requests_same_org(sa_conn, pg_dsn):
    """Several /auth/me-shaped calls for different users of the same org,
    issued concurrently, must each get their own correct plaintext — the
    batched path must not leak one request's decrypted fields into another's
    (e.g. via a shared mutable buffer) under concurrency."""
    import asyncio

    from crypto import init_cryptor
    from sqlalchemy import text as sa_text
    from sqlalchemy.ext.asyncio import create_async_engine

    from crypto import cryptor as _cryptor

    init_cryptor(settings)
    c = _cryptor()
    sa_dsn = pg_dsn.replace("postgresql://", "postgresql+asyncpg://", 1)
    engine = create_async_engine(sa_dsn)
    try:
        async with engine.begin() as setup_conn:
            await service.set_bypass_rls(setup_conn)
            org_id = str(uuid.uuid4())
            await setup_conn.execute(
                sa_text("INSERT INTO orgs (id, name, slug) VALUES (:id, :name, :slug)"),
                {"id": org_id, "name": "Test Org", "slug": f"test-{org_id}"},
            )
            user_ids = []
            for i in range(5):
                uid = str(uuid.uuid4())
                email_enc = await c.encrypt(setup_conn, org_id, f"user{i}@example.com")
                name_enc = await c.encrypt(setup_conn, org_id, f"User {i}")
                await setup_conn.execute(
                    sa_text(
                        "INSERT INTO users (id, org_id, username, password_hash, email_enc, display_name_enc) "
                        "VALUES (:id, :org, :un, 'x', :email_enc, :name_enc)"
                    ),
                    {"id": uid, "org": org_id, "un": f"user-{uid[:8]}", "email_enc": email_enc, "name_enc": name_enc},
                )
                user_ids.append(uid)

        async def _fetch(uid: str):
            async with engine.connect() as conn:
                await service.set_org_guc(conn, org_id)
                return await service.user_dto(conn, uid)

        results = await asyncio.gather(*(_fetch(uid) for uid in user_ids))
        for i, dto in enumerate(results):
            assert dto is not None
            assert dto.email == f"user{i}@example.com"
            assert dto.displayName == f"User {i}"
    finally:
        await engine.dispose()
