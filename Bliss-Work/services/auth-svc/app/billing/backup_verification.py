"""Backup verification for permanent organisation deletion (fail closed).

The deletion executor (`deletion.py`) knows nothing about HOW a backup is proven; it asks a `BackupVerifier` and deletes only if the answer
is a `BackupEvidence`. Anything else -- no verifier configured, no trusted key, no backup, a failed / corrupt / stale / untrusted one, a
restore that did not succeed or did not recover THIS organisation, a service that does not answer, a timeout -- raises
`BackupVerificationError` with a machine-readable `reason`, and deletion is blocked. There is no bypass, no "assume a backup exists" mode.

EVIDENCE MODEL (schema 2; produced on the BACKUP HOST by `scripts/backup-db.sh` and `scripts/restore-test.sh`, verified here):

  <ts>.manifest.json          + <ts>.manifest.json.sig         what the backup run produced (artifacts, sizes, SHA-256, coverage)
  <backup_id>.restore-test.json + <...>.restore-test.json.sig   what an ISOLATED RESTORE of exactly that backup proved

  * Both files are signed with an Ed25519 key that lives only on the backup host (root-only). This process holds only the PUBLIC key
    (BILLING_BACKUP_MANIFEST_PUBKEY_FILE), mounted read-only, and reads the directory through a read-only mount: it can verify evidence,
    it can neither forge nor alter it. An arbitrary, edited or user-created manifest has no valid signature and is refused. A hash alone
    would not distinguish a trusted manifest from a forged one; the signature does.
  * The restore evidence is BOUND to the manifest by its SHA-256: when the backup (manifest) changes, old restore evidence stops matching.
  * A manifest is not proof of recovery and a SHA-256 is not proof of restorability: the restore evidence (an actual restore into a
    disposable Postgres + media directory, integrity checks, and a per-organisation extraction/merge rehearsal) is what establishes it.

WHAT `verify` ESTABLISHES (each failure is a distinct reason, which becomes a metric label):
    backup_missing / backup_manifest_corrupt          a manifest exists and parses (schema 2)
    backup_signing_key_not_configured / _unreadable   a trusted public key is available
    backup_manifest_untrusted                         manifest and restore evidence carry a VALID signature from that key
    backup_failed                                     status == success
    backup_wrong_organisation                         scope "organisations" lists the organisation
    backup_stale                                      completed within BILLING_BACKUP_MAX_AGE_HOURS of `now` (UTC)
    backup_manifest_corrupt                           timestamps consistent (created <= completed <= now; artifacts inside the run);
                                                      every artifact belongs to THIS backup set (same timestamp token as backup_id)
    backup_predates_suspension                        completed AFTER the organisation was suspended (it holds the final state)
    backup_incomplete                                 all nine databases + cluster globals + the media artifact (or "media":"not_applicable")
    backup_unretrievable / backup_corrupt             every artifact exists inside the directory, size and SHA-256 recomputed
    backup_restore_unverified                         restore evidence exists, is bound to THIS manifest, is recent and not older than the backup
    backup_restore_failed                             its status is success with no failed component
    backup_organisation_not_recovered                 THIS organisation was extracted, validated and merge-rehearsed in that restore
The evidence is re-checked cheaply (`revalidate`, local metadata + signatures only) immediately before the purge.

Manifest / evidence field reference: BLISSWORK_REMEDIATION/AEIV/BLISSWORK_BACKUP_RESTORE_VERIFICATION_RUNBOOK.md.
"""
from __future__ import annotations

import asyncio
import base64
import hashlib
import json
import os
import pathlib
import re
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from typing import Protocol

# Every database that holds organisation data (scripts/backup-db.sh loops over exactly these; a test pins the two lists together).
REQUIRED_DATABASES = ("authdb", "taskdb", "messagingdb", "notificationdb", "emaildb", "integrationsdb", "telemetrydb", "stickydb",
                      "billingdb")
GLOBALS = "globals"   # pg_dumpall --globals-only: the roles every dump references; without it a fresh cluster cannot even load the dumps
CLOCK_SKEW = timedelta(minutes=5)
SCHEMA = 2
_TS = re.compile(r"^bk-(\d{8}T\d{6}Z)-[0-9a-f]{8}$")
_PATH = re.compile(r"^(?P<name>[a-z]+)-(?P<ts>\d{8}T\d{6}Z)\.(?:sql|tar)\.enc$")


class BackupVerificationError(Exception):
    """Deletion must be blocked. `reason` is a stable machine-readable code (it becomes a metric label), `detail` is for people."""

    def __init__(self, reason: str, detail: str = "") -> None:
        super().__init__(f"{reason}: {detail}" if detail else reason)
        self.reason, self.detail = reason, detail


@dataclass(frozen=True)
class BackupEvidence:
    org_id: str
    backup_id: str
    source: str                        # which verifier produced it
    scope: str
    completed_at: datetime
    verified_at: datetime
    artifacts: int
    manifest_sha256: str
    restore_test_id: str | None = None
    restore_test_at: datetime | None = None
    restore_evidence_sha256: str | None = None

    def as_record(self) -> dict:
        """What is written to the job's audit trail (no secrets, no paths outside the backup directory)."""
        return {"backup_id": self.backup_id, "source": self.source, "scope": self.scope, "completed_at": self.completed_at.isoformat(),
                "verified_at": self.verified_at.isoformat(), "artifacts": self.artifacts, "manifest_sha256": self.manifest_sha256,
                "restore_test_id": self.restore_test_id, "restore_test_at": self.restore_test_at.isoformat() if self.restore_test_at else None,
                "restore_evidence_sha256": self.restore_evidence_sha256}


class BackupVerifier(Protocol):
    async def verify(self, org_id: str, *, suspended_at: datetime | None, now: datetime) -> BackupEvidence:
        """Prove a usable backup covers `org_id`, or raise BackupVerificationError. May do I/O; the caller bounds it with a timeout and
        never holds a database transaction while it runs."""

    async def revalidate(self, evidence: BackupEvidence, *, now: datetime) -> None:
        """Cheap re-check, immediately before the irreversible purge, that `evidence` is still true (LOCAL metadata only: no network,
        no full re-hash). Raise BackupVerificationError if not."""


class UnconfiguredBackupVerifier:
    """No (usable) backup verification facility is configured: nothing can be proven, so everything is refused. This is the default."""

    def __init__(self, reason: str = "backup_verification_not_configured", detail: str = "") -> None:
        self._reason, self._detail = reason, detail or "BILLING_BACKUP_MANIFEST_DIR / BILLING_BACKUP_MANIFEST_PUBKEY_FILE are not set"

    async def verify(self, org_id: str, *, suspended_at: datetime | None, now: datetime) -> BackupEvidence:
        raise BackupVerificationError(self._reason, self._detail)

    async def revalidate(self, evidence: BackupEvidence, *, now: datetime) -> None:
        raise BackupVerificationError(self._reason)


def _parse_dt(v, what: str) -> datetime:
    try:
        d = datetime.fromisoformat(str(v).replace("Z", "+00:00"))
    except (ValueError, TypeError):
        raise BackupVerificationError("backup_manifest_corrupt", f"{what} is not an ISO timestamp") from None
    return d if d.tzinfo else d.replace(tzinfo=timezone.utc)


def _sha256_file(path: pathlib.Path) -> tuple[int, str]:
    h, n = hashlib.sha256(), 0
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
            n += len(chunk)
    return n, h.hexdigest()


def _load_public_key(path: str):
    try:
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        from cryptography.hazmat.primitives.serialization import load_pem_public_key
    except Exception as exc:  # noqa: BLE001
        raise BackupVerificationError("backup_verification_unavailable", "the cryptography library is not available") from exc
    try:
        key = load_pem_public_key(pathlib.Path(path).read_bytes())
    except (OSError, ValueError) as exc:
        raise BackupVerificationError("backup_signing_key_unreadable", type(exc).__name__) from None
    if not isinstance(key, Ed25519PublicKey):
        raise BackupVerificationError("backup_signing_key_unreadable", "the configured key is not an Ed25519 public key")
    return key


def _read_signed(path: pathlib.Path, key, what: str) -> tuple[dict, bytes, str]:
    """Return (json, raw bytes, sha256) of a file ONLY if `<file>.sig` is a valid Ed25519 signature over its exact bytes."""
    from cryptography.exceptions import InvalidSignature

    try:
        raw = path.read_bytes()
        sig = base64.b64decode(pathlib.Path(str(path) + ".sig").read_bytes().strip(), validate=True)
    except FileNotFoundError:
        raise BackupVerificationError("backup_manifest_untrusted", f"{what} has no signature file") from None
    except (OSError, ValueError) as exc:
        raise BackupVerificationError("backup_manifest_untrusted", f"{what} signature unreadable: {type(exc).__name__}") from None
    try:
        key.verify(sig, raw)
    except InvalidSignature:
        raise BackupVerificationError("backup_manifest_untrusted", f"{what} signature is not valid for the trusted key") from None
    try:
        doc = json.loads(raw)
    except ValueError:
        raise BackupVerificationError("backup_manifest_corrupt", f"{what} is not JSON") from None
    if not isinstance(doc, dict):
        raise BackupVerificationError("backup_manifest_corrupt", f"{what} is not an object")
    return doc, raw, hashlib.sha256(raw).hexdigest()


class ManifestBackupVerifier:
    def __init__(self, directory: str, *, public_key_file: str, max_age: timedelta,
                 restore_test_max_age: timedelta = timedelta(days=8)) -> None:
        self._dir = pathlib.Path(directory)
        self._pub = public_key_file
        self._max_age, self._rt_max_age = max_age, restore_test_max_age   # restore evidence is MANDATORY: there is no switch

    # -- reading ---------------------------------------------------------------------------------------------------------
    def _load_newest(self, key) -> tuple[dict, str, pathlib.Path]:
        if not self._dir.is_dir():
            raise BackupVerificationError("backup_missing", "the manifest directory does not exist or is not mounted")
        files = sorted(self._dir.glob("*.manifest.json"))
        if not files:
            raise BackupVerificationError("backup_missing", "no backup manifest found")
        best: tuple[datetime, dict, str, pathlib.Path] | None = None
        corrupt = untrusted = 0
        last_untrusted: BackupVerificationError | None = None
        for f in files:
            try:
                m, _raw, digest = _read_signed(f, key, f"manifest {f.name}")
                if m.get("schema") != SCHEMA:
                    raise BackupVerificationError("backup_manifest_corrupt", "unsupported manifest schema")
                done = _parse_dt(m.get("completed_at"), "completed_at")
            except BackupVerificationError as exc:
                if exc.reason == "backup_manifest_untrusted":
                    untrusted += 1
                    last_untrusted = exc
                else:
                    corrupt += 1
                continue
            except OSError:
                corrupt += 1
                continue
            if best is None or done >= best[0]:   # a tie goes to the later file name
                best = (done, m, digest, f)
        if best is None:
            if last_untrusted is not None:
                raise last_untrusted                 # forged / unsigned manifests are never "just missing"
            raise BackupVerificationError("backup_manifest_corrupt", f"{corrupt} manifest(s), none readable")
        return best[1], best[2], best[3]

    def _check(self, org_id: str, suspended_at: datetime | None, now: datetime) -> tuple[BackupEvidence, list]:
        if not self._pub:
            raise BackupVerificationError("backup_signing_key_not_configured", "BILLING_BACKUP_MANIFEST_PUBKEY_FILE is not set")
        key = _load_public_key(self._pub)
        m, msha, mpath = self._load_newest(key)
        if m.get("status") != "success":
            raise BackupVerificationError("backup_failed", f"manifest {m.get('backup_id')!r} status is {m.get('status')!r}")
        backup_id = str(m.get("backup_id", ""))
        mts = _TS.match(backup_id)
        if not mts:
            raise BackupVerificationError("backup_manifest_corrupt", "backup_id is malformed")
        scope = m.get("scope")
        if scope == "organisations":
            ids = m.get("org_ids")
            if not isinstance(ids, list) or org_id not in {str(i).lower() for i in ids}:
                raise BackupVerificationError("backup_wrong_organisation", "the backup does not list this organisation")
        elif scope != "full_cluster":
            raise BackupVerificationError("backup_manifest_corrupt", f"unknown scope {scope!r}")
        created = _parse_dt(m.get("created_at"), "created_at")
        done = _parse_dt(m.get("completed_at"), "completed_at")
        if done < created:
            raise BackupVerificationError("backup_manifest_corrupt", "completed_at precedes created_at")
        if done > now + CLOCK_SKEW:
            raise BackupVerificationError("backup_manifest_corrupt", "completed_at is in the future")
        if now - done > self._max_age:
            raise BackupVerificationError("backup_stale", f"completed {now - done} ago; the limit is {self._max_age}")
        if suspended_at is not None and done < suspended_at:
            raise BackupVerificationError("backup_predates_suspension", "the backup was taken before the organisation was suspended")
        arts = m.get("artifacts")
        if not isinstance(arts, list) or not arts:
            raise BackupVerificationError("backup_incomplete", "no artifacts listed")
        have = {a.get("database") for a in arts if isinstance(a, dict)}
        if missing := [d for d in (*REQUIRED_DATABASES, GLOBALS) if d not in have]:
            raise BackupVerificationError("backup_incomplete", f"missing from the backup: {', '.join(missing)}")
        media = m.get("media")
        if media not in ("included", "not_applicable"):
            raise BackupVerificationError("backup_manifest_corrupt", "media must be 'included' or 'not_applicable'")
        if media == "included" and "media" not in have:
            raise BackupVerificationError("backup_incomplete", "the chat media volume is declared included but has no artifact")
        if media == "not_applicable" and "media" in have:
            raise BackupVerificationError("backup_manifest_corrupt", "media is declared not_applicable but an artifact is listed")
        base = self._dir.resolve()
        checked: list[tuple[pathlib.Path, int, str]] = []
        for a in arts:
            if not isinstance(a, dict) or not isinstance(a.get("path"), str) or not isinstance(a.get("sha256"), str) \
                    or not isinstance(a.get("bytes"), int) or isinstance(a.get("bytes"), bool):
                raise BackupVerificationError("backup_manifest_corrupt", "an artifact entry is malformed")
            pm = _PATH.match(a["path"])
            if not pm or pm.group("ts") != mts.group(1) or pm.group("name") != a.get("database"):
                raise BackupVerificationError("backup_manifest_corrupt", f"artifact {a['path']} does not belong to backup set {backup_id}")
            a_created = _parse_dt(a.get("created_at"), "artifact created_at")
            if a_created < created - CLOCK_SKEW or a_created > done + CLOCK_SKEW:
                raise BackupVerificationError("backup_manifest_corrupt", f"artifact {a['path']} timestamp is outside the backup run")
            p = (base / a["path"]).resolve()
            if base not in p.parents:
                raise BackupVerificationError("backup_manifest_corrupt", "an artifact path leaves the backup directory")
            try:
                size, digest = _sha256_file(p)
            except FileNotFoundError:
                raise BackupVerificationError("backup_unretrievable", f"artifact {a['path']} is missing") from None
            except OSError as exc:
                raise BackupVerificationError("backup_unretrievable", f"artifact {a['path']} cannot be read: {type(exc).__name__}") from None
            if size != a["bytes"] or digest != a["sha256"].lower():
                raise BackupVerificationError("backup_corrupt", f"artifact {a['path']} does not match its recorded size/checksum")
            checked.append((p, size, digest))
        rt_id, rt_at, rt_sha = self._check_restore_evidence(key, backup_id, msha, m, done, org_id, now)
        ev = BackupEvidence(org_id=org_id, backup_id=backup_id, source="manifest", scope=str(scope), completed_at=done, verified_at=now,
                            artifacts=len(arts), manifest_sha256=msha, restore_test_id=rt_id, restore_test_at=rt_at,
                            restore_evidence_sha256=rt_sha)
        return ev, checked

    def _check_restore_evidence(self, key, backup_id: str, msha: str, m: dict, done: datetime, org_id: str, now: datetime):
        p = self._dir / f"{backup_id}.restore-test.json"
        if not p.exists():
            raise BackupVerificationError("backup_restore_unverified", "no restore-test evidence exists for this backup")
        r, _raw, rsha = _read_signed(p, key, "restore-test evidence")
        if r.get("schema") != 1 or r.get("backup_id") != backup_id or r.get("manifest_sha256") != msha:
            raise BackupVerificationError("backup_restore_unverified", "the restore evidence is not bound to this exact manifest")
        rt_at = _parse_dt(r.get("completed_at"), "restore completed_at")
        if rt_at < done or rt_at > now + CLOCK_SKEW or now - rt_at > self._rt_max_age:
            raise BackupVerificationError("backup_restore_unverified", "the restore test predates the backup, is in the future or is too old")
        if r.get("status") != "success" or r.get("failures"):
            raise BackupVerificationError("backup_restore_failed", "the restore test did not succeed")
        env_ = r.get("environment") or {}
        if env_.get("isolated") is not True or env_.get("production_credentials") is not False:
            raise BackupVerificationError("backup_restore_unverified", "the restore was not recorded as isolated without production credentials")
        restored = set(r.get("databases_restored") or [])
        if missing := [d for d in REQUIRED_DATABASES if d not in restored]:
            raise BackupVerificationError("backup_restore_failed", f"databases not restored: {', '.join(missing)}")
        if r.get("globals_applied") is not True:
            raise BackupVerificationError("backup_restore_failed", "the cluster globals were not restored")
        media = r.get("media")
        if m.get("media") == "included":
            if not isinstance(media, dict) or media.get("restored") is not True or media.get("failed", 1) != 0:
                raise BackupVerificationError("backup_restore_failed", "the media volume was not restored cleanly")
        elif media != "not_applicable":
            raise BackupVerificationError("backup_restore_failed", "the restore evidence disagrees with the manifest about media")
        checks = (r.get("integrity") or {}).get("checks")
        if not isinstance(checks, list) or not checks or any(not (isinstance(c, dict) and c.get("ok") is True) for c in checks):
            raise BackupVerificationError("backup_restore_failed", "integrity checks are missing or failed")
        orgs = r.get("organisations") or {}
        recovered = {str(i).lower() for i in (orgs.get("recovered") or [])}
        failed = {str(f.get("org_id", "")).lower() for f in (orgs.get("failed") or []) if isinstance(f, dict)}
        if org_id in failed:
            raise BackupVerificationError("backup_organisation_not_recovered", "the organisation's recovery failed in the restore test")
        if org_id not in recovered:
            raise BackupVerificationError("backup_organisation_not_recovered", "this organisation was not recovered in the restore test")
        return str(r.get("test_id", "")), rt_at, rsha

    # -- interface -------------------------------------------------------------------------------------------------------
    async def verify(self, org_id: str, *, suspended_at: datetime | None, now: datetime) -> BackupEvidence:
        try:
            ev, _ = await asyncio.to_thread(self._check, str(org_id).lower(), suspended_at, now)  # hashing is blocking I/O
        except BackupVerificationError:
            raise
        except Exception as exc:  # noqa: BLE001 -- anything unexpected is "cannot prove it"
            raise BackupVerificationError("backup_verification_unavailable", type(exc).__name__) from exc
        return ev

    async def revalidate(self, evidence: BackupEvidence, *, now: datetime) -> None:
        def local() -> None:
            key = _load_public_key(self._pub)
            m, msha, _ = self._load_newest(key)
            if msha != evidence.manifest_sha256 or str(m.get("backup_id")) != evidence.backup_id:
                raise BackupVerificationError("backup_invalid_before_purge", "the manifest changed after it was verified")
            if evidence.restore_evidence_sha256 is not None:
                _r, _raw, rsha = _read_signed(self._dir / f"{evidence.backup_id}.restore-test.json", key, "restore-test evidence")
                if rsha != evidence.restore_evidence_sha256:
                    raise BackupVerificationError("backup_invalid_before_purge", "the restore evidence changed after it was verified")
            base = self._dir.resolve()
            for a in m.get("artifacts", []):
                p = (base / a["path"]).resolve()
                try:
                    if p.stat().st_size != a["bytes"]:
                        raise BackupVerificationError("backup_invalid_before_purge", f"artifact {a['path']} changed size")
                except FileNotFoundError:
                    raise BackupVerificationError("backup_invalid_before_purge", f"artifact {a['path']} disappeared") from None
            if now - evidence.completed_at > self._max_age:
                raise BackupVerificationError("backup_stale", "the backup became too old before the purge")

        try:
            await asyncio.wait_for(asyncio.to_thread(local), timeout=15)
        except BackupVerificationError as exc:
            if exc.reason in ("backup_manifest_untrusted", "backup_missing", "backup_manifest_corrupt"):
                raise BackupVerificationError("backup_invalid_before_purge", exc.reason) from None
            raise
        except Exception as exc:  # noqa: BLE001
            raise BackupVerificationError("backup_verification_unavailable", type(exc).__name__) from exc


def default_verifier() -> BackupVerifier:
    """The verifier production uses. Missing/relative configuration or a missing trusted key => the refusing one (deletion stays blocked)."""
    from ..config import settings

    d = (settings.billing_backup_manifest_dir or "").strip()
    if not d or not os.path.isabs(d):  # a relative or empty path is "not configured", never "current directory"
        return UnconfiguredBackupVerifier()
    pub = (settings.billing_backup_manifest_pubkey_file or "").strip()
    if not pub or not os.path.isabs(pub):
        return UnconfiguredBackupVerifier("backup_signing_key_not_configured", "BILLING_BACKUP_MANIFEST_PUBKEY_FILE is not set to an absolute path")
    return ManifestBackupVerifier(
        d, public_key_file=pub, max_age=timedelta(hours=settings.billing_backup_max_age_hours),
        restore_test_max_age=timedelta(hours=settings.billing_backup_restore_test_max_age_hours))
