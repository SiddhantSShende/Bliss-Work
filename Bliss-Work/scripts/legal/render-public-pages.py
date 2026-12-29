#!/usr/bin/env python3
"""Render the reviewed v2.0 legal texts (docs/legal/*.txt) as static, accessible HTML pages.

Nothing here writes or changes legal wording. Each page is the source text, structure-only
converted (headings, paragraphs, lists), and every run VERIFIES fidelity: the visible text of the
generated HTML must equal the source text, character for character, ignoring only whitespace,
rule lines (-----, =====) and list markers. A mismatch aborts without writing.

The pages are STAGED (docs/legal/public-pages/), not published. Publishing a privacy policy is a
legal commitment and an owner decision; see docs/legal/public-pages/README.md.

Usage:  python3 scripts/legal/render-public-pages.py [--check]    (--check: verify the staged files are current)
"""
from __future__ import annotations

import argparse
import html
import re
import sys
from html.parser import HTMLParser
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "docs" / "legal"
OUT = SRC / "public-pages"
PAGES = [  # (source file, output dir, nav label)
    ("BlissWork-Privacy-Policy.txt", "privacy", "Privacy Policy"),
    ("BlissWork-Terms-of-Service.txt", "terms", "Terms of Service"),
    ("BlissWork-DPA.txt", "dpa", "Data Processing Addendum"),
]
# Browser-tab titles, written out so no case-mangling heuristic can misspell them (e.g. "Terms Of Service").
TITLES = {
    "privacy": "BlissWork Privacy Policy",
    "terms": "BlissWork Terms of Service",
    "dpa": "BlissWork Data Processing Addendum (DPA)",
}
RULE = re.compile(r"^\s*([-=])\1{19,}\s*$")
BULLET = re.compile(r"^( +)- (.*)$")
H3 = re.compile(r"^\d+\.\d+ \S")


def parse(text: str):
    """Return a list of blocks: (kind, payload). kinds: h1,h2,h3,meta,p,ul(list of (level,text))."""
    lines = [l.rstrip() for l in text.split("\n")]
    blocks: list = []
    i, n = 0, len(lines)

    def next_nonblank(j):
        while j < n and not lines[j].strip():
            j += 1
        return j

    # Title = first non-blank line; "Version ..." line = meta.
    i = next_nonblank(0)
    blocks.append(("h1", lines[i].strip()))
    i += 1
    para: list[tuple[int, str]] = []
    ul: list = []
    ul_base = 0

    def flush_p():
        nonlocal para
        if para:
            blocks.append(("p", " ".join(t for _, t in para)))
            para = []

    def flush_ul():
        nonlocal ul
        if ul:
            blocks.append(("ul", ul))
            ul = []

    while i < n:
        raw = lines[i]
        s = raw.strip()
        if not s:
            flush_p(); flush_ul(); i += 1; continue
        if RULE.match(raw):
            # rule / heading lines / rule  => h2 (also for ===== schedule banners)
            j = i + 1
            heading = []
            while j < n and lines[j].strip() and not RULE.match(lines[j]):
                heading.append(lines[j].strip()); j += 1
            if heading and j < n and RULE.match(lines[j]):
                flush_p(); flush_ul()
                blocks.append(("h2", " ".join(heading)))
                i = j + 1
            else:
                i += 1  # a lone rule: decoration only
            continue
        if blocks and blocks[-1][0] == "h1" and s.startswith("Version "):
            blocks.append(("meta", s)); i += 1; continue
        indent = len(raw) - len(raw.lstrip(" "))
        m = BULLET.match(raw)
        if m:
            flush_p()
            # Level is relative to the first bullet of this list (a list may be indented as a whole).
            if not ul:
                ul_base = len(m.group(1))
            ul.append([1 if len(m.group(1)) <= ul_base + 2 else 2, m.group(2).strip()])
            i += 1; continue
        if ul and indent >= 4 and not m:  # list continuation line
            ul[-1][1] += " " + s; i += 1; continue
        flush_ul()
        if indent == 0 and H3.match(s) and len(s) <= 110 and not s.endswith("."):
            flush_p(); blocks.append(("h3", s)); i += 1; continue
        if indent == 0 and re.match(r"^[A-Z][A-Z0-9 &/,()'.-]{4,}$", s) and (not para):
            # an ALL-CAPS banner line outside rules (DPA annex titles): keep as a heading
            blocks.append(("h2", s)); i += 1; continue
        # new paragraph when indentation changes, or a lettered clause / label line starts
        starts_new = bool(para) and (indent != para[-1][0] or re.match(r"^\(\w{1,3}\) ", s) or re.match(r"^Names?: ", s))
        if starts_new:
            flush_p()
        para.append((indent, s))
        i += 1
    flush_p(); flush_ul()
    return blocks


def render(blocks, title: str, here: str) -> str:
    e = html.escape
    nav = " &middot; ".join(
        f'<a href="../{d}/"{" aria-current=\"page\"" if d == here else ""}>{e(lbl)}</a>' for _, d, lbl in PAGES
    )
    out = [
        "<!doctype html>",
        '<html lang="en">',
        "<head>",
        '<meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        f"<title>{e(title)}</title>",
        "<style>",
        "body{margin:0;background:#fff;color:#1a1a1a;font:16px/1.65 system-ui,-apple-system,'Segoe UI',Roboto,Arial,sans-serif}",
        "main,header,footer{max-width:46rem;margin:0 auto;padding:0 1rem}",
        "h1{font-size:1.9rem;line-height:1.25;margin:2rem 0 .5rem}h2{font-size:1.3rem;margin:2.2rem 0 .6rem;border-top:1px solid #d0d0d0;padding-top:1.2rem}",
        "h3{font-size:1.1rem;margin:1.6rem 0 .4rem}p,li{max-width:70ch}.meta{color:#4a4a4a}",
        "a{color:#0b4fa8}a:focus,.skip:focus{outline:3px solid #0b4fa8;outline-offset:2px}",
        ".skip{position:absolute;left:-999px}.skip:focus{left:1rem;top:1rem;background:#fff;padding:.4rem .6rem}",
        "nav{padding:.9rem 0;border-bottom:1px solid #d0d0d0}",
        "</style>",
        "</head>",
        "<body>",
        '<a class="skip" href="#content">Skip to the document</a>',
        f'<header><nav aria-label="Legal documents">{nav}</nav></header>',
        '<main id="content">',
    ]
    for kind, payload in blocks:
        if kind == "h1":
            out.append(f"<h1>{e(payload)}</h1>")
        elif kind == "meta":
            out.append(f'<p class="meta">{e(payload)}</p>')
        elif kind in ("h2", "h3"):
            out.append(f"<{kind}>{e(payload)}</{kind}>")
        elif kind == "p":
            out.append(f"<p>{e(payload)}</p>")
        elif kind == "ul":
            # Nested lists must sit INSIDE the parent <li> (HTML5), so an item that is followed by a
            # deeper item stays open until its sub-list closes.
            buf, depth = ["<ul>"], 1
            for idx, (lvl, t) in enumerate(payload):
                nxt = payload[idx + 1][0] if idx + 1 < len(payload) else 1
                if nxt > lvl:
                    buf.append(f"<li>{e(t)}<ul>"); depth += 1
                else:
                    buf.append(f"<li>{e(t)}</li>")
                    while nxt < lvl:
                        buf.append("</ul></li>"); depth -= 1; lvl -= 1
            buf.append("</ul>")
            out.append("".join(buf))
    out += ["</main>", "</body>", "</html>", ""]
    return "\n".join(out)


class _Text(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self.skip = 0
        self.in_main = False

    def handle_starttag(self, tag, attrs):
        if tag in ("style", "title", "header"):
            self.skip += 1
        if tag == "main":
            self.in_main = True

    def handle_endtag(self, tag):
        if tag in ("style", "title", "header"):
            self.skip -= 1
        if tag == "main":
            self.in_main = False

    def handle_data(self, d):
        if self.in_main and not self.skip:
            self.parts.append(d)


def visible_text(page: str) -> str:
    p = _Text(); p.feed(page); return "".join(p.parts)


def source_text(text: str) -> str:
    keep = []
    for line in text.split("\n"):
        if RULE.match(line):
            continue
        m = BULLET.match(line)
        keep.append(m.group(2) if m else line)
    return "".join(keep)


def squash(s: str) -> str:
    return re.sub(r"\s+", "", s)


def build() -> dict[Path, str]:
    result = {}
    for fname, d, _ in PAGES:
        text = (SRC / fname).read_text(encoding="utf-8")
        blocks = parse(text)
        title = TITLES[d]
        page = render(blocks, title, d)
        a, b = squash(source_text(text)), squash(visible_text(page))
        if a != b:
            k = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
            raise SystemExit(f"FIDELITY FAILURE in {fname} at char {k}: source ...{a[max(0,k-40):k+40]!r} vs html ...{b[max(0,k-40):k+40]!r}")
        result[OUT / d / "index.html"] = page
    return result


def main() -> int:
    ap = argparse.ArgumentParser(); ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    pages = build()
    if a.check:
        stale = [str(p.relative_to(ROOT)) for p, t in pages.items() if not p.exists() or p.read_text(encoding="utf-8") != t]
        if stale:
            print("stale or missing:", *stale, sep="\n  "); return 1
        print(f"public-pages: {len(pages)} page(s) current and text-identical to the sources."); return 0
    for p, t in pages.items():
        p.parent.mkdir(parents=True, exist_ok=True); p.write_text(t, encoding="utf-8")
        print(f"wrote {p.relative_to(ROOT)}  ({len(t)} bytes) - fidelity verified")
    return 0


if __name__ == "__main__":
    sys.exit(main())
