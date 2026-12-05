#!/usr/bin/env python3
"""Build the backup MANIFEST and the RESTORE-TEST evidence on the backup host. Standard library only (the host has no pip).

Signing is NOT done here: the shell scripts sign with `openssl pkeyutl` (Ed25519) using a root-only key, so this helper never touches a
secret. What it guarantees is the SHAPE the application verifier (services/auth-svc/app/billing/backup_verification.py) expects.

    backup_evidence.py manifest   --dir D --ts TS --backup-id ID --created ISO --completed ISO --databases "a b c" --media included|not_applicable
                                  --pg-dump-version V --openssl-version V --retention-days N --out FILE
    backup_evidence.py evidence   --work W --manifest FILE --test-id ID --started ISO --completed ISO --image IMG --out FILE
    backup_evidence.py check      --dir D --manifest FILE            # artifact sizes + SHA-256 against the manifest; exit 1 and print failures
    backup_evidence.py sha256     FILE

Exit status: 0 ok, 1 a check failed (printed), 2 usage/IO error.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import re
import sys
from datetime import datetime, timezone

MANIFEST_SCHEMA = 2
EVIDENCE_SCHEMA = 1
GLOBALS = "globals"
FORMAT = "pg_dump-plain+openssl-aes-256-cbc-pbkdf2"
_TS = re.compile(r"^\d{8}T\d{6}Z$")


def _iso(dt: datetime) -> str:
    return dt.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


def _sha256(path: pathlib.Path) -> tuple[int, str]:
    h, n = hashlib.sha256(), 0
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
            n += len(chunk)
    return n, h.hexdigest()


def cmd_manifest(a) -> int:
    d = pathlib.Path(a.dir)
    if not _TS.match(a.ts):
        print(f"bad timestamp token {a.ts!r}", file=sys.stderr)
        return 2
    names = [*a.databases.split(), GLOBALS, *(["media"] if a.media == "included" else [])]
    arts, problems = [], []
    for n in names:
        p = d / f"{n}-{a.ts}.{'tar' if n == 'media' else 'sql'}.enc"
        if not p.is_file():
            problems.append(f"missing artifact {p.name}")
            continue
        size, digest = _sha256(p)
        if size <= 0:
            problems.append(f"empty artifact {p.name}")
            continue
        arts.append({"database": n, "type": "media_tar" if n == "media" else ("postgres_globals" if n == GLOBALS else "postgres_dump"),
                     "path": p.name, "bytes": size, "sha256": digest,
                     "created_at": _iso(datetime.fromtimestamp(p.stat().st_mtime, timezone.utc)),
                     "verification": "decrypts_to_expected_format"})
    if problems:
        print("; ".join(problems), file=sys.stderr)
        return 1
    m = {"schema": MANIFEST_SCHEMA, "backup_id": a.backup_id, "status": "success", "type": "logical_dump", "scope": "full_cluster",
         "format": FORMAT, "tool": {"name": "backup-db.sh", "version": "2", "pg_dump": a.pg_dump_version, "openssl": a.openssl_version},
         "created_at": a.created, "completed_at": a.completed, "artifacts": arts, "media": a.media, "retention_days": int(a.retention_days)}
    out = pathlib.Path(a.out)
    out.write_text(json.dumps(m, indent=1, sort_keys=True) + "\n")
    return 0


def _read_lines(p: pathlib.Path) -> list[str]:
    return [x for x in p.read_text().splitlines() if x.strip()] if p.exists() else []


def _read_jsonl(p: pathlib.Path) -> list[dict]:
    return [json.loads(x) for x in _read_lines(p)]


def cmd_evidence(a) -> int:
    w = pathlib.Path(a.work)
    mp = pathlib.Path(a.manifest)
    m = json.loads(mp.read_text())
    msha = hashlib.sha256(mp.read_bytes()).hexdigest()
    failures = _read_jsonl(w / "failures.jsonl")
    media_f = w / "media.json"
    media = json.loads(media_f.read_text()) if media_f.exists() else ("not_applicable" if m.get("media") == "not_applicable" else
                                                                      {"restored": False, "files": 0, "bytes": 0, "failed": 1})
    checks = _read_jsonl(w / "checks.jsonl")
    orgs = json.loads((w / "orgs.json").read_text()) if (w / "orgs.json").exists() else {"requested": [], "recovered": [], "failed": []}
    ev = {"schema": EVIDENCE_SCHEMA, "test_id": a.test_id, "backup_id": m["backup_id"], "manifest_sha256": msha,
          "status": "failed" if failures else "success", "started_at": a.started, "completed_at": a.completed,
          "environment": {"kind": "disposable_postgres_container", "image": a.image, "isolated": True, "network": "none",
                          "production_credentials": False},
          "globals_applied": (w / "globals_applied").exists(),
          "databases_restored": _read_lines(w / "dbs_restored.txt"), "media": media,
          "integrity": {"tables": int((w / "tables.txt").read_text() or 0) if (w / "tables.txt").exists() else 0,
                        "rows": int((w / "rows.txt").read_text() or 0) if (w / "rows.txt").exists() else 0, "checks": checks},
          "organisations": orgs, "failures": failures}
    pathlib.Path(a.out).write_text(json.dumps(ev, indent=1, sort_keys=True) + "\n")
    return 0


def cmd_check(a) -> int:
    d = pathlib.Path(a.dir)
    m = json.loads(pathlib.Path(a.manifest).read_text())
    bad = []
    for art in m.get("artifacts", []):
        p = d / art["path"]
        try:
            size, digest = _sha256(p)
        except OSError as exc:
            bad.append(f"{art['path']}: unreadable ({type(exc).__name__})")
            continue
        if size != art["bytes"] or digest != art["sha256"]:
            bad.append(f"{art['path']}: size/SHA-256 differ from the manifest")
    if bad:
        print("\n".join(bad), file=sys.stderr)
        return 1
    return 0


def cmd_orgs(a) -> int:
    """Aggregate org_results.jsonl (one line per organisation x database, plus `media`) into orgs.json: an organisation is RECOVERED only if
    every line for it is ok; the first failing line names the reason."""
    w = pathlib.Path(a.work)
    requested = _read_lines(w / "orgs_requested.txt")
    lines = _read_jsonl(w / "org_results.jsonl")
    recovered, failed = [], []
    for org in requested:
        mine = [x for x in lines if x["org"] == org]
        bad = None
        if not mine:
            bad = "no recovery result was produced"
        for x in mine:
            ex, mg = x.get("extract", {}), x.get("merge", {})
            if ex.get("ok") is not True:
                bad = f"{x['db']}: extract failed ({'; '.join(map(str, (ex.get('errors') or []) + [json.dumps(o) for o in (ex.get('orphans') or [])]))[:200] or 'see evidence'})"
                break
            if mg.get("ok") is not True:
                bad = f"{x['db']}: merge rehearsal failed"
                break
        auth = [x for x in mine if x["db"] == "authdb"]
        if bad is None and (not auth or int(auth[0]["extract"].get("orgs_row", 0)) < 1):
            bad = "authdb has no row for this organisation"
        (failed if bad else recovered).append({"org_id": org, "reason": bad} if bad else org)
    (w / "orgs.json").write_text(json.dumps({"requested": requested, "recovered": recovered, "failed": failed,
                                               "detail": [{"org": x["org"], "db": x["db"], "rows": x.get("extract", {}).get("rows"),
                                                           "merge": {k: v for k, v in x.get("merge", {}).items() if k != "org"}} for x in lines]}))
    return 0


def cmd_media_refs(a) -> int:
    """stdin: `storage_path<TAB>size_bytes` per attachment row of ONE organisation (from the restored messagingdb; storage_path is messaging-svc's
    RelPath, blobs/<org>/<sha[0:2]>/<sha[2:4]>/<sha>). Verify each blob exists in the restored media tree with the recorded size, and that the
    path really lies under this organisation's own blobs/<org>/ directory (a row pointing into another organisation's tree is a failure)."""
    root = pathlib.Path(a.root).resolve()
    own = (root / "blobs" / a.org).resolve()
    ref = miss = bad = foreign = 0
    ex = []
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        rel, size = line.rsplit("\t", 1)
        ref += 1
        p = (root / rel).resolve()
        if own not in p.parents:
            foreign += 1
            ex.append(f"outside org tree {rel[:40]}")
        elif not p.is_file():
            miss += 1
            ex.append(f"missing {rel[-16:]}")
        elif p.stat().st_size != int(size):
            bad += 1
            ex.append(f"size {rel[-16:]}")
    print(json.dumps({"referenced": ref, "missing": miss, "size_mismatch": bad, "outside_org_tree": foreign, "examples": ex[:5]}))
    return 0 if miss == 0 and bad == 0 and foreign == 0 else 1


def cmd_media_stats(a) -> int:
    n = b = 0
    for p in pathlib.Path(a.root).rglob("*"):
        if p.is_file():
            n += 1
            b += p.stat().st_size
    print(json.dumps({"files": n, "bytes": b}))
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("manifest")
    for k in ("dir", "ts", "backup-id", "created", "completed", "databases", "media", "pg-dump-version", "openssl-version", "retention-days", "out"):
        s.add_argument("--" + k, required=True)
    s.set_defaults(fn=cmd_manifest)
    s = sub.add_parser("evidence")
    for k in ("work", "manifest", "test-id", "started", "completed", "image", "out"):
        s.add_argument("--" + k, required=True)
    s.set_defaults(fn=cmd_evidence)
    s = sub.add_parser("check")
    for k in ("dir", "manifest"):
        s.add_argument("--" + k, required=True)
    s.set_defaults(fn=cmd_check)
    s = sub.add_parser("orgs")
    s.add_argument("--work", required=True)
    s.set_defaults(fn=cmd_orgs)
    s = sub.add_parser("media-refs")
    for k in ("root", "org"):
        s.add_argument("--" + k, required=True)
    s.set_defaults(fn=cmd_media_refs)
    s = sub.add_parser("media-stats")
    s.add_argument("--root", required=True)
    s.set_defaults(fn=cmd_media_stats)
    s = sub.add_parser("sha256")
    s.add_argument("file")
    s.set_defaults(fn=lambda a: print("%d %s" % _sha256(pathlib.Path(a.file))) or 0)
    a = ap.parse_args()
    try:
        return a.fn(a)
    except (OSError, ValueError, KeyError) as exc:
        print(f"backup_evidence: {type(exc).__name__}: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    os.umask(0o027)
    sys.exit(main())
