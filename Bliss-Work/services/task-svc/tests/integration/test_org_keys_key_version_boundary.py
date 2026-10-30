"""F-12 regression: org_keys.key_version persistence past the old smallint
ceiling.

Phase audit found four untracked migrations (0025/0022/020/0012
widen_org_keys_key_version.sql) widening org_keys.key_version from smallint
(signed int16, max 32767) to integer (int32), because the ciphertext wire
format (services/shared/crypto/crypto.py's `_HEADER = struct.Struct(">BH")`)
embeds key_version as an UNSIGNED 16-bit int, legitimately reaching 65535 --
~33k past what the old smallint column could even store. That widening was
never exercised against a real database: existing coverage
(test_crypto_interop_vectors.py) proves the encode/decode header round-trip
and the application-level 0..65535 guard, but entirely in-process, with no
DB write.

This test closes that specific gap: an actual INSERT of a key_version value
that is in-range for the wire format but WOULD have overflowed the old
smallint column (32768 = smallint max + 1), through the real Cryptor against
the real (migrated) org_keys table in this suite's throwaway Postgres
container -- never a shared/production database; db_app's conftest runs this
service's own migrations (including 020_widen_org_keys_key_version.sql) fresh
against a testcontainers instance for every test session.
"""

from __future__ import annotations

import pytest
from sqlalchemy import text

pytestmark = pytest.mark.integration

ORG = "66666666-6666-6666-6666-666666666601"


async def test_key_version_32768_persists_and_round_trips(db_app):
    """32768 is one past the old smallint ceiling (32767) and well within the
    wire format's uint16 ceiling (65535). Writing an org_keys row at this
    version would fail with a Postgres out-of-range error against the old
    smallint column -- this INSERT succeeding, and the value reading back
    unchanged, is the actual regression proof the migration exists for."""
    from app.db import get_engine
    from crypto import cryptor

    c = cryptor()
    engine = get_engine()

    dek = b"\x42" * 32
    wrapped, _ = await c._wrap(ORG, dek)

    async with engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        await conn.execute(
            text(
                "INSERT INTO org_keys (org_id, key_version, wrapped_dek) "
                "VALUES (:o, :v, :w)"
            ),
            {"o": ORG, "v": 32768, "w": wrapped},
        )

    async with engine.begin() as conn:
        await conn.execute(text("SELECT set_config('app.bypass_rls', 'on', true)"))
        row = (
            await conn.execute(
                text("SELECT key_version, wrapped_dek FROM org_keys WHERE org_id = :o"),
                {"o": ORG},
            )
        ).first()

    assert row is not None
    assert int(row.key_version) == 32768

    # Round-trip through the real Cryptor at this exact version: unwrap the
    # DEK we just persisted, then encrypt/decrypt a value keyed to it, proving
    # the wider column and the >BH wire header agree end to end.
    unwrapped = await c._unwrap(ORG, bytes(row.wrapped_dek), 32768)
    assert unwrapped == dek

    import struct

    c._current[ORG] = (unwrapped, 32768, __import__("time").monotonic() + 9999)

    class _FakeConn:
        pass

    blob = await c.encrypt(_FakeConn(), ORG, "boundary-value-32768")
    assert struct.Struct(">BH").unpack(blob[:3])[1] == 32768
    c._dek_cache[(ORG, 32768)] = (unwrapped, __import__("time").monotonic() + 9999)
    pt = await c.decrypt(_FakeConn(), ORG, blob)
    assert pt == "boundary-value-32768"
