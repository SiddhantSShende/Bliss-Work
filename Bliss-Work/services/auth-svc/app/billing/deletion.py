"""Permanent deletion of organisations whose billing grace period has run out (lifecycle Stage 5) -- FAIL CLOSED.

`lifecycle.recompute` only SCHEDULES a row in `organization_deletion_jobs`; this module is the executor. A job row is a HINT, never an
authorisation. Nothing is destroyed unless EVERY gate below passes, and a gate that cannot be evaluated is a gate that FAILED:

  1. eligibility (database, under the subscription row lock): job pending, organisation not deleted, no live complimentary grant,
     the authoritative resolver says DELETION_PENDING and `now >= delete_at`, a paid (payment-verified) subscription history, and no
     AEIV event for the organisation still waiting to be applied;
  2. AEIV verification (network, NO transaction held): credentials present and well formed; AEIV answers; authenticated; the snapshot
     is valid, belongs to this organisation, and is not older than what BlissWork holds. Missing configuration, unreachable AEIV, an
     auth failure, an invalid / missing / older snapshot, a conflicting event: BLOCKED. Only a verified answer continues;
  3. backup verification (I/O with a timeout, NO transaction held) through the `BackupVerifier` interface: a usable, recent backup
     taken after the organisation was suspended covers it. No verifier configured / no backup / failed / corrupt / stale / wrong
     organisation / service down / timeout: BLOCKED;
  4. the destructive transaction re-takes the locks and re-runs gate 1, re-validates the backup evidence (`revalidate`, local only) and
     refuses if the evidence is older than BILLING_BACKUP_EVIDENCE_TTL_SECONDS (a lock wait must not stretch it).

A blocked job is left pending and retried by the next run; the structured reason is written to the job (`steps.block`), logged as
`billing_deletion_blocked` (and `billing_deletion_blocked_repeated` from the 3rd consecutive block) and exposed as a metric. The destructive
step runs in ONE transaction with the job's completion and the audit rows, so a failure leaves nothing half-deleted.

Recovery vs deletion is arbitrated by the subscription row lock, taken first (then the job row) here and in `events._apply`.
Dry run is the default: the same gates run, nothing is deleted. Run it only in the slot AFTER the backup (scripts/billing-deletion.sh).
"""
from __future__ import annotations

import asyncio
import json
import time
from contextvars import ContextVar
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone

from sqlalchemy import text

from .. import service
from ..config import settings
from ..db import engine
from ..logging_config import log
from . import aeiv_client, backup_verification, entitlement, reconcile, signing
from .backup_verification import BackupEvidence, BackupVerificationError, BackupVerifier
from .state_machine import ACCESS_STATES, Status

STUCK_AFTER_ATTEMPTS = 3
REPEATED_BLOCK_AFTER = 3

DELETED, WOULD_DELETE, CANCELLED, RESCHEDULED, SKIPPED, HELD_BACK, BLOCKED, FAILED = (
    "deleted", "would_delete", "cancelled", "rescheduled", "skipped", "held_back", "blocked", "failed")


@dataclass
class RunResult:
    outcomes: dict[str, str] = field(default_factory=dict)  # org_id -> outcome[:reason]
    backup_verify_seconds: list[float] = field(default_factory=list)  # one per backup verification attempt (latency metric; no identifiers)

    def count(self, kind: str) -> int:
        return sum(1 for v in self.outcomes.values() if v.split(":")[0] == kind)

    @property
    def failed(self) -> int:
        return self.count(FAILED)

    @property
    def blocked(self) -> int:
        return self.count(BLOCKED)


@dataclass(frozen=True)
class _Eligible:
    """Passed gate 1: the facts the later gates need."""
    suspend_at: datetime | None
    delete_at: datetime
    stored_subscription: str | None
    stored_version: int
    slug: str | None
    status: str


_latency: ContextVar[list[float] | None] = ContextVar("billing_deletion_backup_verify_seconds", default=None)


async def run(now: datetime | None = None, *, execute: bool = False, limit: int = 50, verifier: BackupVerifier | None = None) -> RunResult:
    n = now or datetime.now(timezone.utc)
    verifier = verifier or backup_verification.default_verifier()
    res = RunResult()
    _latency.set(res.backup_verify_seconds)
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        jobs = [(str(r[0]), str(r[1])) for r in (await conn.execute(
            text("SELECT id, org_id FROM organization_deletion_jobs WHERE status IN ('scheduled', 'failed') "
                 "AND scheduled_at <= :n ORDER BY scheduled_at, id LIMIT :l"), {"n": n, "l": limit})).all()]
    for job_id, org_id in jobs:
        try:
            outcome = await _process(job_id, org_id, n, execute, verifier)
        except Exception as exc:  # noqa: BLE001 -- the transaction rolled back; record it and go on to the next organisation
            outcome = await _record_failure(job_id, org_id, exc)
        res.outcomes[org_id] = outcome
        if outcome == DELETED:
            await _after_commit(org_id)
    log.info("billing_deletion_run", execute=execute, **{k: res.count(k) for k in
             (DELETED, WOULD_DELETE, CANCELLED, RESCHEDULED, SKIPPED, HELD_BACK, BLOCKED, FAILED)})
    return res


async def _process(job_id: str, org_id: str, n: datetime, execute: bool, verifier: BackupVerifier) -> str:
    # Gate 1 (first look). Commits immediately: nothing below holds a transaction while it waits for the network or the disk.
    async with engine.begin() as conn:
        await _setup(conn, org_id)
        el = await _evaluate(conn, job_id, org_id, n)
    if isinstance(el, str):
        return await _settle(job_id, org_id, el)

    # Gate 2: AEIV.
    reason = await _verify_aeiv(org_id, el, n)
    if reason:
        return await _block(job_id, org_id, reason)

    # Gate 3: backup. Re-read the suspension date: the AEIV pull above may have changed the organisation.
    async with engine.begin() as conn:
        await _setup(conn, org_id)
        el = await _evaluate(conn, job_id, org_id, n)
    if isinstance(el, str):
        return await _settle(job_id, org_id, el)
    t0 = time.monotonic()
    try:
        evidence = await asyncio.wait_for(verifier.verify(org_id, suspended_at=el.suspend_at, now=n),
                                          timeout=settings.billing_backup_verify_timeout_seconds)
    except BackupVerificationError as exc:
        return await _block(job_id, org_id, exc.reason, exc.detail)
    except asyncio.TimeoutError:
        return await _block(job_id, org_id, "backup_verification_timeout")
    except Exception as exc:  # noqa: BLE001 -- the verification service failed: that is not a pass
        return await _block(job_id, org_id, "backup_verification_unavailable", type(exc).__name__)
    finally:
        sink = _latency.get()
        if sink is not None:
            sink.append(time.monotonic() - t0)
    verified_monotonic = time.monotonic()

    if not execute:
        await _clear_block(job_id)
        log.warning("billing_deletion_would_delete", org_id=org_id, delete_at=el.delete_at.isoformat(), backup=evidence.backup_id)
        return WOULD_DELETE

    # Gate 4: the destructive transaction. Every non-destructive verdict RETURNS (committing only harmless bookkeeping); only the
    # fully verified path reaches `_purge`, and any exception rolls the whole transaction back.
    verdict: str | None = None
    detail = ""
    async with engine.begin() as conn:
        await _setup(conn, org_id)
        el = await _evaluate(conn, job_id, org_id, n)               # locks re-taken, everything re-checked: a payment may have landed
        if isinstance(el, str):
            verdict = el
        elif el.suspend_at is not None and evidence.completed_at < el.suspend_at:
            verdict = f"{BLOCKED}:backup_predates_suspension"
        elif time.monotonic() - verified_monotonic > settings.billing_backup_evidence_ttl_seconds:
            verdict, detail = f"{BLOCKED}:backup_evidence_expired", "the verified evidence aged out while waiting for the locks"
        else:
            try:
                await asyncio.wait_for(verifier.revalidate(evidence, now=n), timeout=15)
            except BackupVerificationError as exc:
                verdict, detail = f"{BLOCKED}:{exc.reason}", exc.detail
            except Exception as exc:  # noqa: BLE001
                verdict, detail = f"{BLOCKED}:backup_verification_unavailable", type(exc).__name__
            if verdict is None:
                return await _purge(conn, job_id, org_id, n, el, evidence)
    return await _settle(job_id, org_id, verdict, detail)


async def _settle(job_id: str, org_id: str, outcome: str, detail: str = "") -> str:
    """A verdict reached without destroying anything. Blocks are recorded (reason, count, alert); the rest pass through."""
    if outcome.startswith(f"{BLOCKED}:"):
        return await _block(job_id, org_id, outcome.split(":", 1)[1], detail)
    return outcome


async def _setup(conn, org_id: str) -> None:
    await service.set_bypass_rls(conn)
    await service.set_org_guc(conn, org_id)


async def _evaluate(conn, job_id: str, org_id: str, n: datetime) -> "_Eligible | str":
    """Gate 1 under the locks. Returns the facts if the organisation is eligible, else an outcome string (after the harmless
    bookkeeping -- cancelling a stale job, re-aiming an early one -- which the caller COMMITS by leaving its transaction normally)."""
    # Lock order everywhere: subscription row, then the job row. (Never create a trial row here: a missing row means there is
    # nothing to act on.)
    sub = (await conn.execute(text(entitlement._SELECT + " FOR UPDATE"), {"o": org_id})).mappings().first()
    job = (await conn.execute(text("SELECT status FROM organization_deletion_jobs WHERE id=:j FOR UPDATE"), {"j": job_id})).first()
    org = (await conn.execute(text("SELECT slug, deleted_at FROM orgs WHERE id=:o FOR UPDATE"), {"o": org_id})).first()
    if job is None or job[0] not in ("scheduled", "failed"):
        return f"{SKIPPED}:job_not_pending"
    if org is None or org[1] is not None:
        await _finish_job(conn, job_id, "completed", {"already_deleted": True})
        return f"{SKIPPED}:already_deleted"
    if sub is None:
        await _finish_job(conn, job_id, "cancelled", {"reason": "no_subscription_row"})
        return f"{CANCELLED}:no_subscription_row"
    r = entitlement._resolution(sub, n)
    if sub["complimentary_grant_id"] is not None and r.status in ACCESS_STATES:
        await _finish_job(conn, job_id, "cancelled", {"reason": "complimentary_grant"})
        return f"{CANCELLED}:complimentary_grant"
    if r.status in ACCESS_STATES:  # renewed / reactivated: the deletion must not happen
        await _finish_job(conn, job_id, "cancelled", {"reason": f"access_restored:{r.status.value}"})
        return f"{CANCELLED}:access_restored"
    if r.status != Status.DELETION_PENDING or r.delete_at is None or n < r.delete_at:
        # Still inside the grace window (or the dates moved): the job is early. Re-aim it at the true deadline.
        if r.delete_at is not None:
            await conn.execute(text("UPDATE organization_deletion_jobs SET scheduled_at=:d WHERE id=:j"), {"d": r.delete_at, "j": job_id})
        return f"{RESCHEDULED}:not_due"
    if sub["payment_verified_subscription_id"] is None:
        return f"{SKIPPED}:trial_only_organisation"  # erasing never-paid trials is NOT part of the approved lifecycle
    pending = (await conn.execute(
        text("SELECT count(*) FROM billing_events WHERE org_id=:o AND processing_status IN ('received', 'failed')"), {"o": org_id})).scalar()
    if pending:
        return f"{BLOCKED}:aeiv_pending_events"
    return _Eligible(suspend_at=r.suspend_at, delete_at=r.delete_at, stored_subscription=sub["aeiv_subscription_id"],
                     stored_version=int(sub["last_event_version"] or 0), slug=org[0], status=sub["subscription_status"])


def _aeiv_config_state() -> str:
    try:
        keys = signing.parse_secrets(settings.aeiv_api_secrets)
    except ValueError:
        return "malformed"
    return "ok" if keys else "missing"


async def _verify_aeiv(org_id: str, el: _Eligible, n: datetime) -> str | None:
    """Gate 2. Returns a block reason, or None when AEIV VERIFIED the organisation's state. Never raises, never skips."""
    state = _aeiv_config_state()
    if state != "ok":
        return f"aeiv_credentials_{state}"  # missing configuration is not verification
    try:
        snap = await aeiv_client.get_subscription(org_id)
    except aeiv_client.AeivError as exc:
        if exc.code == "bad_response":
            return "aeiv_invalid_response"        # 2xx that is not a usable answer
        if exc.status in (401, 403):
            return "aeiv_auth_failed"
        if exc.status >= 500 or exc.status in (408, 429):
            return "aeiv_unavailable"
        return "aeiv_invalid_response"
    except Exception:  # noqa: BLE001 -- anything else from the client is "could not ask"
        return "aeiv_unavailable"
    if snap is None:
        return "aeiv_snapshot_missing"        # BlissWork holds a PAID subscription, AEIV says it has none: inconsistent
    if not isinstance(snap, dict) or not isinstance(snap.get("version"), int) or isinstance(snap.get("version"), bool):
        return "aeiv_invalid_snapshot"
    try:
        out = await reconcile.pull_snapshot(org_id, n, snap=snap)   # validates, binds to the organisation, applies a renewal if there is one
    except aeiv_client.AeivError:
        return "aeiv_invalid_snapshot"
    except Exception:  # noqa: BLE001
        return "aeiv_verification_error"
    if out is None:
        return "aeiv_invalid_snapshot"
    if out.status == "processed":
        return None                           # applied (maybe a renewal): the destructive gate re-evaluates the new state
    if out.status == "stale":
        if snap["version"] < el.stored_version or (snap.get("aeiv_subscription_id") != el.stored_subscription and el.stored_subscription):
            return "aeiv_snapshot_older_than_stored"
        return None                           # AEIV and BlissWork agree (same version): verified
    return f"aeiv_snapshot_{out.status}"      # conflict / orphaned / failed: something is inconsistent


# -- blocking, bookkeeping ----------------------------------------------------------------------------------------------

async def _block(job_id: str, org_id: str, reason: str, detail: str = "") -> str:
    count = 1
    try:
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)
            row = (await conn.execute(text("SELECT steps FROM organization_deletion_jobs WHERE id=:j FOR UPDATE"), {"j": job_id})).first()
            steps = (json.loads(row[0]) if isinstance(row[0], str) else (row[0] or {})) if row else {}
            prev = steps.get("block") or {}
            count = int(prev.get("count", 0)) + 1 if prev.get("reason") == reason else 1
            steps["block"] = {"reason": reason, "detail": detail[:200], "count": count, "at": datetime.now(timezone.utc).isoformat()}
            await conn.execute(text("UPDATE organization_deletion_jobs SET steps=CAST(:s AS jsonb), last_error=:e WHERE id=:j"),
                               {"s": json.dumps(steps), "e": f"blocked: {reason}"[:300], "j": job_id})
    except Exception:  # noqa: BLE001
        log.error("billing_deletion_block_unrecorded", org_id=org_id, reason=reason)
    log.error("billing_deletion_blocked", org_id=org_id, reason=reason, count=count)
    if count >= REPEATED_BLOCK_AFTER:
        log.error("billing_deletion_blocked_repeated", org_id=org_id, reason=reason, count=count)
    return f"{BLOCKED}:{reason}"


async def _clear_block(job_id: str) -> None:
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        await conn.execute(text("UPDATE organization_deletion_jobs SET steps = steps - 'block', last_error = NULL "
                                "WHERE id=:j AND steps ? 'block'"), {"j": job_id})


async def _purge(conn, job_id: str, org_id: str, n: datetime, el: _Eligible, evidence: BackupEvidence) -> str:
    from ..jobs.purge_orgs import purge_one  # late: the job module pulls in the crypto stack

    await conn.execute(text("UPDATE organization_deletion_jobs SET status='running', attempts=attempts+1 WHERE id=:j"), {"j": job_id})
    # The database only lets an organisation be marked deleted once a requested deletion's grace period has elapsed
    # (orgs_deleted_guard). The billing grace period WAS that period, verified above, so record the request now.
    await conn.execute(
        text("UPDATE orgs SET delete_requested_at=COALESCE(delete_requested_at, now()), purge_after=now() "
             "WHERE id=:o AND deleted_at IS NULL"), {"o": org_id})
    await purge_one(conn, org_id, el.slug, None)   # also queues the durable AEIV deletion notice, in this transaction
    await conn.execute(text("UPDATE organization_subscriptions SET subscription_status='DELETED', updated_at=now() WHERE org_id=:o"), {"o": org_id})
    await conn.execute(
        text("INSERT INTO subscription_transitions (org_id, from_status, to_status, trigger) VALUES (:o, :f, 'DELETED', 'billing_deletion')"),
        {"o": org_id, "f": el.status})
    await _finish_job(conn, job_id, "completed", {"purged": True, "delete_at": el.delete_at.isoformat(), "subscription_version": el.stored_version,
                                                  "backup_evidence": evidence.as_record()})
    log.warning("billing_organization_deleted", org_id=org_id, delete_at=el.delete_at.isoformat(), backup=evidence.backup_id)
    return DELETED


async def _finish_job(conn, job_id: str, status: str, steps: dict) -> None:
    ts = "completed_at" if status == "completed" else "cancelled_at"
    await conn.execute(
        text(f"UPDATE organization_deletion_jobs SET status=:s, {ts}=now(), steps=CAST(:st AS jsonb), last_error=NULL WHERE id=:j"),
        {"s": status, "st": json.dumps(steps), "j": job_id})


async def _record_failure(job_id: str, org_id: str, exc: Exception) -> str:
    log.error("billing_deletion_failed", org_id=org_id, error=type(exc).__name__)
    try:
        async with engine.begin() as conn:
            await service.set_bypass_rls(conn)
            attempts = (await conn.execute(
                text("UPDATE organization_deletion_jobs SET status='failed', attempts=attempts+1, last_error=:e "
                     "WHERE id=:j AND status IN ('scheduled', 'failed', 'running') RETURNING attempts"),
                {"e": f"{type(exc).__name__}: {str(exc)[:300]}", "j": job_id})).scalar()
        if attempts and attempts >= STUCK_AFTER_ATTEMPTS:
            log.error("billing_deletion_stuck", org_id=org_id, attempts=attempts)
    except Exception:  # noqa: BLE001
        log.error("billing_deletion_failure_unrecorded", org_id=org_id)
    return f"{FAILED}:{type(exc).__name__}"


async def _after_commit(org_id: str) -> None:
    """Outside the transaction: drop this process's cached key. (AEIV is told by the durable notice queued inside the purge
    transaction and delivered by billing-sync, not by a best-effort call here.)"""
    try:
        from crypto import cryptor

        cryptor().purge_org(org_id)
    except Exception as exc:  # noqa: BLE001 -- the shred is already durable (org_keys row is gone)
        log.warning("billing_deletion_cache_purge_failed", org_id=org_id, error=type(exc).__name__)


# -- metrics ------------------------------------------------------------------------------------------------------------

BLOCK_REASON_GROUPS = ("backup", "aeiv")


async def collect_metrics(now: datetime | None = None) -> dict:
    """Gauges for the deletion queue, from the database. No tenant identifiers: counts and bounded `reason` labels only."""
    n = now or datetime.now(timezone.utc)
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rows = (await conn.execute(text(
            "SELECT status, attempts, scheduled_at, steps->'block'->>'reason' AS reason, COALESCE((steps->'block'->>'count')::int, 0) AS bcount "
            "FROM organization_deletion_jobs WHERE status IN ('scheduled', 'failed', 'running')"))).mappings().all()
    pending = [r for r in rows]
    m = {"pending": len(pending),
         "stuck": sum(1 for r in pending if r["attempts"] >= STUCK_AFTER_ATTEMPTS or r["bcount"] >= REPEATED_BLOCK_AFTER),
         "retrying": sum(1 for r in pending if r["attempts"] > 0),
         "failed": sum(1 for r in pending if r["status"] == "failed"),
         "overdue_24h": sum(1 for r in pending if r["scheduled_at"] <= n - timedelta(hours=24)),
         "blocked_backup": sum(1 for r in pending if (r["reason"] or "").startswith("backup")),
         "blocked_aeiv": sum(1 for r in pending if (r["reason"] or "").startswith("aeiv")),
         "blocked_by_reason": {}}
    for r in pending:
        if r["reason"]:
            m["blocked_by_reason"][r["reason"]] = m["blocked_by_reason"].get(r["reason"], 0) + 1
    return m


def metric_lines(m: dict, *, execute: bool, now_ts: float, run_ok: bool, blocked_this_run: int = 0, failed_this_run: int = 0,
                 backup_verify_seconds: list[float] | None = None) -> list[str]:
    """Pushgateway lines (job `blisswork_billing_deletion`). Names/labels are documented in the verification document."""
    L = [f"blisswork_billing_deletion_last_run_timestamp_seconds {now_ts}",
         f"blisswork_billing_deletion_last_run_ok {1 if run_ok else 0}",
         f"blisswork_billing_deletion_executor_enabled {1 if execute else 0}",
         f"blisswork_billing_deletion_jobs_pending {m['pending']}",
         f"blisswork_billing_deletion_jobs_stuck {m['stuck']}",
         f"blisswork_billing_deletion_jobs_retrying {m['retrying']}",
         f"blisswork_billing_deletion_jobs_failed {m['failed']}",
         f"blisswork_billing_deletion_jobs_overdue {m['overdue_24h']}",
         f"blisswork_billing_deletion_backup_verification_failures {m['blocked_backup']}",
         f"blisswork_billing_deletion_aeiv_verification_failures {m['blocked_aeiv']}",
         f"blisswork_billing_deletion_blocked_this_run {blocked_this_run}",
         f"blisswork_billing_deletion_failed_this_run {failed_this_run}"]
    if backup_verify_seconds:  # latency of this run's backup verifications (seconds); absent when nothing was verified
        L.append(f"blisswork_billing_deletion_backup_verification_seconds_max {max(backup_verify_seconds):.3f}")
        L.append(f"blisswork_billing_deletion_backup_verification_attempts {len(backup_verify_seconds)}")
    for reason, c in sorted(m["blocked_by_reason"].items()):
        safe = "".join(ch for ch in reason if ch.isalnum() or ch == "_")[:60]
        L.append(f'blisswork_billing_deletion_jobs_blocked{{reason="{safe}"}} {c}')
    return L


__all__ = ["run", "RunResult", "collect_metrics", "metric_lines", "DELETED", "WOULD_DELETE", "CANCELLED", "RESCHEDULED", "SKIPPED",
           "HELD_BACK", "BLOCKED", "FAILED"]
