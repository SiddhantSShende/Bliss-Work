"""Query/time helpers for the timeline, sessions, and roster routes.

Split out of `timeline.py`: the route handlers stay in that file; the pieces
below are the per-row decrypt, the login/logout lookup, and the clock/window
math they share.
"""
from __future__ import annotations

import json
from datetime import datetime, timedelta, timezone

from sqlalchemy import text

from crypto import CryptoError, cryptor

from ..config import settings
from ..logging_setup import log


async def _detail(db, org_id: str, blob) -> dict[str, str] | None:
    """Decrypt the per-row detail, or return None.

    A row whose detail cannot be decrypted is NOT an error worth failing the
    whole page for: after a crypto-shred (right-to-erasure deletes the org's
    DEK) every historical blob becomes permanently unreadable BY DESIGN, and the
    timeline should still render the surrounding metadata rather than 500.
    """
    if blob is None:
        return None
    try:
        raw = await cryptor().decrypt(db, org_id, blob)
    except CryptoError:
        log.info("detail_undecryptable", org_id=org_id)
        return None
    if not raw:
        return None
    try:
        parsed = json.loads(raw)
    except ValueError:
        return None
    return {k: str(v) for k, v in parsed.items()} if isinstance(parsed, dict) else None


async def _last_auth_actions(db, org_id: str) -> dict[str, tuple[datetime | None, datetime | None]]:
    """Most recent login and logout per member, from the server-observed rows.

    Bounded to the VISIBLE window (not the 90-day retention window) and to
    `category = 'auth'`, which the (org_id, user_id, occurred_at DESC) index
    serves directly.

    The window matters for consistency, not just for policy: this feeds the
    roster's last-login column, which sits beside a timeline that now stops at
    seven days. Reading the retention window here would report an 89-day-old
    sign-in next to a list that claims to hold everything.
    """
    rows = (
        await db.execute(
            text(
                """
                SELECT user_id,
                       MAX(occurred_at) FILTER (WHERE action = 'login')  AS last_login,
                       MAX(occurred_at) FILTER (WHERE action = 'logout') AS last_logout
                  FROM activity_events
                 WHERE org_id = :org AND category = 'auth'
                   AND occurred_at >= now() - make_interval(days => :days)
                 GROUP BY user_id
                """
            ),
            {"org": org_id, "days": settings.visible_window_days},
        )
    ).all()
    return {str(r.user_id): (r.last_login, r.last_logout) for r in rows}


def _now() -> datetime:
    return datetime.now(timezone.utc)


def _start_of_today() -> datetime:
    return _now().replace(hour=0, minute=0, second=0, microsecond=0)


def _visible_floor() -> datetime:
    """The oldest moment the per-event detail views may show.

    The timeline and the session list are the intrusive surfaces — a
    minute-by-minute record of one named person — and they were the only
    endpoints here with NO time bound at all: cursor and limit only, so "Load
    older" walked back through the full 90-day retention horizon.

    Clamping here rather than in the client is the point. A frontend-only limit
    is a suggestion, and it would have left the same data one curl away.

    Note the pagination falls out for free: once the query is floored, the
    keyset walk simply runs out of rows and `next_cursor` goes null at the
    boundary, so the "Load older" buttons disappear on their own.
    """
    return _now() - timedelta(days=settings.visible_window_days)


def _state(has_open_session: bool, last_seen: datetime | None) -> str:
    """Three states, where presence today has only two.

    A session stays open while a tab is open but the person is away from the
    keyboard; the sweeper is what eventually turns that into offline. Reporting
    'idle' in between is the difference between "their laptop is on" and "they
    are working" — which is the whole point of the distinction.
    """
    if not has_open_session or last_seen is None:
        return "offline"
    age = (_now() - last_seen).total_seconds()
    if age > settings.session_timeout_seconds:
        return "offline"  # sweeper has not caught it yet, but it is gone
    return "online" if age <= 120 else "idle"
