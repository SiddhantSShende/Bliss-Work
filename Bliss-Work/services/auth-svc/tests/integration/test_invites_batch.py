"""POST /auth/invites/batch against a real Postgres.

    TEST_DATABASE_URL=postgresql://taskboard:taskboard_dev_pw@postgres:5432/authdb_scratch_invites \\
        python -m pytest tests/integration/test_invites_batch.py -q
"""
from __future__ import annotations

import uuid

import pytest
from sqlalchemy import text

from app.routes import invites as invites_routes
from app.routes import invites_batch as batch_routes
from app.schemas_invites import CreateInviteBatchRequest
from app.security.auth_dep import Principal
from crypto import cryptor, init_cryptor
from app.config import settings

pytestmark = pytest.mark.integration


@pytest.fixture(autouse=True)
def _init_crypto():
    init_cryptor(settings)


class _FakeRequest:
    client = None
    headers: dict = {}


async def _seed_org(conn, name_suffix: str) -> str:
    org_id = str(uuid.uuid4())
    await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
    await conn.execute(
        text("INSERT INTO orgs (id, name, slug) VALUES (:id, :name, :slug)"),
        {"id": org_id, "name": f"Acme {name_suffix}", "slug": f"acme-{name_suffix}"},
    )
    return org_id


async def _seed_active_member(conn, org_id: str, email: str) -> None:
    await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": org_id})
    await conn.execute(
        text(
            """
            INSERT INTO users (id, org_id, email_enc, email_bidx, username, password_hash,
                                display_name_enc, email_verified, status)
            VALUES (:id, :org, :enc, :bidx, :uname, 'x', :dn, true, 'active')
            """
        ),
        {
            "id": str(uuid.uuid4()),
            "org": org_id,
            "enc": await cryptor().encrypt(conn, org_id, email),
            "bidx": cryptor().blind_index(email),
            "uname": f"member-{uuid.uuid4().hex[:8]}",
            "dn": await cryptor().encrypt(conn, org_id, "Existing"),
        },
    )


async def test_batch_partial_failure_does_not_block_the_rest(sa_engine):
    batch_routes.engine = sa_engine
    async with sa_engine.begin() as conn:
        org_id = await _seed_org(conn, uuid.uuid4().hex[:8])
        existing_member_email = f"member-{uuid.uuid4().hex[:8]}@example.com"
        await _seed_active_member(conn, org_id, existing_member_email)

    admin_id = str(uuid.uuid4())
    async with sa_engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": org_id})
        await conn.execute(
            text(
                "INSERT INTO users (id, org_id, email_enc, email_bidx, username, password_hash, "
                "display_name_enc, email_verified, status) "
                "VALUES (:id, :org, 'x', :bidx, 'admin', 'x', 'x', true, 'active')"
            ),
            {"id": admin_id, "org": org_id, "bidx": cryptor().blind_index(f"{admin_id}@x.test")},
        )
        await conn.execute(
            text(
                "INSERT INTO user_roles (user_id, role_id, org_id) "
                "SELECT :u, id, :o FROM roles WHERE name = 'org_admin'"
            ),
            {"u": admin_id, "o": org_id},
        )

    principal = Principal(user_id=admin_id, org_id=org_id, roles=["org_admin"], username="admin")
    new_email = f"brand-new-{uuid.uuid4().hex[:8]}@example.com"
    body = CreateInviteBatchRequest(
        batchId=str(uuid.uuid4()),
        emails=[new_email, "not-an-email", existing_member_email, new_email],
        role="member",
    )

    result = await batch_routes.create_invite_batch(_FakeRequest(), body, principal)

    assert result.total == 4
    assert result.invited == [new_email]
    assert result.skippedDuplicateInBatch == [new_email]
    assert result.skippedExistingMember == [existing_member_email]
    assert len(result.failed) == 1
    assert result.failed[0].email == "not-an-email"


async def test_batch_retry_with_same_id_returns_cached_result_without_reprocessing(sa_engine):
    batch_routes.engine = sa_engine
    async with sa_engine.begin() as conn:
        org_id = await _seed_org(conn, uuid.uuid4().hex[:8])

    admin_id = str(uuid.uuid4())
    async with sa_engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": org_id})
        await conn.execute(
            text(
                "INSERT INTO users (id, org_id, email_enc, email_bidx, username, password_hash, "
                "display_name_enc, email_verified, status) "
                "VALUES (:id, :org, 'x', :bidx, 'admin', 'x', 'x', true, 'active')"
            ),
            {"id": admin_id, "org": org_id, "bidx": cryptor().blind_index(f"{admin_id}@x.test")},
        )
        await conn.execute(
            text(
                "INSERT INTO user_roles (user_id, role_id, org_id) "
                "SELECT :u, id, :o FROM roles WHERE name = 'org_admin'"
            ),
            {"u": admin_id, "o": org_id},
        )

    principal = Principal(user_id=admin_id, org_id=org_id, roles=["org_admin"], username="admin")
    email = f"once-only-{uuid.uuid4().hex[:8]}@example.com"
    batch_id = str(uuid.uuid4())
    body = CreateInviteBatchRequest(batchId=batch_id, emails=[email], role="member")

    first = await batch_routes.create_invite_batch(_FakeRequest(), body, principal)
    second = await batch_routes.create_invite_batch(_FakeRequest(), body, principal)

    assert first == second
    async with sa_engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": org_id})
        count = (
            await conn.execute(
                text("SELECT count(*) AS n FROM invites WHERE org_id = :o AND email = :e"),
                {"o": org_id, "e": email},
            )
        ).scalar_one()
    # The retry replayed the cached response rather than minting a second invite.
    assert count == 1


async def test_batch_non_owner_cannot_grant_admin_role_in_bulk(sa_engine):
    batch_routes.engine = sa_engine
    async with sa_engine.begin() as conn:
        org_id = await _seed_org(conn, uuid.uuid4().hex[:8])

    admin_id = str(uuid.uuid4())
    owner_id = str(uuid.uuid4())
    async with sa_engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.org_id', :o, true)"), {"o": org_id})
        for uid, uname in ((admin_id, "admin"), (owner_id, "owner")):
            await conn.execute(
                text(
                    "INSERT INTO users (id, org_id, email_enc, email_bidx, username, password_hash, "
                    "display_name_enc, email_verified, status, mfa_enrolled, mfa_totp_secret_enc) "
                    "VALUES (:id, :org, 'x', :bidx, :uname, 'x', 'x', true, 'active', true, '\\x01')"
                ),
                {"id": uid, "org": org_id, "bidx": cryptor().blind_index(f"{uid}@x.test"), "uname": uname},
            )
            await conn.execute(
                text(
                    "INSERT INTO user_roles (user_id, role_id, org_id) "
                    "SELECT :u, id, :o FROM roles WHERE name = 'org_admin'"
                ),
                {"u": uid, "o": org_id},
            )
        # owner_id, not admin_id, is the Owner (F-11: only the Owner grants admin).
        await conn.execute(text("UPDATE orgs SET owner_user_id = :i WHERE id = :o"), {"i": owner_id, "o": org_id})

    principal = Principal(user_id=admin_id, org_id=org_id, roles=["org_admin"], username="admin")
    email = f"would-be-admin-{uuid.uuid4().hex[:8]}@example.com"
    body = CreateInviteBatchRequest(batchId=str(uuid.uuid4()), emails=[email], role="org_admin")

    result = await batch_routes.create_invite_batch(_FakeRequest(), body, principal)

    assert result.invited == []
    assert len(result.failed) == 1
    assert result.failed[0].email == email
