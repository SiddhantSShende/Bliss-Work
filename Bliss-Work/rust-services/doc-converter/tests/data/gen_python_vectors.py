"""Run INSIDE the legacy image: emit differential-test vectors computed by the real Python code."""
import json, csv, io, random, sys, math, os, tempfile
sys.path.insert(0, "/app")
from urllib.parse import urlparse, parse_qs
from app import config, sheets
from app.errors import ConvertError

out = {}

# repr(float) as used by metrics.render()
floats = [0.0, 0.5, 1.0, 2.0, 90.0, 0.1+0.2, 5.7745398039999145, 1e-5, 0.0001, 0.00012345, 1e16, 1e15, 123456789012345678.0,
          1.5e-7, 0.001, 33.000000000000004, 1e22, 2.5e-5, 9999999999999998.0, 12345.6789, 100.0, 0.30000000000000004]
rnd = random.Random(7)
floats += [rnd.random() * 10 ** rnd.randint(-8, 20) for _ in range(300)]
out["float_repr"] = [[x, repr(x), f"{x:.3f}"] for x in floats]

# int() parsing as used by config._int / Content-Length
ints = ["12", " 12", "12 ", "+12", "-5", "0", "00012", "1_000", "1__0", "_1", "1_", "abc", "", " ", "1.5", "1e3", "0x10", "٣", "+-1", "- 1", "１２"]
def pyint(s):
    try: return int(s)
    except ValueError: return None
out["int_parse"] = [[s, pyint(s)] for s in ints]

# urlparse(...).path and parse_qs(...)['kind'][0]
targets = ["/convert?kind=docx", "/convert/?kind=docx", "/healthz", "/healthz?x=1", "/healthz;x=1", "/a/b;c/d", "//host/convert?kind=x",
           "//healthz", "http://h/convert?kind=doc", "/convert#frag", "/convert?kind=a%20b", "/convert?kind=d%6Fcx", "/", "", "/convert;p?kind=doc",
           "/a;b", "/a;b;c", "/x/y?z", "///a", "/%2Fconvert"]
out["url_path"] = [[t, urlparse(t).path] for t in targets]
queries = ["kind=docx", "kind=", "kind=&kind=docx", "kind=docx&kind=xls", "a=1&kind=xlsx&b=2", "kind=d%6Fcx", "kind=DOCX", "", "kind", "kind=a+b",
           "KIND=docx", "kind=%ff", "kind=%E2%82%AC", "k%69nd=docx", "kind=docx;kind=xls", "&&kind=pdf&&", "kind==docx"]
def kind(q):
    return (parse_qs(q).get("kind") or [""])[0]
out["kind_query"] = [[q, kind(q)] for q in queries]

# json.dumps(ensure_ascii=False) of strings, and the exact sheets artifact
strs = ["plain", "q\"uote", "back\\slash", "tab\there", "nl\nline", "cr\rline", "bs\bff\f", "\x00\x01\x1f", "del\x7f", "ünï", "日本語", "😀", "  ", "﻿bom", "", "/slash/", "\u0085"]
out["json_str"] = [[s, json.dumps(s, ensure_ascii=False)] for s in strs]

# sheets._pack_sheet on adversarial CSV text -> (packed text, total, truncated) or error
def pack(text_bytes):
    with tempfile.NamedTemporaryFile(delete=False) as f:
        f.write(text_bytes); p = f.name
    try:
        return list(sheets._pack_sheet(p)) + [None]
    except ConvertError as e:
        return [None, None, None, e.code]
    finally:
        os.unlink(p)

cases = [
    b"", b"\n", b"\r\n", b"\r", b"a", b"a\n", b"a,b\n", b"a,b\r\n", b"a,b\rc,d\r", b"a,b\nc,d", b",\n", b",,\n", b"\n\n\n",
    b'"a","b"\n', b'"a,b",c\n', b'"a""b",c\n', b'"a\nb",c\n', b'"a\r\nb",c\n', b'"unterminated\n', b'"unterminated', b'a"b,c\n', b'"a"b,c\n', b'"a" ,b\n',
    b' a , b \n', b'a,"",c\n', b'""\n', b'"",\n', b'x,"\n', b'a\x00b,c\n', "ünï,日本,😀\n".encode(), b"\xff\xfe,a\n", b"a\xe2\x82,b\n", b"\xef\xbb\xbfa,b\n",
    b'a,b\n"multi\nline\n\n",z\n', b'"q""",\n', b'a\n\n\nb\n', b'"a"\n"b"\n', b'a,b,c,d\n',
    b'"has\rcr",x\n', b'plain\rwith\rcr\n', b'tab\there,x\n', b'"a,b",\n', b'a b,c d\n',
]
cases += [bytes(rnd.choice(b'ab,"\n\r \x00\xff\xc3') for _ in range(rnd.randint(0, 40))) for _ in range(400)]
out["pack_default"] = [[c.hex(), *pack(c)] for c in cases]

# row/col/field limits: run with small ceilings so the cases stay small
config.SHEET_MAX_ROWS = 3; config.SHEET_MAX_COLS = 2; config.SHEET_MAX_BYTES = 10
lim = [b"a,b,c\n1,2,3\n4,5,6\n7,8,9\n10,11,12\n", b"a,b\n", b"a\n"*10, b"abcdefghij,x\n", b"abcdefghijk,x\n", b'"abcdefghij",x\n', b'"abcdefghijk",x\n', b"a,b,c,d,e\n"*5]
out["pack_limits"] = {"max_rows": 3, "max_cols": 2, "max_bytes": 10, "cases": [[c.hex(), *pack(c)] for c in lim]}
config.SHEET_MAX_ROWS = 5000; config.SHEET_MAX_COLS = 200; config.SHEET_MAX_BYTES = 8 * 1024 * 1024

# the whole artifact
def artifact(sheet_list, max_sheets=64, max_bytes=8*1024*1024):
    config.SHEET_MAX_SHEETS = max_sheets; config.SHEET_MAX_BYTES = max_bytes
    paths = []
    for name, data in sheet_list:
        f = tempfile.NamedTemporaryFile(delete=False); f.write(data); f.close(); paths.append((name, f.name))
    try:
        return [sheets.build_artifact(paths).decode("utf-8"), None]
    except ConvertError as e:
        return [None, e.code]
    finally:
        for _, p in paths: os.unlink(p)
        config.SHEET_MAX_SHEETS = 64; config.SHEET_MAX_BYTES = 8 * 1024 * 1024
art = []
for sl, ms, mb in [
    ([("Zulu", b"FIXTURE-SHEET-MARKER,2,3,5\n"), ("Beta ünï", b'"second sheet, with comma"\n')], 64, 8*1024*1024),
    ([("a" * 300, b"x\n")], 64, 8*1024*1024),
    ([("日" * 300, b"x\n")], 64, 8*1024*1024),
    ([("s1", b"a\n"), ("s2", b"b\n"), ("s3", b"c\n")], 2, 8*1024*1024),
    ([], 64, 8*1024*1024),
    ([("big", b"x" * 100 + b"\n")], 64, 150),
    ([("ctl", b'"\x01\x02\n\t",y\n')], 64, 8*1024*1024),
]:
    art.append({"sheets": [[n, d.hex()] for n, d in sl], "max_sheets": ms, "max_bytes": mb, "result": artifact(sl, ms, mb)})
out["artifact"] = art

json.dump(out, sys.stdout, ensure_ascii=False)
