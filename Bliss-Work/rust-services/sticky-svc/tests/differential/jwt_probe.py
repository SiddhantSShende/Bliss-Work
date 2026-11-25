from __future__ import annotations

import base64
import hashlib
import json
import time
import urllib.error
import urllib.request

import jwt
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


PRIVATE = Ed25519PrivateKey.from_private_bytes(hashlib.sha256(b"sticky-svc-jwt-fixture").digest())
NOW = int(time.time())
USER_ID = "22222222-2222-4222-8222-222222222222"
ORG_ID = "11111111-1111-4111-8111-111111111111"


def mint(**changes):
    claims = {
        "sub": USER_ID,
        "org_id": ORG_ID,
        "roles": ["member"],
        "username": "alice",
        "iss": "task-board",
        "iat": NOW - 10,
        "exp": NOW + 300,
        "av": 5,
    }
    claims.update(changes)
    return jwt.encode(claims, PRIVATE, algorithm="EdDSA", headers={"kid": "fixture-k1"})


def mint_other_signer(**changes):
    other = Ed25519PrivateKey.generate()
    claims = {
        "sub": USER_ID,
        "org_id": ORG_ID,
        "roles": ["member"],
        "iss": "task-board",
        "iat": NOW - 10,
        "exp": NOW + 300,
        "av": 5,
    }
    claims.update(changes)
    return jwt.encode(claims, other, algorithm="EdDSA", headers={"kid": "fixture-k1"})


def fetch(url: str, auth: str | None) -> tuple[int, object]:
    headers = {}
    if auth is not None:
        headers["Authorization"] = auth
    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=5) as response:
            status = response.status
            raw = response.read().decode()
    except urllib.error.HTTPError as error:
        status = error.code
        raw = error.read().decode()
    try:
        return status, json.loads(raw)
    except json.JSONDecodeError:
        return status, raw


valid = mint()
cases = [
    ("valid", "Bearer " + valid),
    ("expired", "Bearer " + mint(exp=NOW - 31)),
    ("invalid_signature", "Bearer " + mint_other_signer()),
    ("unknown_kid", "Bearer " + jwt.encode(
        {
            "sub": USER_ID, "org_id": ORG_ID, "roles": ["member"], "iss": "task-board",
            "iat": NOW - 10, "exp": NOW + 300, "av": 5,
        },
        PRIVATE,
        algorithm="EdDSA",
        headers={"kid": "unknown-kid"},
    )),
    ("wrong_issuer", "Bearer " + mint(iss="wrong")),
    ("wrong_audience", "Bearer " + mint(aud="sticky-svc")),
    ("missing_sub", "Bearer " + mint(sub=None)),
    ("missing_org", "Bearer " + mint(org_id=None)),
    ("invalid_org", "Bearer " + mint(org_id=7)),
    ("invalid_roles", "Bearer " + mint(roles={"member": True})),
    ("member_delete", "Bearer " + mint()),
]


def normalize(body: object) -> object:
    if isinstance(body, dict):
        out = {}
        for key, value in body.items():
            if key == "requestId":
                out[key] = "<request-id>"
            else:
                out[key] = normalize(value)
        return out
    if isinstance(body, list):
        return [normalize(value) for value in body]
    return body

failed = False
print("case\tpython_status\trust_status\tresult")
for index, (name, auth) in enumerate(cases):
    method = "DELETE" if name == "member_delete" else "GET"
    route = f"/api/v1/sticky/pins/{USER_ID}"
    if name != "member_delete":
        route = "/api/v1/sticky/pins"
    py_status, py_body = fetch(f"http://sticky-python:8008{route}", auth)
    if method == "DELETE":
        req = urllib.request.Request(
            f"http://sticky-rust:8008{route}",
            method="DELETE",
            headers={"Authorization": auth},
        )
        try:
            with urllib.request.urlopen(req, timeout=5) as response:
                rs_status, rs_body = response.status, response.read().decode()
        except urllib.error.HTTPError as error:
            rs_status, rs_body = error.code, error.read().decode()
        try:
            rs_body = json.loads(rs_body)
        except json.JSONDecodeError:
            pass
        req = urllib.request.Request(
            f"http://sticky-python:8008{route}",
            method="DELETE",
            headers={"Authorization": auth},
        )
        try:
            with urllib.request.urlopen(req, timeout=5) as response:
                py_status, py_body = response.status, response.read().decode()
        except urllib.error.HTTPError as error:
            py_status, py_body = error.code, error.read().decode()
        try:
            py_body = json.loads(py_body)
        except json.JSONDecodeError:
            pass
    else:
        rs_status, rs_body = fetch(f"http://sticky-rust:8008{route}", auth)
    result = "PASS" if py_status == rs_status and normalize(py_body) == normalize(rs_body) else "DIFF"
    if result == "DIFF":
        failed = True
        print(f"{name}\t{py_status}\t{rs_status}\t{result}")
        print(f"  python={py_body!r}")
        print(f"  rust={rs_body!r}")
    else:
        print(f"{name}\t{py_status}\t{rs_status}\t{result}")
if failed:
    raise SystemExit(1)
