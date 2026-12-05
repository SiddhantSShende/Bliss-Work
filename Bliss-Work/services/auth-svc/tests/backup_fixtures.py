"""TEST FIXTURES that play the part of the BACKUP HOST (signing key, manifest and restore-evidence writers).

Production code never imports this module and never fabricates evidence: the real producers are `scripts/backup-db.sh` and
`scripts/restore-test.sh`, whose output is verified by `ManifestBackupVerifier` in `scripts/ci/backup-restore-selftest.sh` (real Postgres,
real dumps, real restore). These fixtures only let the verifier's many failure modes be exercised cheaply and deterministically."""
from __future__ import annotations

import base64
import hashlib
import json
import pathlib
from datetime import datetime, timedelta

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from app.billing import backup_verification as bv

H = timedelta(hours=1)
ORG = "11111111-1111-4111-8111-111111111111"
OTHER = "22222222-2222-4222-8222-222222222222"


class Host:
    """A backup host: owns the private key, publishes the public key."""

    def __init__(self, d: pathlib.Path, name: str = "key"):
        self.key = Ed25519PrivateKey.generate()
        self.pub_path = d / f"{name}.pub.pem"
        self.pub_path.write_bytes(self.key.public_key().public_bytes(serialization.Encoding.PEM, serialization.PublicFormat.SubjectPublicKeyInfo))

    def sign(self, path: pathlib.Path) -> None:
        sig = self.key.sign(path.read_bytes())
        pathlib.Path(str(path) + ".sig").write_text(base64.b64encode(sig).decode())


def ts_of(completed: datetime) -> str:
    return (completed - H).strftime("%Y%m%dT%H%M%SZ")


def make_backup(d: pathlib.Path, host: Host, *, completed: datetime, status="success", scope="full_cluster", org_ids=None, drop=None,
                media="included", corrupt=None, remove=None, traversal=False, extra=None, created=None, sign=True, suffix="a1b2c3d4",
                art_ts=None, art_created=None, backup_id=None) -> dict:
    created = created or completed - H
    ts = ts_of(completed)
    backup_id = backup_id or f"bk-{ts}-{suffix}"
    arts = []
    names = [*bv.REQUIRED_DATABASES, bv.GLOBALS, *(["media"] if media == "included" else [])]
    for n in names:
        if n == drop:
            continue
        fname = f"{n}-{art_ts or ts}.{'tar' if n == 'media' else 'sql'}.enc"
        data = (n * 40).encode()
        (d / fname).write_bytes(data)
        arts.append({"database": n, "type": "media_tar" if n == "media" else "postgres_dump", "path": fname, "bytes": len(data),
                     "sha256": hashlib.sha256(data).hexdigest(), "created_at": (art_created or created + timedelta(minutes=5)).isoformat(),
                     "verification": "decrypts_to_expected_format"})
    if traversal:
        arts[0]["path"] = "../escape.sql.enc"
    m = {"schema": 2, "backup_id": backup_id, "status": status, "type": "logical_dump", "scope": scope,
         "format": "pg_dump-plain+openssl-aes-256-cbc-pbkdf2", "tool": {"name": "backup-db.sh", "version": "2"},
         "created_at": created.isoformat(), "completed_at": completed.isoformat(), "artifacts": arts, "media": media, "retention_days": 14}
    if org_ids is not None:
        m["org_ids"] = org_ids
    if extra:
        m.update(extra)
    mp = d / f"{backup_id}.manifest.json"
    mp.write_text(json.dumps(m))
    if sign:
        host.sign(mp)
    if corrupt:
        p = d / f"{corrupt}-{art_ts or ts}.{'tar' if corrupt == 'media' else 'sql'}.enc"
        p.write_bytes(p.read_bytes()[:-1] + b"X")           # same size, different bytes
    if remove:
        (d / f"{remove}-{art_ts or ts}.{'tar' if remove == 'media' else 'sql'}.enc").unlink()
    return m


def make_restore(d: pathlib.Path, host: Host, backup: dict, *, completed: datetime, status="success", recovered=(ORG,), failed=(),
                 dbs=None, globals_applied=True, media="auto", checks_ok=True, isolated=True, prod_creds=False, failures=None, sign=True,
                 bind=None, backup_id=None, test_id="rt-1") -> dict:
    bid = backup_id or backup["backup_id"]
    mp = d / f"{backup['backup_id']}.manifest.json"
    msha = bind or hashlib.sha256(mp.read_bytes()).hexdigest()
    if media == "auto":
        media = {"restored": True, "files": 3, "bytes": 30, "failed": 0} if backup["media"] == "included" else "not_applicable"
    r = {"schema": 1, "test_id": test_id, "backup_id": bid, "manifest_sha256": msha, "status": status,
         "started_at": (completed - timedelta(minutes=10)).isoformat(), "completed_at": completed.isoformat(),
         "environment": {"kind": "disposable_postgres_container", "image": "postgres:17-alpine", "isolated": isolated, "production_credentials": prod_creds},
         "globals_applied": globals_applied, "databases_restored": list(bv.REQUIRED_DATABASES if dbs is None else dbs), "media": media,
         "integrity": {"tables": 100, "rows": 1000, "checks": [{"name": "row_counts", "ok": checks_ok}, {"name": "foreign_keys", "ok": checks_ok}]},
         "organisations": {"requested": [*recovered, *failed], "recovered": list(recovered), "failed": [{"org_id": f, "reason": "x"} for f in failed]},
         "failures": failures or []}
    rp = d / f"{bid}.restore-test.json"
    rp.write_text(json.dumps(r))
    if sign:
        host.sign(rp)
    return r


def good_set(d: pathlib.Path, host: Host, *, completed: datetime, restore_after=timedelta(hours=1), **kw) -> dict:
    """A complete, signed, restore-verified backup set: what a healthy backup host leaves behind."""
    m = make_backup(d, host, completed=completed, **{k: v for k, v in kw.items() if k in ("scope", "org_ids", "media", "suffix", "created")})
    make_restore(d, host, m, completed=completed + restore_after, **{k: v for k, v in kw.items() if k in ("recovered", "failed", "test_id")})
    return m
