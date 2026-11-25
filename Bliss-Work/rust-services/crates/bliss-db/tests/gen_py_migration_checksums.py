#!/usr/bin/env python3
"""Ledger checksums exactly as the Python services compute them (services/*/app/db.py:
`sql = f.read_text(encoding="utf-8"); sha256(sql.encode("utf-8")).hexdigest()`), for every
migration file in the repo. Run inside any legacy image with /services mounted read-only.
Output: a JSON object {"<service>/migrations/<file>": "<hex>"}."""
import hashlib, json, sys
from pathlib import Path

root = Path("/services")
out, crlf = {}, 0
for f in sorted(root.glob("*/migrations/*.sql")):
    raw = f.read_bytes()
    crlf += b"\r" in raw
    text = f.read_text(encoding="utf-8")
    out[f"{f.parent.parent.name}/migrations/{f.name}"] = hashlib.sha256(text.encode("utf-8")).hexdigest()
json.dump({"files_with_cr": crlf, "checksums": out}, sys.stdout, indent=0, sort_keys=True)
print(f"{len(out)} migration files, {crlf} containing a CR", file=sys.stderr)
