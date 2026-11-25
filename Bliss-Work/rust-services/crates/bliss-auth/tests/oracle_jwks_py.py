#!/usr/bin/env python3
"""Runs the REAL `jwks_auth.JwksCache` (httpx + resilience breaker/retry) through scripted
scenarios against a local HTTP stub, with `time.monotonic` frozen in both modules.

stdout: JSON list of scenarios with, per step, the result and the cumulative fetch count."""
import asyncio, base64, hashlib, json, sys, threading, time as _real_time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, "/app")
import httpx
import jwks_auth, resilience
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization


class FakeTime:
    def __init__(self): self.t = 0.0
    def monotonic(self): return self.t


ft = FakeTime()
jwks_auth.time = ft
resilience.time = ft


def pub(seed):
    k = Ed25519PrivateKey.from_private_bytes(hashlib.sha256(seed.encode()).digest())
    raw = k.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def okp(kid): return {"kty": "OKP", "crv": "Ed25519", "kid": kid, "x": pub(kid)}


DOCS = {
    "A": {"keys": [okp("k1"), okp("k2"), {"kty": "RSA", "kid": "rsa"}, {"kty": "OKP", "crv": "X25519", "kid": "xk", "x": pub("k1")}, {"kty": "OKP", "crv": "Ed25519", "x": pub("k1")}]},
    "B": {"keys": [okp("k3")]},
    "C": {"keys": [okp("k1")]},
    "D": {"keys": []},
}
state = {"mode": "ok", "doc": "A", "fetches": 0, "request_ids": []}
lock = threading.Lock()


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_GET(self):
        with lock:
            state["fetches"] += 1
            state["request_ids"].append(self.headers.get("X-Request-Id"))
            mode, doc = state["mode"], state["doc"]
        if mode == "hang":
            _real_time.sleep(1.0)
        code, body = (200, json.dumps(DOCS[doc]).encode()) if mode in ("ok", "hang") else (int(mode), b"{}")
        try:
            self.send_response(code); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
        except Exception:
            pass


srv = ThreadingHTTPServer(("127.0.0.1", 18002), H)
threading.Thread(target=srv.serve_forever, daemon=True).start()

SCENARIOS = {
    "cold_start_ttl_boundary": [(0, "k1"), (1, "k1"), (299, "k2"), (300, "k1"), (300.5, "k1"), (301, "k2")],
    "unknown_kid_cooldown": [(0, "zz"), (1, "yy"), (9.9, "xx"), (10, "ww"), (10.5, "k1"), (19.9, "vv"), (20.1, "uu")],
    "kidless_two_keys_is_ambiguous": [(0, None), (1, ""), (11, None)],
    "kidless_single_key_resolves": [(0, None, {"doc": "C"}), (1, "", {}), (2, "nokid", {})],
    "outage_breaker_opens_then_half_open_probe_closes": [(0, "k1", {"mode": "500"}), (1, "k1", {}), (2, "k1", {}), (29.9, "k1", {}), (31, "k1", {"mode": "ok"}), (32, "k1", {})],
    "non_transient_404_never_opens_the_breaker": [(0, "k1", {"mode": "404"}), (1, "k1", {}), (2, "k1", {}), (3, "k1", {}), (4, "k1", {}), (5, "k1", {}), (6, "k1", {}), (7, "k1", {"mode": "ok"})],
    "refresh_failure_after_ttl_then_recovery": [(0, "k1", {}), (301, "k1", {"mode": "500"}), (302, "k1", {"mode": "ok"}), (303, "k1", {})],
    "document_replaced_on_refresh": [(0, "k1", {}), (301, "k3", {"doc": "B"}), (302, "k1", {}), (303, "k3", {})],
    "empty_document_then_keys": [(0, "k1", {"doc": "D"}), (1, "k1", {}), (11, "k1", {"doc": "A"}), (12, "k1", {})],
    "concurrent_cold_start_known_kid": [(0, "k1", {"concurrent": 12})],
    "concurrent_cold_start_unknown_kid": [(0, "zz", {"concurrent": 12})],
    "concurrent_after_ttl": [(0, "k1", {}), (301, "k1", {"concurrent": 12})],
}


async def one(cache, kid):
    try:
        key = await cache.get_key(kid)
    except resilience.CircuitOpenError:
        return "circuit_open"
    except httpx.HTTPError:
        return "http_error"
    except Exception as e:  # noqa: BLE001
        return "exc:" + type(e).__name__
    if key is None:
        return "none"
    raw = key.public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    for k in ("k1", "k2", "k3"):
        if base64.urlsafe_b64encode(raw).rstrip(b"=").decode() == pub(k):
            return "key:" + k
    return "key:?"


async def run():
    out = []
    for name, steps in SCENARIOS.items():
        state.update(mode="ok", doc="A", fetches=0, request_ids=[])
        ft.t = 0.0
        cache = jwks_auth.JwksCache("http://127.0.0.1:18002/jwks.json", cache_ttl=300.0, timeout=0.3, attempts=3, kid_miss_cooldown=10.0, fail_max=5, reset_timeout=30.0, request_id_fn=lambda: "rid-1")
        trace = []
        for step in steps:
            t, kid = step[0], step[1]
            opts = step[2] if len(step) > 2 else {}
            ft.t = float(t)
            for k in ("mode", "doc"):
                if k in opts: state[k] = opts[k]
            n = opts.get("concurrent", 1)
            results = await asyncio.gather(*[one(cache, kid) for _ in range(n)])
            trace.append({"t": t, "kid": kid, "mode": state["mode"], "doc": state["doc"], "n": n, "results": sorted(set(results)) if n > 1 else results[0], "fetches": state["fetches"]})
        out.append({"name": name, "steps": trace, "request_ids": sorted({r for r in state["request_ids"] if r})})
    json.dump(out, open("/out/golden.json", "w"), separators=(",", ":"))


asyncio.run(run())
