"""Structural guard for G-03: every way an organisation can be permanently deleted must queue the durable AEIV notice.

An organisation is destroyed by exactly one function, `jobs.purge_orgs.purge_one` (it is the only place that sets `orgs.deleted_at`), called by the
user-requested purge (`purge_orgs.run`) and by the billing-driven executor (`billing.deletion._purge`). If someone adds a second deleter, or
`purge_one` stops queueing the notice, AEIV would silently keep charging for a deleted organisation: this test fails first."""
from __future__ import annotations

import pathlib
import re

APP = pathlib.Path(__file__).resolve().parents[1] / "app"


def _py():
    return [p for p in APP.rglob("*.py") if "__pycache__" not in p.parts]


def test_only_purge_one_sets_deleted_at():
    writers = [p.relative_to(APP).as_posix() for p in _py()
               if re.search(r"SET\s+deleted_at\s*=", p.read_text(), re.IGNORECASE) and "orgs" in p.read_text()]
    assert writers == ["jobs/purge_orgs.py"], writers


def test_purge_one_queues_the_aeiv_notice_inside_its_own_transaction():
    src = (APP / "jobs" / "purge_orgs.py").read_text()
    body = src[src.index("async def purge_one("):src.index("async def run(")]
    assert "aeiv_deletion_notice.enqueue(conn, org_id)" in body
    assert body.index("aeiv_deletion_notice.enqueue") < body.index("enqueue_event("), "the notice must be queued before the org.deleted event"


def test_the_only_callers_of_purge_one_are_the_two_known_deletion_paths():
    callers = sorted(p.relative_to(APP).as_posix() for p in _py() if re.search(r"\bpurge_one\(", p.read_text()) and p.name != "purge_orgs.py")
    assert callers == ["billing/deletion.py"], callers          # (purge_orgs.run is the other, inside purge_orgs.py itself)
    assert "await purge_one(conn, org_id, slug, requested_by)" in (APP / "jobs" / "purge_orgs.py").read_text()


def test_nothing_else_calls_the_aeiv_deletion_endpoint_so_there_is_a_single_durable_sender():
    senders = sorted(p.relative_to(APP).as_posix() for p in _py() if "notify_deleted(" in p.read_text() and p.name != "aeiv_client.py")
    assert senders == ["billing/aeiv_deletion_notice.py"], senders
