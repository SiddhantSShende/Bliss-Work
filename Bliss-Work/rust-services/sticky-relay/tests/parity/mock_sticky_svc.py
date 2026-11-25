#!/usr/bin/env python3
"""A scripted stand-in for sticky-svc's GET /internal/pins/undelivered, for old-vs-new parity runs.

The Nth call to the endpoint returns PAGES[N] (an empty page once the script is exhausted), so the
legacy Go relay and the Rust relay see exactly the same dependency. Every request is appended to
/out/requests.jsonl. Wrong or missing X-Internal-Token gets sticky-svc's 403 envelope.
Standard library only; runs in the stock python image, on an internal network, never in production.
"""
import json, os, random, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TOKEN = os.environ["STICKY_INTERNAL_TOKEN"]
OUT = "/out/requests.jsonl"
rnd = random.Random(7)


def uid():
    return "%08x-%04x-4%03x-a%03x-%012x" % (rnd.getrandbits(32), rnd.getrandbits(16), rnd.getrandbits(12), rnd.getrandbits(12), rnd.getrandbits(48))


OPENED = "2026-11-17T09:00:00Z"


def pin(org, who, attempts, opened=OPENED):
    return {"taskId": uid(), "orgId": org, "assigneeId": who, "openedAt": opened, "deliveryAttempts": attempts}


ORGS = [uid(), uid()]
PEOPLE = [uid() for _ in range(40)] + ["<b>&amp;", 'a"b', "\u00e9\u65e5\u672c\u8a9e\U0001F600"]
page1 = [pin(ORGS[i % 2], who, 1 + (i % 3)) for i, who in enumerate(PEOPLE)] + [pin(ORGS[0], PEOPLE[0], 2), pin(ORGS[0], PEOPLE[0], 5), pin(ORGS[1], PEOPLE[1], 12)]
PAGES = [
    page1,                                                       # 1: many people, one nudge each (some with several pins)
    [],                                                          # 2: nothing
    [pin(ORGS[0], PEOPLE[3], 13), pin(ORGS[0], PEOPLE[4], 40)],  # 3: all past the cap -> claimed, not nudged
    [pin(ORGS[0], PEOPLE[5], 12), pin(ORGS[0], PEOPLE[5], 13)],  # 4: the last allowed nudge
    (500, "boom"),                                               # 5: sticky-svc error
    (200, '[{"taskId":'),                                        # 6: truncated JSON
    [pin(ORGS[1], PEOPLE[6], 3), {**pin(ORGS[1], PEOPLE[7], 3), "openedAt": "yesterday"}, pin(ORGS[1], PEOPLE[8], 4)],  # 7: one unparseable row is skipped
    [],                                                          # 8
]

# Scenario "outage": two small pages, then nothing. The first is published while Kafka is up, the
# second is claimed while the harness has stopped Kafka, so its nudges must be carried over and
# delivered exactly once after Kafka returns.
OUTAGE = [[pin(ORGS[0], PEOPLE[i], 1) for i in range(5)], [pin(ORGS[1], PEOPLE[i], 2) for i in range(5, 10)]]
if os.environ.get("SCRIPT") == "outage":
    PAGES = OUTAGE

lock = threading.Lock()
calls = {"n": 0}
state = {"served": 0}


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):  # quiet
        pass

    def _send(self, status, body, ctype="application/json"):
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/healthz":
            return self._send(200, '{"status":"ok"}')
        if path != "/internal/pins/undelivered":
            return self._send(404, '{"error":{"code":"not_found"}}')
        token_ok = self.headers.get("X-Internal-Token") == TOKEN
        with lock:
            calls["n"] += 1
            n = calls["n"]
            page, served = [], 0
            if token_ok:
                if os.environ.get("SCRIPT") == "outage":
                    # Page 1 immediately; page 2 only once the harness has CONFIRMED Kafka is down
                    # and has created /out/gate; empty pages otherwise.
                    if state["served"] == 0:
                        page, state["served"], served = PAGES[0], 1, 1
                    elif state["served"] == 1 and os.path.exists("/out/gate"):
                        page, state["served"], served = PAGES[1], 2, 2
                elif n <= len(PAGES):
                    page, served = PAGES[n - 1], n
            with open(OUT, "a") as f:
                f.write(json.dumps({"n": n, "query": query, "token_ok": token_ok, "served": served}) + "\n")
        if not token_ok:
            return self._send(403, '{"error":{"code":"forbidden","message":"forbidden","requestId":"x"}}')
        if isinstance(page, tuple):
            return self._send(page[0], page[1])
        self._send(200, json.dumps(page, ensure_ascii=False))


ThreadingHTTPServer(("0.0.0.0", 8008), H).serve_forever()
