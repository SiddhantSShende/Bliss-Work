from __future__ import annotations

import json
import urllib.error
import urllib.request


def fetch(url: str) -> tuple[int, dict[str, str], object]:
    req = urllib.request.Request(url)
    try:
        with urllib.request.urlopen(req, timeout=5) as response:
            status = response.status
            headers = {k.lower(): v for k, v in response.headers.items()}
            raw = response.read().decode("utf-8")
    except urllib.error.HTTPError as error:
        status = error.code
        headers = {k.lower(): v for k, v in error.headers.items()}
        raw = error.read().decode("utf-8")
    try:
        body: object = json.loads(raw)
    except json.JSONDecodeError:
        body = raw
    return status, headers, body


matrix = [
    "healthz",
    "readyz",
    "api/v1/sticky/pins",
    "api/v1/sticky/pins?limit=0",
    "api/v1/sticky/pins/not-a-uuid",
    "internal/pins/undelivered",
    "internal/pins/undelivered?limit=501",
]

def normalize(body: object) -> object:
    if isinstance(body, dict):
        out = {key: normalize(value) for key, value in body.items()}
        if "requestId" in out:
            out["requestId"] = "<request-id>"
        return out
    if isinstance(body, list):
        return [normalize(value) for value in body]
    return body

failed = False
print("route\tpython_status\trust_status\tbody_status")
for route in matrix:
    py_status, py_headers, py_body = fetch(f"http://sticky-python:8008/{route}")
    rs_status, rs_headers, rs_body = fetch(f"http://sticky-rust:8008/{route}")
    status_match = py_status == rs_status
    body_match = normalize(py_body) == normalize(rs_body)
    result = "PASS" if status_match and body_match else "DIFF"
    if not status_match or not body_match:
        failed = True
        print(f"{route}\t{py_status}\t{rs_status}\t{result}")
        print(f"  python={py_body!r}")
        print(f"  rust={rs_body!r}")
    else:
        print(f"{route}\t{py_status}\t{rs_status}\t{result}")
if failed:
    raise SystemExit(1)
