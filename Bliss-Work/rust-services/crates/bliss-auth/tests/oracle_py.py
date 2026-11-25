#!/usr/bin/env python3
"""Runs the REAL sticky-svc `app.auth.verify_bearer` (real PyJWT 2.13, real JwksCache + httpx +
resilience, real authz guard on a real Redis) over a generated corpus of tokens, Authorization
headers, methods and Redis states. PyJWT's clock is frozen so the golden is reproducible.

Env: ORACLE_REDIS (live redis URL). Run inside the legacy sticky-svc image with /app on the path.
stdout: {"now", "issuer", "jwks", "cases": [...]}"""
import asyncio, base64, hashlib, itertools, json, os, random, sys, threading, types
from http.server import BaseHTTPRequestHandler, HTTPServer

NOW = 1_800_000_000
rnd = random.Random(20261118)

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization


def key(seed):
    return Ed25519PrivateKey.from_private_bytes(hashlib.sha256(seed.encode()).digest())


def pub_b64(k):
    raw = k.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


K = {"k1": key("k1"), "k2": key("k2"), "k3": key("k3-unknown")}
JWKS = {"keys": [
    {"kty": "OKP", "crv": "Ed25519", "kid": "k1", "x": pub_b64(K["k1"]), "use": "sig", "alg": "EdDSA"},
    {"kty": "OKP", "crv": "Ed25519", "kid": "k2", "x": pub_b64(K["k2"])},
    {"kty": "OKP", "crv": "X25519", "kid": "xk", "x": pub_b64(K["k1"])},
    {"kty": "RSA", "kid": "rsa", "n": "AQAB", "e": "AQAB"},
    {"kty": "OKP", "crv": "Ed25519", "x": pub_b64(K["k1"])},
]}


class JWKS_H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        body = json.dumps(JWKS).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)


srv = HTTPServer(("127.0.0.1", 18001), JWKS_H)
threading.Thread(target=srv.serve_forever, daemon=True).start()

os.environ.update({"JWKS_URL": "http://127.0.0.1:18001/jwks.json", "AUTHZ_REDIS_URL": os.environ["ORACLE_REDIS"], "TB_ENV": "development"})
sys.path.insert(0, "/app")

import datetime as _dt
import jwt.api_jwt as api_jwt


class FrozenDT(_dt.datetime):
    @classmethod
    def now(cls, tz=None):
        return cls.fromtimestamp(NOW, tz=tz)


api_jwt.datetime = types.SimpleNamespace(datetime=FrozenDT, timezone=_dt.timezone, timedelta=_dt.timedelta) if False else api_jwt.datetime
# api_jwt does `from datetime import datetime, timezone, timedelta` -> patch the name it uses.
api_jwt.datetime = FrozenDT

from fastapi import HTTPException
from redis import asyncio as aioredis
from app.auth import Principal, verify_bearer


def b64(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def dumps(o, style=0):
    if style == 1:
        return json.dumps(o, separators=(",", ":"), ensure_ascii=False)
    return json.dumps(o, separators=(",", ":"))


def tok(header, payload, signer="k1", style=0, sig_mutator=None, seg_mutator=None):
    h = b64(dumps(header, style).encode()); p = b64(dumps(payload, style).encode())
    sig = K[signer].sign(f"{h}.{p}".encode())
    if sig_mutator: sig = sig_mutator(sig)
    parts = [h, p, b64(sig)]
    if seg_mutator: parts = seg_mutator(parts)
    return ".".join(parts)


H = {"alg": "EdDSA", "typ": "JWT", "kid": "k1"}
BASE = {"sub": "u1", "org_id": "o1", "iss": "task-board", "iat": NOW - 10, "exp": NOW + 300, "roles": ["member"], "username": "alice", "av": 5}


def with_(**kw):
    d = dict(BASE)
    for k, v in kw.items():
        if v is ...: d.pop(k, None)
        else: d[k] = v
    return d


cases = []


def add(authz, method="GET", ver="5", sentinel=True, org_flag=False, note=""):
    cases.append({"authorization": authz, "method": method, "ver": ver, "sentinel": sentinel, "org_flag": org_flag, "note": note})


def bearer(t): return "Bearer " + t


# --- valid and near-valid payloads ---------------------------------------------------------------
add(bearer(tok(H, BASE)), note="valid")
add(bearer(tok(H, BASE)), "POST", note="valid POST")
for role_set in ([], ["org_admin"], ["super_admin"], ["member", "org_admin"], "org_admin", None, 5, {"org_admin": 1}, [5, None, "x"], ["a"] * 30):
    add(bearer(tok(H, with_(roles=role_set))), note=f"roles={role_set!r}")
    add(bearer(tok(H, with_(roles=role_set))), "DELETE", note=f"roles={role_set!r} DELETE")
for k in ["sub", "org_id", "iss", "iat", "exp", "roles", "username", "av"]:
    add(bearer(tok(H, with_(**{k: ...}))), note=f"missing {k}")
ALT = [None, "", "x", 0, 1, -1, 5, 5.0, 5.5, True, False, [], {}, [1], {"a": 1}, "5", " 5 ", "1e3", "٣", 2**70, 1e30, float("inf")]
for k in ["sub", "org_id", "iss", "iat", "exp", "nbf", "aud", "jti", "username", "av", "roles"]:
    for v in ALT:
        try: p = with_(**{k: v})
        except Exception: continue
        try: t = tok(H, p)
        except Exception: continue
        add(bearer(t), note=f"{k}={v!r}")
# time edges (leeway 30)
for off in (-1, 0, 1, 29, 30, 31, 299, 300, 301):
    add(bearer(tok(H, with_(exp=NOW + off))), note=f"exp=now+{off}")
    add(bearer(tok(H, with_(exp=NOW - off))), note=f"exp=now-{off}")
    add(bearer(tok(H, with_(iat=NOW + off))), note=f"iat=now+{off}")
    add(bearer(tok(H, with_(nbf=NOW + off))), note=f"nbf=now+{off}")
    add(bearer(tok(H, with_(nbf=NOW - off))), note=f"nbf=now-{off}")
for aud in ("svc", ["svc"], "", [], None, ["a", 5], 5):
    add(bearer(tok(H, with_(aud=aud))), note=f"aud={aud!r}")
add(bearer(tok(H, with_(jti="abc"))), note="jti str"); add(bearer(tok(H, with_(extra={"x": [1, 2, {"y": None}]}))), note="extra claims")
add(bearer(tok(H, with_(username="é日\U0001F600"), style=1)), note="unicode username"); add(bearer(tok(H, with_(username="é日\U0001F600"))), note="unicode escaped")
add(bearer(tok(H, with_(sub="x" * 5000))), note="long sub")
# --- headers -------------------------------------------------------------------------------------
for hv in [{"alg": "EdDSA", "kid": "k2"}, {"alg": "EdDSA", "kid": "k3"}, {"alg": "EdDSA", "kid": "unknown"}, {"alg": "EdDSA"}, {"alg": "EdDSA", "kid": ""}, {"alg": "EdDSA", "kid": None},
           {"alg": "EdDSA", "kid": 5}, {"alg": "EdDSA", "kid": 0}, {"alg": "EdDSA", "kid": ["k1"]}, {"alg": "EdDSA", "kid": "k1 "}, {"alg": "EdDSA", "kid": "K1"}, {"alg": "EdDSA", "kid": "xk"}, {"alg": "EdDSA", "kid": "rsa"},
           {"alg": "eddsa", "kid": "k1"}, {"alg": "EDDSA", "kid": "k1"}, {"alg": "none", "kid": "k1"}, {"alg": "HS256", "kid": "k1"}, {"alg": "ES256", "kid": "k1"}, {"alg": "RS256", "kid": "k1"}, {"alg": None, "kid": "k1"}, {"alg": ["EdDSA"], "kid": "k1"}, {"kid": "k1"}, {},
           {"alg": "EdDSA", "kid": "k1", "typ": "JWS"}, {"alg": "EdDSA", "kid": "k1", "typ": None}, {"alg": "EdDSA", "kid": "k1", "crit": ["exp"]}, {"alg": "EdDSA", "kid": "k1", "b64": False}, {"alg": "EdDSA", "kid": "k1", "b64": True},
           {"alg": "EdDSA", "kid": "k1", "jku": "http://evil/jwks"}, {"alg": "EdDSA", "kid": "k1", "jwk": {"kty": "OKP"}}, {"alg": "EdDSA", "kid": "k1", "x5u": "x"}, {"alg": "EdDSA", "kid": "k1", "extra": [1] * 50}]:
    add(bearer(tok(hv, BASE)), note=f"header={hv!r}")
add(bearer(tok(H, BASE, signer="k2")), note="kid k1 signed by k2 key"); add(bearer(tok({**H, "kid": "k2"}, BASE, signer="k2")), note="k2 valid"); add(bearer(tok({**H, "kid": "k1"}, BASE, signer="k3")), note="signed by unknown key")
add(bearer(tok({"alg": "EdDSA"}, BASE)), note="kid-less token, two active keys (ambiguous)")
# --- encodings and structure ---------------------------------------------------------------------
good = tok(H, BASE)
h_, p_, s_ = good.split(".")
def seg(*parts): return ".".join(parts)
flip = lambda s: bytes([s[0] ^ 1]) + s[1:]
for name, t in {
    "sig flipped": tok(H, BASE, sig_mutator=flip), "sig truncated": tok(H, BASE, sig_mutator=lambda s: s[:-1]), "sig 63 bytes": tok(H, BASE, sig_mutator=lambda s: s[:63]), "sig 65 bytes": tok(H, BASE, sig_mutator=lambda s: s + b"\0"),
    "sig empty": tok(H, BASE, sig_mutator=lambda s: b""), "sig zeros": tok(H, BASE, sig_mutator=lambda s: b"\0" * 64), "sig S>=L": tok(H, BASE, sig_mutator=lambda s: s[:32] + b"\xff" * 32),
    "payload tampered": seg(h_, b64(dumps(with_(sub="u2")).encode()), s_), "header tampered": seg(b64(dumps({**H, "kid": "k2"}).encode()), p_, s_),
    "padded sig": seg(h_, p_, s_ + "=="), "padded header": seg(h_ + "==", p_, s_), "padded payload": seg(h_, p_ + "=", s_),
    "std alphabet sig": seg(h_, p_, s_.replace("-", "+").replace("_", "/")), "junk char in sig": seg(h_, p_, s_[:10] + "!" + s_[10:]), "junk char in payload": seg(h_, p_[:10] + "!" + p_[10:], s_), "junk in header": seg(h_[:5] + "*" + h_[5:], p_, s_),
    "whitespace in payload": seg(h_, p_[:10] + " " + p_[10:], s_), "newline in sig": seg(h_, p_, s_[:10] + "\n" + s_[10:]), "extra segment": seg(h_, p_, s_, "x"), "extra empty segment": seg(h_, p_, s_, ""), "two segments": seg(h_, p_), "one segment": h_, "empty": "", "dots only": "..",
    "empty header": seg("", p_, s_), "empty payload": seg(h_, "", s_), "payload not json": seg(h_, b64(b"not json"), s_), "payload array": seg(h_, b64(b"[1,2]"), s_), "payload null": seg(h_, b64(b"null"), s_), "header array": seg(b64(b"[1]"), p_, s_), "header string": seg(b64(b'"x"'), p_, s_),
    "header invalid utf8": seg(b64(b'{"alg":"EdDSA","kid":"\xff"}'), p_, s_), "payload invalid utf8": seg(h_, b64(b'{"sub":"\xff"}'), s_), "nan in payload": seg(h_, b64(b'{"sub":"u1","exp":NaN,"iat":1}'), s_),
    "long junk": "A" * 100000, "unicode token": "tökén.x.y", "binary-ish": "\x00\x01.\x02.\x03",
}.items():
    add(bearer(t), note=name)
# --- Authorization header forms ------------------------------------------------------------------
for name, a in {"lowercase scheme": "bearer " + good, "upper scheme": "BEARER " + good, "two spaces": "Bearer  " + good, "trailing space": "Bearer " + good + " ", "tab": "Bearer\t" + good, "no space": "Bearer" + good, "only scheme": "Bearer", "scheme space": "Bearer ",
                "basic": "Basic abc", "empty": "", "none": None, "token only": good, "bearer twice": "Bearer Bearer " + good, "space inside": "Bearer " + good[:20] + " " + good[20:], "leading space": " Bearer " + good, "bearer ": "Bearer " + good}.items():
    add(a, note=f"authz header: {name}")
# --- authz guard composition (Redis state) -------------------------------------------------------
for ver, sent, flag, role in itertools.product(["4", "5", "6", None, "abc"], [True, False], [False, True], [["member"], ["org_admin"], ["super_admin"]]):
    for method in ("GET", "POST"):
        add(bearer(tok(H, with_(roles=role))), method, ver=ver, sentinel=sent, org_flag=flag, note=f"guard ver={ver} sentinel={sent} flag={flag} roles={role}")
# --- random combinations -------------------------------------------------------------------------
VALS = {"sub": ["u1", "u2", "", None, 5, ...], "org_id": ["o1", "", None, 7, ...], "iss": ["task-board", "other", None, ...], "iat": [NOW - 10, NOW + 29, NOW + 31, 1.5, "12", None, ...], "exp": [NOW + 300, NOW - 29, NOW - 31, 2.5, "9999999999", None, ...],
        "roles": [["member"], ["org_admin"], [], None, "x", 5], "av": [5, 4, 6, 0, None, 2.0, ...], "aud": [..., "svc", ""], "nbf": [..., NOW - 5, NOW + 100], "username": ["alice", None, 5, ...]}
HV = [H, {**H, "kid": "k2"}, {**H, "kid": "k3"}, {"alg": "EdDSA"}, {**H, "alg": "HS256"}, {**H, "kid": 5}]
for _ in range(700):
    p = dict(BASE)
    for k, vs in VALS.items():
        if rnd.random() < 0.35:
            v = rnd.choice(vs)
            if v is ...: p.pop(k, None)
            else: p[k] = v
    hv = rnd.choice(HV)
    try: t = tok(hv, p, signer=rnd.choice(["k1", "k1", "k1", "k2", "k3"]))
    except Exception: continue
    add(bearer(t), rnd.choice(["GET", "POST", "DELETE", "HEAD"]), ver=rnd.choice(["5", "5", "4", "6", None]), sentinel=rnd.random() < 0.9, org_flag=rnd.random() < 0.1, note="random")


async def main():
    r = aioredis.from_url(os.environ["ORACLE_REDIS"], decode_responses=True)
    out = []
    for c in cases:
        await r.flushdb()
        if c["sentinel"]: await r.set("authz:ready", "1")
        if c["ver"] is not None: await r.set("authz:v:u1", c["ver"])
        if c["org_flag"]: await r.set("orgsusp:o1", "1")
        try:
            p = await verify_bearer(c["authorization"], c["method"])
            outcome = {"ok": True, "principal": {"user_id": p.user_id, "org_id": p.org_id, "roles": p.roles, "username": p.username}}
        except HTTPException as e:
            outcome = {"ok": False, "status": e.status_code, "detail": e.detail}
        except BaseException as e:  # noqa: BLE001
            outcome = {"ok": False, "exc": type(e).__name__}
        out.append({**c, "outcome": outcome})
    with open("/out/golden.json", "w") as f:  # stdout carries the app's own log lines
        json.dump({"now": NOW, "issuer": "task-board", "jwks": JWKS, "cases": out}, f, ensure_ascii=True, separators=(",", ":"))


asyncio.run(main())
