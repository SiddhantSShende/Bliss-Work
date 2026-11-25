"""A TLS test double for the Google / Microsoft / Slack / Gmail / Graph endpoints.

It answers on the REAL hostnames (the service containers resolve them to this container with
`--add-host` and trust the harness CA through SSL_CERT_FILE), so neither the legacy Python service
nor the Rust candidate is reconfigured: both talk to the same URLs they use in production.

It enforces the rules a real OAuth server enforces (PKCE S256, single-use and expiring codes,
client-secret checks, redirect_uri match, refresh-token rotation, throttling) and records every
request. This is a MOCK: passing against it is NOT real-provider parity.

Control (plain HTTP on :8081): POST /ctl/<verb> with JSON, GET /ctl/log, GET /.well-known/jwks.json.
"""
from __future__ import annotations

import base64
import hashlib
import json
import ssl
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOCK = threading.Lock()
STATE: dict = {}


def reset() -> None:
    STATE.clear()
    STATE.update(log=[], codes={}, refresh={}, access={}, faults={}, slack_tokens=set(), counter=0)


reset()


def b64url_sha256(value: str) -> str:
    return base64.urlsafe_b64encode(hashlib.sha256(value.encode()).digest()).rstrip(b"=").decode()


def next_id() -> int:
    STATE["counter"] += 1
    return STATE["counter"]


class Reply(Exception):
    def __init__(self, status: int, body, headers: dict | None = None):
        self.status, self.body, self.headers = status, body, headers or {}


def check_fault(key: str) -> None:
    with LOCK:
        fault = STATE["faults"].get(key)
        if not fault:
            return
        if fault.get("remaining") is not None:
            if fault["remaining"] <= 0:
                return
            fault["remaining"] -= 1
        fault = dict(fault)
    if fault.get("delay"):
        time.sleep(fault["delay"])
    if fault.get("status"):
        headers = {"Retry-After": fault["retry_after"]} if fault.get("retry_after") else {}
        raise Reply(fault["status"], fault.get("body") or {"error": "injected"}, headers)


def bearer(headers) -> str:
    value = headers.get("Authorization", "")
    return value[7:] if value.startswith("Bearer ") else ""


def oauth_token(form: dict) -> Reply:
    grant = form.get("grant_type", "")
    with LOCK:
        n = next_id()
        if grant == "authorization_code":
            info = STATE["codes"].get(form.get("code", ""))
            if info is None:
                raise Reply(400, {"error": "invalid_grant", "error_description": "Malformed auth code."})
            if info["client_id"] != form.get("client_id") or info["client_secret"] != form.get("client_secret"):
                raise Reply(401, {"error": "invalid_client", "error_description": "Unauthorized"})
            if info["used"]:
                raise Reply(400, {"error": "invalid_grant", "error_description": "Bad Request"})
            if time.time() > info["expires_at"]:
                raise Reply(400, {"error": "invalid_grant", "error_description": "Expired authorization code."})
            if info["redirect_uri"] != form.get("redirect_uri"):
                raise Reply(400, {"error": "redirect_uri_mismatch"})
            if b64url_sha256(form.get("code_verifier", "")) != info["challenge"]:
                raise Reply(400, {"error": "invalid_grant", "error_description": "Invalid code verifier."})
            info["used"] = True
            access = f"at-{n}"
            STATE["access"][access] = info["identity"]
            body = {"access_token": access, "expires_in": info.get("expires_in", 3600), "token_type": "Bearer"}
            if info.get("scope"):
                body["scope"] = info["scope"]
            if info.get("refresh_token"):
                body["refresh_token"] = info["refresh_token"]
                STATE["refresh"][info["refresh_token"]] = {
                    "valid": True, "rotate": False, "identity": info["identity"],
                    "expires_in": info.get("expires_in", 3600), "client_secret": info["client_secret"],
                }
            return Reply(200, body)
        if grant == "refresh_token":
            rt = form.get("refresh_token", "")
            info = STATE["refresh"].get(rt)
            if info is None or not info["valid"]:
                raise Reply(400, {"error": "invalid_grant", "error_description": "Token has been expired or revoked."})
            if info["client_secret"] != form.get("client_secret"):
                raise Reply(401, {"error": "invalid_client"})
            access = f"at-r{n}"
            STATE["access"][access] = info["identity"]
            body = {"access_token": access, "expires_in": info["expires_in"], "token_type": "Bearer"}
            if info["rotate"]:
                info["valid"] = False
                new_rt = f"rt-rot-{n}"
                STATE["refresh"][new_rt] = dict(info, valid=True)
                body["refresh_token"] = new_rt
            return Reply(200, body)
    raise Reply(400, {"error": "unsupported_grant_type"})


def route(host: str, method: str, path: str, headers, form: dict, body) -> Reply:
    host = host.split(":")[0]
    if host == "oauth2.googleapis.com" and method == "POST" and path == "/token":
        check_fault("token")
        return oauth_token(form)
    if host == "login.microsoftonline.com" and method == "POST" and path.endswith("/oauth2/v2.0/token"):
        check_fault("token")
        return oauth_token(form)
    if (host == "openidconnect.googleapis.com" and path == "/v1/userinfo") or (
        host == "graph.microsoft.com" and path == "/v1.0/me"
    ):
        check_fault("userinfo")
        with LOCK:
            identity = STATE["access"].get(bearer(headers))
        if identity is None:
            raise Reply(401, {"error": "invalid_token"})
        return Reply(200, identity)
    if host == "oauth2.googleapis.com" and path == "/revoke":
        check_fault("revoke")
        return Reply(200, {})
    if host == "slack.com":
        if path == "/api/auth.test":
            check_fault("slack.auth_test")
            with LOCK:
                ok = bearer(headers) in STATE["slack_tokens"]
            return Reply(200, {"ok": True, "team": "Acme", "team_id": "T-ACME", "user_id": "U1"} if ok
                         else {"ok": False, "error": "invalid_auth"})
        if path == "/api/auth.revoke":
            check_fault("slack.revoke")
            return Reply(200, {"ok": True, "revoked": True})
        if path == "/api/chat.postMessage":
            check_fault("slack.post")
            if str((body or {}).get("channel", "")).startswith("C"):
                with LOCK:
                    n = next_id()
                return Reply(200, {"ok": True, "ts": f"1700000000.{n:06d}", "channel": body["channel"]})
            return Reply(200, {"ok": False, "error": "channel_not_found"})
    if host == "gmail.googleapis.com" and path == "/gmail/v1/users/me/messages/send":
        check_fault("gmail.send")
        with LOCK:
            n = next_id()
        return Reply(200, {"id": f"gm-{n}", "threadId": "t1", "labelIds": ["SENT"]})
    if host == "graph.microsoft.com" and path.startswith("/v1.0/chats/") and path.endswith("/messages"):
        check_fault("graph.send")
        with LOCK:
            n = next_id()
        return Reply(201, {"id": f"msg-{n}"})
    return Reply(404, {"error": "no such fake route", "host": host, "path": path})


class Provider(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def handle_any(self):
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        ctype = self.headers.get("Content-Type", "")
        form, body = {}, None
        if "application/x-www-form-urlencoded" in ctype:
            form = {k: v[-1] for k, v in urllib.parse.parse_qs(raw.decode(), keep_blank_values=True).items()}
        elif raw:
            try:
                body = json.loads(raw)
            except ValueError:
                body = None
        host = self.headers.get("Host", "")
        path = self.path.split("?")[0]
        with LOCK:
            STATE["log"].append({
                "host": host.split(":")[0], "method": self.command, "path": path,
                "authorization": self.headers.get("Authorization"), "form": form, "json": body,
                "content_type": ctype.split(";")[0],
            })
        try:
            reply = route(host, self.command, path, self.headers, form, body)
        except Reply as r:
            reply = r
        data = json.dumps(reply.body).encode()
        self.send_response(reply.status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        for k, v in reply.headers.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_PUT = do_DELETE = handle_any


class Control(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    JWKS = b"{}"

    def log_message(self, *args):
        pass

    def reply(self, status, obj):
        data = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/ctl/log":
            with LOCK:
                return self.reply(200, list(STATE["log"]))
        if self.path == "/.well-known/jwks.json":
            data = open("/fixture/jwks.json", "rb").read()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        self.reply(404, {})

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        data = json.loads(self.rfile.read(length) or b"{}")
        verb = self.path.rsplit("/", 1)[-1]
        with LOCK:
            if verb == "reset":
                reset()
            elif verb == "issue_code":
                STATE["codes"][data["code"]] = dict(
                    challenge=data["challenge"], redirect_uri=data["redirect_uri"],
                    client_id=data["client_id"], client_secret=data["client_secret"],
                    expires_at=time.time() + 600, used=False, identity=data["identity"],
                    refresh_token=data.get("refresh_token"), expires_in=data.get("expires_in", 3600),
                    scope=data.get("scope"))
            elif verb == "expire_code":
                STATE["codes"][data["code"]]["expires_at"] = time.time() - 1
            elif verb == "refresh_token":
                STATE["refresh"][data["token"]] = dict(
                    valid=True, rotate=data.get("rotate", False), identity=data.get("identity", {}),
                    expires_in=data.get("expires_in", 3600), client_secret=data["client_secret"])
            elif verb == "revoke_refresh":
                STATE["refresh"][data["token"]]["valid"] = False
            elif verb == "slack_token":
                STATE["slack_tokens"].add(data["token"])
            elif verb == "fault":
                STATE["faults"][data["key"]] = data
            elif verb == "clear_faults":
                STATE["faults"].clear()
        self.reply(200, {"ok": True})


def main() -> None:
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("/certs/server.pem", "/certs/server.key")
    tls = ThreadingHTTPServer(("0.0.0.0", 443), Provider)
    tls.socket = context.wrap_socket(tls.socket, server_side=True)
    threading.Thread(target=tls.serve_forever, daemon=True).start()
    ThreadingHTTPServer(("0.0.0.0", 8081), Control).serve_forever()


if __name__ == "__main__":
    main()
