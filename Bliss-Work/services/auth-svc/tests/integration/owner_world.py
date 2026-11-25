"""Shared fixtures for the Owner-governance integration tests: one real org
(Owner O, admins A and B, members M and N, suspended S) plus a second org's
admin X, a `call` helper that drives the REAL ASGI app, and readers that look at
the database rather than at responses.

Not a test module (no `test_` prefix); test files import `*` from it so pytest
registers the fixtures.
"""
from __future__ import annotations

import uuid

import httpx
import pyotp
import pytest
from sqlalchemy import text

from app import org_delete_notices, service
from app.config import settings
from app.routes import invites as invites_routes
from app.routes import members as members_routes
from app.routes import org_lifecycle as org_lifecycle_routes
from app.routes import ownership as ownership_routes
from app.security.auth_dep import Principal, get_principal
from app.security.passwords import hash_password_async
from crypto import cryptor, init_cryptor

__all__ = ["World", "world", "call", "_init_crypto", "_body", "_code", "_role_path", "TRANSFER", "PASSWORD", "Principal", "service", "text", "uuid", "httpx", "pytest"]


@pytest.fixture(autouse=True)
def _init_crypto():
    # Normally done once at app startup; the dev KEK defaults are fine here.
    init_cryptor(settings)


PASSWORD = "Owner-governance-test-pw-1"
# Everyone seeded with MFA except N (active member) and S (suspended): the
# fixtures for "successor without MFA".
MFA_USERS = ("O", "A", "B", "M", "X")


class World:
    """One org: owner O, admins A and B, members M and N, suspended S, plus a
    second org's admin X (the cross-org successor) — all with real rows."""

    def __init__(self, sa_engine, org_id: str, ids: dict[str, str], families: dict[str, str], secrets: dict[str, str]) -> None:
        self.engine, self.org_id, self.ids, self.families, self.secrets = sa_engine, org_id, ids, families, secrets

    def step_up(self, name: str, **over) -> dict:
        """A valid step-up for `name` (password + the current TOTP code)."""
        return {"password": PASSWORD, "totpCode": pyotp.TOTP(self.secrets[name]).now(), **over}

    def __getitem__(self, name: str) -> str:
        return self.ids[name]

    async def roles(self, name: str) -> list[str]:
        async with self.engine.connect() as conn:
            await service.set_org_guc(conn, self.org_id)
            return sorted(await service.roles_for_user(conn, self.ids[name]))

    async def owner(self) -> str | None:
        async with self.engine.connect() as conn:
            await service.set_org_guc(conn, self.org_id)
            v = (await conn.execute(text("SELECT owner_user_id FROM orgs WHERE id = :o"), {"o": self.org_id})).scalar()
        return str(v) if v else None

    async def audit(self, action: str) -> list[dict]:
        async with self.engine.connect() as conn:
            await service.set_org_guc(conn, self.org_id)
            rows = (
                await conn.execute(
                    text("SELECT actor_id, target, meta FROM audit_log WHERE org_id = :o AND action = :a"),
                    {"o": self.org_id, "a": action},
                )
            ).all()
        return [{"actor": str(r.actor_id), "target": r.target, "meta": r.meta} for r in rows]

    async def live_tokens(self, name: str) -> int:
        async with self.engine.begin() as conn:
            await service.set_bypass_rls(conn)
            return (
                await conn.execute(
                    text("SELECT count(*) FROM refresh_tokens WHERE user_id = :u AND NOT revoked"),
                    {"u": self.ids[name]},
                )
            ).scalar_one()

    def principal(self, name: str, claim: str | None = None) -> Principal:
        """`claim` overrides the role in the token (stale/forged claims)."""
        return Principal(
            user_id=self.ids[name], org_id=self.org_id, roles=[claim or self._token_role(name)],
            username=name, sid=self.families[name],  # the session the token was "minted" for
        )

    async def new_session(self, name: str, claim: str) -> Principal:
        """A principal for a FRESH sign-in by `name` (new refresh-token family),
        carrying `claim` — what the client holds after a forced re-login."""
        family = str(uuid.uuid4())
        async with self.engine.begin() as conn:
            await service.set_bypass_rls(conn)
            await conn.execute(
                text(
                    "INSERT INTO refresh_tokens (id, user_id, token_hash, family_id, expires_at) "
                    "VALUES (:id, :u, :h, :f, now() + interval '1 day')"
                ),
                {"id": str(uuid.uuid4()), "u": self.ids[name], "h": uuid.uuid4().bytes, "f": family},
            )
        return Principal(user_id=self.ids[name], org_id=self.org_id, roles=[claim], username=name, sid=family)

    def _token_role(self, name: str) -> str:
        return "org_admin" if name in ("O", "A", "B") else "member"


async def _seed(sa_engine) -> World:
    org_id, other_org = str(uuid.uuid4()), str(uuid.uuid4())
    spec = {"O": "org_admin", "A": "org_admin", "B": "org_admin", "M": "member", "N": "member", "S": "member"}
    ids = {k: str(uuid.uuid4()) for k in (*spec, "X")}
    families = {k: str(uuid.uuid4()) for k in ids}
    secrets = {k: pyotp.random_base32() for k in MFA_USERS}
    pw_hash = await hash_password_async(PASSWORD)
    async with sa_engine.begin() as conn:
        await service.set_bypass_rls(conn)
        for oid, tag in ((org_id, "own"), (other_org, "oth")):
            await conn.execute(
                text("INSERT INTO orgs (id, name, slug) VALUES (:i, :n, :s)"),
                {"i": oid, "n": tag, "s": f"{tag}-{oid}"},
            )
        rid = {r: (await conn.execute(text("SELECT id FROM roles WHERE name=:n"), {"n": r})).scalar() for r in ("org_admin", "member")}
        for name, role in {**spec, "X": "org_admin"}.items():
            oid = other_org if name == "X" else org_id
            await conn.execute(
                text(
                    "INSERT INTO users (id, org_id, username, password_hash, status, mfa_enrolled, mfa_enrolled_at, mfa_totp_secret_enc) "
                    "VALUES (:i, :o, :u, :pw, :st, :mfa, CASE WHEN :mfa THEN now() END, :sec)"
                ),
                {
                    "i": ids[name], "o": oid, "u": name, "pw": pw_hash,
                    "st": "suspended" if name == "S" else "active",
                    "mfa": name in MFA_USERS,
                    "sec": await cryptor().encrypt(conn, oid, secrets[name]) if name in MFA_USERS else None,
                },
            )
            await conn.execute(
                text("INSERT INTO user_roles (user_id, role_id, org_id) VALUES (:u, :r, :o)"),
                {"u": ids[name], "r": rid[role], "o": oid},
            )
            await conn.execute(
                text(
                    "INSERT INTO refresh_tokens (id, user_id, token_hash, family_id, expires_at) "
                    "VALUES (:id, :u, :h, :f, now() + interval '1 day')"
                ),
                {"id": str(uuid.uuid4()), "u": ids[name], "h": uuid.uuid4().bytes, "f": families[name]},
            )
        # Owner is set AFTER the roles exist: orgs_owner_guard validates it.
        await conn.execute(text("UPDATE orgs SET owner_user_id = :u WHERE id = :o"), {"u": ids["O"], "o": org_id})
    return World(sa_engine, org_id, ids, families, secrets)


@pytest.fixture
async def world(monkeypatch, sa_engine):
    from app import rate_limit

    # The per-IP governance budgets (rate_limit._SENSITIVE_LIMITS) would 429 a
    # suite that deliberately hammers these routes from one address; they have
    # their own test (test_governance_rate_limits_exist).
    for key in [k for k in rate_limit._SENSITIVE_LIMITS if k[1].startswith(("/auth/org/ownership", "/auth/org/delete"))]:
        monkeypatch.delitem(rate_limit._SENSITIVE_LIMITS, key)
    for mod in (members_routes, ownership_routes, org_lifecycle_routes, invites_routes, org_delete_notices):
        monkeypatch.setattr(mod, "engine", sa_engine)
    monkeypatch.setattr(service, "engine", sa_engine)  # record_failed_attempts counts on its own connection
    return await _seed(sa_engine)


@pytest.fixture
async def call(world, monkeypatch):
    """call(as_who, method, path, json) -> httpx.Response through the real app."""
    from app.main import app

    async def _call(who: str | Principal, method: str, path: str, json=None) -> httpx.Response:
        principal = who if isinstance(who, Principal) else world.principal(who)
        if method == "POST" and path == TRANSFER and json is not None and "stepUp" not in json:
            # The acting user's own step-up, as a real client would send. Pass
            # stepUp=None (or your own) in the body to test the other cases.
            actor = next((k for k, v in world.ids.items() if v == principal.user_id), None)
            if actor in world.secrets:
                json = {**json, "stepUp": world.step_up(actor)}
        app.dependency_overrides[get_principal] = lambda: principal
        try:
            async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
                return await c.request(method, path, json=json)
        finally:
            app.dependency_overrides.pop(get_principal, None)

    return _call


def _body(w: World, successor: str | None, role: str = "member", **kw) -> dict:
    return {
        "successorUserId": w[successor] if successor else None,
        "formerOwnerRole": role,
        "confirm": True,
        "operationId": str(uuid.uuid4()),
        **kw,
    }


def _code(r: httpx.Response) -> str:
    return r.json()["error"]["code"]


TRANSFER = "/auth/org/ownership/transfer"


def _role_path(w: World, who: str) -> str:
    return f"/auth/members/{w[who]}/role"


