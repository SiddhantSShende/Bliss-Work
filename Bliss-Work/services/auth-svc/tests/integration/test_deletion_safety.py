"""Permanent deletion FAILS CLOSED: AEIV verification (G-02) and backup verification (G-01), against a REAL Postgres.

Every blocked case asserts the organisation is untouched (no partial deletion), the structured reason is recorded on the job, and a
later run with the condition fixed deletes it. Frozen clocks; the AEIV side is the in-repo simulator, the backup side is either a
refusing/failing verifier double or the real ManifestBackupVerifier over a temporary directory. Proves BlissWork's half only."""
from __future__ import annotations

import asyncio
import json
from datetime import timedelta

import httpx
import pytest
from sqlalchemy import text

from app import service
from app.billing import aeiv_client, backup_verification as bv, deletion, events
from app.config import settings
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_subscription_lifecycle import (E, GOOD, T0, _wiring, apply, buy, ent, job, org_row, run_deletion, snap,  # noqa: F401
                                                           suspended_org, tick)
from tests.integration.test_billing_notices import org_with_admins
from tests.backup_fixtures import Host, make_backup, make_restore

pytestmark = pytest.mark.integration
D = timedelta
DUE = E + D(days=7)                                   # the end of day 7


class Log:
    def __init__(self):
        self.rows = []

    def _rec(self, level):
        return lambda event, **kw: self.rows.append((level, event, kw))

    def __getattr__(self, name):
        return self._rec(name)

    def events(self, level=None):
        return [e for (lv, e, _) in self.rows if level in (None, lv)]


@pytest.fixture
def spy(monkeypatch):
    lg = Log()
    monkeypatch.setattr(deletion, "log", lg)
    return lg


async def block_of(env_, oid):
    j = await job(env_, oid)
    steps = json.loads(j["steps"]) if isinstance(j["steps"], str) else (j["steps"] or {})
    return steps.get("block")


async def intact(env_, oid):
    """Nothing was deleted, not even partly."""
    assert (await org_row(env_, oid))["deleted_at"] is None and (await org_row(env_, oid))["name"] != "(deleted)"
    assert (await env_.sub(oid))["subscription_status"] == "DELETION_PENDING"
    assert (await job(env_, oid))["status"] in ("scheduled", "failed")
    assert (await env_.q("SELECT count(*) AS n FROM users WHERE org_id=:o", o=oid))[0]["n"] >= 1
    assert (await env_.q("SELECT count(*) AS n FROM aeiv_deletion_notices WHERE org_id=:o", o=oid))[0]["n"] == 0
    assert (await env_.q("SELECT count(*) AS n FROM deleted_orgs WHERE org_id=:o", o=oid))[0]["n"] == 0
    assert not (await ent(env_, oid, DUE)).access


async def blocked(env_, oid, reason, **kw):
    res = await run_deletion(DUE, execute=True, **kw)
    assert res.outcomes[oid] == f"blocked:{reason}", res.outcomes
    assert res.blocked == 1
    await intact(env_, oid)
    b = await block_of(env_, oid)
    assert b["reason"] == reason
    return b


# ── G-02: AEIV verification fails closed ───────────────────────────────────────────────────────────────────────────

@pytest.mark.parametrize("value,reason", [("", "aeiv_credentials_missing"), ("   ", "aeiv_credentials_missing"),
                                          ("garbage-without-a-colon", "aeiv_credentials_malformed"), ("kid:short", "aeiv_credentials_malformed")])
async def test_missing_or_malformed_aeiv_credentials_block_deletion(env, monkeypatch, value, reason):  # noqa: F811
    oid = await suspended_org(env)
    monkeypatch.setattr(settings, "aeiv_api_secrets", value)
    await blocked(env, oid, reason)


def _transport(handler):
    aeiv_client.set_transport(httpx.MockTransport(handler))


def _raise(exc):
    def h(req):
        raise exc
    return h


@pytest.mark.parametrize("handler,reason", [
    (_raise(httpx.ConnectError("down")), "aeiv_unavailable"),
    (_raise(httpx.ReadTimeout("slow")), "aeiv_unavailable"),
    (lambda r: httpx.Response(500), "aeiv_unavailable"),
    (lambda r: httpx.Response(503, json={"error": "snapshot_unavailable"}), "aeiv_unavailable"),
    (lambda r: httpx.Response(429), "aeiv_unavailable"),
    (lambda r: httpx.Response(401, json={"error": "unauthorized"}), "aeiv_auth_failed"),
    (lambda r: httpx.Response(403), "aeiv_auth_failed"),
    (lambda r: httpx.Response(400, json={"error": "x"}), "aeiv_invalid_response"),
    (lambda r: httpx.Response(200, content=b"<html>"), "aeiv_invalid_response"),
    (lambda r: httpx.Response(200, json=["a"]), "aeiv_invalid_response"),
    (lambda r: httpx.Response(404, json={"error": "not_found"}), "aeiv_snapshot_missing"),
    (lambda r: httpx.Response(200, json={"object": "subscription"}), "aeiv_snapshot_missing"),
    (lambda r: httpx.Response(200, json={"subscription": {"aeiv_subscription_id": "sub_A"}}), "aeiv_invalid_snapshot"),
    (lambda r: httpx.Response(200, json={"subscription": {"aeiv_subscription_id": "sub_A", "version": "1"}}), "aeiv_invalid_snapshot"),
])
async def test_an_unavailable_unauthorised_missing_or_unusable_aeiv_answer_blocks_deletion(env, handler, reason):  # noqa: F811
    oid = await suspended_org(env)
    _transport(handler)
    await blocked(env, oid, reason)


async def test_an_invalid_snapshot_blocks_deletion(env):  # noqa: F811
    oid = await suspended_org(env)
    bad = env.sim.snapshot(oid, version=2, start=T0, end=T0 + D(days=40), payment={"reference": "pay_X1", "amount_minor": 3540, "currency": "USD"})
    env.sim.subs[oid] = bad                                               # a 40-day "monthly" period: inconsistent
    await blocked(env, oid, "aeiv_snapshot_conflict")


async def test_a_snapshot_that_names_another_organisation_blocks_deletion(env):  # noqa: F811
    a, b = await suspended_org(env, sub="sub_A"), await suspended_org(env, sub="sub_B")
    env.sim.subs[a] = env.sim.subs[b]                                      # AEIV answers A's request with B's subscription
    res = await run_deletion(DUE, execute=True)
    assert res.outcomes[a] == "blocked:aeiv_invalid_snapshot" and res.outcomes[b] == deletion.DELETED
    assert (await org_row(env, a))["deleted_at"] is None


async def test_a_snapshot_older_than_what_blissworks_holds_blocks_deletion(env):  # noqa: F811
    oid = await suspended_org(env)
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await c.execute(text("UPDATE organization_subscriptions SET last_event_version=5 WHERE org_id=:o"), {"o": oid})
    await blocked(env, oid, "aeiv_snapshot_older_than_stored")             # AEIV still says version 1


async def test_a_pending_aeiv_event_blocks_deletion(env):  # noqa: F811
    oid = await suspended_org(env)
    ev = env.sim.event("subscription.renewed", snap(env, oid, 2, E, ref="pay_LATE1"))
    async with env.engine.begin() as c:
        await service.set_bypass_rls(c)
        await events.store_event(c, ev)
    await blocked(env, oid, "aeiv_pending_events")


async def test_every_block_is_a_structured_failure_retried_each_run_and_alerted_when_repeated(env, monkeypatch, spy):  # noqa: F811
    oid = await suspended_org(env)
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    for i in (1, 2, 3):
        res = await run_deletion(DUE, execute=True)
        assert res.outcomes[oid] == "blocked:aeiv_credentials_missing"
        assert (await block_of(env, oid))["count"] == i
    assert spy.events("error").count("billing_deletion_blocked") == 3 and spy.events("error").count("billing_deletion_blocked_repeated") == 1
    m = await deletion.collect_metrics(DUE)
    assert (m["pending"], m["stuck"], m["blocked_aeiv"], m["blocked_backup"]) == (1, 1, 1, 0)
    from tests.aeiv_sim import API_KID, API_SECRET
    monkeypatch.setattr(settings, "aeiv_api_secrets", f"{API_KID}:{API_SECRET}")          # the condition is fixed
    assert (await run_deletion(DUE + D(minutes=1), execute=True)).outcomes[oid] == deletion.DELETED   # the next run, condition fixed
    j = await job(env, oid)
    steps = json.loads(j["steps"]) if isinstance(j["steps"], str) else j["steps"]
    assert j["status"] == "completed" and "block" not in steps and steps["backup_evidence"]["backup_id"] == "test-backup"


async def test_the_dry_run_runs_the_same_gates_and_never_reports_would_delete_when_blocked(env, monkeypatch):  # noqa: F811
    oid = await suspended_org(env)
    assert (await run_deletion(DUE)).outcomes[oid] == deletion.WOULD_DELETE
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    assert (await run_deletion(DUE)).outcomes[oid] == "blocked:aeiv_credentials_missing"
    await intact(env, oid)


async def test_a_verified_aeiv_answer_lets_the_remaining_gates_decide_and_a_renewal_that_slipped_past_us_ends_the_deletion(env):  # noqa: F811
    oid = await suspended_org(env)
    env.sim.event("subscription.renewed", snap(env, oid, 2, E, ref="pay_SLIP1"))
    res = await run_deletion(DUE, execute=True)
    assert res.outcomes[oid].split(":")[0] in (deletion.CANCELLED, deletion.SKIPPED)
    assert (await org_row(env, oid))["deleted_at"] is None


# ── G-01: backup verification fails closed ─────────────────────────────────────────────────────────────────────────

async def test_with_no_backup_verification_facility_configured_permanent_deletion_is_blocked(env, monkeypatch):  # noqa: F811
    oid = await suspended_org(env)
    monkeypatch.setattr(settings, "billing_backup_manifest_dir", "")
    res = await deletion.run(DUE, execute=True)                            # NO verifier injected: the production default
    assert res.outcomes[oid] == "blocked:backup_verification_not_configured"
    await intact(env, oid)
    m = await deletion.collect_metrics(DUE)
    assert m["blocked_backup"] == 1 and m["blocked_by_reason"] == {"backup_verification_not_configured": 1}


def manifest_verifier(d, host, **kw):
    kw.setdefault("max_age", D(hours=26))
    return bv.ManifestBackupVerifier(str(d), public_key_file=str(host.pub_path), **kw)


def backup_set(tmp_path, oid, **kw):
    """A signed backup set (fixtures PLAY the backup host); kw is split between the backup and its restore evidence."""
    host = Host(tmp_path / "keys") if (tmp_path / "keys").exists() else None
    if host is None:
        (tmp_path / "keys").mkdir()
        host = Host(tmp_path / "keys")
    d = tmp_path / "set"
    d.mkdir(exist_ok=True)
    completed = kw.pop("completed", DUE - D(hours=3))
    restore = kw.pop("restore", {})
    recovered = kw.pop("recovered", (oid,))
    m = make_backup(d, host, completed=completed, **kw)
    if restore is not None:
        make_restore(d, host, m, completed=completed + D(hours=1), recovered=recovered, **restore)
    return d, host


async def test_a_valid_verified_backup_allows_deletion_and_the_evidence_is_recorded(env, tmp_path):  # noqa: F811
    oid = await suspended_org(env)
    d, host = backup_set(tmp_path, oid)
    assert (await run_deletion(DUE, execute=True, verifier=manifest_verifier(d, host))).outcomes[oid] == deletion.DELETED
    j = await job(env, oid)
    steps = json.loads(j["steps"]) if isinstance(j["steps"], str) else j["steps"]
    ev = steps["backup_evidence"]
    assert ev["backup_id"].startswith("bk-") and ev["source"] == "manifest" and ev["artifacts"] == 11 and len(ev["manifest_sha256"]) == 64
    assert ev["restore_test_id"] == "rt-1" and len(ev["restore_evidence_sha256"]) == 64
    assert (await org_row(env, oid))["deleted_at"] is not None


@pytest.mark.parametrize("label,kw,reason", [
    ("failed", dict(status="failed"), "backup_failed"),
    ("corrupt", dict(corrupt="authdb"), "backup_corrupt"),
    ("stale", dict(completed=DUE - D(hours=60)), "backup_stale"),
    ("wrong organisation", dict(scope="organisations", org_ids=["00000000-0000-4000-8000-000000000999"]), "backup_wrong_organisation"),
    ("predates suspension", dict(completed=E), "backup_predates_suspension"),
    ("incomplete", dict(drop="billingdb"), "backup_incomplete"),
    ("no globals", dict(drop="globals"), "backup_incomplete"),
    ("unretrievable", dict(remove="taskdb"), "backup_unretrievable"),
    ("unsigned manifest", dict(sign=False), "backup_manifest_untrusted"),
    ("restore test missing", dict(restore=None), "backup_restore_unverified"),
    ("restore failed", dict(restore=dict(status="failed")), "backup_restore_failed"),
    ("restore bound to another manifest", dict(restore=dict(bind="0" * 64)), "backup_restore_unverified"),
    ("organisation not recovered", dict(recovered=("00000000-0000-4000-8000-000000000999",)), "backup_organisation_not_recovered"),
])
async def test_a_failed_corrupt_stale_wrong_incomplete_unrestored_or_untrusted_backup_blocks_deletion(env, tmp_path, label, kw, reason):  # noqa: F811
    oid = await suspended_org(env)
    d, host = backup_set(tmp_path, oid, **kw)
    await blocked(env, oid, reason, verifier=manifest_verifier(d, host, max_age=D(days=30) if label == "predates suspension" else D(hours=26)))


async def test_a_missing_backup_blocks_deletion(env, tmp_path):  # noqa: F811
    oid = await suspended_org(env)
    (tmp_path / "keys").mkdir()
    (tmp_path / "set").mkdir()
    await blocked(env, oid, "backup_missing", verifier=manifest_verifier(tmp_path / "set", Host(tmp_path / "keys")))


async def test_backup_storage_that_is_not_mounted_blocks_deletion(env, tmp_path):  # noqa: F811
    oid = await suspended_org(env)
    (tmp_path / "keys").mkdir()
    await blocked(env, oid, "backup_missing", verifier=manifest_verifier(tmp_path / "not-mounted", Host(tmp_path / "keys")))


async def test_backup_evidence_that_changes_between_scheduling_and_deletion_blocks_the_purge(env, tmp_path):  # noqa: F811
    """Eligibility is established, then the evidence is REPLACED (a new, validly signed but different manifest) before the purge."""
    import json as _json

    oid = await suspended_org(env)
    d, host = backup_set(tmp_path, oid)
    real = manifest_verifier(d, host)

    class Replace:
        async def verify(self, org_id, *, suspended_at, now):
            ev = await real.verify(org_id, suspended_at=suspended_at, now=now)
            mp = next(d.glob("bk-*.manifest.json"))
            doc = _json.loads(mp.read_text())
            doc["retention_days"] = 99
            mp.write_text(_json.dumps(doc))
            host.sign(mp)                                                   # trusted, but no longer the evidence that was verified
            return ev

        async def revalidate(self, evidence, *, now):
            return await real.revalidate(evidence, now=now)

    await blocked(env, oid, "backup_invalid_before_purge", verifier=Replace())


class Broken:
    def __init__(self, exc=None, delay=0, revalidate_exc=None):
        self.exc, self.delay, self.revalidate_exc = exc, delay, revalidate_exc

    async def verify(self, org_id, *, suspended_at, now):
        if self.delay:
            await asyncio.sleep(self.delay)
        if self.exc:
            raise self.exc
        return await GOOD.verify(org_id, suspended_at=suspended_at, now=now)

    async def revalidate(self, evidence, *, now):
        if self.revalidate_exc:
            raise self.revalidate_exc


async def test_a_verification_service_that_fails_is_not_a_pass(env):  # noqa: F811
    oid = await suspended_org(env)
    await blocked(env, oid, "backup_verification_unavailable", verifier=Broken(exc=ConnectionError("service down")))


async def test_a_verification_that_times_out_blocks_deletion(env, monkeypatch):  # noqa: F811
    oid = await suspended_org(env)
    monkeypatch.setattr(settings, "billing_backup_verify_timeout_seconds", 1)
    await blocked(env, oid, "backup_verification_timeout", verifier=Broken(delay=5))


async def test_a_backup_that_becomes_invalid_after_verification_is_caught_immediately_before_the_purge(env):  # noqa: F811
    oid = await suspended_org(env)
    v = Broken(revalidate_exc=bv.BackupVerificationError("backup_invalid_before_purge", "artifact vanished"))
    await blocked(env, oid, "backup_invalid_before_purge", verifier=v)


async def test_a_real_artifact_removed_between_verification_and_purge_blocks_the_purge(env, tmp_path):  # noqa: F811
    oid = await suspended_org(env)
    d, host = backup_set(tmp_path, oid)
    real = manifest_verifier(d, host)

    class Sabotage:
        async def verify(self, org_id, *, suspended_at, now):
            ev = await real.verify(org_id, suspended_at=suspended_at, now=now)
            next(d.glob("authdb-*.sql.enc")).unlink()                       # the backup is damaged right after it was proven good
            return ev

        async def revalidate(self, evidence, *, now):
            return await real.revalidate(evidence, now=now)

    await blocked(env, oid, "backup_invalid_before_purge", verifier=Sabotage())


async def test_evidence_that_ages_out_while_the_purge_waits_for_its_locks_is_refused(env, monkeypatch):  # noqa: F811
    oid = await suspended_org(env)
    monkeypatch.setattr(settings, "billing_backup_evidence_ttl_seconds", 1)
    held = asyncio.Event()

    class SlowLock:
        async def verify(self, org_id, *, suspended_at, now):
            ev = await GOOD.verify(org_id, suspended_at=suspended_at, now=now)

            async def hold():
                conn = await env.engine.connect()
                tx = await conn.begin()
                await service.set_bypass_rls(conn)
                await conn.execute(text("SELECT 1 FROM organization_subscriptions WHERE org_id=:o FOR UPDATE"), {"o": org_id})
                held.set()
                await asyncio.sleep(1.8)
                await tx.rollback()
                await conn.close()

            asyncio.create_task(hold())
            await held.wait()                                               # the lock is held when the purge transaction starts
            return ev

        async def revalidate(self, evidence, *, now):
            return None

    await blocked(env, oid, "backup_evidence_expired", verifier=SlowLock())


# ── nothing half-deleted, retries, concurrency ─────────────────────────────────────────────────────────────────────

async def test_a_failure_inside_the_purge_rolls_everything_back_including_the_aeiv_notice(env, monkeypatch):  # noqa: F811
    from app.jobs import purge_orgs

    oid = await suspended_org(env)
    real, state = purge_orgs.purge_one, {"fail": True}

    async def flaky(conn, org_id, slug, by):
        if state["fail"]:
            await real(conn, org_id, slug, by)                              # all of it runs (incl. queueing the notice) ...
            raise RuntimeError("crash after the purge statements")         # ... then the process fails before commit
        return await real(conn, org_id, slug, by)

    monkeypatch.setattr(purge_orgs, "purge_one", flaky)
    res = await run_deletion(DUE, execute=True)
    assert res.outcomes[oid].startswith(deletion.FAILED)
    assert (await job(env, oid))["status"] == "failed" and (await job(env, oid))["attempts"] == 1
    assert (await org_row(env, oid))["deleted_at"] is None
    assert (await env.q("SELECT count(*) AS n FROM aeiv_deletion_notices WHERE org_id=:o", o=oid))[0]["n"] == 0   # rolled back with it
    state["fail"] = False
    assert (await run_deletion(DUE + D(hours=1), execute=True)).outcomes[oid] == deletion.DELETED
    assert (await env.q("SELECT count(*) AS n FROM aeiv_deletion_notices WHERE org_id=:o", o=oid))[0]["n"] == 1


async def test_concurrent_runners_and_many_organisations_delete_each_exactly_once(env):  # noqa: F811
    orgs = [await suspended_org(env, sub=f"sub_M{i}") for i in range(4)]
    bystander, _ = await org_with_admins(env, admins=1)
    await buy(env, bystander, sub="sub_BYST")
    before = await env.sub(bystander)
    r1, r2 = await asyncio.gather(run_deletion(DUE, execute=True), run_deletion(DUE, execute=True))
    for o in orgs:
        assert (await org_row(env, o))["deleted_at"] is not None
        assert (await env.q("SELECT count(*) AS n FROM outbox WHERE payload->>'type'='org.deleted' AND payload->>'orgId'=:o", o=o))[0]["n"] == 1
        assert (await env.q("SELECT count(*) AS n FROM aeiv_deletion_notices WHERE org_id=:o", o=o))[0]["n"] == 1
        assert (await env.q("SELECT count(*) AS n FROM subscription_transitions WHERE org_id=:o AND trigger='billing_deletion'", o=o))[0]["n"] == 1
    assert sum(1 for r in (r1, r2) for v in r.outcomes.values() if v == deletion.DELETED) == 4
    assert (await org_row(env, bystander))["deleted_at"] is None and await env.sub(bystander) == before
    assert (await run_deletion(DUE + D(days=1), execute=True)).outcomes == {}


async def test_the_metric_lines_carry_counts_and_bounded_reasons_never_tenant_identifiers(env, monkeypatch):  # noqa: F811
    oid = await suspended_org(env)
    monkeypatch.setattr(settings, "aeiv_api_secrets", "")
    await run_deletion(DUE, execute=True)
    m = await deletion.collect_metrics(DUE + D(days=2))
    lines = deletion.metric_lines(m, execute=True, now_ts=1.0, run_ok=False, blocked_this_run=1)
    blob = "\n".join(lines)
    assert oid not in blob and 'blisswork_billing_deletion_jobs_blocked{reason="aeiv_credentials_missing"} 1' in lines
    assert "blisswork_billing_deletion_jobs_overdue 1" in lines and "blisswork_billing_deletion_aeiv_verification_failures 1" in lines
    assert "blisswork_billing_deletion_executor_enabled 1" in lines
