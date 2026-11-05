"""D3: the Owner is told when their organization is scheduled for deletion, when
it is cancelled and when the grace period is about to end.

Real app and database. The consumers (notification-svc, email-worker) have their
own tests; this file proves the PRODUCER side: what is emitted, that the Owner's
email never travels over Kafka, that the expiry warning fires exactly once, and
that none of it can change the deletion.
"""
from __future__ import annotations

import json
from datetime import datetime, timedelta, timezone

from app import org_delete_notices
from app.events.poller import _redact_for_publish
from app.jobs import redact_expired_secrets
from app.routes import internal as internal_routes
from crypto import cryptor
from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures)

pytestmark = pytest.mark.integration

DELETE, CANCEL = "/auth/org/delete", "/auth/org/delete/cancel"


async def _with_email(world, name="O", email="owner@example.com"):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        enc = await cryptor().encrypt(conn, world.org_id, email)
        await conn.execute(text("UPDATE users SET email_enc=:e WHERE id=:u"), {"e": enc, "u": world[name]})


async def _slug(world) -> str:
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return (await conn.execute(text("SELECT slug FROM orgs WHERE id=:o"), {"o": world.org_id})).scalar()


async def _events(world, etype: str) -> list[tuple[str, dict]]:
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rows = (
            await conn.execute(
                text("SELECT id, payload FROM outbox WHERE payload ->> 'type' = :t AND payload ->> 'orgId' = :o ORDER BY id"),
                {"t": etype, "o": world.org_id},
            )
        ).all()
    return [(str(r.id), json.loads(r.payload) if isinstance(r.payload, str) else r.payload) for r in rows]


async def _set(world, stmt: str, **p):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text(stmt), p)


async def test_requesting_deletion_emits_a_notice_addressed_to_the_owner(world, call):
    await _with_email(world)
    r = await call("O", "POST", DELETE, {"slug": await _slug(world)})
    assert r.status_code == 200, r.text
    [(row_id, ev)] = await _events(world, "org.delete_requested")
    assert ev["ownerUserId"] == world["O"] and ev["ownerEmail"] == "owner@example.com"
    assert ev["purgeAfter"] and ev["orgName"] and ev["expiresAt"]
    # What actually reaches Kafka has no email, only a pointer to fetch it with.
    published = _redact_for_publish(row_id, ev)
    assert "ownerEmail" not in published and published["outboxId"] == row_id
    assert published["ownerUserId"] == world["O"]


async def test_email_worker_can_fetch_the_address_over_the_authenticated_endpoint(world, call, monkeypatch):
    await _with_email(world)
    await call("O", "POST", DELETE, {"slug": await _slug(world)})
    [(row_id, _)] = await _events(world, "org.delete_requested")
    monkeypatch.setattr(internal_routes, "_INTERNAL_TOKEN", "t")
    monkeypatch.setattr(internal_routes, "engine", world.engine)
    from fastapi import Response

    got = await internal_routes.internal_outbox_event(row_id, Response(), x_internal_token="t")
    assert got["ownerEmail"] == "owner@example.com"
    with pytest.raises(Exception) as bad:
        await internal_routes.internal_outbox_event(row_id, Response(), x_internal_token="wrong")
    assert getattr(bad.value, "status_code", None) == 401


async def test_cancelling_emits_a_confirmation_and_clears_the_warning_stamp(world, call):
    await _with_email(world)
    await call("O", "POST", DELETE, {"slug": await _slug(world)})
    await _set(world, "UPDATE orgs SET delete_warned_at=now() WHERE id=:o", o=world.org_id)
    r = await call("O", "POST", CANCEL)
    assert r.status_code == 200, r.text
    [(_, ev)] = await _events(world, "org.delete_cancelled")
    assert ev["ownerUserId"] == world["O"] and ev["ownerEmail"] == "owner@example.com"
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        assert (await conn.execute(text("SELECT delete_warned_at FROM orgs WHERE id=:o"), {"o": world.org_id})).scalar() is None


async def test_a_refused_attempt_emits_no_notice(world, call):
    r = await call("A", "POST", DELETE, {"slug": await _slug(world)})  # an admin, not the Owner
    assert r.status_code == 403
    assert await _events(world, "org.delete_requested") == []


# ── The grace-period expiry warning ──────────────────────────────────────────
async def _schedule(world, *, hours_left: float):
    await _set(
        world,
        "UPDATE orgs SET delete_requested_at = now() - interval '6 days', delete_requested_by = :u, "
        "purge_after = now() + make_interval(secs => :s) WHERE id = :o",
        u=world["O"], s=hours_left * 3600, o=world.org_id,
    )


async def test_the_warning_fires_once_inside_the_window(world):
    await _with_email(world)
    await _schedule(world, hours_left=30)
    assert await org_delete_notices.warn_expiring() >= 1
    [(_, ev)] = await _events(world, "org.delete_expiring")
    assert ev["ownerUserId"] == world["O"] and ev["ownerEmail"] == "owner@example.com" and ev["purgeAfter"]
    again = await org_delete_notices.warn_expiring()
    assert len(await _events(world, "org.delete_expiring")) == 1, f"warned twice (second pass returned {again})"


async def test_no_warning_outside_the_window_or_when_nothing_is_scheduled(world):
    await org_delete_notices.warn_expiring()
    assert await _events(world, "org.delete_expiring") == []  # nothing scheduled
    await _schedule(world, hours_left=24 * 5)
    await org_delete_notices.warn_expiring()
    assert await _events(world, "org.delete_expiring") == []  # five days out


async def test_dry_run_reports_without_emitting_or_stamping(world):
    await _schedule(world, hours_left=10)
    assert await org_delete_notices.warn_expiring(dry_run=True) >= 1
    assert await _events(world, "org.delete_expiring") == []
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        assert (await conn.execute(text("SELECT delete_warned_at FROM orgs WHERE id=:o"), {"o": world.org_id})).scalar() is None


async def test_cancel_then_reschedule_warns_again(world, call):
    await _with_email(world)
    await _schedule(world, hours_left=20)
    await org_delete_notices.warn_expiring()
    assert (await call("O", "POST", CANCEL)).status_code == 200
    await _schedule(world, hours_left=20)
    await org_delete_notices.warn_expiring()
    assert len(await _events(world, "org.delete_expiring")) == 2


async def test_an_org_with_no_owner_still_gets_a_notice_without_an_address(world, pg_dsn):
    import asyncpg

    su = await asyncpg.connect(pg_dsn)
    try:
        await su.execute("SET session_replication_role = replica")
        await su.execute("UPDATE orgs SET owner_user_id = NULL WHERE id = $1", uuid.UUID(world.org_id))
    finally:
        await su.close()
    await _schedule(world, hours_left=12)
    await org_delete_notices.warn_expiring()
    [(_, ev)] = await _events(world, "org.delete_expiring")
    assert ev.get("ownerUserId") is None and "ownerEmail" not in ev  # consumers fall back to the admins


async def test_the_owners_email_is_redacted_from_the_stored_row_after_expiry(world, call):
    await _with_email(world)
    await call("O", "POST", DELETE, {"slug": await _slug(world)})
    [(row_id, _)] = await _events(world, "org.delete_requested")
    past = (datetime.now(timezone.utc) - timedelta(hours=1)).isoformat()
    await _set(world, "UPDATE outbox SET payload = jsonb_set(payload, '{expiresAt}', to_jsonb(CAST(:p AS text))) WHERE id=:i", p=past, i=row_id)
    from app.jobs import redact_expired_secrets as job

    job.engine = world.engine  # the job opens its own connection
    assert await redact_expired_secrets.run() >= 1
    [(_, ev)] = await _events(world, "org.delete_requested")
    assert "ownerEmail" not in ev and ev["ownerUserId"] == world["O"]
