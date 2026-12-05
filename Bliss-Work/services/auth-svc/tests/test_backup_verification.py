"""Backup verification for permanent deletion (schema 2): the interface, the refusing default, trusted (signed) evidence, restore evidence.

Pure (no database). The manifests here come from `tests/backup_fixtures.py`, which PLAYS the backup host; production code never fabricates
them. The real producers (scripts/backup-db.sh, scripts/restore-test.sh) are verified end to end by scripts/ci/backup-restore-selftest.sh."""
from __future__ import annotations

import hashlib
import json
import pathlib
import re
from datetime import datetime, timedelta, timezone

import pytest

from app.billing import backup_verification as bv
from app.config import settings
from tests.backup_fixtures import H, ORG, OTHER, Host, good_set, make_backup, make_restore

NOW = datetime(2026, 12, 10, 5, 0, tzinfo=timezone.utc)
SUSPENDED = NOW - timedelta(days=4)
DONE = NOW - 3 * H
ROOT = pathlib.Path(__file__).resolve().parents[3]


def verifier(d, host, **kw):
    kw.setdefault("max_age", timedelta(hours=26))
    return bv.ManifestBackupVerifier(str(d), public_key_file=str(host.pub_path), **kw)


@pytest.fixture
def host(tmp_path):
    keys = tmp_path / "keys"
    keys.mkdir()
    return Host(keys)


@pytest.fixture
def d(tmp_path):
    p = tmp_path / "backups"
    p.mkdir()
    return p


def clear(d):
    for f in d.iterdir():
        f.unlink()


async def expect(v, reason, *, org=ORG, suspended=SUSPENDED, now=NOW):
    with pytest.raises(bv.BackupVerificationError) as e:
        await v.verify(org, suspended_at=suspended, now=now)
    assert e.value.reason == reason, (e.value.reason, e.value.detail)


async def test_a_complete_trusted_restore_verified_backup_is_accepted_and_the_evidence_is_recorded(d, host):
    good_set(d, host, completed=DONE)
    ev = await verifier(d, host).verify(ORG, suspended_at=SUSPENDED, now=NOW)
    assert ev.artifacts == len(bv.REQUIRED_DATABASES) + 2 and ev.scope == "full_cluster" and ev.org_id == ORG and ev.restore_test_id == "rt-1"
    rec = ev.as_record()
    assert len(rec["manifest_sha256"]) == 64 and len(rec["restore_evidence_sha256"]) == 64 and rec["backup_id"].startswith("bk-")
    assert "path" not in json.dumps(rec)


async def test_the_default_verifier_refuses_everything_there_is_no_assume_a_backup_exists_mode(monkeypatch):
    monkeypatch.setattr(settings, "billing_backup_manifest_dir", "")
    v = bv.default_verifier()
    assert isinstance(v, bv.UnconfiguredBackupVerifier)
    await expect(v, "backup_verification_not_configured")
    monkeypatch.setattr(settings, "billing_backup_manifest_dir", "relative/dir")          # relative = not configured, never "cwd"
    assert isinstance(bv.default_verifier(), bv.UnconfiguredBackupVerifier)
    monkeypatch.setattr(settings, "billing_backup_manifest_dir", "/some/absolute/dir")
    monkeypatch.setattr(settings, "billing_backup_manifest_pubkey_file", "")              # a directory but no trusted key: still refused
    await expect(bv.default_verifier(), "backup_signing_key_not_configured")
    monkeypatch.setattr(settings, "billing_backup_manifest_pubkey_file", "/some/key.pem")
    assert isinstance(bv.default_verifier(), bv.ManifestBackupVerifier)


async def test_a_missing_or_unreadable_trusted_key_blocks(d, host, tmp_path):
    good_set(d, host, completed=DONE)
    await expect(bv.ManifestBackupVerifier(str(d), public_key_file=str(tmp_path / "nope.pem"), max_age=timedelta(hours=26)), "backup_signing_key_unreadable")
    (tmp_path / "junk.pem").write_text("not a key")
    await expect(bv.ManifestBackupVerifier(str(d), public_key_file=str(tmp_path / "junk.pem"), max_age=timedelta(hours=26)), "backup_signing_key_unreadable")


async def test_missing_backup_and_unmounted_directory(d, host, tmp_path):
    await expect(verifier(d, host), "backup_missing")
    await expect(verifier(tmp_path / "not-mounted", host), "backup_missing")


# ── trust: the signature is what separates evidence from an arbitrary file ─────────────────────────────────────────

async def test_an_unsigned_manifest_is_untrusted_not_missing(d, host):
    make_backup(d, host, completed=DONE, sign=False)
    await expect(verifier(d, host), "backup_manifest_untrusted")


async def test_a_tampered_manifest_fails_its_signature(d, host):
    good_set(d, host, completed=DONE)
    mp = next(d.glob("*.manifest.json"))
    mp.write_text(mp.read_text().replace('"success"', '"success" ', 1))                   # one byte changed after signing
    await expect(verifier(d, host), "backup_manifest_untrusted")


async def test_a_manifest_signed_by_a_different_key_is_untrusted(d, host, tmp_path):
    other = tmp_path / "other"
    other.mkdir()
    good_set(d, Host(other), completed=DONE)
    await expect(verifier(d, host), "backup_manifest_untrusted")


async def test_a_forged_newer_manifest_cannot_displace_the_real_one(d, host, tmp_path):
    good_set(d, host, completed=NOW - 20 * H, suffix="aaaaaaaa")
    evil = tmp_path / "evil"
    evil.mkdir()
    forged = make_backup(evil, Host(evil), completed=NOW - 2 * H, suffix="eeeeeeee")
    for ext in ("", ".sig"):
        (d / f"{forged['backup_id']}.manifest.json{ext}").write_bytes((evil / f"{forged['backup_id']}.manifest.json{ext}").read_bytes())
    ev = await verifier(d, host).verify(ORG, suspended_at=None, now=NOW)     # the forged file is skipped; the real, older, restore-verified set stands
    assert ev.backup_id.endswith("aaaaaaaa")


# ── manifest checks ─────────────────────────────────────────────────────────────────────────────────────────────────

async def test_failed_backup(d, host):
    make_backup(d, host, completed=DONE, status="failed")
    await expect(verifier(d, host), "backup_failed")


async def test_a_corrupt_artifact_is_detected_by_checksum_even_when_the_size_is_right(d, host):
    good_set(d, host, completed=DONE)
    art = next(d.glob("authdb-*.sql.enc"))
    art.write_bytes(art.read_bytes()[:-1] + b"X")
    await expect(verifier(d, host), "backup_corrupt")


async def test_a_corrupt_unknown_or_old_schema_manifest(d, host):
    p = d / "bk-20261210T010000Z-aaaaaaaa.manifest.json"
    p.write_text("{not json")
    host.sign(p)
    await expect(verifier(d, host), "backup_manifest_corrupt")
    p.write_text(json.dumps({"schema": 1}))
    host.sign(p)
    await expect(verifier(d, host), "backup_manifest_corrupt")
    p.unlink()
    (d / (p.name + ".sig")).unlink()
    make_backup(d, host, completed=DONE, scope="galaxy")
    await expect(verifier(d, host), "backup_manifest_corrupt")


async def test_a_stale_backup(d, host):
    good_set(d, host, completed=NOW - timedelta(hours=40))
    await expect(verifier(d, host), "backup_stale")


async def test_a_backup_taken_before_the_organisation_was_suspended_does_not_hold_its_final_state(d, host):
    good_set(d, host, completed=SUSPENDED - H)
    await expect(verifier(d, host, max_age=timedelta(days=30)), "backup_predates_suspension")


async def test_wrong_organisation_for_an_organisation_scoped_backup(d, host):
    good_set(d, host, completed=DONE, scope="organisations", org_ids=[OTHER], recovered=(ORG,))
    await expect(verifier(d, host), "backup_wrong_organisation")


@pytest.mark.parametrize("drop", ["messagingdb", "globals", "media"])
async def test_incomplete_backups_missing_a_database_the_globals_or_the_declared_media(d, host, drop):
    make_backup(d, host, completed=DONE, drop=drop)
    await expect(verifier(d, host), "backup_incomplete")


async def test_media_not_applicable_is_accepted_only_when_declared_and_consistent(d, host):
    good_set(d, host, completed=DONE, media="not_applicable")
    assert (await verifier(d, host).verify(ORG, suspended_at=SUSPENDED, now=NOW)).restore_test_id == "rt-1"
    clear(d)
    make_backup(d, host, completed=DONE, media="whatever")
    await expect(verifier(d, host), "backup_manifest_corrupt")


async def test_an_unretrievable_artifact(d, host):
    good_set(d, host, completed=DONE)
    next(d.glob("taskdb-*.sql.enc")).unlink()
    await expect(verifier(d, host), "backup_unretrievable")


async def test_an_artifact_path_that_leaves_the_backup_directory_or_belongs_to_another_set_is_refused(d, host):
    (d.parent / "escape.sql.enc").write_bytes(b"x")
    make_backup(d, host, completed=DONE, traversal=True)
    await expect(verifier(d, host), "backup_manifest_corrupt")
    clear(d)
    make_backup(d, host, completed=DONE, art_ts="20250101T000000Z")                         # artifacts from ANOTHER backup set
    await expect(verifier(d, host), "backup_manifest_corrupt")


async def test_inconsistent_timestamps_are_refused(d, host):
    make_backup(d, host, completed=DONE, created=DONE + H)                                    # completed before it was created
    await expect(verifier(d, host), "backup_manifest_corrupt")
    clear(d)
    make_backup(d, host, completed=DONE, art_created=DONE + timedelta(days=2))                # an artifact stamped outside the run
    await expect(verifier(d, host), "backup_manifest_corrupt")
    clear(d)
    make_backup(d, host, completed=NOW + timedelta(hours=3))                                   # from the future
    await expect(verifier(d, host), "backup_manifest_corrupt")


# ── restore evidence ────────────────────────────────────────────────────────────────────────────────────────────────

async def test_a_manifest_without_restore_evidence_is_not_proof_of_recovery(d, host):
    make_backup(d, host, completed=DONE)
    await expect(verifier(d, host), "backup_restore_unverified")


@pytest.mark.parametrize("label,kw,reason", [
    ("failed status", dict(status="failed"), "backup_restore_failed"),
    ("failed component", dict(failures=[{"component": "media", "reason": "tar"}]), "backup_restore_failed"),
    ("missing database", dict(dbs=["authdb"]), "backup_restore_failed"),
    ("globals not applied", dict(globals_applied=False), "backup_restore_failed"),
    ("failed integrity check", dict(checks_ok=False), "backup_restore_failed"),
    ("media not restored", dict(media={"restored": False, "failed": 1}), "backup_restore_failed"),
    ("media n/a but manifest included", dict(media="not_applicable"), "backup_restore_failed"),
    ("not isolated", dict(isolated=False), "backup_restore_unverified"),
    ("production credentials used", dict(prod_creds=True), "backup_restore_unverified"),
    ("organisation not recovered", dict(recovered=(OTHER,)), "backup_organisation_not_recovered"),
    ("organisation recovery failed", dict(recovered=(), failed=(ORG,)), "backup_organisation_not_recovered"),
    ("restore predates the backup", dict(completed=DONE - H), "backup_restore_unverified"),
    ("restore too old", dict(completed=NOW - timedelta(days=20)), "backup_restore_unverified"),
    ("bound to another manifest", dict(bind="0" * 64), "backup_restore_unverified"),
])
async def test_restore_evidence_failures_block(d, host, label, kw, reason):
    m = make_backup(d, host, completed=DONE)
    kw.setdefault("completed", DONE + H)
    make_restore(d, host, m, **kw)
    await expect(verifier(d, host, max_age=timedelta(days=30), restore_test_max_age=timedelta(days=8)), reason)


async def test_restore_evidence_for_a_different_backup_id_is_not_accepted(d, host):
    m = make_backup(d, host, completed=DONE)
    make_restore(d, host, m, completed=DONE + H, backup_id="bk-20260101T000000Z-bbbbbbbb")
    src = d / "bk-20260101T000000Z-bbbbbbbb.restore-test.json"
    dst = d / f"{m['backup_id']}.restore-test.json"
    src.rename(dst)
    pathlib.Path(str(src) + ".sig").unlink()
    host.sign(dst)                                                                              # validly signed, but it names another backup
    await expect(verifier(d, host), "backup_restore_unverified")


async def test_unsigned_or_tampered_restore_evidence_is_untrusted(d, host):
    m = make_backup(d, host, completed=DONE)
    make_restore(d, host, m, completed=DONE + H, sign=False)
    await expect(verifier(d, host), "backup_manifest_untrusted")
    rp = d / f"{m['backup_id']}.restore-test.json"
    host.sign(rp)
    rp.write_text(rp.read_text().replace('"success"', '"success" ', 1))
    await expect(verifier(d, host), "backup_manifest_untrusted")


async def test_restore_evidence_is_not_reused_after_the_backup_changes(d, host):
    m = good_set(d, host, completed=DONE)
    assert (await verifier(d, host).verify(ORG, suspended_at=SUSPENDED, now=NOW)).backup_id == m["backup_id"]
    mp = d / f"{m['backup_id']}.manifest.json"
    changed = json.loads(mp.read_text())
    changed["retention_days"] = 99
    mp.write_text(json.dumps(changed))
    host.sign(mp)                                                                              # a legitimately re-signed, DIFFERENT manifest
    await expect(verifier(d, host), "backup_restore_unverified")                              # the old restore proves nothing about it


async def test_the_newest_manifest_decides_an_old_good_one_cannot_vouch_for_a_newer_failed_run(d, host):
    good_set(d, host, completed=NOW - 20 * H, suffix="aaaaaaaa")
    make_backup(d, host, completed=NOW - 2 * H, status="failed", suffix="bbbbbbbb")
    await expect(verifier(d, host), "backup_failed")


# ── revalidation immediately before the purge ───────────────────────────────────────────────────────────────────────

async def test_revalidate_catches_a_backup_that_changes_after_it_was_verified(d, host):
    m = good_set(d, host, completed=DONE)
    v = verifier(d, host)
    ev = await v.verify(ORG, suspended_at=SUSPENDED, now=NOW)
    await v.revalidate(ev, now=NOW)                                                            # still fine
    art = next(d.glob("authdb-*.sql.enc"))
    keep = art.read_bytes()
    art.write_bytes(b"shorter")
    with pytest.raises(bv.BackupVerificationError) as e:
        await v.revalidate(ev, now=NOW)
    assert e.value.reason == "backup_invalid_before_purge"
    art.write_bytes(keep)
    rp = d / f"{m['backup_id']}.restore-test.json"
    changed = json.loads(rp.read_text())
    changed["test_id"] = "rt-2"
    rp.write_text(json.dumps(changed))
    host.sign(rp)                                                                              # evidence replaced after verification
    with pytest.raises(bv.BackupVerificationError) as e2:
        await v.revalidate(ev, now=NOW)
    assert e2.value.reason == "backup_invalid_before_purge"
    rp.unlink()
    with pytest.raises(bv.BackupVerificationError):
        await v.revalidate(ev, now=NOW)


async def test_revalidate_refuses_evidence_that_aged_past_the_limit_or_whose_signature_vanished(d, host):
    m = good_set(d, host, completed=DONE)
    v = verifier(d, host)
    ev = await v.verify(ORG, suspended_at=SUSPENDED, now=NOW)
    with pytest.raises(bv.BackupVerificationError) as e:
        await v.revalidate(ev, now=NOW + timedelta(days=2))
    assert e.value.reason == "backup_stale"
    (d / f"{m['backup_id']}.manifest.json.sig").unlink()
    with pytest.raises(bv.BackupVerificationError) as e2:
        await v.revalidate(ev, now=NOW)
    assert e2.value.reason == "backup_invalid_before_purge"


async def test_an_unexpected_failure_inside_the_verifier_is_not_a_pass(d, host, monkeypatch):
    good_set(d, host, completed=DONE)
    v = verifier(d, host)
    monkeypatch.setattr(v, "_check", lambda *a: (_ for _ in ()).throw(MemoryError()))
    await expect(v, "backup_verification_unavailable")


# ── the producers and the verifier agree ─────────────────────────────────────────────────────────────────────────────

def test_backup_db_sh_and_restore_test_sh_cover_exactly_the_databases_the_verifier_requires():
    script = (ROOT / "scripts" / "backup-db.sh").read_text()
    m = re.search(r'^DATABASES="([^"]+)"', script, re.MULTILINE)
    assert m, 'backup-db.sh must declare DATABASES="..." once, so this test can pin it to the verifier'
    assert tuple(m.group(1).split()) == bv.REQUIRED_DATABASES
    rt = (ROOT / "scripts" / "restore-test.sh").read_text()
    assert tuple(re.search(r'^DBS="([^"]+)"', rt, re.MULTILINE).group(1).split()) == bv.REQUIRED_DATABASES


def test_the_helper_script_and_the_verifier_share_one_schema_version():
    helper = (ROOT / "scripts" / "lib" / "backup_evidence.py").read_text()
    assert f"MANIFEST_SCHEMA = {bv.SCHEMA}" in helper


def test_sha_helper_agrees_with_hashlib(tmp_path):
    p = tmp_path / "x"
    p.write_bytes(b"abc" * 1000)
    assert bv._sha256_file(p) == (3000, hashlib.sha256(b"abc" * 1000).hexdigest())


def test_verification_latency_metrics_are_emitted_only_when_something_was_verified_and_carry_no_tenant_label():
    from app.billing import deletion
    m = {"pending": 0, "stuck": 0, "retrying": 0, "failed": 0, "overdue_24h": 0, "blocked_backup": 0, "blocked_aeiv": 0,
         "blocked_by_reason": {}}
    none = deletion.metric_lines(m, execute=False, now_ts=1.0, run_ok=True)
    assert not any("backup_verification_seconds" in line for line in none)
    some = deletion.metric_lines(m, execute=False, now_ts=1.0, run_ok=True, backup_verify_seconds=[0.2, 1.5, 0.7])
    assert "blisswork_billing_deletion_backup_verification_seconds_max 1.500" in some
    assert "blisswork_billing_deletion_backup_verification_attempts 3" in some
    assert not any("{" in line for line in some)
