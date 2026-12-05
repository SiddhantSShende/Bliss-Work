"""auth-svc against a REAL backup set: the output of the real `scripts/backup-db.sh` and `scripts/restore-test.sh`, produced from real
pg_dump output of a real Postgres and a real restore, read through a READ-ONLY mount as the application user (uid 10001).

Skipped unless REAL_BACKUP_DIR is set: only `scripts/ci/backup-restore-selftest.sh` sets it (it creates the artifacts first). Nothing in this file
fabricates evidence; the failure cases MUTATE COPIES of the real artifacts or use the real failed-restore set the self-test produced.
Proves BlissWork's half on disposable infrastructure; it is not a production backup and not an AEIV test."""
from __future__ import annotations

import json
import os
import pathlib
import shutil
from datetime import datetime, timedelta, timezone

import pytest

from app import service
from app.billing import backup_verification as bv, deletion, entitlement
from tests.integration.test_aeiv_billing import env  # noqa: F401
from tests.integration.test_billing_notices import add_user
from tests.integration.test_subscription_lifecycle import _wiring, add_interval, buy, job, org_row, tick  # noqa: F401

REAL = os.environ.get("REAL_BACKUP_DIR")
PUB = os.environ.get("REAL_BACKUP_PUBKEY", "")
ORG_A = os.environ.get("REAL_BACKUP_ORG", "")
ORG_B = os.environ.get("REAL_BACKUP_OTHER_ORG", "")
RESTOREFAIL = os.environ.get("REAL_BACKUP_RESTOREFAIL_DIR")
pytestmark = [pytest.mark.integration, pytest.mark.skipif(not REAL, reason="REAL_BACKUP_DIR not set: run scripts/ci/backup-restore-selftest.sh")]
D = timedelta
NOW = datetime.now(timezone.utc)


def verifier(d: str, **kw):
    kw.setdefault("max_age", D(hours=26))
    return bv.ManifestBackupVerifier(d, public_key_file=PUB, **kw)


def mutable_copy(tmp_path: pathlib.Path) -> str:
    dst = tmp_path / "copy"
    shutil.copytree(REAL, dst)
    return str(dst)


async def expect(v, reason, org=None):
    with pytest.raises(bv.BackupVerificationError) as e:
        await v.verify(org or ORG_A, suspended_at=None, now=NOW)
    assert e.value.reason == reason, (e.value.reason, e.value.detail)


# ── auth-svc reads the evidence through the intended mount ─────────────────────────────────────────────────────────

async def test_the_application_user_reads_real_evidence_through_a_read_only_mount_and_cannot_write_to_it():
    if os.environ.get("REAL_EXPECT_UID"):
        assert os.getuid() == int(os.environ["REAL_EXPECT_UID"])           # the application user, not root
    for org in (ORG_A, ORG_B):
        ev = await verifier(REAL).verify(org, suspended_at=None, now=NOW)
        assert ev.backup_id.startswith("bk-") and ev.restore_test_id.startswith("rt-") and ev.artifacts >= 11 and ev.scope == "full_cluster"
    for attempt in ("created.txt", "bk-injected.manifest.json"):
        with pytest.raises(OSError):                                       # EROFS / EACCES: it can neither forge nor alter evidence
            (pathlib.Path(REAL) / attempt).write_text("x")
    victim = next(pathlib.Path(REAL).glob("authdb-*.sql.enc"))
    with pytest.raises(OSError):
        victim.unlink()
    with pytest.raises(OSError):
        victim.open("ab").write(b"x")


async def test_an_organisation_that_is_not_in_the_restored_backup_is_refused():
    await expect(verifier(REAL), "backup_organisation_not_recovered", org="cccccccc-cccc-4ccc-8ccc-cccccccccccc")


async def test_real_evidence_is_refused_with_the_wrong_trusted_key_or_no_key(tmp_path):
    from tests.backup_fixtures import Host

    other = Host(tmp_path, "other")
    with pytest.raises(bv.BackupVerificationError) as e:
        await bv.ManifestBackupVerifier(REAL, public_key_file=str(other.pub_path), max_age=D(hours=26)).verify(ORG_A, suspended_at=None, now=NOW)
    assert e.value.reason == "backup_manifest_untrusted"
    with pytest.raises(bv.BackupVerificationError) as e2:
        await bv.ManifestBackupVerifier(REAL, public_key_file="", max_age=D(hours=26)).verify(ORG_A, suspended_at=None, now=NOW)
    assert e2.value.reason == "backup_signing_key_not_configured"


async def test_a_backup_that_predates_the_suspension_or_is_too_old_is_refused():
    with pytest.raises(bv.BackupVerificationError) as e:
        await verifier(REAL).verify(ORG_A, suspended_at=NOW + D(hours=1), now=NOW)
    assert e.value.reason == "backup_predates_suspension"
    with pytest.raises(bv.BackupVerificationError) as e2:
        await verifier(REAL).verify(ORG_A, suspended_at=None, now=NOW + D(days=3))
    assert e2.value.reason == "backup_stale"


# ── mutations of COPIES of the real artifacts ──────────────────────────────────────────────────────────────────────

async def test_real_evidence_that_is_tampered_corrupted_or_incomplete_is_refused(tmp_path):
    c = pathlib.Path(mutable_copy(tmp_path))
    manifest = next(c.glob("bk-*.manifest.json"))
    evidence = next(c.glob("bk-*.restore-test.json"))
    original = manifest.read_bytes()
    manifest.write_bytes(original + b" ")                                                       # one byte appended after signing
    await expect(verifier(str(c)), "backup_manifest_untrusted")
    manifest.write_bytes(original)
    ev_bytes = evidence.read_bytes()
    evidence.write_bytes(ev_bytes.replace(b'"success"', b'"success" ', 1))
    await expect(verifier(str(c)), "backup_manifest_untrusted")
    evidence.write_bytes(ev_bytes)
    art = next(c.glob("authdb-*.sql.enc"))
    data = art.read_bytes()
    art.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))                                          # same size, one bit flipped
    await expect(verifier(str(c)), "backup_corrupt")
    art.write_bytes(data)
    art.unlink()
    await expect(verifier(str(c)), "backup_unretrievable")
    art.write_bytes(data)
    pathlib.Path(str(evidence) + ".sig").unlink()
    await expect(verifier(str(c)), "backup_manifest_untrusted")
    pathlib.Path(str(evidence) + ".sig").write_bytes(pathlib.Path(str(manifest) + ".sig").read_bytes())   # a valid signature, over a different file
    await expect(verifier(str(c)), "backup_manifest_untrusted")
    evidence.unlink()
    await expect(verifier(str(c)), "backup_restore_unverified")


@pytest.mark.skipif(not RESTOREFAIL, reason="no real failed-restore set was produced")
async def test_a_real_restore_that_failed_blocks_even_though_the_backup_artifacts_are_intact():
    with pytest.raises(bv.BackupVerificationError) as e:
        await verifier(RESTOREFAIL).verify(ORG_A, suspended_at=None, now=NOW)
    assert e.value.reason == "backup_restore_failed", (e.value.reason, e.value.detail)


# ── the deletion executor against the real evidence ───────────────────────────────────────────────────────────────

async def pending_org(env_, oid: str, sub: str):
    """An organisation that went through the REAL lifecycle (activation -> expiry -> suspension -> DELETION_PENDING), arranged in the past so
    that day 7 has already arrived in REAL time: the real backup (taken minutes ago) then post-dates its suspension, as the gate requires."""
    async with env_.engine.begin() as c:
        await service.set_bypass_rls(c)
        from sqlalchemy import text
        await c.execute(text("INSERT INTO orgs (id,name,slug) VALUES (:i,'Real backup org',:s)"), {"i": oid, "s": f"rb-{oid}"})
        await entitlement.create_trial(c, oid)
    await add_user(env_, oid)
    start = NOW - D(days=42)
    await buy(env_, oid, now=start, sub=sub)
    expiry = add_interval(start, "monthly")
    assert expiry + D(days=7) <= NOW
    await tick(expiry)
    await tick(expiry + D(days=3))
    await tick(expiry + D(days=6))
    assert (await job(env_, oid)) is not None and (await env_.sub(oid))["subscription_status"] == "DELETION_PENDING"


async def test_the_deletion_executor_accepts_real_valid_evidence_and_rejects_every_invalid_or_missing_case(env, tmp_path):  # noqa: F811
    await pending_org(env, ORG_A, "sub_A")
    unknown = "dddddddd-dddd-4ddd-8ddd-dddddddddddd"
    await pending_org(env, unknown, "sub_D")

    async def run(v):
        return (await deletion.run(NOW, execute=True, verifier=v)).outcomes

    async def intact(*orgs):
        for o in orgs:
            assert (await org_row(env, o))["deleted_at"] is None and (await job(env, o))["status"] in ("scheduled", "failed")

    # 1. the organisation that is NOT in the real backup: blocked, and the one that is, is blocked too while the evidence is invalid
    c = pathlib.Path(mutable_copy(tmp_path))
    art = next(c.glob("taskdb-*.sql.enc"))
    good = art.read_bytes()
    art.write_bytes(good[:-1] + bytes([good[-1] ^ 1]))
    out = await run(verifier(str(c)))
    assert out[ORG_A] == "blocked:backup_corrupt" and out[unknown] == "blocked:backup_corrupt"
    await intact(ORG_A, unknown)
    art.write_bytes(good)
    (next(c.glob("bk-*.restore-test.json"))).unlink()
    out = await run(verifier(str(c)))
    assert out[ORG_A] == "blocked:backup_restore_unverified"
    await intact(ORG_A, unknown)

    # 2. the real, valid evidence: the backup gate passes for the organisation that was recovered, and ONLY for it
    out = await run(verifier(REAL))
    assert out[unknown] == "blocked:backup_organisation_not_recovered"
    await intact(unknown)
    assert out[ORG_A] == deletion.DELETED                                                        # a disposable organisation in a disposable database
    row = await job(env, ORG_A)
    steps = json.loads(row["steps"]) if isinstance(row["steps"], str) else row["steps"]
    assert steps["backup_evidence"]["source"] == "manifest" and steps["backup_evidence"]["restore_test_id"].startswith("rt-")
    assert len(steps["backup_evidence"]["manifest_sha256"]) == 64 and len(steps["backup_evidence"]["restore_evidence_sha256"]) == 64
