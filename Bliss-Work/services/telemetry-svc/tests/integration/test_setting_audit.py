"""Phase 8 — changing the workspace's activity-tracking settings is an audited act.

Runs the REAL auth-svc as a subprocess (its own non-superuser database, real hash-chained audit_log) and drives
telemetry's real PUT /telemetry/settings at it, then reads the audit rows back. Opt-in:

    P8_AUTH_DB_URL=postgresql://auth_user:pw@host/authdb        # the role auth-svc connects as
    P8_AUTH_DB_ADMIN_URL=postgresql://postgres:…@host/authdb    # superuser URL for the SAME database (seed + read)
    P8_AUTH_KEYS_DIR=/dir/with/ed25519_private.pem+ed25519_public.pem   # throwaway keys, never the repo's
    TELEMETRY_DATABASE_URL=…  pytest tests/integration/test_setting_audit.py
"""
from __future__ import annotations

import json
import os
import signal
import subprocess
import time
import uuid
from pathlib import Path

import pytest

pytestmark = [pytest.mark.integration, pytest.mark.asyncio(loop_scope="module")]

NEEDED = ("TELEMETRY_DATABASE_URL", "P8_AUTH_DB_URL", "P8_AUTH_DB_ADMIN_URL", "P8_AUTH_KEYS_DIR")
if not all(os.getenv(k) for k in NEEDED):
    pytest.skip("needs " + ", ".join(NEEDED), allow_module_level=True)

httpx = pytest.importorskip("httpx")
pytest_asyncio = pytest.importorskip("pytest_asyncio")
asyncpg = pytest.importorskip("asyncpg")

from app.auth import Principal, require_principal  # noqa: E402
from app.config import settings  # noqa: E402
from app.main import app  # noqa: E402
from app.rate_limit import limiter  # noqa: E402

TOKEN = "e2e-auth-token"
AUTH_SVC = Path(__file__).resolve().parents[3] / "auth-svc"
_current: dict[str, Principal] = {}


def as_user(org, user, *roles):
    _current["p"] = Principal(user_id=user, org_id=org, roles=list(roles) or ["member"], username="u")


def _free_port() -> int:
    import socket

    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@pytest.fixture(scope="module")
def auth_svc():
    port = _free_port()
    shared = AUTH_SVC.parent / "shared"
    keys = os.environ["P8_AUTH_KEYS_DIR"]
    env = {
        **os.environ,
        "AUTH_DATABASE_URL": os.environ["P8_AUTH_DB_URL"], "AUTH_INTERNAL_TOKEN": TOKEN, "KAFKA_BROKERS": "127.0.0.1:1",
        "CAPTCHA_ENABLED": "false", "JWT_PRIVATE_KEY_PATH": f"{keys}/ed25519_private.pem", "JWT_PUBLIC_KEY_PATH": f"{keys}/ed25519_public.pem",
        "PYTHONPATH": ":".join(str(shared / m) for m in (
            "internal_auth", "logging_setup", "crypto", "jwks_auth", "client_ip", "authz_version", "db_pool_metrics",
            "kafka_stuck_metrics", "backoff", "outbox_dlq", "kafka_security", "kafka_lazy_producer", "resilience", "tracing",
            "org_purge_tables", "prune_events", "jwtauth", "internalauth", "kafkaauth")),
    }
    proc = subprocess.Popen([str(AUTH_SVC / ".venv/bin/python"), "-m", "uvicorn", "app.main:app", "--host", "127.0.0.1", "--port", str(port),
                             "--log-level", "warning"], cwd=AUTH_SVC, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            start_new_session=True)
    base = f"http://127.0.0.1:{port}"
    for _ in range(100):
        try:
            if httpx.get(base + "/readyz", timeout=1).status_code == 200:
                break
        except httpx.HTTPError:
            time.sleep(0.25)
    else:
        os.killpg(proc.pid, signal.SIGKILL)
        pytest.fail("auth-svc did not become ready")
    yield base
    os.killpg(proc.pid, signal.SIGKILL)


@pytest_asyncio.fixture(loop_scope="module", scope="module")
async def client(auth_svc):
    limiter.enabled = False
    async with app.router.lifespan_context(app):
        app.dependency_overrides[require_principal] = lambda: _current["p"]
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
            yield c
    app.dependency_overrides.clear()
    limiter.enabled = True


@pytest.fixture(autouse=True)
def _wired(auth_svc):
    settings.auth_internal_base, settings.auth_internal_token = auth_svc, TOKEN
    yield


async def seed_org(*, admin=True):
    org, user = str(uuid.uuid4()), str(uuid.uuid4())
    conn = await asyncpg.connect(os.environ["P8_AUTH_DB_ADMIN_URL"])
    try:
        await conn.execute("INSERT INTO orgs (id, name, slug) VALUES ($1,'A Co',$2)", uuid.UUID(org), f"a-{org}")
        await conn.execute("INSERT INTO users (id, org_id, username, password_hash) VALUES ($1,$2,$3,'x')", uuid.UUID(user), uuid.UUID(org), f"u-{user[:8]}")
        await conn.execute("INSERT INTO user_roles (user_id, role_id, org_id) SELECT $1, id, $2 FROM roles WHERE name = $3",
                           uuid.UUID(user), uuid.UUID(org), "org_admin" if admin else "member")
    finally:
        await conn.close()
    return org, user


async def audit_rows(org):
    conn = await asyncpg.connect(os.environ["P8_AUTH_DB_ADMIN_URL"])
    try:
        rows = await conn.fetch("SELECT action, actor_id::text AS actor, target, meta, seq, at FROM audit_log "
                                "WHERE org_id = $1 AND action LIKE 'org.activity_%' ORDER BY seq", uuid.UUID(org))
        return [{**dict(r), "meta": json.loads(r["meta"]) if isinstance(r["meta"], str) else r["meta"]} for r in rows]
    finally:
        await conn.close()


async def current(client):
    return (await client.get("/telemetry/settings")).json()


async def test_turning_tracking_off_is_audited_with_actor_organisation_time_and_the_change(client):
    org, admin = await seed_org()
    as_user(org, admin, "org_admin")
    r = await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300},
                         headers={"x-request-id": "req-77", "user-agent": "Mozilla/5.0 (Audit)", "x-forwarded-for": "203.0.113.5"})
    assert r.status_code == 200 and (await current(client))["enabled"] is False
    [row] = await audit_rows(org)
    assert (row["action"], row["actor"], row["target"]) == ("org.activity_tracking_changed", admin, org)
    assert row["at"] is not None                                    # stamped by the audit log itself
    m = row["meta"]
    assert (m["setting"], m["previous"], m["new"], m["reportedBy"]) == ("activity.tracking_enabled", True, False, "telemetry-svc")
    assert (m["requestId"], m["ip"], m["userAgent"]) == ("req-77", "203.0.113.5", "Mozilla/5.0 (Audit)") and m["eventId"]


async def test_each_changed_field_is_its_own_row_and_an_unchanged_save_writes_nothing(client):
    org, admin = await seed_org()
    as_user(org, admin, "org_admin")
    await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 900})
    rows = await audit_rows(org)
    assert [r["action"] for r in rows] == ["org.activity_tracking_changed", "org.activity_idle_threshold_changed"]
    assert (rows[1]["meta"]["previous"], rows[1]["meta"]["new"]) == (300, 900)
    await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 900})    # nothing changed
    assert len(await audit_rows(org)) == 2
    assert [r["seq"] for r in await audit_rows(org)] == sorted(r["seq"] for r in await audit_rows(org))   # one chain, in order


async def test_a_member_cannot_change_a_setting_and_nothing_is_audited(client):
    org, member = await seed_org(admin=False)
    as_user(org, member)                                           # an ordinary member
    r = await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})
    assert r.status_code == 403 and (await current(client))["enabled"] is True
    assert await audit_rows(org) == []


async def test_if_the_audit_cannot_be_written_the_change_is_not_made(client, monkeypatch):
    org, admin = await seed_org()
    as_user(org, admin, "org_admin")
    good = settings.auth_internal_base
    monkeypatch.setattr(settings, "auth_internal_base", "http://127.0.0.1:1")                 # auth-svc unreachable
    r = await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})
    assert r.status_code == 503 and (await current(client))["enabled"] is True                # unchanged
    monkeypatch.setattr(settings, "auth_internal_base", good)
    monkeypatch.setattr(settings, "auth_internal_token", "wrong")                              # auth-svc answers 401
    assert (await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})).status_code == 503
    monkeypatch.setattr(settings, "auth_internal_token", "")                                   # not configured: fail CLOSED
    assert (await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})).status_code == 503
    assert (await current(client))["enabled"] is True and await audit_rows(org) == []
    monkeypatch.setattr(settings, "auth_internal_token", TOKEN)                                # recovered: the same request now lands, once
    assert (await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})).status_code == 200
    assert len(await audit_rows(org)) == 1


async def test_an_admin_auth_svc_no_longer_recognises_cannot_change_a_setting(client):
    org, admin = await seed_org()
    as_user(org, admin, "org_admin")                                # the (still-valid) token says admin…
    conn = await asyncpg.connect(os.environ["P8_AUTH_DB_ADMIN_URL"])
    try:
        await conn.execute("DELETE FROM user_roles WHERE user_id = $1", uuid.UUID(admin))   # …but the role was just revoked
    finally:
        await conn.close()
    r = await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})
    assert r.status_code == 403 and (await current(client))["enabled"] is True and await audit_rows(org) == []


async def test_an_admin_of_one_org_cannot_have_a_change_recorded_in_another_orgs_log(client):
    org_a, admin_a = await seed_org()
    org_b, admin_b = await seed_org()
    as_user(org_b, admin_a, "org_admin")                            # org A's admin presented under org B
    r = await client.put("/telemetry/settings", json={"enabled": False, "idleThresholdSeconds": 300})
    assert r.status_code == 403 and await audit_rows(org_b) == [] and await audit_rows(org_a) == []
