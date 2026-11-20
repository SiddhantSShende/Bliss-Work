"""Reconciliation: closes the gap when a webhook is missed or delayed.

Everything pulled goes through the SAME store+apply path as a webhook (unique
event id, version check), so a replay is harmless."""
from __future__ import annotations

from datetime import datetime, timezone

from sqlalchemy import text

from .. import service
from ..db import engine
from ..logging_config import log
from . import aeiv_client, events

MAX_PAGES = 20


async def pull_events() -> int:
    """GET /events?after=<last stored id>, oldest first, applying anything new."""
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        after = (await conn.execute(
            text("SELECT event_id FROM billing_events ORDER BY event_id DESC LIMIT 1"))).scalar()
    applied = 0
    for _ in range(MAX_PAGES):
        try:
            page = await aeiv_client.get_events(after=after)
        except aeiv_client.AeivError as e:
            if e.status == 400 and e.code == "unknown_cursor" and after:
                log.error("aeiv_unknown_cursor", after=after)  # alert; start over, dedupe protects us
                after = None
                continue
            raise
        for env in page.get("events", []):
            if not isinstance(env, dict) or "id" not in env:
                continue
            async with engine.begin() as conn:
                await service.set_bypass_rls(conn)
                stored = await events.store_event(conn, env, signature_status="pulled")
            if stored:
                await events.process_event(str(env["id"]))
                applied += 1
            after = str(env["id"])
        if not page.get("has_more"):
            break
    return applied


async def pull_snapshot(org_id: str, now: datetime | None = None) -> events.Outcome | None:
    """GET /subscriptions/{org} and apply it as a synthetic `subscription.updated`
    (id derived from subscription id + version => idempotent, version-checked)."""
    snap = await aeiv_client.get_subscription(org_id)
    if not snap or not snap.get("aeiv_subscription_id") or not isinstance(snap.get("version"), int):
        return None
    env = {"id": f"snap_{snap['aeiv_subscription_id']}_{snap['version']}", "type": "subscription.updated",
           "api_version": "1", "created_at": datetime.now(timezone.utc).isoformat(), "data": snap}
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await events.store_event(conn, env, signature_status="pulled")
    return await events.process_event(env["id"], now)
