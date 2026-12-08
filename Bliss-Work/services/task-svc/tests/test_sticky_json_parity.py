"""The direct-JSON inbox path must be indistinguishable from the pydantic DTO path.

`/tasks/inbox` and `/tasks/sticky` used to build `StickyTaskDTO` models and let FastAPI validate and
re-serialize them. They now serialize the same rows straight to JSON (see `_sticky_json`), which saves
roughly a quarter of the request's CPU. Clients must not be able to tell the difference: same keys, same
key order, same values, same null handling, same participants payload.

No DB: `_sticky_fetch` (the only DB/crypto step, shared by both paths) is replaced with fixed rows.
"""
from __future__ import annotations

import json
from datetime import datetime, timezone
from types import SimpleNamespace
from uuid import UUID

import pytest

from app.auth import Principal
from app.routes import tasks_read

pytestmark = pytest.mark.asyncio

ORG = "00000000-0000-0000-0000-0000000000aa"
PRINCIPAL = Principal(user_id="00000000-0000-0000-0000-0000000000bb", org_id=ORG, roles=["member"], username="u")


def _row(i: int, **over):
    base = dict(
        id=UUID(int=i + 1),
        org_id=UUID(ORG),
        project_id=None,
        channel_id=None,
        sender_id=UUID(int=9000 + i),
        sender_username="sender",
        sender_display_name="",
        status="SENT",
        status_version=1,
        assigned_at=datetime(2026, 12, 1, 9, 30, 15, 123456, tzinfo=timezone.utc),
        acknowledged_at=None,
        completed_at=None,
        ignored_at=None,
        left_at=None,
        reviewed_at=None,
        review_rating=None,
        deadline_at=None,
        missed_at=None,
        reassign_count=0,
        reassigned_at=None,
        title_enc=b"t",
        description_enc=b"d",
        review_enc=None,
        participants=[],
    )
    base.update(over)
    return SimpleNamespace(**base)


ROWS = [
    _row(0),
    _row(
        1,
        project_id=UUID(int=77),
        channel_id=UUID(int=78),
        sender_display_name='Zoë "Z" O\'Neil \\ 日本語  ',
        status="ACKNOWLEDGED",
        status_version=4,
        acknowledged_at=datetime(2026, 12, 2, tzinfo=timezone.utc),
        deadline_at=datetime(2026, 12, 9, 17, 0, tzinfo=timezone.utc),
        reassign_count=2,
        reassigned_at=datetime(2026, 12, 3, tzinfo=timezone.utc),
        participants=[{"userId": "a", "username": "ann", "status": "SENT"}, {"userId": "b", "username": "bo<>&", "status": "COMPLETED"}],
    ),
    _row(
        2,
        status="COMPLETED",
        status_version=7,
        completed_at=datetime(2026, 12, 4, tzinfo=timezone.utc),
        reviewed_at=datetime(2026, 12, 5, tzinfo=timezone.utc),
        review_rating=5,
        missed_at=datetime(2026, 12, 1, tzinfo=timezone.utc),
    ),
]
# (title, description, review) per row; None is how an absent ciphertext decrypts.
PLAINTEXTS = ["Title 0", "Desc 0", None, "Tïtle \"1\" \n 😀", "Línea\ttab", "Great job", None, None, "Reviewed"]


@pytest.fixture(autouse=True)
def _fake_fetch(monkeypatch):
    async def fake(principal, statuses, limit, offset, participants_text=False):
        rows = []
        for r in ROWS:
            c = SimpleNamespace(**vars(r))
            if participants_text:  # what Postgres hands back for `::text`
                c.participants = json.dumps(r.participants) if r.participants else "[]"
            rows.append(c)
        return rows, list(PLAINTEXTS)

    monkeypatch.setattr(tasks_read, "_sticky_fetch", fake)


async def test_json_body_equals_the_dto_serialization():
    dto = await tasks_read._sticky_list(PRINCIPAL)
    expected = [d.model_dump(mode="json") for d in dto]
    resp = await tasks_read._sticky_json(PRINCIPAL)
    assert resp.media_type == "application/json"
    assert json.loads(resp.body) == expected


async def test_key_order_is_the_dto_field_order():
    resp = await tasks_read._sticky_json(PRINCIPAL)
    got = json.loads(resp.body, object_pairs_hook=lambda p: [k for k, _ in p])
    assert got[0] == list(tasks_read.StickyTaskDTO.model_fields)


async def test_empty_result_is_an_empty_array():
    async def none(*a, **k):
        return [], []

    tasks_read._sticky_fetch = none  # restored by the autouse monkeypatch teardown
    resp = await tasks_read._sticky_json(PRINCIPAL)
    assert resp.body == b"[]"


async def test_unicode_and_control_characters_round_trip():
    resp = await tasks_read._sticky_json(PRINCIPAL)
    body = json.loads(resp.body)
    assert body[1]["title"] == 'Tïtle "1" \n 😀'
    assert body[1]["senderDisplayName"] == ROWS[1].sender_display_name
    assert body[1]["participants"][1]["username"] == "bo<>&"


async def test_missing_plaintext_becomes_empty_string_for_title_and_description_but_null_review():
    resp = await tasks_read._sticky_json(PRINCIPAL)
    body = json.loads(resp.body)
    assert body[2]["title"] == "" and body[2]["description"] == ""
    assert body[0]["review"] is None
    assert body[2]["review"] == "Reviewed"
