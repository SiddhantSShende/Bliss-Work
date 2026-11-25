#!/usr/bin/env python3
"""Generate the doc-converter parity corpus: hostile fixtures, scenarios and rules.

Stdlib only, deterministic. Run from anywhere:

    python3 -I rust-services/doc-converter/tests/parity/gen_parity_assets.py

Writes (relative to this file):
    fixtures-generated/   hostile inputs (zip bombs, bad magic, garbage) - git-ignored,
                          regenerate with this script
    scenarios/            one JSON file per scenario (committed)
    rules/                equivalence rules, every relaxation justified (committed)

The real Office fixtures (fixture.docx etc.) are produced separately by the
service's own tests/make_fixtures.py inside the existing converter image, because
only LibreOffice can write them; they live in ../fixtures/ and are committed.
"""
import io
import json
import random
import struct
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
GEN = HERE / "fixtures-generated"
SCEN = HERE / "scenarios"
RULES = HERE / "rules"
REAL = "../../fixtures"  # relative to scenarios/
GENREL = "../fixtures-generated"

OLE = bytes.fromhex("D0CF11E0A1B11AE1")
MB = 1024 * 1024


# ---------------------------------------------------------------- fixtures --
def zip_bytes(entries, deflate=True):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED if deflate else zipfile.ZIP_STORED) as zf:
        for name, data in entries.items():
            zf.writestr(name, data)
    return buf.getvalue()


def zip_with_encrypted_flag():
    """A valid zip whose central-directory entry claims entry-level encryption."""
    raw = bytearray(zip_bytes({"word/document.xml": b"<x/>" * 100}))
    cd = raw.index(b"PK\x01\x02")
    flags = struct.unpack_from("<H", raw, cd + 8)[0] | 0x1
    struct.pack_into("<H", raw, cd + 8, flags)
    return bytes(raw)


def make_fixtures():
    GEN.mkdir(exist_ok=True)
    rnd = random.Random(20261117)
    real = HERE.parent / "fixtures"
    files = {
        "exe.bin": b"MZ\x90\x00" + b"\x00" * 4096,
        "garbage_ole.bin": OLE + rnd.randbytes(4096),
        "garbage_zip.bin": b"PK\x03\x04" + rnd.randbytes(4096),
        "zip_bomb_ratio.zip": zip_bytes({"word/document.xml": b"\x00" * (8 * MB)}),
        "zip_many_entries.zip": zip_bytes({f"e{i}": b"" for i in range(20_001)}),
        "zip_encrypted_flag.zip": zip_with_encrypted_flag(),
        "pk_only.bin": b"PK",
    }
    for kind, n in (("docx", 300), ("xlsx", 200), ("pptx", 500), ("doc", 600), ("xls", 700), ("ppt", 2000)):
        files[f"truncated_{kind}.bin"] = (real / f"fixture.{kind}").read_bytes()[:n]
    # The original suite's hand-built hostile documents (services/doc-converter/tests/builders.py).
    import importlib.util
    spec = importlib.util.spec_from_file_location("legacy_builders", HERE.parents[3] / "services/doc-converter/tests/builders.py")
    b = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(b)
    files["macro_odt.bin"] = b.macro_odt("/tmp/canary_macro", "dom:load")
    files["docx_with_links.docx"] = b.docx_with_links("http://203.0.113.1/pixel.png", "/etc/hostname")
    files["xlsx_formulas.xlsx"] = b.xlsx_with_formulas(
        "1+1", 'HYPERLINK("http://203.0.113.1/","x")', 'WEBSERVICE("http://203.0.113.1/")', 'CONCATENATE("a","b")', "2*3.5")
    for name, data in files.items():
        (GEN / name).write_bytes(data)


# ------------------------------------------------------------------- rules --
SERVER_HEADERS = [
    {"name": "server", "reason": "Python's BaseHTTP banner (includes the interpreter version); the Rust server identifies itself differently. Not part of any caller's contract."},
    {"name": "date", "reason": "Wall-clock time of the response."},
    {"name": "connection", "reason": "Python's _fail() closed the socket silently after an error because the request body may be unread; the Rust server announces the same close with `Connection: close`. Same behaviour on the wire, stated explicitly."},
]
DURATION = {
    "name": "x-preview-duration-ms",
    "pattern": "^[0-9]+$",
    "reason": "Conversion wall-clock time in ms; must exist and be an integer on both sides, value differs per run.",
}
# LibreOffice writes volatile metadata into every PDF it exports.
# Found by the control run (legacy vs a second identical legacy instance, same input):
# exactly these three trailer fields differ; PDF lengths and every other byte are equal.
PDF_NORMALIZE = [
    {"pattern": r"/CreationDate\(D:[0-9]{14}Z'\)", "replace": "/CreationDate(D:<ts>Z')",
     "reason": "LibreOffice stamps the PDF with the export time (to the second)."},
    {"pattern": r"/ID \[ <[0-9A-F]+>\n<[0-9A-F]+> \]", "replace": "/ID [ <id>\n<id> ]",
     "reason": "The trailer /ID is a hash of the content AND the creation time, so it changes on every export."},
    {"pattern": r"/DocChecksum /[0-9A-F]+", "replace": "/DocChecksum /<checksum>",
     "reason": "LibreOffice's /DocChecksum is derived from the (time-dependent) /ID."},
]


def write_rules():
    RULES.mkdir(exist_ok=True)

    def dump(name, obj):
        (RULES / name).write_text(json.dumps(obj, indent=2) + "\n")

    dump("error-json.json", {"headers": {"ignore": SERVER_HEADERS}})
    framing = "The legacy handler parsed Content-Length with Python int() inside the route; axum/hyper (the approved HTTP stack, ADR-03) validates framing headers in the protocol layer and answers 400 before routing, for every client. Both are a refusal that closes the connection; a well-formed caller (auth-svc/httpx, messaging-svc/net/http) never sends a malformed length."
    dump("error-json-framing-415.json", {
        "headers": {"ignore": SERVER_HEADERS},
        "status": {"accepted_differences": [{"legacy": 415, "rust": 400, "reason": framing}]},
    })
    dump("error-json-framing-422.json", {
        "headers": {"ignore": SERVER_HEADERS},
        "status": {"accepted_differences": [{"legacy": 422, "rust": 400, "reason": framing + " Here Python accepted '+12' (a valid int()), read 12 bytes and rejected them as an invalid zip."}]},
    })
    dump("sheets.json", {"headers": {"ignore": SERVER_HEADERS, "dynamic": [DURATION]}})
    dump("pdf.json", {"headers": {"ignore": SERVER_HEADERS, "dynamic": [DURATION]}, "body": {"normalize": PDF_NORMALIZE}})
    dump("metrics.json", {
        "headers": {"ignore": SERVER_HEADERS + [{
            "name": "content-length",
            "reason": "The page length varies with the digit count of the timing values normalized in the body. Body integrity is still enforced: the capture client fails on any response shorter than its declared length."}]},
        "body": {"normalize": [
            {"pattern": r"(?m)^(doc_converter_request_duration_seconds_(?:bucket|sum)\{[^}]*\}) \S+$",
             "replace": "$1 <timing>",
             "reason": "Histogram bucket counts and sums depend on how long each conversion took; the metric names, labels, and the _count lines are still compared exactly."},
            {"pattern": r"(?m)^(doc_converter_uptime_seconds) \S+$",
             "replace": "$1 <uptime>",
             "reason": "Process uptime."},
        ]},
    })
    dump("plain.json", {"headers": {"ignore": SERVER_HEADERS}})


# --------------------------------------------------------------- scenarios --
def scenario(name, description, request, rules="error-json.json", profile="default", concurrent=None):
    s = {"name": name, "description": description, "profile": profile, "rules": f"../rules/{rules}", "request": request}
    if concurrent:
        s["concurrent"] = concurrent
    (SCEN / f"{name}.json").write_text(json.dumps(s, indent=2) + "\n")


def get(target, method="GET"):
    return {"method": method, "target": target}


def convert(kind_query, body_file=None, body=None, length="auto", method="POST", target=None, send_body=True):
    r = {"method": method, "target": target or f"/convert{kind_query}"}
    r["headers"] = [["Content-Length", length]] if length is not None else []
    if body_file:
        r["body"] = {"file": body_file}
    elif body is not None:
        r["body"] = body
    if not send_body:
        r["send_body"] = False
    return r


def raw(head, body_text=None):
    r = {"raw_head": head.replace("\n", "\r\n") + "\r\n\r\n"}
    if body_text is not None:
        r["body"] = {"text": body_text}
    return r


def make_scenarios():
    SCEN.mkdir(exist_ok=True)
    for old in SCEN.glob("*.json"):
        old.unlink()
    F = lambda n: f"{REAL}/fixture.{n}"
    G = lambda n: f"{GENREL}/{n}"
    EXE = {"file": G("exe.bin")}

    # -- routing and the two GET endpoints -----------------------------------
    scenario("010_healthz", "GET /healthz is 200 'ok' text/plain", get("/healthz"), "plain.json")
    scenario("011_healthz_with_query", "A query string does not change routing", get("/healthz?x=1&y=2"), "plain.json")
    scenario("012_healthz_trailing_slash", "No trailing-slash redirect: 415 unsupported", get("/healthz/"))
    scenario("013_unknown_get", "Unknown GET path: 415 unsupported", get("/nope"))
    scenario("014_root_get", "GET / is unsupported", get("/"))
    scenario("015_unknown_post", "POST to an unknown path: 415 unsupported", convert("", body={"text": "hello"}, target="/nope"))
    scenario("016_get_convert", "GET /convert is not a convert request", get("/convert?kind=docx"))
    scenario("017_head_healthz", "HEAD is not implemented by the legacy server", get("/healthz", "HEAD"), "plain.json")
    scenario("018_put_convert", "PUT is not implemented by the legacy server", convert("?kind=docx", body={"text": "x"}, method="PUT"), "plain.json")
    scenario("019_delete_root", "DELETE is not implemented by the legacy server", get("/", "DELETE"), "plain.json")

    # -- kind selection ------------------------------------------------------
    body = {"text": "PK\u0003\u0004abcd"}
    for name, q, why in [
        ("020_kind_missing", "", "No kind parameter"),
        ("021_kind_blank", "?kind=", "Blank kind is dropped by parse_qs"),
        ("022_kind_unknown_rtf", "?kind=rtf", "Unknown kind"),
        ("023_kind_unknown_pdf", "?kind=pdf", "pdf is an OUTPUT, not an input kind"),
        ("024_kind_uppercase", "?kind=DOCX", "Kinds are case-sensitive"),
        ("025_kind_other_param", "?type=docx", "Only `kind` is read"),
    ]:
        scenario(name, why + " -> 415 unsupported", convert(q, body=body))
    scenario("026_trailing_slash_convert", "POST /convert/ is not /convert", convert("", body=body, target="/convert/?kind=docx"))

    # -- request framing -----------------------------------------------------
    scenario("030_cl_missing", "No Content-Length -> 415 unsupported",
             raw("POST /convert?kind=docx HTTP/1.1\nHost: converter", None))
    scenario("031_cl_zero", "Content-Length: 0 -> 415 unsupported", convert("?kind=docx", length="0"))
    scenario("032_cl_negative", "Negative Content-Length (legacy: 415; hyper rejects framing itself)",
             raw("POST /convert?kind=docx HTTP/1.1\nHost: converter\nContent-Length: -5"), "error-json-framing-415.json")
    scenario("033_cl_too_large", "Declared length over the 100 MiB cap is refused WITHOUT reading the body -> 413",
             convert("?kind=docx", length=str(100 * MB + 1), send_body=False))
    scenario("034_chunked_no_length", "Chunked request without Content-Length -> 415 unsupported",
             raw("POST /convert?kind=docx HTTP/1.1\nHost: converter\nTransfer-Encoding: chunked", "5\r\nhello\r\n0\r\n\r\n"))
    scenario("035_cl_garbage", "Non-numeric Content-Length (legacy: 415; hyper rejects framing itself)",
             raw("POST /convert?kind=docx HTTP/1.1\nHost: converter\nContent-Length: abc"), "error-json-framing-415.json")
    scenario("991_cl_plus_sign", "'+12' is a valid int() in Python but not a valid HTTP length",
             raw("POST /convert?kind=docx HTTP/1.1\nHost: converter\nContent-Length: +12", "PK\u0003\u0004abcdefgh"), "error-json-framing-422.json")

    # -- magic bytes / type confusion ----------------------------------------
    for k in ("doc", "docx", "xls", "xlsx", "ppt", "pptx"):
        scenario(f"040_exe_as_{k}", f"A renamed executable as {k} is refused before LibreOffice -> 415",
                 convert(f"?kind={k}", body=EXE))
    scenario("041_ole_as_docx", "OLE bytes under a ZIP kind -> 415", convert("?kind=docx", body_file=F("doc")))
    scenario("042_zip_as_doc", "ZIP bytes under an OLE kind -> 415", convert("?kind=doc", body_file=F("docx")))
    scenario("043_body_shorter_than_magic", "Two bytes of body: shorter than the magic -> 415", convert("?kind=docx", body_file=G("pk_only.bin")))

    # -- the happy path ------------------------------------------------------
    for k in ("doc", "docx", "ppt", "pptx"):
        scenario(f"050_convert_{k}", f"{k} -> PDF", convert(f"?kind={k}", body_file=F(k)), "pdf.json")
    for k in ("xls", "xlsx"):
        scenario(f"051_convert_{k}", f"{k} -> sheets JSON, in workbook order", convert(f"?kind={k}", body_file=F(k)), "sheets.json")
    scenario("052_kind_percent_encoded", "kind=d%6Fcx decodes to docx", convert("?kind=d%6Fcx", body_file=F("docx")), "pdf.json")
    scenario("053_kind_first_wins", "Repeated kind: the first value is used", convert("?kind=docx&kind=xls", body_file=F("docx")), "pdf.json")
    scenario("054_kind_blank_then_value", "A blank kind is dropped, the next one is used", convert("?kind=&kind=docx", body_file=F("docx")), "pdf.json")
    scenario("055_extra_params_ignored", "Unrelated parameters are ignored", convert("?a=1&kind=xlsx&b=2", body_file=F("xlsx")), "sheets.json")

    # -- corrupt and hostile input that reaches (or is stopped before) LibreOffice
    for k in ("docx", "xlsx", "pptx", "doc", "xls", "ppt"):
        scenario(f"060_truncated_{k}", f"Truncated {k} fails safely with a closed error code", convert(f"?kind={k}", body_file=G(f"truncated_{k}.bin")))
    scenario("061_garbage_after_ole_magic", "OLE magic then random bytes -> 422", convert("?kind=doc", body_file=G("garbage_ole.bin")))
    scenario("062_garbage_after_zip_magic", "PK magic then random bytes -> 422", convert("?kind=docx", body_file=G("garbage_zip.bin")))
    scenario("063_zip_bomb_ratio", "8 MiB of zeros in a ~8 KiB zip: refused by ratio before LibreOffice -> 422 limit", convert("?kind=docx", body_file=G("zip_bomb_ratio.zip")))
    scenario("064_zip_many_entries", "20,001 zip entries: refused by entry count -> 422 limit", convert("?kind=xlsx", body_file=G("zip_many_entries.zip")))
    scenario("065_zip_encrypted_entry", "Encrypted-entry flag in the central directory -> 422 unconvertible", convert("?kind=docx", body_file=G("zip_encrypted_flag.zip")))

    # -- LibreOffice behaviours the sandbox exists to constrain (hardened profile + pinned filter)
    scenario("066_macro_odt_as_docx", "An ODT carrying a document-open macro, sent as docx: the pinned MS Word filter must not open it (fails closed)", convert("?kind=docx", body_file=G("macro_odt.bin")))
    scenario("067_docx_with_links", "Remote linked image and INCLUDETEXT of a local file are not resolved: same PDF as the legacy sandbox", convert("?kind=docx", body_file=G("docx_with_links.docx")), "pdf.json")
    scenario("068_xlsx_formulas", "Formulas with no cached value (incl. WEBSERVICE/HYPERLINK) render exactly as in the legacy sandbox", convert("?kind=xlsx", body_file=G("xlsx_formulas.xlsx")), "sheets.json")

    # -- limits that need a differently-configured instance --------------------
    scenario("070_output_cap_docx", "CONVERT_MAX_OUTPUT_BYTES=200: oversized PDF -> 422 limit, nothing partial", convert("?kind=docx", body_file=F("docx")), profile="tiny-output")
    scenario("071_output_cap_xlsx", "CONVERT_MAX_OUTPUT_BYTES=200: oversized sheets artifact -> 422 limit", convert("?kind=xlsx", body_file=F("xlsx")), profile="tiny-output")
    scenario("072_timeout", "CONVERT_TIMEOUT_SECONDS=1: slow job is killed -> 422 timeout", convert("?kind=docx", body_file=F("docx")), profile="short-timeout")
    scenario("073_busy", "CONVERT_CONCURRENCY=1: a concurrent second job is answered 503 busy while one still succeeds",
             convert("?kind=docx", body_file=F("docx")), "pdf.json", profile="one-slot",
             concurrent={"copies": 4, "require_statuses": [200, 503]})

    # -- last: counters reflect everything above on the default profile. The '+12' length
    # scenario runs AFTER the snapshot because Python counts it as a job and Rust refuses it at
    # the HTTP layer, which would make the counters differ for a reason already pinned elsewhere.
    scenario("990_metrics", "Metrics after the whole default-profile run (timing values normalized)", get("/metrics"), "metrics.json")


LARGE = [  # (scenario, kind, fixture file) - from the legacy tests/make_large_fixtures.py (README "Limits (measured)")
    ("L01_doc200p_docx", "docx", "doc200p.docx"), ("L02_doc200p_doc", "doc", "doc200p.doc"),
    ("L03_sheet50k_xlsx", "xlsx", "sheet50k.xlsx"), ("L04_sheet50k_xls", "xls", "sheet50k.xls"),
    ("L05_sheets30_xlsx", "xlsx", "sheets30.xlsx"),
    ("L06_deck_img_s_pptx", "pptx", "deck_img_s.pptx"), ("L07_deck_img_s_ppt", "ppt", "deck_img_s.ppt"),
]


def make_large_scenarios():
    """Scenarios for the large fixtures that exist under fixtures-generated/large/ (opt-in, --large)."""
    d = HERE / "scenarios-large"
    d.mkdir(exist_ok=True)
    for old in d.glob("*.json"):
        old.unlink()
    n = 0
    for name, kind, fixture in LARGE:
        if not (GEN / "large" / fixture).is_file():
            continue
        rules = "sheets.json" if kind in ("xls", "xlsx") else "pdf.json"
        s = {"name": name, "description": f"Large fixture {fixture} -> same artifact as the legacy sandbox", "profile": "default",
             "rules": f"../rules/{rules}",
             "request": {"method": "POST", "target": f"/convert?kind={kind}", "headers": [["Content-Length", "auto"]],
                         "body": {"file": f"../fixtures-generated/large/{fixture}"}}}
        (d / f"{name}.json").write_text(json.dumps(s, indent=2) + "\n")
        n += 1
    return n


if __name__ == "__main__":
    import sys
    make_fixtures()
    write_rules()
    make_scenarios()
    if "--large" in sys.argv:
        print(f"large scenarios: {make_large_scenarios()}")
    print(f"fixtures: {len(list(GEN.iterdir()))}  scenarios: {len(list(SCEN.glob('*.json')))}  rules: {len(list(RULES.glob('*.json')))}")
