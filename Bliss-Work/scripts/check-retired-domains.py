#!/usr/bin/env python3
"""CI policy guard: the retired BlissWork hostnames must not reappear.

BlissWork's only application domain is app.blissworknetwork.com. Two hosts under
the RnR Techs zone were retired on 2026-12-29 (see
docs/operations/RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md). This guard fails when
either comes back in active source or configuration, including deployment files,
CI workflows, Caddy/nginx config, client endpoints, scripts and tests.

What it flags (case-insensitive unless noted):
  * either retired hostname, in any common obfuscation: URL-encoded (%2e),
    bracketed ([.]), backslash-escaped, \\x2e / \\u002e, HTML entity (&#46;),
    and split string literals ("a" + ".b");
  * the same hostnames base64-encoded (all 3 alignments; case-sensitive) or hex;
  * ANY other subdomain of the retired zone (label.<zone>);
  * the retired VPS's public IPv4 / IPv6 address.
What it deliberately does NOT flag: the bare zone apex and e-mail addresses at
it. Production DNS for the canonical host currently CNAMEs to the apex, so the
apex is a live dependency, not a retired host.

Historical evidence (audits, incident records, the retirement record itself) is
exempted ONLY through infra/policy/retired-domains.allow: one `path | reason`
per line. An entry without a reason is an error. An entry that no longer matches
anything is reported (and fails with --strict-allowlist) so the list shrinks.

Patterns are assembled from fragments so this file does not match itself.

Usage:  python3 scripts/check-retired-domains.py [--root DIR] [--strict-allowlist]
Exit:   0 clean, 1 violations or bad allowlist, 2 usage/environment error.
"""
from __future__ import annotations

import argparse
import base64
import html
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote

_ZONE = "rnr" + "techs"
_TLD = "com"
_LABELS = ("bliss" + "work", "communi" + "cation")
_HOSTS = tuple(f"{label}.{_ZONE}.{_TLD}" for label in _LABELS)
_IPS = ("51.68." + "220.117", "2001:41d0:801:2000::" + "e41")

ALLOWLIST_REL = "Bliss-Work/infra/policy/retired-domains.allow"
SELF_RELS = {
    "Bliss-Work/scripts/check-retired-domains.py",
    "Bliss-Work/scripts/check_retired_domains_test.py",
    ALLOWLIST_REL,
}
MAX_BYTES = 8 * 1024 * 1024

# Normalised text: encodings collapsed to plain characters, then searched.
_HOST_RE = re.compile(r"(?:%s)\.%s\.%s" % ("|".join(_LABELS), _ZONE, _TLD), re.I)
_SUB_RE = re.compile(r"(?<![a-z0-9-])(?!www\.)[a-z0-9][a-z0-9-]*\.%s\.%s" % (_ZONE, _TLD), re.I)
_IP_RES = [re.compile(re.escape(ip), re.I) for ip in _IPS]


def _b64_needles(host: str) -> list[str]:
    """Substrings of base64(host) that survive any 0/1/2-byte alignment."""
    out = []
    for pad in range(3):
        enc = base64.b64encode((b"\x00" * pad) + host.encode()).decode().rstrip("=")
        drop = {0: 0, 1: 2, 2: 3}[pad]  # leading chars tainted by the pad bytes
        core = enc[drop:]
        core = core[: max(len(core) - 3, 0)]  # trailing group depends on what follows
        if len(core) >= 12:
            out.append(core)
    return out


_B64 = [n for h in _HOSTS for n in _b64_needles(h)]
_HEX = [h.encode().hex() for h in _HOSTS]


def _normalise(text: str) -> str:
    t = unquote(text)  # %2e, %2E
    t = html.unescape(t)  # &#46; &period;
    t = re.sub(r"\\x2e|\\u002e|\\056", ".", t, flags=re.I)
    t = re.sub(r"\[\.\]|\(\.\)|\{\.\}", ".", t)
    t = t.replace("\\.", ".")
    return t


def _squash(text: str) -> str:
    """Join split string literals: "a" + ".b"  ->  a.b"""
    return re.sub(r"[\"'`+\s]+", "", text)


def scan_text(text: str) -> list[tuple[int, str, str]]:
    """Return (line_no, category, snippet) for every violation in `text`."""
    hits: list[tuple[int, str, str]] = []
    for no, line in enumerate(text.splitlines(), 1):
        norm = _normalise(line)
        m = _HOST_RE.search(norm)
        if m:
            hits.append((no, "retired-host", m.group(0).lower()))
            continue
        m = _SUB_RE.search(norm)
        if m:
            hits.append((no, "retired-zone-subdomain", m.group(0).lower()))
            continue
        if any(r.search(line) for r in _IP_RES):
            hits.append((no, "retired-vps-ip", "<ip>"))
            continue
        low = line.lower()
        if any(n in line for n in _B64):
            hits.append((no, "base64-encoded-host", "<base64>"))
        elif any(h in low for h in _HEX):
            hits.append((no, "hex-encoded-host", "<hex>"))
    # Split literals across tokens on ONE line (e.g. "a" + ".b").
    if not hits:
        for no, line in enumerate(text.splitlines(), 1):
            if _ZONE in line.lower() and re.search(r"[\"'`]\s*\+\s*[\"'`]", line):
                sq = _normalise(_squash(line))
                m = _HOST_RE.search(sq) or _SUB_RE.search(sq)
                if m:
                    hits.append((no, "split-literal-host", m.group(0).lower()))
    return hits


def parse_allowlist(path: Path) -> tuple[dict[str, str], list[str]]:
    entries: dict[str, str] = {}
    errors: list[str] = []
    if not path.exists():
        return entries, errors
    for no, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        p, sep, reason = line.partition("|")
        p, reason = p.strip(), reason.strip()
        if not sep or not reason:
            errors.append(f"{path.name}:{no}: entry needs `path | reason` (a reason is mandatory): {raw!r}")
        elif p in entries:
            errors.append(f"{path.name}:{no}: duplicate entry for {p}")
        else:
            entries[p] = reason
    return entries, errors


def list_files(root: Path) -> list[str]:
    try:
        out = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
            check=True, capture_output=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError) as exc:
        raise SystemExit(f"check-retired-domains: cannot list files with git in {root}: {exc}")
    return [p for p in out.decode("utf-8", "surrogateescape").split("\0") if p]


def run(root: Path, strict_allowlist: bool = False, out=sys.stdout) -> int:
    allow, errors = parse_allowlist(root / ALLOWLIST_REL)
    used: set[str] = set()
    violations: list[str] = []
    for rel in list_files(root):
        if rel in SELF_RELS:
            continue
        # A retired name in a file *name* is also a reintroduction.
        for cat, text in (("retired-host-in-path", rel),):
            for _no, c, snip in scan_text(text):
                violations.append(f"{rel}: {c} in path ({snip})")
        fp = root / rel
        try:
            if not fp.is_file() or fp.is_symlink() or fp.stat().st_size > MAX_BYTES:
                continue
            data = fp.read_bytes()
        except OSError:
            continue
        if b"\0" in data[:8192]:
            continue  # binary
        hits = scan_text(data.decode("utf-8", "replace"))
        if not hits:
            continue
        if rel in allow:
            used.add(rel)
            continue
        for no, cat, snip in hits:
            violations.append(f"{rel}:{no}: {cat} ({snip})")
    stale = sorted(set(allow) - used)
    for e in errors:
        print(f"ERROR  {e}", file=out)
    for v in violations:
        print(f"RETIRED-DOMAIN  {v}", file=out)
    for s in stale:
        label = "ERROR " if strict_allowlist else "WARN  "
        print(f"{label} stale allowlist entry (no match any more, remove it): {s}", file=out)
    bad = bool(errors or violations or (strict_allowlist and stale))
    if bad:
        print(
            "\nBlissWork's only application domain is app.blissworknetwork.com. Remove the reference, or - only for "
            f"dated historical evidence - add the file to {ALLOWLIST_REL} with a reason.",
            file=out,
        )
        return 1
    print(f"check-retired-domains: clean ({len(allow)} allowlisted historical file(s)).", file=out)
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--root", help="repository root (default: git top-level of the cwd)")
    ap.add_argument("--strict-allowlist", action="store_true")
    a = ap.parse_args(argv)
    if a.root:
        root = Path(a.root).resolve()
    else:
        try:
            top = subprocess.run(["git", "rev-parse", "--show-toplevel"], check=True, capture_output=True, text=True).stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            print("check-retired-domains: not inside a git repository", file=sys.stderr)
            return 2
        root = Path(top)
    return run(root, a.strict_allowlist)


if __name__ == "__main__":
    sys.exit(main())
