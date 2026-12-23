"""The organisation's tracking switch applied to client-reported beacon events (audit MSA-08).

`classify` is a pure function so the rule is written down once and unit-tested; routes/ingest.py applies it
to every beacon, the one write path a (possibly modified) desktop client can reach.

The rule (docs/TELEMETRY.md, "Organisation switch"):

* Organisation tracking ON (the existing `tracking_settings.enabled`): every client-reported event is stored,
  exactly as before.
* Organisation tracking OFF: nothing new is stored from the client EXCEPT the security / audit records —
  category 'security' (a refused screen-capture attempt) and the file open/download audit source
  (`attachment.opened` / `attachment.downloaded`), of which only the derived `file.*` security row is kept,
  never the engagement row. This includes the Windows OS-level capture events (`app.focus`, `os.idle`):
  the action name, not the client-claimed category, decides, so a modified client cannot launder them as
  'security'. Server-observed events (the Kafka consumer) are product records, not client monitoring, and
  are not touched here.
* If the switch cannot be read, the org counts as OFF (fail closed).
* A dropped event is dropped silently: no error, not counted in `accepted`, and it never reaches the
  derived-interval, rollup or session paths. The desktop client deletes the batch on any 2xx, so an old
  build that keeps sending events causes no retry storm.

There is NO per-member consent record here: capture is governed by the organisation's switch.
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import Literal

from sqlalchemy.ext.asyncio import AsyncSession

from .ingest import FILE_SECURITY_ACTIONS  # re-exported there; importing security_mirror first is circular
from .intervals import get_settings
from .logging_setup import log

Disposition = Literal["store", "mirror_only", "drop"]

# The Windows OS-level capture actions (apps/desktop/src/main/activity-outbox.ts `toWire`: kind 'app' | 'idle').
CAPTURE_ACTIONS = frozenset({"app.focus", "os.idle"})


@dataclass(frozen=True)
class TrackingState:
    """What the server knows when a beacon arrives. The default is the fail-closed value."""

    org_enabled: bool = False


def classify(action: str, category: str, state: TrackingState) -> Disposition:
    """What to do with ONE client-reported event.

    `category` must be the EFFECTIVE category (already clamped to the set a client may claim), so an
    unknown value has already become 'navigation' and cannot match 'security'.
    """
    if state.org_enabled:
        return "store"
    if action in CAPTURE_ACTIONS:
        return "drop"  # whatever category the client put on it
    if category == "security":
        return "store"
    if action in FILE_SECURITY_ACTIONS:
        return "mirror_only"
    return "drop"


async def load_state(db: AsyncSession, org_id: str) -> TrackingState:
    """The org switch, read NOW and never cached, so a switch-off applies to the very next request.

    The lookup runs inside its own SAVEPOINT: a failed statement poisons a Postgres transaction, and the
    beacon's own work (the session touch, the batch claim) must not be lost because a lookup failed. A
    failure is fail-closed: the org counts as OFF (only security records are stored).
    """
    try:
        async with db.begin_nested():
            return TrackingState(org_enabled=(await get_settings(db, org_id)).enabled)
    except Exception as exc:  # noqa: BLE001 — fail closed on ANY lookup failure
        log.warning("tracking_state_lookup_failed", error=type(exc).__name__)
        return TrackingState()
