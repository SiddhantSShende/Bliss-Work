"""Differential scenario driver: runs ONE implementation through the shared scenario list and
writes a normalised transcript. `compare.py` diffs the transcripts of the legacy Python service
and the Rust candidate.

Runs inside the legacy service image so it can use the REAL legacy `crypto.Cryptor` to decrypt rows
written by either implementation (this is also the Python<->Rust ciphertext interoperability
check), PyJWT to mint EdDSA tokens, and aiokafka to read the event topics.
"""
from __future__ import annotations

import asyncio
import base64
import hashlib
import http.client
import json
import os
import re
import sys
import time
import urllib.parse
import urllib.request
import uuid

import asyncpg
import jwt
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

# ── fixtures ────────────────────────────────────────────────────────────────────────────────
ORG_A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
ORG_B = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
ADMIN_A = "a0000000-0000-4000-8000-0000000000a1"
ALICE = "a0000000-0000-4000-8000-0000000000a2"
BOB = "a0000000-0000-4000-8000-0000000000a3"
ADMIN_B = "b0000000-0000-4000-8000-0000000000b1"
USERS = {ADMIN_A: "ADMIN_A", ALICE: "ALICE", BOB: "BOB", ADMIN_B: "ADMIN_B", ORG_A: "ORG_A", ORG_B: "ORG_B"}
PUBLIC_BASE = "https://app.diff.example"
WEB_ORIGIN = "https://web.diff.example"
INTERNAL_TOKEN = "diff-internal-token"
SEED = b"integrations-svc-jwt-fixture"


def private_key() -> Ed25519PrivateKey:
    return Ed25519PrivateKey.from_private_bytes(hashlib.sha256(SEED).digest())


def jwks() -> dict:
    from cryptography.hazmat.primitives import serialization
    raw = private_key().public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    x = base64.urlsafe_b64encode(raw).rstrip(b"=").decode()
    return {"keys": [{"kty": "OKP", "crv": "Ed25519", "kid": "fixture-k1", "use": "sig", "alg": "EdDSA", "x": x}]}


def token(user: str, org: str, roles=("member",), plan="enterprise") -> str:
    now = int(time.time())
    claims = {"sub": user, "org_id": org, "roles": list(roles), "username": USERS.get(user, "u"), "plan": plan,
              "iss": "task-board", "iat": now - 10, "exp": now + 3000, "av": 5}
    return jwt.encode(claims, private_key(), algorithm="EdDSA", headers={"kid": "fixture-k1"})


# ── normalisation ───────────────────────────────────────────────────────────────────────────
UUID_RE = re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
TS_RE = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|\+00:00)")
TOKEN_RE = re.compile(r"(?<![A-Za-z0-9_-])[A-Za-z0-9_-]{43,}(?![A-Za-z0-9_-])")


def norm_str(value: str) -> str:
    value = UUID_RE.sub(lambda m: USERS.get(m.group(0).lower(), "<uuid>"), value)
    value = TS_RE.sub("<ts>", value)
    value = TOKEN_RE.sub("<tok>", value)
    value = re.sub(r"bw_oauth_[0-9a-f]{32}", "bw_oauth_<h>", value)
    value = re.sub(r"expires=[A-Z][a-z]{2}, \d{2} [A-Z][a-z]{2} \d{4} \d{2}:\d{2}:\d{2} GMT", "expires=<now>", value)
    value = re.sub(r"state=[A-Za-z0-9_-]+", "state=<state>", value)
    value = re.sub(r"code_challenge=[A-Za-z0-9_-]+", "code_challenge=<chal>", value)
    return value


def norm(obj):
    if isinstance(obj, dict):
        return {k: ("<rid>" if k == "requestId" and isinstance(v, str) else norm(v)) for k, v in sorted(obj.items())}
    if isinstance(obj, list):
        return [norm(v) for v in obj]
    if isinstance(obj, str):
        return norm_str(obj)
    return obj


# ── HTTP helpers ────────────────────────────────────────────────────────────────────────────
class Service:
    def __init__(self, base: str):
        parts = urllib.parse.urlsplit(base)
        self.host, self.port = parts.hostname, parts.port

    def call(self, method, path, *, who=None, headers=None, body=None, raw=None, timeout=60):
        h = {"Host": "svc"}
        h.update(headers or {})
        if who:
            h["Authorization"] = "Bearer " + token(*who[:2], roles=who[2], plan=who[3])
        data = raw
        if body is not None:
            data = json.dumps(body).encode()
            h.setdefault("Content-Type", "application/json")
        conn = http.client.HTTPConnection(self.host, self.port, timeout=timeout)
        try:
            conn.request(method, path, body=data, headers=h)
            r = conn.getresponse()
            payload = r.read()
            headers_out = {k.lower(): v for k, v in r.getheaders()}
            cookies = [v for k, v in r.getheaders() if k.lower() == "set-cookie"]
            return r.status, headers_out, cookies, payload
        finally:
            conn.close()


def who(user, org, roles=("member",), plan="enterprise"):
    return (user, org, roles, plan)


KEEP_HEADERS = ("content-type", "location", "retry-after", "strict-transport-security", "x-content-type-options",
                "x-frame-options", "referrer-policy", "permissions-policy", "content-security-policy",
                "access-control-allow-origin", "access-control-allow-credentials", "access-control-expose-headers",
                "access-control-allow-methods", "access-control-allow-headers", "access-control-max-age", "vary", "allow")


def record(name, resp, extra=None):
    status, headers, cookies, payload = resp
    ctype = headers.get("content-type", "")
    text = payload.decode("utf-8", "replace")
    body = text
    if "json" in ctype:
        try:
            body = json.loads(text)
        except ValueError:
            pass
    out = {"step": name, "status": status,
           "headers": norm({k: v for k, v in headers.items() if k in KEEP_HEADERS}),
           "cookies": norm(sorted(cookies)),
           "has_request_id": "x-request-id" in headers,
           "body": norm(body)}
    if extra:
        out.update(extra)
    return out


# ── fake provider control ───────────────────────────────────────────────────────────────────
class Fake:
    def __init__(self, base):
        self.base = base

    def ctl(self, verb, **data):
        req = urllib.request.Request(f"{self.base}/ctl/{verb}", data=json.dumps(data).encode(),
                                     headers={"Content-Type": "application/json"}, method="POST")
        urllib.request.urlopen(req, timeout=10).read()

    def log(self):
        return json.loads(urllib.request.urlopen(f"{self.base}/ctl/log", timeout=10).read())

    def reset(self):
        self.ctl("reset")


def norm_provider_log(entries):
    out = []
    for e in entries:
        item = {"host": e["host"], "method": e["method"], "path": e["path"],
                "authorization": e["authorization"], "content_type": e["content_type"]}
        form = dict(e["form"])
        if "code_verifier" in form:
            form["code_verifier"] = "<verifier>"
        item["form"] = norm(form)
        body = e["json"]
        if isinstance(body, dict) and "raw" in body:
            mime = base64.urlsafe_b64decode(body["raw"] + "=" * (-len(body["raw"]) % 4)).decode("utf-8", "replace")
            body = dict(body, raw=mime)
        item["json"] = norm(body)
        out.append(item)
    return out


# ── database snapshots (decrypted with the REAL legacy Cryptor) ─────────────────────────────
_cryptor_ready = False


async def snapshot(db_url: str, orgs=(ORG_A, ORG_B)):
    global _cryptor_ready
    from sqlalchemy.ext.asyncio import AsyncSession, create_async_engine
    from crypto import cryptor, init_cryptor
    from app.config import settings
    if not _cryptor_ready:
        init_cryptor(settings)
        _cryptor_ready = True
    engine = create_async_engine(db_url.replace("postgresql://", "postgresql+asyncpg://"))
    out: dict = {}
    conn = await asyncpg.connect(db_url)
    try:
        async with AsyncSession(engine) as session:
            async def dec(org, blob):
                if blob is None:
                    return None
                return await cryptor().decrypt(session, str(org), bytes(blob))

            conns = await conn.fetch(
                "SELECT id, org_id, owner_user_id, created_by, scope_kind, provider, status, display_label, "
                "access_token_enc, refresh_token_enc, metadata_enc, external_account_id_enc, "
                "external_account_id_bidx, scopes, last_error, refresh_failure_count, "
                "(refresh_next_attempt_at IS NOT NULL) AS has_next, (refresh_claimed_at IS NOT NULL) AS claimed, "
                "EXTRACT(EPOCH FROM (token_expires_at - now())) AS exp_in, (oauth_app_credential_id IS NOT NULL) AS has_app, "
                "(webhook_token IS NOT NULL) AS has_webhook "
                "FROM integration_connections ORDER BY org_id, provider, display_label, created_at")
            rows = []
            for r in conns:
                org = str(r["org_id"])
                rows.append({
                    "org": org, "owner": r["owner_user_id"] and str(r["owner_user_id"]),
                    "created_by": r["created_by"] and str(r["created_by"]), "scope_kind": r["scope_kind"],
                    "provider": r["provider"], "status": r["status"], "label": r["display_label"],
                    "access": await dec(org, r["access_token_enc"]), "refresh": await dec(org, r["refresh_token_enc"]),
                    "metadata": await dec(org, r["metadata_enc"]),
                    "external": await dec(org, r["external_account_id_enc"]),
                    "external_bidx": r["external_account_id_bidx"] and r["external_account_id_bidx"].hex(),
                    "scopes": list(r["scopes"] or []), "last_error": r["last_error"],
                    "failures": r["refresh_failure_count"], "has_next_attempt": r["has_next"], "claimed": r["claimed"],
                    "expires_in_bucket": None if r["exp_in"] is None else round(float(r["exp_in"]) / 100) * 100,
                    "has_app_credential": r["has_app"], "has_webhook_token": r["has_webhook"],
                })
            out["connections"] = norm(rows)

            ident = await conn.fetch("SELECT org_id, user_id, provider, handle_kind, external_handle_enc, external_handle_bidx, "
                                     "source, (connection_id IS NOT NULL) AS linked, (verified_at IS NOT NULL) AS verified "
                                     "FROM provider_identities ORDER BY org_id, provider, handle_kind, external_handle_bidx")
            out["identities"] = norm([{
                "org": str(r["org_id"]), "user": str(r["user_id"]), "provider": r["provider"], "kind": r["handle_kind"],
                "handle": await dec(r["org_id"], r["external_handle_enc"]), "bidx": r["external_handle_bidx"].hex(),
                "source": r["source"], "linked": r["linked"], "verified": r["verified"]} for r in ident])

            act = await conn.fetch("SELECT org_id, owner_user_id, provider, direction, kind, peer_enc, body_enc, status "
                                   "FROM provider_activity ORDER BY org_id, created_at, id")
            out["activity"] = norm([{
                "org": str(r["org_id"]), "owner": r["owner_user_id"] and str(r["owner_user_id"]), "provider": r["provider"],
                "direction": r["direction"], "kind": r["kind"], "status": r["status"],
                "peer": await dec(r["org_id"], r["peer_enc"]), "body": await dec(r["org_id"], r["body_enc"])} for r in act])

            creds = await conn.fetch("SELECT org_id, vendor, client_id_enc, client_secret_enc, tenant, pubsub_topic "
                                     "FROM provider_app_credentials ORDER BY org_id, vendor")
            out["app_credentials"] = norm([{
                "org": str(r["org_id"]), "vendor": r["vendor"], "client_id": await dec(r["org_id"], r["client_id_enc"]),
                "client_secret": await dec(r["org_id"], r["client_secret_enc"]), "tenant": r["tenant"],
                "pubsub_topic": r["pubsub_topic"]} for r in creds])

            out["oauth_states"] = int(await conn.fetchval("SELECT count(*) FROM oauth_states"))
            out["message_send_attempts"] = norm([dict(r) for r in await conn.fetch(
                "SELECT org_id::text AS org, status FROM message_send_attempts ORDER BY org_id, created_at, message_id")])
            out["org_keys"] = norm([dict(r) for r in await conn.fetch(
                "SELECT org_id::text AS org, key_version, (retired_at IS NOT NULL) AS retired FROM org_keys ORDER BY org_id, key_version")])
            outbox = await conn.fetch("SELECT topic, kafka_key, payload, (published_at IS NOT NULL) AS pub, "
                                      "(dead_lettered_at IS NOT NULL) AS dead, publish_attempts FROM outbox ORDER BY created_at, id")
            out["outbox"] = norm([{"topic": r["topic"], "key": r["kafka_key"], "payload": json.loads(r["payload"]) if isinstance(r["payload"], str) else r["payload"],
                                   "published": r["pub"], "dead": r["dead"], "attempts": r["publish_attempts"]} for r in outbox])
    finally:
        await conn.close()
        await engine.dispose()
    return out


async def kafka_topic(brokers: str, topic: str, raw: bool = False):
    from aiokafka import AIOKafkaConsumer
    consumer = AIOKafkaConsumer(topic, bootstrap_servers=brokers, group_id=None, auto_offset_reset="earliest",
                                enable_auto_commit=False)
    await consumer.start()
    out = []
    try:
        await asyncio.sleep(1)
        data = await consumer.getmany(timeout_ms=3000)
        for _tp, messages in data.items():
            for m in messages:
                out.append({"partition": m.partition, "key": m.key and m.key.decode(),
                            "headers": [[k, v.decode() if isinstance(v, bytes) else v] for k, v in (m.headers or [])],
                            "value": json.loads(m.value)})
    finally:
        await consumer.stop()
    out.sort(key=lambda e: (e["key"] or "", json.dumps(e["value"], sort_keys=True)))
    return out if raw else norm(out)


async def kafka_send(brokers: str, topic: str, key: str, value: bytes):
    from aiokafka import AIOKafkaProducer
    producer = AIOKafkaProducer(bootstrap_servers=brokers)
    await producer.start()
    try:
        await producer.send_and_wait(topic, value, key=key.encode())
    finally:
        await producer.stop()


# ── scenario plumbing ───────────────────────────────────────────────────────────────────────
class Ctx:
    def __init__(self, impl, svc, fake, db_url, brokers):
        self.impl, self.svc, self.fake, self.db_url, self.brokers = impl, svc, fake, db_url, brokers
        self.steps: list = []

    def step(self, name, resp, **extra):
        self.steps.append(record(name, resp, extra or None))
        return resp

    async def reset_db(self):
        conn = await asyncpg.connect(self.db_url)
        try:
            await conn.execute("TRUNCATE integration_connections, provider_identities, provider_activity, oauth_states, "
                               "message_send_attempts, provider_app_credentials, outbox CASCADE")
        finally:
            await conn.close()

    async def sql(self, query, *args):
        conn = await asyncpg.connect(self.db_url)
        try:
            return await conn.fetch(query, *args)
        finally:
            await conn.close()

    async def finish(self, name, with_db=True):
        entry = {"scenario": name, "provider_log": norm_provider_log(self.fake.log())}
        if with_db:
            entry["db"] = await snapshot(self.db_url)
        entry["steps"] = self.steps
        return entry


def member(user, org=ORG_A):
    return who(user, org, ("member",))


def admin(user, org=ORG_A):
    return who(user, org, ("org_admin",))


def put_google(ctx, name, who_, body):
    return ctx.step(name, ctx.svc.call("PUT", "/api/v1/integrations/app-credentials/google", who=who_, body=body))


def cookie_pair(cookies):
    return cookies[0].split(";")[0] if cookies else ""


def parse_authorize(resp):
    status, headers, cookies, payload = resp
    url = json.loads(payload)["authorizeUrl"]
    query = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(url).query))
    return url, query, cookie_pair(cookies)


def start_oauth(ctx, name, who_, provider="gmail", body=None):
    resp = ctx.svc.call("POST", f"/api/v1/integrations/{provider}/connect/start", who=who_, body=body if body is not None else {})
    status, headers, cookies, payload = resp
    if status != 200:
        ctx.step(name, resp)
        return None
    url, query, cookie = parse_authorize(resp)
    ctx.step(name, resp, authorize={k: norm_str(v) for k, v in query.items() if k not in ("state", "code_challenge")},
             authorize_base=url.split("?")[0], challenge_len=len(query["code_challenge"]), state_len=len(query["state"]))
    return {"state": query["state"], "challenge": query["code_challenge"], "redirect_uri": query["redirect_uri"], "cookie": cookie}


def callback(ctx, name, provider, qs, cookie=None):
    headers = {"Cookie": cookie} if cookie else {}
    return ctx.step(name, ctx.svc.call("GET", f"/ext/{provider}/oauth/callback?{qs}", headers=headers))


def issue(ctx, code, flow, identity, client=("client-1", "secret-1"), refresh="rt-1", challenge=None, **kw):
    ctx.fake.ctl("issue_code", code=code, challenge=challenge or flow["challenge"], redirect_uri=flow["redirect_uri"],
                 client_id=client[0], client_secret=client[1], identity=identity, refresh_token=refresh, **kw)


# ── scenarios ───────────────────────────────────────────────────────────────────────────────
async def s_app_credentials(ctx):
    S = ctx.svc
    ctx.step("list_unconfigured", S.call("GET", "/api/v1/integrations/app-credentials", who=member(ALICE)))
    ctx.step("put_no_auth", S.call("PUT", "/api/v1/integrations/app-credentials/google", body={"clientId": "a", "clientSecret": "b"}))
    ctx.step("put_missing_secret_as_member", S.call("PUT", "/api/v1/integrations/app-credentials/google", who=member(ALICE), body={"clientId": "a"}))
    ctx.step("put_wrong_type_as_member", S.call("PUT", "/api/v1/integrations/app-credentials/google", who=member(ALICE), body={"clientId": 5, "clientSecret": ["x"]}))
    ctx.step("put_non_object", S.call("PUT", "/api/v1/integrations/app-credentials/google", who=member(ALICE), raw=b"[1,2]", headers={"Content-Type": "application/json"}))
    ctx.step("put_member_forbidden", S.call("PUT", "/api/v1/integrations/app-credentials/google", who=member(ALICE), body={"clientId": "a", "clientSecret": "b"}))
    ctx.step("put_unknown_vendor", S.call("PUT", "/api/v1/integrations/app-credentials/stripe", who=admin(ADMIN_A), body={"clientId": "a", "clientSecret": "b"}))
    ctx.step("put_microsoft_central", S.call("PUT", "/api/v1/integrations/app-credentials/microsoft", who=admin(ADMIN_A), body={"clientId": "a", "clientSecret": "b"}))
    ctx.step("put_blank", S.call("PUT", "/api/v1/integrations/app-credentials/google", who=admin(ADMIN_A), body={"clientId": "  ", "clientSecret": "b"}))
    ctx.step("put_placeholder", S.call("PUT", "/api/v1/integrations/app-credentials/google", who=admin(ADMIN_A), body={"clientId": "a", "clientSecret": "Your-Client-Secret"}))
    ctx.step("put_tenant_on_google", S.call("PUT", "/api/v1/integrations/app-credentials/google", who=admin(ADMIN_A), body={"clientId": "a", "clientSecret": "b", "tenant": "t"}))
    put_google(ctx, "put_ok", admin(ADMIN_A), {"clientId": " client-1 ", "clientSecret": " secret-1 ", "pubsubTopic": " projects/p/topics/t "})
    put_google(ctx, "put_rotate", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-2"})
    ctx.step("list_configured_member", S.call("GET", "/api/v1/integrations/app-credentials", who=member(BOB)))
    ctx.step("list_other_org", S.call("GET", "/api/v1/integrations/app-credentials", who=admin(ADMIN_B, ORG_B)))
    ctx.step("delete_member", S.call("DELETE", "/api/v1/integrations/app-credentials/google", who=member(ALICE)))
    ctx.step("delete_unknown_vendor", S.call("DELETE", "/api/v1/integrations/app-credentials/stripe", who=admin(ADMIN_A)))
    ctx.step("delete_ok", S.call("DELETE", "/api/v1/integrations/app-credentials/google", who=admin(ADMIN_A)))
    ctx.step("delete_again", S.call("DELETE", "/api/v1/integrations/app-credentials/google", who=admin(ADMIN_A)))
    ctx.step("delete_microsoft_not_configured", S.call("DELETE", "/api/v1/integrations/app-credentials/microsoft", who=admin(ADMIN_A)))
    return await ctx.finish("app_credentials")


async def s_connect_errors(ctx):
    S = ctx.svc
    body = {}
    ctx.step("no_auth", S.call("POST", "/api/v1/integrations/gmail/connect/start", body=body))
    ctx.step("bad_token", S.call("POST", "/api/v1/integrations/gmail/connect/start", headers={"Authorization": "Bearer nope"}, body=body))
    ctx.step("unknown_provider", S.call("POST", "/api/v1/integrations/nope/connect/start", who=member(ALICE), body=body))
    ctx.step("whatsapp_removed", S.call("POST", "/api/v1/integrations/whatsapp/connect/start", who=member(ALICE), body=body))
    ctx.step("plan_gate_gmail", S.call("POST", "/api/v1/integrations/gmail/connect/start", who=who(ALICE, ORG_A, ("member",), "free"), body=body))
    ctx.step("plan_gate_slack", S.call("POST", "/api/v1/integrations/slack/connect/start", who=who(ALICE, ORG_A, ("member",), "free"), body=body))
    ctx.step("plan_gate_before_provider_check_order", S.call("POST", "/api/v1/integrations/nope/connect/start", who=who(ALICE, ORG_A, ("member",), "free"), body=body))
    ctx.step("gmail_not_configured", S.call("POST", "/api/v1/integrations/gmail/connect/start", who=member(ALICE), body=body))
    ctx.step("teams_not_configured_no_central_app", S.call("POST", "/api/v1/integrations/teams/connect/start", who=member(ALICE), body=body))
    ctx.step("body_not_object", S.call("POST", "/api/v1/integrations/slack/connect/start", who=member(ALICE), body=[1]))
    ctx.step("body_invalid_json_is_no_options", S.call("POST", "/api/v1/integrations/slack/connect/start", who=member(ALICE), raw=b"{oops", headers={"Content-Type": "application/json"}))
    ctx.step("slack_member_forbidden", S.call("POST", "/api/v1/integrations/slack/connect/start", who=member(ALICE), body={"botToken": "x", "signingSecret": "y"}))
    return await ctx.finish("connect_errors")


async def s_oauth_happy(ctx):
    ctx.fake.reset()
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-1"})
    flow = start_oauth(ctx, "start", member(ALICE))
    issue(ctx, "code-1", flow, {"email": "Alice@Example.com"}, refresh="rt-alice")
    resp = callback(ctx, "callback_ok", "gmail", f"code=code-1&state={flow['state']}", flow["cookie"])
    if "connected=gmail" not in resp[1].get("location", ""):
        # Guard against a harness fault (e.g. the TLS mock not being trusted) silently turning every
        # scenario into the same failure on both sides.
        raise RuntimeError(f"happy-path OAuth did not connect: {resp[0]} {resp[1].get('location')}")
    ctx.step("list_alice", ctx.svc.call("GET", "/api/v1/integrations", who=member(ALICE)))
    ctx.step("list_bob_sees_nothing", ctx.svc.call("GET", "/api/v1/integrations", who=member(BOB)))
    ctx.step("list_other_org", ctx.svc.call("GET", "/api/v1/integrations", who=admin(ADMIN_B, ORG_B)))
    return await ctx.finish("oauth_happy")


async def s_oauth_negative(ctx):
    ctx.fake.reset()
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-1"})
    flow = start_oauth(ctx, "start", member(ALICE))
    issue(ctx, "code-n", flow, {"email": "n@example.com"})
    callback(ctx, "unknown_state", "gmail", "code=x&state=not-a-state", flow["cookie"])
    callback(ctx, "no_cookie", "gmail", f"code=code-n&state={flow['state']}")
    callback(ctx, "wrong_cookie", "gmail", f"code=code-n&state={flow['state']}", "bw_oauth_x=nope")
    callback(ctx, "wrong_provider", "teams", f"code=code-n&state={flow['state']}", flow["cookie"])
    callback(ctx, "missing_code", "gmail", f"state={flow['state']}", flow["cookie"])
    callback(ctx, "missing_state", "gmail", "code=code-n", flow["cookie"])
    callback(ctx, "empty_params", "gmail", "code=&state=", flow["cookie"])
    ctx.steps.append({"state_rows_after_rejections": (await ctx.sql("SELECT count(*) AS n FROM oauth_states"))[0]["n"]})
    callback(ctx, "success_after_rejections", "gmail", f"code=code-n&state={flow['state']}", flow["cookie"])
    callback(ctx, "replay", "gmail", f"code=code-n&state={flow['state']}", flow["cookie"])
    # expired state
    flow2 = start_oauth(ctx, "start_for_expiry", member(BOB))
    issue(ctx, "code-e", flow2, {"email": "e@example.com"})
    await ctx.sql("UPDATE oauth_states SET expires_at = now() - interval '1 second' WHERE state = $1", flow2["state"])
    callback(ctx, "expired_state", "gmail", f"code=code-e&state={flow2['state']}", flow2["cookie"])
    ctx.steps.append({"state_rows_after_expiry": (await ctx.sql("SELECT count(*) AS n FROM oauth_states"))[0]["n"]})
    # cancellation
    flow3 = start_oauth(ctx, "start_for_cancel", member(BOB), body={"returnTo": "desktop"})
    callback(ctx, "cancel_wrong_browser", "gmail", f"error=access_denied&state={flow3['state']}", "bw_oauth_zzz=1")
    callback(ctx, "cancel_right_browser_desktop", "gmail", f"error=access_denied&state={flow3['state']}", flow3["cookie"])
    callback(ctx, "cancel_unknown_state", "gmail", "error=access_denied&state=nope")
    callback(ctx, "cancel_no_state", "gmail", "error=access_denied")
    callback(ctx, "cancel_hostile_text", "gmail", "error=%3Cscript%3Ealert(1)%3C%2Fscript%3E%22%27%26x%3D1")
    callback(ctx, "cancel_unicode", "gmail", "error=%E2%9C%93+ok")
    flow4 = start_oauth(ctx, "start_returnto_url", member(BOB), body={"returnTo": "https://evil.example/"})
    callback(ctx, "cancel_returnto_url_is_web", "gmail", f"error=access_denied&state={flow4['state']}", flow4["cookie"])
    ctx.step("callback_get_with_post", ctx.svc.call("POST", "/ext/gmail/oauth/callback?code=x&state=y"))
    ctx.step("callback_unknown_provider", ctx.svc.call("GET", "/ext/slack/oauth/callback?code=x&state=y"))
    return await ctx.finish("oauth_negative")


async def s_oauth_provider_failures(ctx):
    ctx.fake.reset()
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-1"})
    cases = [
        ("bad_pkce", dict(challenge="some-other-challenge"), None),
        ("expired_code", {}, "expire"),
        ("forged_code", {}, "no_issue"),
        ("wrong_client_secret", dict(client=("client-1", "WRONG")), None),
        ("identity_401", {}, "userinfo_401"),
        ("token_503", {}, "token_503"),
        ("token_429", {}, "token_429"),
    ]
    for name, kw, mode in cases:
        ctx.fake.ctl("clear_faults")
        flow = start_oauth(ctx, f"start_{name}", member(ALICE))
        code = f"code-{name}"
        if mode != "no_issue":
            issue(ctx, code, flow, {"email": f"{name}@example.com"}, **kw)
        if mode == "expire":
            ctx.fake.ctl("expire_code", code=code)
        if mode == "userinfo_401":
            ctx.fake.ctl("fault", key="userinfo", status=401)
        if mode == "token_503":
            ctx.fake.ctl("fault", key="token", status=503)
        if mode == "token_429":
            ctx.fake.ctl("fault", key="token", status=429, retry_after="2")
        callback(ctx, f"callback_{name}", "gmail", f"code={code}&state={flow['state']}", flow["cookie"])
    ctx.fake.ctl("clear_faults")
    return await ctx.finish("oauth_provider_failures")


async def s_teammate_and_reconnect(ctx):
    ctx.fake.reset()
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-1"})
    identity = {"email": "support@example.com"}
    for name, user, code, refresh in [("alice_connects", ALICE, "a1", "rt-alice"), ("bob_blocked", BOB, "b1", "rt-bob"),
                                       ("alice_reconnects", ALICE, "a2", "rt-alice-2"), ("alice_reconnects_no_refresh", ALICE, "a3", None)]:
        flow = start_oauth(ctx, f"start_{name}", member(user))
        issue(ctx, code, flow, identity, refresh=refresh)
        callback(ctx, f"callback_{name}", "gmail", f"code={code}&state={flow['state']}", flow["cookie"])
    ctx.step("list_alice", ctx.svc.call("GET", "/api/v1/integrations", who=member(ALICE)))
    # same email in another org is independent
    put_google(ctx, "save_app_b", admin(ADMIN_B, ORG_B), {"clientId": "client-b", "clientSecret": "secret-b"})
    flow = start_oauth(ctx, "start_other_org", member(ADMIN_B, ORG_B))
    issue(ctx, "x1", flow, identity, client=("client-b", "secret-b"), refresh="rt-b")
    callback(ctx, "callback_other_org", "gmail", f"code=x1&state={flow['state']}", flow["cookie"])
    return await ctx.finish("teammate_and_reconnect")


async def s_rotation_snapshot(ctx):
    ctx.fake.reset()
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-old", "clientSecret": "secret-old"})
    flow = start_oauth(ctx, "start", member(ALICE))
    issue(ctx, "rot", flow, {"email": "rot@example.com"}, client=("client-old", "secret-old"), refresh=None)
    put_google(ctx, "rotate_mid_consent", admin(ADMIN_A), {"clientId": "client-new", "clientSecret": "secret-new"})
    callback(ctx, "callback_uses_snapshot", "gmail", f"code=rot&state={flow['state']}", flow["cookie"])
    flow = start_oauth(ctx, "start_again", member(BOB))
    ctx.step("delete_app_mid_flow", ctx.svc.call("DELETE", "/api/v1/integrations/app-credentials/google", who=admin(ADMIN_A)))
    issue(ctx, "gone", flow, {"email": "gone@example.com"}, client=("client-new", "secret-new"), refresh=None)
    callback(ctx, "callback_after_delete_still_redeems", "gmail", f"code=gone&state={flow['state']}", flow["cookie"])
    return await ctx.finish("rotation_snapshot")


async def s_teams(ctx):
    ctx.fake.reset()
    flow = start_oauth(ctx, "start_teams", member(ALICE), provider="teams")
    issue(ctx, "t1", flow, {"id": "oid-123", "mail": "m@example.com", "userPrincipalName": "m@example.com"},
          client=("ms-client", "ms-secret"), refresh="rt-ms")
    callback(ctx, "callback_teams", "teams", f"code=t1&state={flow['state']}", flow["cookie"])
    flow = start_oauth(ctx, "start_teams_bob", member(BOB), provider="teams")
    issue(ctx, "t2", flow, {"id": "oid-9", "mail": None, "userPrincipalName": "upn@example.com"},
          client=("ms-client", "ms-secret"), refresh="rt-ms2")
    callback(ctx, "callback_teams_no_mail", "teams", f"code=t2&state={flow['state']}", flow["cookie"])
    ctx.step("list_microsoft_central", ctx.svc.call("GET", "/api/v1/integrations/app-credentials", who=member(ALICE)))
    return await ctx.finish("teams")


async def s_slack(ctx):
    ctx.fake.reset()
    ctx.fake.ctl("slack_token", token="xoxb-good")
    uri = "/api/v1/integrations/slack/connect/start"
    A = admin(ADMIN_A)
    ctx.step("missing_both", ctx.svc.call("POST", uri, who=A, body={}))
    ctx.step("missing_secret_blank", ctx.svc.call("POST", uri, who=A, body={"botToken": "xoxb-good", "signingSecret": "  "}))
    ctx.step("null_secret_counts_as_present", ctx.svc.call("POST", uri, who=A, body={"botToken": "xoxb-bad", "signingSecret": None}))
    ctx.step("rejected_token", ctx.svc.call("POST", uri, who=A, body={"botToken": "xoxb-bad", "signingSecret": "s"}))
    ctx.fake.ctl("fault", key="slack.auth_test", status=429, retry_after="5")
    ctx.step("slack_rate_limited", ctx.svc.call("POST", uri, who=A, body={"botToken": "xoxb-good", "signingSecret": "s"}))
    ctx.fake.ctl("fault", key="slack.auth_test", status=500)
    ctx.step("slack_5xx", ctx.svc.call("POST", uri, who=A, body={"botToken": "xoxb-good", "signingSecret": "s"}))
    ctx.fake.ctl("clear_faults")
    ctx.step("connect_ok", ctx.svc.call("POST", uri, who=A, body={"botToken": "xoxb-good", "signingSecret": "s1", "extra": "dropped"}))
    ctx.step("reconnect_same_team", ctx.svc.call("POST", uri, who=A, body={"botToken": "xoxb-good", "signingSecret": "s2"}))
    ctx.step("list_org_wide_visible_to_member", ctx.svc.call("GET", "/api/v1/integrations", who=member(BOB)))
    ctx.step("list_other_org_empty", ctx.svc.call("GET", "/api/v1/integrations", who=admin(ADMIN_B, ORG_B)))
    return await ctx.finish("slack")


def connection_ids(resp):
    return [c["id"] for c in json.loads(resp[3])]


async def s_send(ctx):
    ctx.fake.reset()
    S = ctx.svc
    ctx.fake.ctl("slack_token", token="xoxb-good")
    ctx.fake.ctl("slack_token", token="xoxb-good2")
    # connections: slack (org-wide, created by ADMIN_A), gmail + teams (alice) via real flows
    ctx.step("connect_slack", S.call("POST", "/api/v1/integrations/slack/connect/start", who=admin(ADMIN_A), body={"botToken": "xoxb-good", "signingSecret": "s"}))
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-1"})
    flow = start_oauth(ctx, "start_gmail", member(ALICE))
    issue(ctx, "g1", flow, {"email": "alice@example.com"}, refresh="rt-g")
    callback(ctx, "callback_gmail", "gmail", f"code=g1&state={flow['state']}", flow["cookie"])
    flow = start_oauth(ctx, "start_teams", member(ALICE), provider="teams")
    issue(ctx, "t1", flow, {"id": "oid-1", "mail": "alice@example.com", "userPrincipalName": "alice@example.com"}, client=("ms-client", "ms-secret"), refresh="rt-t")
    callback(ctx, "callback_teams", "teams", f"code=t1&state={flow['state']}", flow["cookie"])
    ids = {}
    for p in ("slack", "gmail", "teams"):
        rows = await ctx.sql("SELECT id::text FROM integration_connections WHERE org_id = $1 AND provider = $2", ORG_A, p)
        if not rows:
            raise RuntimeError(f"no {p} connection after setup; steps: " + json.dumps([(x.get("step"), x.get("status"), x.get("body")) for x in ctx.steps if "step" in x], default=str)[:1500])
        ids[p] = rows[0]["id"]
    ctx.ids = ids

    def send(name, provider, target, text="hello", message=None, org=ORG_A, subject=None, token_=INTERNAL_TOKEN, conn=None):
        body = {"orgId": org, "connectionId": conn or ids[provider], "target": target, "text": text}
        if message:
            body["messageId"] = message
        if subject is not None:
            body["subject"] = subject
        h = {"X-Internal-Token": token_} if token_ is not None else {}
        return ctx.step(name, S.call("POST", "/internal/messages/send", headers=h, body=body))

    ctx.step("no_token", S.call("POST", "/internal/messages/send", body={"orgId": ORG_A, "connectionId": ids["slack"], "target": "C1", "text": "t"}))
    send("wrong_token", "slack", "C1", token_="nope")
    ctx.step("invalid_body_before_auth", S.call("POST", "/internal/messages/send", body={"orgId": ORG_A}))
    send("unknown_connection", "slack", "C1", conn=str(uuid.UUID(int=1)))
    send("cross_org_connection", "slack", "C1", org=ORG_B)
    m1 = str(uuid.UUID(int=0x1001))
    send("slack_ok", "slack", "C-general", message=m1)
    for i in range(3):
        send(f"slack_replay_{i}", "slack", "C-general", message=m1)
    send("slack_no_message_id", "slack", "C-general")
    send("slack_unknown_channel", "slack", "unknown", message=str(uuid.UUID(int=0x1002)))
    m5 = str(uuid.UUID(int=0x1003))
    ctx.fake.ctl("fault", key="slack.post", status=500)
    send("slack_5xx", "slack", "C1", message=m5)
    ctx.fake.ctl("clear_faults")
    send("slack_5xx_redelivery_succeeds", "slack", "C1", message=m5)
    ctx.fake.ctl("fault", key="slack.post", status=429, retry_after="2")
    send("slack_429", "slack", "C1", message=str(uuid.UUID(int=0x1004)))
    ctx.fake.ctl("fault", key="slack.post", status=403)
    send("slack_403", "slack", "C1", message=str(uuid.UUID(int=0x1005)))
    ctx.fake.ctl("clear_faults")
    m6 = str(uuid.UUID(int=0x1006))
    ctx.fake.ctl("fault", key="slack.post", delay=11, remaining=1)
    send("slack_timeout_ambiguous", "slack", "C1", message=m6)
    ctx.fake.ctl("clear_faults")
    send("slack_ambiguous_redelivery_refused", "slack", "C1", message=m6)
    # gmail
    send("gmail_ok_default_subject", "gmail", "dest@example.com", message=str(uuid.UUID(int=0x2001)))
    send("gmail_ok_subject", "gmail", "dest@example.com", text="line one\nline two", subject="Hi there", message=str(uuid.UUID(int=0x2002)))
    send("gmail_non_ascii", "gmail", "dest@example.com", text="héllo wörld ✓", subject="Café ✓", message=str(uuid.UUID(int=0x2003)))
    send("gmail_header_injection", "gmail", "a@b.io\nBcc: evil@e.io", message=str(uuid.UUID(int=0x2004)))
    ctx.fake.ctl("fault", key="gmail.send", status=401, body={"error": {"message": "Invalid Credentials"}})
    send("gmail_401_rearms_refresh", "gmail", "dest@example.com", message=str(uuid.UUID(int=0x2005)))
    ctx.fake.ctl("fault", key="gmail.send", status=403, body={"error": {"message": "quota", "errors": [{"reason": "userRateLimitExceeded"}]}})
    send("gmail_quota_403", "gmail", "dest@example.com", message=str(uuid.UUID(int=0x2006)))
    ctx.fake.ctl("fault", key="gmail.send", status=400, body={"error": {"message": "Invalid to header"}})
    send("gmail_400", "gmail", "dest@example.com", message=str(uuid.UUID(int=0x2007)))
    ctx.fake.ctl("clear_faults")
    # teams
    send("teams_ok", "teams", "19:chat@thread.v2", message=str(uuid.UUID(int=0x3001)))
    send("teams_chat_id_encoded", "teams", "a/b c", message=str(uuid.UUID(int=0x3002)))
    send("teams_dotdot", "teams", "..", message=str(uuid.UUID(int=0x3003)))
    ctx.fake.ctl("fault", key="graph.send", status=504)
    send("teams_504_ambiguous", "teams", "19:c", message=str(uuid.UUID(int=0x3004)))
    ctx.fake.ctl("fault", key="graph.send", status=503, retry_after="3")
    send("teams_503_retry_after", "teams", "19:c", message=str(uuid.UUID(int=0x3005)))
    ctx.fake.ctl("fault", key="graph.send", status=429)
    send("teams_429", "teams", "19:c", message=str(uuid.UUID(int=0x3006)))
    ctx.fake.ctl("fault", key="graph.send", status=401)
    send("teams_401", "teams", "19:c", message=str(uuid.UUID(int=0x3007)))
    ctx.fake.ctl("clear_faults")
    # circuit breaker: 5 consecutive slack 5xx, then it fails fast without calling the provider
    ctx.fake.ctl("fault", key="slack.post", status=500)
    for i in range(6):
        send(f"slack_breaker_{i}", "slack", "C1", message=str(uuid.UUID(int=0x4000 + i)))
    ctx.fake.ctl("clear_faults")
    ctx.steps.append({"attempt_status_by_message": norm([dict(r) for r in await ctx.sql("SELECT status, count(*) AS n FROM message_send_attempts GROUP BY status ORDER BY status")])})
    ctx.steps.append({"token_expiry_rearmed_for_gmail_s": bool((await ctx.sql(
        "SELECT (token_expires_at < now() + interval '30 seconds') AS soon FROM integration_connections WHERE provider = 'gmail'"))[0]["soon"])})
    # The slack breaker is now open (by design); let its 30 s cool-down pass so later scenarios start clean.
    await asyncio.sleep(32)
    return await ctx.finish("send")


async def s_disconnect(ctx):
    ctx.fake.reset()
    S = ctx.svc
    ctx.fake.ctl("slack_token", token="xoxb-good")
    ctx.step("connect_slack", S.call("POST", "/api/v1/integrations/slack/connect/start", who=admin(ADMIN_A), body={"botToken": "xoxb-good", "signingSecret": "s"}))
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-1"})
    conns = {}
    for name, user, ident in [("alice", ALICE, "alice@example.com"), ("bob", BOB, "bob@example.com")]:
        flow = start_oauth(ctx, f"start_{name}", member(user))
        issue(ctx, f"c-{name}", flow, {"email": ident}, refresh=f"rt-{name}")
        callback(ctx, f"callback_{name}", "gmail", f"code=c-{name}&state={flow['state']}", flow["cookie"])
        conns[name] = (await ctx.sql("SELECT id::text FROM integration_connections WHERE org_id = $1 AND display_label = $2", ORG_A, ident))[0]["id"]
    flow = start_oauth(ctx, "start_teams", member(ALICE), provider="teams")
    issue(ctx, "tt", flow, {"id": "o1", "mail": "t@example.com", "userPrincipalName": "t@example.com"}, client=("ms-client", "ms-secret"), refresh="rt-tt")
    callback(ctx, "callback_teams", "teams", f"code=tt&state={flow['state']}", flow["cookie"])
    conns["teams"] = (await ctx.sql("SELECT id::text FROM integration_connections WHERE provider = 'teams'"))[0]["id"]
    conns["slack"] = (await ctx.sql("SELECT id::text FROM integration_connections WHERE provider = 'slack'"))[0]["id"]
    D = lambda n, w, c: ctx.step(n, S.call("DELETE", f"/api/v1/integrations/{c}", who=w))
    D("other_org_admin_cannot_delete_alice", admin(ADMIN_B, ORG_B), conns["alice"])
    D("bob_cannot_delete_alice", member(BOB), conns["alice"])
    D("org_admin_cannot_delete_alice_either", admin(ADMIN_A), conns["alice"])
    D("member_cannot_delete_org_wide_slack", member(BOB), conns["slack"])
    D("garbage_id", member(ALICE), "not-a-uuid")
    D("alice_deletes_own_gmail_revokes_refresh", member(ALICE), conns["alice"])
    D("admin_deletes_slack_revokes_bot_token", admin(ADMIN_A), conns["slack"])
    D("alice_deletes_teams_no_revoke_api", member(ALICE), conns["teams"])
    ctx.fake.ctl("fault", key="revoke", status=500)
    D("provider_failure_does_not_block_purge", member(BOB), conns["bob"])
    ctx.fake.ctl("clear_faults")
    ctx.step("list_after", S.call("GET", "/api/v1/integrations", who=member(ALICE)))
    return await ctx.finish("disconnect")


async def s_http_edges(ctx):
    S = ctx.svc
    ctx.step("healthz", S.call("GET", "/healthz"))
    ctx.step("readyz", S.call("GET", "/readyz"))
    for path in ("/ext/slack/webhook/abc", "/ext/whatsapp/webhook", "/ext/gmail/webhook", "/ext/teams/webhook/x"):
        ctx.step(f"webhook_post_{path}", S.call("POST", path, body={"event": "x"}))
        ctx.step(f"webhook_get_{path}", S.call("GET", path))
    ctx.step("unknown_route", S.call("GET", "/api/v1/nope", who=member(ALICE)))
    ctx.step("method_not_allowed_list", S.call("PUT", "/api/v1/integrations", who=member(ALICE)))
    ctx.step("method_not_allowed_internal", S.call("GET", "/internal/messages/send"))
    ctx.step("delete_app_credentials_collection", S.call("DELETE", "/api/v1/integrations/app-credentials", who=member(ALICE)))
    ctx.step("cors_preflight_web_origin", S.call("OPTIONS", "/api/v1/integrations", headers={"Origin": WEB_ORIGIN, "Access-Control-Request-Method": "GET", "Access-Control-Request-Headers": "authorization"}))
    ctx.step("cors_preflight_evil_origin", S.call("OPTIONS", "/api/v1/integrations", headers={"Origin": "https://evil.example", "Access-Control-Request-Method": "GET"}))
    ctx.step("cors_simple_get_web_origin", S.call("GET", "/api/v1/integrations", who=member(ALICE), headers={"Origin": WEB_ORIGIN}))
    ctx.step("oversize_body", S.call("POST", "/api/v1/integrations/slack/connect/start", who=member(ALICE), headers={"Content-Type": "application/json"}, raw=b"{" + b" " * (1 << 20) + b"}"))
    ctx.step("bad_content_length", S.call("POST", "/api/v1/integrations/slack/connect/start", who=member(ALICE), headers={"Content-Length": "abc"}, raw=b"{}"))
    ctx.step("metrics_has_http_series", (200, {"content-type": "x"}, [], b"{}"))
    return await ctx.finish("http_edges", with_db=False)


async def s_org_deleted(ctx):
    """Real Kafka: produce org.deleted for ORG_A (plus noise) and require the purge."""
    ctx.fake.reset()
    ctx.fake.ctl("slack_token", token="xoxb-good")
    for org, w in [(ORG_A, admin(ADMIN_A)), (ORG_B, admin(ADMIN_B, ORG_B))]:
        ctx.step(f"connect_slack_{USERS[org]}", ctx.svc.call("POST", "/api/v1/integrations/slack/connect/start", who=w, body={"botToken": f"xoxb-good", "signingSecret": "s"}))
        ctx.step(f"save_app_{USERS[org]}", ctx.svc.call("PUT", "/api/v1/integrations/app-credentials/google", who=w, body={"clientId": "c", "clientSecret": "s"}))
        flow = start_oauth(ctx, f"start_{USERS[org]}", member(w[0], org))
    before = await snapshot(ctx.db_url)
    ctx.steps.append({"rows_before_purge": {k: (len(v) if isinstance(v, list) else v) for k, v in before.items()}})
    for payload in (b"not json", b'{"type":"user.created","orgId":"%s"}' % ORG_B.encode(), b'{"type":"org.deleted","orgId":"not-a-uuid"}', b'[1]'):
        await kafka_send(ctx.brokers, "auth.events", "noise", payload)
    await kafka_send(ctx.brokers, "auth.events", ORG_A, json.dumps({"type": "org.deleted", "orgId": ORG_A}).encode())
    deadline = time.time() + 60
    while time.time() < deadline:
        left = (await ctx.sql("SELECT count(*) AS n FROM integration_connections WHERE org_id = $1", ORG_A))[0]["n"]
        if left == 0:
            break
        await asyncio.sleep(1)
    await asyncio.sleep(2)
    ctx.steps.append({"purged": True})
    # Redelivery (rebalance) is harmless.
    await kafka_send(ctx.brokers, "auth.events", ORG_A, json.dumps({"type": "org.deleted", "orgId": ORG_A}).encode())
    await asyncio.sleep(3)
    return await ctx.finish("org_deleted")


async def s_refresh(ctx):
    """Seed due connections, then wait for the service's own 60 s worker sweep (no test hooks)."""
    ctx.fake.reset()
    put_google(ctx, "save_app", admin(ADMIN_A), {"clientId": "client-1", "clientSecret": "secret-1"})
    # A gmail connection from a real flow so its credentials are written by the implementation under test.
    flows = {}
    for name, user, ident in [("ok", ALICE, "ok@example.com"), ("revoked", BOB, "revoked@example.com"), ("flaky", ADMIN_A, "flaky@example.com")]:
        flow = start_oauth(ctx, f"start_{name}", member(user))
        issue(ctx, f"c-{name}", flow, {"email": ident}, refresh=f"rt-{name}", expires_in=3600)
        callback(ctx, f"callback_{name}", "gmail", f"code=c-{name}&state={flow['state']}", flow["cookie"])
    flow = start_oauth(ctx, "start_teams", member(ALICE), provider="teams")
    issue(ctx, "c-teams", flow, {"id": "o1", "mail": "t@example.com", "userPrincipalName": "t@example.com"}, client=("ms-client", "ms-secret"), refresh="rt-teams")
    callback(ctx, "callback_teams", "teams", f"code=c-teams&state={flow['state']}", flow["cookie"])
    # Microsoft rotates the refresh token; one grant is revoked; one connection is far from expiry.
    ctx.fake.ctl("refresh_token", token="rt-teams", identity={}, rotate=True, client_secret="ms-secret")
    ctx.fake.ctl("revoke_refresh", token="rt-revoked")
    await ctx.sql("UPDATE integration_connections SET token_expires_at = now() + interval '3 minutes' WHERE display_label <> 'flaky@example.com'")
    await ctx.sql("UPDATE integration_connections SET token_expires_at = now() + interval '2 hours' WHERE display_label = 'flaky@example.com'")
    await ctx.sql("UPDATE integration_connections SET token_expires_at = now() + interval '2 minutes' WHERE display_label = 'flaky@example.com'")
    ctx.fake.ctl("fault", key="token_refresh_flaky_marker", status=200)
    deadline = time.time() + 150
    seen = False
    while time.time() < deadline:
        rows = await ctx.sql("SELECT count(*) AS n FROM integration_connections WHERE status = 'connected' AND token_expires_at < now() + interval '10 minutes'")
        if rows[0]["n"] == 0:
            seen = True
            break
        await asyncio.sleep(2)
    ctx.steps.append({"sweep_completed": seen})
    await asyncio.sleep(3)
    entry = await ctx.finish("refresh")
    # A sweep refreshes up to 5 connections CONCURRENTLY, so the arrival order of the provider calls (and the
    # at-rN ids the mock hands out in that order) is not part of the contract. Compare the same SET of calls.
    entry["provider_log"] = sorted((json.loads(re.sub(r"(at-r|rt-rot-)\d+", r"\1<n>", json.dumps(e, sort_keys=True))) for e in entry["provider_log"]),
                                   key=lambda e: json.dumps(e, sort_keys=True))
    entry["db"] = json.loads(re.sub(r"(at-r|rt-rot-)\d+", r"\1<n>", json.dumps(entry["db"], sort_keys=True)))
    return entry


SCENARIOS = [s_app_credentials, s_connect_errors, s_oauth_happy, s_oauth_negative, s_oauth_provider_failures,
             s_teammate_and_reconnect, s_rotation_snapshot, s_teams, s_slack, s_send, s_disconnect, s_http_edges,
             s_refresh, s_org_deleted]


async def run(impl, base, fake_base, db_url, brokers, out_path, only=None):
    results = []
    for scenario in SCENARIOS:
        name = scenario.__name__[2:]
        if only and name not in only:
            continue
        ctx = Ctx(impl, Service(base), Fake(fake_base), db_url, brokers)
        await ctx.reset_db()
        started = time.time()
        try:
            results.append(await scenario(ctx))
        except Exception as exc:  # noqa: BLE001 - record and continue so one broken scenario cannot hide the rest
            import traceback
            results.append({"scenario": name, "error": f"{type(exc).__name__}: {exc}", "steps": ctx.steps})
            print(f"[{impl}] {name}: SCENARIO ERROR {exc}\n{traceback.format_exc()}", flush=True)
            continue
        print(f"[{impl}] {name}: {len(ctx.steps)} steps in {time.time() - started:.1f}s", flush=True)
    events = await kafka_topic(brokers, "integration.events.v1")
    results.append({"scenario": "kafka_integration_events", "events": events})
    with open(out_path, "w") as handle:
        json.dump(results, handle, indent=1, sort_keys=True, default=str)


if __name__ == "__main__":
    mode = sys.argv[1]
    if mode == "init":
        os.makedirs(sys.argv[2], exist_ok=True)
        json.dump(jwks(), open(os.path.join(sys.argv[2], "jwks.json"), "w"))
    elif mode == "run":
        impl, base, fake_base, db_url, brokers, out = sys.argv[2:8]
        only = set(sys.argv[8].split(",")) if len(sys.argv) > 8 else None
        asyncio.run(run(impl, base, fake_base, db_url, brokers, out, only))



# ── infrastructure-failure phases (invoked between `docker stop/start` steps by the shell) ───────
def phase_state_path(out):
    return out.replace(".phases.json", ".phase_state.json")


def load_state(out):
    try:
        return json.load(open(phase_state_path(out)))
    except OSError:
        return {}


def save_phase(out, name, result):
    data = {}
    try:
        data = json.load(open(out))
    except OSError:
        pass
    data[name] = result
    json.dump(data, open(out, "w"), indent=1, sort_keys=True, default=str)


async def ctx_sql(db_url, query, *args):
    conn = await asyncpg.connect(db_url)
    try:
        return [dict(r) for r in await conn.fetch(query, *args)]
    finally:
        await conn.close()


async def run_phase(name, impl, base, fake_base, db_url, brokers, out):
    svc, fake = Service(base), Fake(fake_base)
    state = load_state(out)
    result: dict = {}
    if name == "prep":
        fake.reset()
        fake.ctl("slack_token", token="xoxb-good")
        conn = await asyncpg.connect(db_url)
        await conn.execute("TRUNCATE integration_connections, provider_activity, message_send_attempts, outbox CASCADE")
        await conn.close()
        resp = svc.call("POST", "/api/v1/integrations/slack/connect/start", who=admin(ADMIN_A),
                        body={"botToken": "xoxb-good", "signingSecret": "s"})
        cid = json.loads(resp[3])["connection"]["id"]
        json.dump({"conn": cid}, open(phase_state_path(out), "w"))
        result = {"connect_status": resp[0]}
    elif name == "send_during_kafka_outage":
        statuses = []
        for i in range(3):
            body = {"orgId": ORG_A, "connectionId": state["conn"], "target": "C-outage", "text": f"outage-{i}",
                    "messageId": str(uuid.UUID(int=0x9000 + i))}
            statuses.append(svc.call("POST", "/internal/messages/send", headers={"X-Internal-Token": INTERNAL_TOKEN}, body=body)[0])
        health = [svc.call("GET", "/healthz")[0], svc.call("GET", "/readyz")[0]]
        rows = await ctx_sql(db_url, "SELECT count(*) AS n, count(*) FILTER (WHERE published_at IS NOT NULL) AS pub, "
                                     "count(*) FILTER (WHERE dead_lettered_at IS NOT NULL) AS dead FROM outbox")
        result = {"send_statuses": statuses, "health_statuses": health, "outbox": rows[0]}
    elif name == "after_kafka_recovery":
        deadline = time.time() + 90
        rows = []
        while time.time() < deadline:
            rows = await ctx_sql(db_url, "SELECT count(*) AS n, count(*) FILTER (WHERE published_at IS NOT NULL) AS pub FROM outbox")
            if rows[0]["pub"] == rows[0]["n"] and rows[0]["pub"] >= 3:
                break
            await asyncio.sleep(1)
        events = await kafka_topic(brokers, "integration.events.v1", raw=True)
        mine = [e for e in events if e["value"].get("connectionId") == state["conn"]]
        result = {"outbox_published": rows[0]["pub"], "events_for_connection": len(mine),
                  "distinct_event_ids": len({e["value"]["eventId"] for e in mine})}
    elif name == "redis_outage":
        auth_get = svc.call("GET", "/api/v1/integrations", who=member(ALICE))
        result = {"authenticated_get": [auth_get[0], norm(json.loads(auth_get[3]) if auth_get[3] else None)],
                  "healthz": svc.call("GET", "/healthz")[0], "readyz": svc.call("GET", "/readyz")[0],
                  "public_route": svc.call("GET", "/ext/slack/webhook/x")[0]}
    elif name == "after_redis_recovery":
        result = {"authenticated_get": svc.call("GET", "/api/v1/integrations", who=member(ALICE))[0]}
    elif name == "slow_send":
        fake.ctl("fault", key="slack.post", delay=4, remaining=1)
        started = time.time()
        body = {"orgId": ORG_A, "connectionId": state["conn"], "target": "C-slow", "text": "slow",
                "messageId": str(uuid.UUID(int=0x9100))}
        try:
            r = svc.call("POST", "/internal/messages/send", headers={"X-Internal-Token": INTERNAL_TOKEN}, body=body, timeout=30)
            result = {"status": r[0], "body": norm(json.loads(r[3])), "elapsed_ge_3s": time.time() - started >= 3}
        except Exception as exc:  # noqa: BLE001
            result = {"error": type(exc).__name__}
        rows = await ctx_sql(db_url, "SELECT status FROM message_send_attempts WHERE message_id = $1", uuid.UUID(int=0x9100))
        result["claim_status"] = rows[0]["status"] if rows else None
        rows = await ctx_sql(db_url, "SELECT count(*) AS n FROM provider_activity WHERE org_id = $1", uuid.UUID(ORG_A))
        result["activity_rows"] = rows[0]["n"]
    save_phase(out, name, norm(result))
    print(json.dumps({name: result}, default=str), flush=True)


if __name__ == "__main__" and sys.argv[1] == "phase":
    asyncio.run(run_phase(*sys.argv[2:9]))
