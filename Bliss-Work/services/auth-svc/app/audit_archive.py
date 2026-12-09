"""Independent, append-only copy of the sequenced audit log.

audit_log is hash-chained, append-only for ordinary sessions and (after
scripts/provision-audit-roles.sql) writable only through audit_append(). None of
that helps if someone with enough database power rewrites or deletes history in
authdb itself. So every sequenced entry is also copied, by this module, into a
SEPARATE database under SEPARATE credentials (infra/postgres/audit/archive-init.sql):
the archive's writer role can INSERT and SELECT and nothing else, so even an
attacker holding auth-svc's credentials cannot alter what was already archived.

Two jobs:

* ``Exporter`` copies entries the archive does not have yet. Idempotent
  (``ON CONFLICT DO NOTHING`` on (org, seq)), resumable (it asks the archive
  where it stopped), and it REFUSES to paper over a hole: if authdb's next entry is
  not the archive's last + 1, authdb is missing history, so it stops and reports
  rather than archiving a gap as though it were normal.
* ``reconcile`` compares the two and reports every way they can disagree: an entry
  deleted from authdb, an entry whose content or hash differs, a broken chain on
  either side, a sequence hole. Entries authdb has that the archive does not are
  only LAG (reported separately) — the exporter has not run yet.

What this does not defend against, stated plainly: a Postgres superuser on the
cluster that hosts BOTH databases, and truncation of the tail of both. The daily
anchor (newest entry_hash per org, ``--anchor``) is meant to be shipped to storage
the database operators cannot write to.
"""
from __future__ import annotations

import asyncio
import json
import os
import time
from dataclasses import dataclass, field

import asyncpg
from prometheus_client import Counter, Gauge
from sqlalchemy import text

from . import service
from .db import engine
from .logging_config import log

BATCH = 500
LOOP_SECONDS = 30

ENABLED = Gauge("audit_archive_enabled", "1 when an external audit archive is configured, else 0", multiprocess_mode="livemax")
LAG = Gauge("audit_archive_lag_entries", "Sequenced audit entries in authdb not yet in the external archive", multiprocess_mode="livemax")
LAST_SUCCESS = Gauge("audit_archive_last_success_timestamp_seconds", "Unix time of the last complete export pass", multiprocess_mode="livemax")
FAILURES = Counter("audit_archive_export_failures_total", "Failed audit-archive export passes")
GAPS = Counter("audit_archive_authdb_gaps_total", "Times authdb was missing history the archive already holds")


@dataclass
class Discrepancy:
    kind: str  # missing_in_authdb | mismatch | archive_chain_broken | authdb_chain_broken | authdb_sequence_hole
    org_id: str
    seq: int | None = None
    detail: str = ""


@dataclass
class Report:
    discrepancies: list[Discrepancy] = field(default_factory=list)
    lag: int = 0  # entries authdb has that the archive does not (not tampering)
    orgs: int = 0
    anchors: dict[str, str] = field(default_factory=dict)  # org -> newest archived entry_hash (hex)

    @property
    def ok(self) -> bool:
        return not self.discrepancies


def archive_url() -> str:
    return os.environ.get("AUDIT_ARCHIVE_DATABASE_URL", "")


async def connect() -> asyncpg.Connection | None:
    url = archive_url()
    return await asyncpg.connect(url, timeout=5) if url else None


def _canonical(meta) -> str | None:
    return service._canonical_meta(meta) if meta is not None else None  # noqa: SLF001 - one definition of the hashed bytes


async def _authdb_rows(org_id: str, *, after_seq: int = 0, limit: int | None = None) -> list:
    async with engine.connect() as conn:
        await service.set_bypass_rls(conn)
        q = (
            "SELECT id, actor_id, action, target, meta, at, prev_hash, entry_hash, seq FROM audit_log "
            "WHERE org_id = :o AND seq IS NOT NULL AND seq > :s ORDER BY seq"
        )
        if limit:
            q += " LIMIT :l"
        return list((await conn.execute(text(q), {"o": org_id, "s": after_seq, "l": limit})).all())


async def _authdb_heads() -> dict[str, int]:
    async with engine.connect() as conn:
        await service.set_bypass_rls(conn)
        rows = (await conn.execute(text("SELECT org_id, max(seq) AS m FROM audit_log WHERE seq IS NOT NULL GROUP BY org_id"))).all()
    return {str(r.org_id): int(r.m) for r in rows}


async def _archive_heads(arc: asyncpg.Connection) -> dict[str, int]:
    return {str(r["org_id"]): int(r["m"]) for r in await arc.fetch("SELECT org_id, max(seq) AS m FROM audit_archive GROUP BY org_id")}


async def export_once(arc: asyncpg.Connection) -> int:
    """Copy everything the archive lacks. Returns the number of entries copied.
    Raises on any failure (the loop counts it and tries again)."""
    copied = 0
    auth_heads, arc_heads = await _authdb_heads(), await _archive_heads(arc)
    lag = 0
    for org, head in auth_heads.items():
        done = arc_heads.get(org, 0)
        while done < head:
            rows = await _authdb_rows(org, after_seq=done, limit=BATCH)
            if not rows:
                break
            if int(rows[0].seq) != done + 1:
                GAPS.inc()
                log.error("audit_archive_authdb_gap", org_id=org, archived_up_to=done, authdb_next=int(rows[0].seq))
                raise RuntimeError(f"authdb is missing audit entries {done + 1}..{int(rows[0].seq) - 1} for org {org}")
            for prev, cur in zip(rows, rows[1:]):
                if int(cur.seq) != int(prev.seq) + 1 or bytes(cur.prev_hash) != bytes(prev.entry_hash):
                    GAPS.inc()
                    log.error("audit_archive_authdb_gap", org_id=org, after_seq=int(prev.seq), authdb_next=int(cur.seq))
                    raise RuntimeError(f"authdb is missing audit entries after {int(prev.seq)} for org {org}")
            await arc.executemany(
                "INSERT INTO audit_archive (org_id, seq, entry_id, actor_id, action, target, meta, at, prev_hash, entry_hash) "
                "VALUES ($1,$2,$3,$4,$5,$6,$7::jsonb,$8,$9,$10) ON CONFLICT (org_id, seq) DO NOTHING",
                [
                    (org, int(r.seq), r.id, r.actor_id, r.action, r.target,
                     _canonical(r.meta), r.at, bytes(r.prev_hash), bytes(r.entry_hash))
                    for r in rows
                ],
            )
            copied += len(rows)
            done = int(rows[-1].seq)
        lag += max(0, head - done)
    LAG.set(lag)
    return copied


async def run(stop: asyncio.Event) -> None:
    """Background loop. Never raises; failures are counted, logged and retried."""
    ENABLED.set(1 if archive_url() else 0)
    if not archive_url():
        log.warning("audit_archive_not_configured", detail="AUDIT_ARCHIVE_DATABASE_URL is unset: audit entries have no independent copy")
        return
    while not stop.is_set():
        try:
            arc = await connect()
            try:
                n = await export_once(arc)
            finally:
                await arc.close()
            LAST_SUCCESS.set(time.time())
            if n:
                log.info("audit_archive_exported", entries=n)
        except Exception as exc:  # noqa: BLE001 - the loop must survive archive/db outages
            FAILURES.inc()
            log.error("audit_archive_export_failed", error=str(exc)[:200])
        try:
            await asyncio.wait_for(stop.wait(), timeout=LOOP_SECONDS)
        except asyncio.TimeoutError:
            pass


def _chain_problems(org: str, rows: list[dict]) -> list[Discrepancy]:
    """Recompute an archived chain from the archive's own rows."""
    out: list[Discrepancy] = []
    prev_hash = None
    expected = 1
    for r in rows:
        if int(r["seq"]) != expected:
            out.append(Discrepancy("archive_chain_broken", org, int(r["seq"]), f"sequence hole before {int(r['seq'])}"))
            expected = int(r["seq"])
        if prev_hash is not None and bytes(r["prev_hash"]) != prev_hash:
            out.append(Discrepancy("archive_chain_broken", org, int(r["seq"]), "prev_hash does not match previous entry"))
        recomputed = service._audit_entry_hash(  # noqa: SLF001
            bytes(r["prev_hash"]), org,
            str(r["actor_id"]) if r["actor_id"] is not None else None,
            r["action"], r["target"], _canonical(r["meta"]), r["at"], int(r["seq"]),
        )
        if recomputed != bytes(r["entry_hash"]):
            out.append(Discrepancy("archive_chain_broken", org, int(r["seq"]), "entry_hash does not match content"))
        prev_hash = bytes(r["entry_hash"])
        expected = int(r["seq"]) + 1
    return out


async def reconcile(arc: asyncpg.Connection, org_id: str | None = None) -> Report:
    """Compare authdb with the archive for one org (or all)."""
    rep = Report()
    auth_heads = await _authdb_heads()
    arc_heads = await _archive_heads(arc)
    orgs = [org_id] if org_id else sorted(set(auth_heads) | set(arc_heads))
    rep.orgs = len(orgs)
    for org in orgs:
        arc_rows = [dict(r) for r in await arc.fetch(
            "SELECT seq, entry_id, actor_id, action, target, meta, at, prev_hash, entry_hash FROM audit_archive WHERE org_id = $1 ORDER BY seq", org)]
        rep.discrepancies += _chain_problems(org, [
            {**r, "meta": json.loads(r["meta"]) if isinstance(r["meta"], str) else r["meta"]} for r in arc_rows
        ])
        auth_rows = {int(r.seq): r for r in await _authdb_rows(org)}
        # authdb's own chain + sequence
        async with engine.connect() as conn:
            await service.set_bypass_rls(conn)
            own = await service.verify_audit_chain(conn, org)
        if not own["ok"]:
            rep.discrepancies.append(Discrepancy("authdb_chain_broken", org, None, f"{own['reason']} at {own['broken_at']}"))
        for r in arc_rows:
            seq = int(r["seq"])
            a = auth_rows.get(seq)
            if a is None:
                rep.discrepancies.append(Discrepancy("missing_in_authdb", org, seq, "archived entry no longer exists in authdb"))
                continue
            same = (
                str(a.id) == str(r["entry_id"]) and bytes(a.entry_hash) == bytes(r["entry_hash"])
                and bytes(a.prev_hash) == bytes(r["prev_hash"]) and a.action == r["action"] and a.target == r["target"]
                and (str(a.actor_id) if a.actor_id else None) == (str(r["actor_id"]) if r["actor_id"] else None)
                and a.at == r["at"]
            )
            if not same:
                rep.discrepancies.append(Discrepancy("mismatch", org, seq, "authdb and archive disagree about this entry"))
        archived = {int(r["seq"]) for r in arc_rows}
        rep.lag += len([s for s in auth_rows if s not in archived])
        if arc_rows:
            rep.anchors[org] = bytes(arc_rows[-1]["entry_hash"]).hex()
    return rep
