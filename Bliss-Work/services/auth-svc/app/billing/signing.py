"""AEIV contract signing primitives (Appendix A). Pure functions, no I/O.

Never log secrets or signatures from here."""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import re

TOLERANCE_SECONDS = 300
_KID = re.compile(r"^[A-Za-z0-9_.-]{1,32}$")


def parse_secrets(raw: str) -> list[tuple[str, str]]:
    """'kid:secret,kid2:secret2' -> ordered [(kid, secret)]. The first signs."""
    out: list[tuple[str, str]] = []
    for part in (raw or "").split(","):
        part = part.strip()
        if not part:
            continue
        kid, sep, secret = part.partition(":")
        if not sep or not _KID.match(kid) or len(secret) < 32:
            raise ValueError("invalid AEIV secret entry (need kid:secret, secret >= 32 chars)")
        out.append((kid, secret))
    return out


def _hmac_hex(secret: str, message: str) -> str:
    return hmac.new(secret.encode(), message.encode(), hashlib.sha256).hexdigest()


def sign_event(secret: str, t: int, raw_body: str) -> str:
    return f"t={t},v1={_hmac_hex(secret, f'{t}.{raw_body}')}"


def verify_event_signature(
    header: str | None, raw_body: bytes, secret: str | None, now: int,
    tolerance: int = TOLERANCE_SECONDS,
) -> bool:
    """True iff `header` (t=...,v1=...[,v1=...]) signs `raw_body` with `secret`
    and t is within tolerance. Constant-time compare; any v1 may match."""
    if not header or not secret:
        return False
    t_val: int | None = None
    sigs: list[str] = []
    for item in header.split(","):
        k, _, v = item.strip().partition("=")
        # ASCII only, and bounded: str.isdigit() is true for e.g. "\u00b2" (int() then raises), a 5000-digit string
        # trips int()'s conversion limit, and compare_digest() raises TypeError on a non-ASCII str. Each of those
        # would be a 500 from an UNAUTHENTICATED endpoint; a malformed header must simply fail verification.
        if k == "t" and v.isascii() and v.isdigit() and len(v) <= 12:
            t_val = int(v)
        elif k == "v1" and v and v.isascii() and len(v) <= 256:
            sigs.append(v)
    if t_val is None or not sigs or abs(now - t_val) > tolerance:
        return False
    try:
        body_text = raw_body.decode("utf-8")
    except UnicodeDecodeError:
        return False
    expected = _hmac_hex(secret, f"{t_val}.{body_text}")
    return any(hmac.compare_digest(expected, s) for s in sigs)


def sign_pull_request(secret: str, t: int, method: str, path_and_query: str, body: bytes = b"") -> str:
    body_hash = hashlib.sha256(body).hexdigest()
    message = f"{method.upper()}\n{path_and_query}\n{body_hash}"
    return f"t={t},v1={_hmac_hex(secret, f'{t}.{message}')}"


def _b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def mint_handover_token(claims: dict, kid: str, secret: str) -> str:
    """Appendix A.1. Key order matches the reference: v, kid, then claims."""
    payload = _b64url(json.dumps({"v": 1, "kid": kid, **claims}, separators=(",", ":")).encode())
    sig = _b64url(hmac.new(secret.encode(), ("aeiv-session-v1." + payload).encode(), hashlib.sha256).digest())
    return f"v1.{payload}.{sig}"
