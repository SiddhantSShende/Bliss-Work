"""TEST STUB for messaging-svc's POST /internal/messages/hydrate in the isolated ws-load stack.
Answers every requested messageId with a minimal message so the gateway can complete reconnect replay.
It is NOT messaging-svc: it does no auth, storage or tenancy; it exists only so replay can be exercised."""
import json
from http.server import BaseHTTPRequestHandler, HTTPServer


class H(BaseHTTPRequestHandler):
    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        ids = json.loads(self.rfile.read(n) or b"{}").get("messageIds", [])
        out = {i: {"orgId": "stub", "clientMsgId": i, "conversationId": "stub", "messageId": i, "isThreadRoot": False,
                   "seq": 1, "senderId": "stub", "recipientId": "stub", "body": "hydrated-by-stub",
                   "occurredAt": "2026-12-04T00:00:00Z"} for i in ids}
        b = json.dumps(out).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)

    def log_message(self, *a):
        pass


HTTPServer(("0.0.0.0", 8004), H).serve_forever()
