"""D5: ownership transfer needs a successor with verified MFA and a fresh
step-up by the current Owner. Real app, real rows, the real step-up verifier.

Everything here is decided from the database. No token claim says "MFA", so
there is none to forge — the tests prove that by changing the database under an
unchanged token.
"""
from __future__ import annotations

import pathlib
import time
import uuid

import asyncpg
import pyotp

from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures)
from tests.integration.owner_world import _body, _code

pytestmark = pytest.mark.integration


async def _sql(world, stmt: str, **params):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        res = await conn.execute(text(stmt), params)
        return res.scalar() if res.returns_rows else None


async def _last_counter(world, who: str):
    return await _sql(world, "SELECT mfa_totp_last_counter FROM users WHERE id=:u", u=world[who])


def _step_up(world, who="O", **over) -> dict:
    return world.step_up(who, **over)


# ── The successor ────────────────────────────────────────────────────────────
async def test_a_successor_without_mfa_is_refused_and_nothing_changes(world, call):
    r = await call("O", "POST", TRANSFER, _body(world, "N"))  # N never enrolled
    assert (r.status_code, _code(r)) == (422, "SUCCESSOR_MFA_REQUIRED")
    assert await world.owner() == world["O"] and await world.roles("N") == ["member"]
    assert await _last_counter(world, "O") is None  # the Owner's code was not spent
    [failed] = await world.audit("org.ownership_transfer_failed")
    assert failed["meta"]["code"] == "SUCCESSOR_MFA_REQUIRED"


async def test_a_half_finished_enrolment_does_not_count(world, call):
    await _sql(world, "UPDATE users SET mfa_totp_secret_enc = NULL WHERE id=:u", u=world["M"])  # flag, no factor
    r = await call("O", "POST", TRANSFER, _body(world, "M"))
    assert (r.status_code, _code(r)) == (422, "SUCCESSOR_MFA_REQUIRED")


async def test_a_disabled_mfa_does_not_count(world, call):
    await _sql(world, "UPDATE users SET mfa_enrolled = false WHERE id=:u", u=world["M"])  # secret left behind
    r = await call("O", "POST", TRANSFER, _body(world, "M"))
    assert (r.status_code, _code(r)) == (422, "SUCCESSOR_MFA_REQUIRED")


async def test_a_successor_with_verified_mfa_succeeds_and_the_audit_says_so(world, call):
    r = await call("O", "POST", TRANSFER, _body(world, "M"))
    assert r.status_code == 200, r.text
    assert await world.owner() == world["M"]
    [ok] = await world.audit("org.ownership_transferred")
    assert ok["meta"]["stepUp"] == "verified" and ok["meta"]["successorMfa"] == "verified"
    dump = str(ok["meta"])
    assert PASSWORD not in dump and pyotp.TOTP(world.secrets["O"]).now() not in dump  # secrets never stored


# ── The current Owner ────────────────────────────────────────────────────────
async def test_no_step_up_means_no_transfer(world, call):
    r = await call("O", "POST", TRANSFER, _body(world, "M", stepUp=None))
    assert (r.status_code, _code(r)) == (403, "STEP_UP_REQUIRED")
    assert await world.owner() == world["O"]


async def test_a_wrong_password_is_refused(world, call):
    r = await call("O", "POST", TRANSFER, _body(world, "M", stepUp=_step_up(world, password="not-the-password")))
    assert r.status_code == 401 and await world.owner() == world["O"]
    assert await _last_counter(world, "O") is None  # a wrong password never reaches the code


async def test_a_wrong_code_is_refused(world, call):
    good = pyotp.TOTP(world.secrets["O"]).now()
    wrong = f"{(int(good) + 1) % 1_000_000:06d}"
    r = await call("O", "POST", TRANSFER, _body(world, "M", stepUp=_step_up(world, totpCode=wrong)))
    assert r.status_code == 401 and await world.owner() == world["O"]


async def test_an_expired_code_is_refused(world, call):
    stale = pyotp.TOTP(world.secrets["O"]).at(time.time() - 900)  # far outside the tolerance window
    r = await call("O", "POST", TRANSFER, _body(world, "M", stepUp=_step_up(world, totpCode=stale)))
    assert r.status_code == 401 and await world.owner() == world["O"]


async def test_a_code_works_once(world, call, pg_dsn):
    code = pyotp.TOTP(world.secrets["O"]).now()
    ok = await call("O", "POST", TRANSFER, _body(world, "M", "org_admin", stepUp=_step_up(world, totpCode=code)))
    assert ok.status_code == 200, ok.text
    su = await asyncpg.connect(pg_dsn)  # put ownership back, as a separate fresh intent
    try:
        await su.execute("SET session_replication_role = replica")
        await su.execute("UPDATE orgs SET owner_user_id=$1 WHERE id=$2", uuid.UUID(world["O"]), uuid.UUID(world.org_id))
    finally:
        await su.close()
    again = await call("O", "POST", TRANSFER, _body(world, "A", "org_admin", stepUp=_step_up(world, totpCode=code)))
    assert again.status_code == 401  # the same code, a second time
    assert await world.owner() == world["O"]


async def test_a_backup_code_is_a_valid_second_factor_once(world, call):
    from app.routes import mfa_service

    codes = mfa_service.generate_backup_codes(2)
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await mfa_service.store_backup_codes(conn, world.org_id, world["O"], codes)
    r = await call("O", "POST", TRANSFER, _body(world, "M", stepUp={"password": PASSWORD, "backupCode": codes[0]}))
    assert r.status_code == 200, r.text


async def _legacy_owner_without_mfa(pg_dsn, world):
    """A founder who became Owner before MFA was required: only a superuser can put the
    database in this state, because the users trigger refuses it to everyone else."""
    su = await asyncpg.connect(pg_dsn)
    try:
        await su.execute("SET session_replication_role = replica")
        await su.execute("UPDATE users SET mfa_enrolled=false, mfa_totp_secret_enc=NULL WHERE id=$1", uuid.UUID(world["O"]))
    finally:
        await su.close()


async def test_an_owner_without_mfa_is_told_to_enrol_and_cannot_pass(world, call, pg_dsn):
    await _legacy_owner_without_mfa(pg_dsn, world)
    r = await call("O", "POST", TRANSFER, _body(world, "M"))  # a step-up body is present and well-formed
    assert (r.status_code, _code(r)) == (403, "OWNER_MFA_REQUIRED")
    assert await world.owner() == world["O"]


async def test_there_is_no_mfa_claim_to_forge(world, call, pg_dsn):
    # The token says whatever it likes; the database says O has no MFA.
    await _legacy_owner_without_mfa(pg_dsn, world)
    forged = world.principal("O")
    forged.roles = ["org_admin", "mfa_verified", "super_admin"]
    r = await call(forged, "POST", TRANSFER, _body(world, "M", stepUp=_step_up(world)))
    assert (r.status_code, _code(r)) == (403, "OWNER_MFA_REQUIRED")


async def test_a_replay_of_a_committed_transfer_needs_no_new_step_up(world, call):
    body = _body(world, "M", "org_admin")  # keeping admin keeps O's session alive for the retry
    first = await call("O", "POST", TRANSFER, body)
    assert first.status_code == 200
    retry = await call("O", "POST", TRANSFER, {**body, "stepUp": None})  # client retry after a timeout
    assert retry.status_code == 200 and retry.json()["alreadyApplied"] is True


async def test_failed_step_ups_count_toward_the_identity_lockout(world, call):
    iid = str(uuid.uuid4())
    from crypto import cryptor

    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(
            text("INSERT INTO identities (id, email_bidx, password_hash) SELECT :i, :b, password_hash FROM users WHERE id=:u"),
            {"i": iid, "b": cryptor().blind_index(f"owner-{iid}@example.com"), "u": world["O"]},
        )
        await conn.execute(text("UPDATE users SET identity_id=:i WHERE id=:u"), {"i": iid, "u": world["O"]})
    seen = []
    for _ in range(12):
        r = await call("O", "POST", TRANSFER, _body(world, "M", stepUp=_step_up(world, password="wrong")))
        seen.append(r.status_code)
        if r.status_code == 429:
            break
    assert 401 in seen and seen[-1] == 429, seen  # the same lockout /auth/login uses
    good = await call("O", "POST", TRANSFER, _body(world, "M"))
    assert good.status_code == 429  # locked: even the right answer waits
    assert await world.owner() == world["O"]


# ── No other path ────────────────────────────────────────────────────────────
async def test_the_database_refuses_an_mfa_less_owner_even_via_plain_sql(world):
    await _sql(world, "UPDATE users SET mfa_enrolled = false WHERE id=:u", u=world["A"])
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        try:
            async with conn.begin_nested():
                await conn.execute(
                    text("UPDATE orgs SET owner_user_id=:a WHERE id=:o"), {"a": world["A"], "o": world.org_id}
                )
            raised = False
        except Exception as exc:  # noqa: BLE001
            raised = "verified multi-factor" in str(exc)
    assert raised and await world.owner() == world["O"]


def test_only_the_reviewed_code_paths_move_the_owner():
    root = pathlib.Path(__file__).resolve().parents[2] / "app"
    found = sorted(
        str(f.relative_to(root)) for f in root.rglob("*.py") if "SET owner_user_id" in f.read_text()
    )
    assert found == ["routes/auth.py", "routes/ownership_service.py"], found  # org creation + the step-up-gated transfer


# ── The Owner cannot switch their own MFA off ────────────────────────────────
async def test_the_database_refuses_to_clear_the_owners_mfa(world):
    from sqlalchemy.exc import DBAPIError

    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        for stmt in ("UPDATE users SET mfa_enrolled=false WHERE id=:u", "UPDATE users SET mfa_totp_secret_enc=NULL WHERE id=:u"):
            with pytest.raises(DBAPIError, match="cannot turn off multi-factor"):
                async with conn.begin_nested():
                    await conn.execute(text(stmt), {"u": world["O"]})
        # Re-enrolling (replacing the secret) and a non-owner turning theirs off are fine.
        await conn.execute(text("UPDATE users SET mfa_totp_secret_enc='\\x02' WHERE id=:u"), {"u": world["O"]})
        await conn.execute(text("UPDATE users SET mfa_enrolled=false WHERE id=:u"), {"u": world["M"]})


async def test_the_disable_route_refuses_the_owner_but_not_an_ordinary_user(world, monkeypatch):
    import httpx

    from app.main import app
    from app.routes import mfa_challenge
    from app.security.auth_dep import get_principal

    monkeypatch.setattr(mfa_challenge, "engine", world.engine)

    async def post(who: str, code: str):
        app.dependency_overrides[get_principal] = lambda: world.principal(who)
        try:
            async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
                return await c.post("/auth/mfa/disable", json=world.step_up(who))
        finally:
            app.dependency_overrides.pop(get_principal, None)

    r = await post("O", "")
    assert r.status_code == 409 and r.json()["error"]["code"] == "OWNER_MFA_REQUIRED"
    r = await post("M", "")
    assert r.status_code == 204
