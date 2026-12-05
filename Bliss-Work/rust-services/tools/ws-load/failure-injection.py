#!/usr/bin/env python3
"""Failure injection against the ISOLATED ws-load-test stack (never production/staging).

usage: failure-injection.py [scenario ...]   (default: all)
scenarios: kafka_outage redis_outage gateway_kill gateway_graceful auth_expiry authz_stale

Each scenario keeps K authenticated clients connected, injects the fault, publishes real Kafka events, and
records observed behaviour + measured recovery time. Results are printed as JSON (one object per scenario).
Refuses to run unless the containers belong to the ws-load-test compose project.
"""
import base64, json, os, socket, struct, subprocess, sys, threading, time, urllib.request, uuid

KEYS = os.path.expanduser("~/ws-load-test-keys")
HERE = os.path.dirname(os.path.abspath(__file__))
C = {n: f"ws-load-test-{n}-1" for n in ("ws-gateway", "kafka", "redis")}
PORT = int(os.environ.get("WS_GATEWAY_PORT", "8090"))
K = 12


def sh(*a, timeout=90, inp=None):
    return subprocess.run(a, capture_output=True, text=True, timeout=timeout, input=inp)


def guard():
    for c in C.values():
        p = sh("docker", "inspect", "-f", '{{index .Config.Labels "com.docker.compose.project"}}', c).stdout.strip()
        if p != "ws-load-test":
            sys.exit(f"refusing: {c} not in ws-load-test project ({p!r})")


def mint(n, ttl=3600, av=1):
    out = sh(sys.executable, f"{HERE}/mint-tokens.py", "--tenants", "2", "--users", str(n), "--ttl", str(ttl)).stdout
    return [json.loads(l) for l in out.splitlines()]


def http(path, timeout=3):
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{PORT}{path}", timeout=timeout) as r:
            return r.status
    except urllib.error.HTTPError as e:
        return e.code
    except Exception:
        return None


class Client(threading.Thread):
    """Minimal WS client: connects, sends hello, records received frames and disconnects."""

    def __init__(self, idn, last_seq=None, caps=None):
        super().__init__(daemon=True)
        self.caps, self.sock = caps, None
        self.idn, self.frames, self.ready_at, self.closed_at, self.status = idn, [], None, None, None
        self.stop = False
        self.last_seq = last_seq

    def run(self):
        try:
            s = socket.create_connection(("127.0.0.1", PORT), timeout=5)
        except OSError:
            self.status = 0; self.closed_at = time.time(); return
        key = base64.b64encode(os.urandom(16)).decode()
        s.sendall((f"GET /ws?token={self.idn['token']} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nUpgrade: websocket\r\n"
                   f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
                   f"Origin: http://localhost:5173\r\n\r\n").encode())
        buf = b""
        s.settimeout(5)
        while b"\r\n\r\n" not in buf:
            try:
                d = s.recv(4096)
            except OSError:
                d = b""
            if not d:
                self.status = 0; self.closed_at = time.time(); s.close(); return
            buf += d
        head, _, buf = buf.partition(b"\r\n\r\n")
        self.status = int(head.split(b"\r\n")[0].split()[1])
        if self.status != 101:
            self.closed_at = time.time(); s.close(); return
        self.sock = s
        self.send_hello(self.last_seq)
        s.settimeout(1.0)
        dead = False
        while not self.stop and not dead:
            # parse as many complete frames as the buffer holds
            while True:
                if len(buf) < 2: break
                ln, off = buf[1] & 0x7F, 2
                if ln == 126:
                    if len(buf) < 4: break
                    ln, off = struct.unpack(">H", buf[2:4])[0], 4
                elif ln == 127:
                    if len(buf) < 10: break
                    ln, off = struct.unpack(">Q", buf[2:10])[0], 10
                if len(buf) < off + ln: break
                op, body, buf = buf[0] & 0x0F, buf[off:off + ln], buf[off + ln:]
                if op == 8:
                    dead = True; break
                if op == 9:
                    m = os.urandom(4)
                    try: s.sendall(bytes([0x8A, 0x80 | len(body)]) + m + bytes(b ^ m[i % 4] for i, b in enumerate(body)))
                    except OSError: dead = True; break
                    continue
                try: j = json.loads(body)
                except Exception: continue
                if j.get("type") == "ready":
                    self.ready_at = time.time()
                self.frames.append((time.time(), j))
            if dead: break
            try:
                d = s.recv(65536)
            except socket.timeout:
                continue
            except OSError:
                break
            if not d:
                break
            buf += d
        self.closed_at = time.time() if not self.stop else None
        try: s.close()
        except OSError: pass

    def send_hello(self, last_seq=None):
        hello = {"type": "hello"}
        if last_seq is not None:
            hello["lastSeenSeq"] = last_seq
        if self.caps:
            hello["caps"] = self.caps
        pl = json.dumps(hello).encode(); mask = os.urandom(4)
        self.sock.sendall(bytes([0x81, 0x80 | len(pl)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(pl)))

    def types(self):
        return [j.get("type") for _, j in self.frames]

    def events(self):
        return {j.get("eventId") for _, j in self.frames if j.get("type") == "message.created"}


def start_clients(ids):
    cs = [Client(i) for i in ids]
    for c in cs: c.start()
    t = time.time()
    while time.time() - t < 15 and not all(c.ready_at for c in cs):
        time.sleep(0.2)
    return cs


def publish(recipients, n_each=1, sent_marker="fi"):
    """Publish n_each message.created per recipient through the real Kafka topic. Returns {eventId: recipient}."""
    sent, lines = {}, []
    for r in recipients:
        for _ in range(n_each):
            eid = str(uuid.uuid4())
            ev = {"type": "message.created", "eventId": eid, "recipientId": r, "senderId": r,
                  "conversationId": str(uuid.uuid4()), "messageId": str(uuid.uuid4()), "body": sent_marker,
                  "sentAtMs": int(time.time() * 1000)}
            sent[eid] = r
            lines.append(f"{r}|{json.dumps(ev)}")
    p = sh("docker", "exec", "-i", C["kafka"], "/opt/kafka/bin/kafka-console-producer.sh", "--bootstrap-server", "localhost:9092",
           "--topic", "messaging.events.v1", "--property", "parse.key=true", "--property", "key.separator=|",
           inp="\n".join(lines) + "\n", timeout=60)
    return sent, p.returncode


def wait_delivery(clients, sent, timeout=45):
    t0 = time.time()
    while time.time() - t0 < timeout:
        got = set().union(*(c.events() for c in clients)) if clients else set()
        if set(sent) <= got:
            return round(time.time() - t0, 2), True
        time.sleep(0.5)
    got = set().union(*(c.events() for c in clients)) if clients else set()
    return round(time.time() - t0, 2), set(sent) <= got


def integrity(clients, sent):
    """lost / misdelivered / duplicate counts for events in `sent`."""
    lost = mis = dup = 0
    for eid, rcpt in sent.items():
        holders = [c for c in clients if any(j.get("eventId") == eid for _, j in c.frames)]
        right = [c for c in holders if c.idn["sub"] == rcpt]
        if not right: lost += 1
        mis += len([c for c in holders if c.idn["sub"] != rcpt])
        for c in right:
            if sum(1 for _, j in c.frames if j.get("eventId") == eid) > 1: dup += 1
    return {"lost": lost, "misdelivered": mis, "duplicates": dup}


def wait_ready(timeout=120):
    t0 = time.time()
    while time.time() - t0 < timeout:
        if http("/readyz") == 200:
            return round(time.time() - t0, 2)
        time.sleep(0.25)
    return None


def seed_sentinel():
    sh("docker", "exec", C["redis"], "redis-cli", "set", "authz:ready", "1")


def stop_all(cs):
    for c in cs: c.stop = True
    for c in cs: c.join(timeout=3)


# ── scenarios ────────────────────────────────────────────────────────────────
def kafka_outage():
    ids = mint(K); cs = start_clients(ids)
    r = {"scenario": "kafka_outage", "clients_ready": sum(1 for c in cs if c.ready_at)}
    sh("docker", "stop", "-t", "5", C["kafka"]); t_down = time.time()
    time.sleep(15)
    r["during_outage"] = {"healthz": http("/healthz"), "readyz": http("/readyz"),
                          "clients_still_connected": sum(1 for c in cs if c.closed_at is None and c.ready_at)}
    sh("docker", "start", C["kafka"])
    t = time.time()
    while sh("docker", "inspect", "-f", "{{.State.Health.Status}}", C["kafka"]).stdout.strip() != "healthy" and time.time() - t < 120:
        time.sleep(2)
    r["kafka_healthy_after_s"] = round(time.time() - t_down, 1)
    sent, rc = publish([c.idn["sub"] for c in cs]); r["publish_rc"] = rc
    d, ok = wait_delivery(cs, sent, 90)
    r["post_recovery_delivery_s_after_publish"] = d; r["all_delivered"] = ok
    r["integrity"] = integrity(cs, sent)
    r["recovery_time_s_from_kafka_start"] = round(time.time() - t_down - 15, 1)
    r["gateway_restarts"] = sh("docker", "inspect", "-f", "{{.RestartCount}}", C["ws-gateway"]).stdout.strip()
    stop_all(cs); return r


def redis_outage():
    ids = mint(K); cs = start_clients(ids); seed_sentinel()
    r = {"scenario": "redis_outage", "clients_ready": sum(1 for c in cs if c.ready_at)}
    sh("docker", "stop", "-t", "3", C["redis"]); t_down = time.time(); time.sleep(12)
    r["during_outage"] = {"healthz": http("/healthz"), "readyz": http("/readyz"),
                          "clients_still_connected": sum(1 for c in cs if c.closed_at is None and c.ready_at),
                          "new_handshake_status": (lambda c: (c.start(), c.join(8), c.status)[2])(Client(mint(1)[0]))}
    sh("docker", "start", C["redis"]); t0 = time.time()
    r["readyz_recovery_s_after_redis_start"] = wait_ready(120)
    seed_sentinel()  # redis restarted WITHOUT persistence: authz:ready sentinel is gone (documented, ephemeral)
    time.sleep(3)
    sent, rc = publish([c.idn["sub"] for c in cs])
    d, ok = wait_delivery(cs, sent, 45)
    r["delivery_after_recovery"] = {"all_delivered": ok, "seconds": d, **integrity(cs, sent)}
    fresh = Client(mint(1)[0]); fresh.start(); fresh.join(6)
    r["new_connection_after_recovery"] = fresh.status
    r["clients_connected_after"] = sum(1 for c in cs if c.closed_at is None and c.ready_at)
    r["total_outage_s"] = round(time.time() - t_down, 1)
    stop_all(cs); fresh.stop = True; return r


def _gateway_fault(mode):
    ids = mint(K); cs = start_clients(ids)
    r = {"scenario": f"gateway_{mode}", "clients_ready": sum(1 for c in cs if c.ready_at)}
    t_kill = time.time()
    if mode == "kill": sh("docker", "kill", "-s", "KILL", C["ws-gateway"])
    else: sh("docker", "stop", "-t", "30", C["ws-gateway"])
    time.sleep(2)
    r["disconnect_observed"] = sum(1 for c in cs if c.closed_at is not None)
    r["disconnect_detect_s_max"] = round(max([c.closed_at - t_kill for c in cs if c.closed_at] or [0]), 2)
    # events published while the gateway is DOWN: must be delivered after restart + reconnect
    sent_down, rc = publish([c.idn["sub"] for c in cs]); r["published_while_down"] = len(sent_down)
    sh("docker", "start", C["ws-gateway"]); t_up = time.time()
    r["readyz_after_restart_s"] = wait_ready(60)
    seed_sentinel()
    re = [Client(c.idn) for c in cs]
    for c in re: c.start()
    t = time.time()
    while time.time() - t < 15 and not all(c.ready_at for c in re): time.sleep(0.2)
    r["reconnected"] = sum(1 for c in re if c.ready_at)
    r["reconnect_s_after_restart"] = round(max([c.ready_at - t_up for c in re if c.ready_at] or [0]), 2)
    d, ok = wait_delivery(re, sent_down, 40)
    r["events_published_while_down"] = {"delivered_after_reconnect": ok, "seconds": d, **integrity(re, sent_down)}
    # and a normal live event after recovery
    sent_live, _ = publish([c.idn["sub"] for c in re]); d2, ok2 = wait_delivery(re, sent_live, 30)
    r["live_after_recovery"] = {"all_delivered": ok2, "seconds": d2, **integrity(re, sent_live)}
    r["total_recovery_s"] = round(time.time() - t_kill, 1)
    r["gateway_exit_code_before_restart"] = None
    stop_all(cs + re); return r


def gateway_kill(): return _gateway_fault("kill")
def gateway_graceful(): return _gateway_fault("graceful")


def auth_expiry():
    short = mint(1, ttl=2)[0]; ok = Client(short); ok.start(); ok.join(2)
    first = ok.status; time.sleep(34)  # gateway allows 30 s clock skew past exp
    late = Client(short); late.start(); late.join(4)
    garbage = Client({"token": "x.y.z", "sub": "s"}); garbage.start(); garbage.join(4)
    ok.stop = True
    return {"scenario": "auth_expiry", "fresh_short_ttl_token_status": first, "same_token_after_expiry_status": late.status,
            "garbage_token_status": garbage.status, "expected": [101, 401, 401],
            "passed": [first, late.status, garbage.status] == [101, 401, 401]}


def authz_stale():
    seed_sentinel()
    t = mint(1)[0]
    sh("docker", "exec", C["redis"], "redis-cli", "set", f"authz:v:{t['sub']}", "5")
    c = Client(t); c.start(); c.join(4)
    sh("docker", "exec", C["redis"], "redis-cli", "del", f"authz:v:{t['sub']}")
    return {"scenario": "authz_stale", "token_av1_vs_server_av5_status": c.status, "expected": 401, "passed": c.status == 401}


def replay_hydration():
    """Hydrate dependency (messaging-svc stub) down during reconnect replay: capable vs legacy client, live traffic meanwhile,
    then dependency restored + client retry. Verifies: bounded failure, explicit signal, no partial replay, no loss, order."""
    r = {"scenario": "replay_hydration"}
    ids = mint(2)
    cap, leg = ids
    # 1. events land in the replay outbox while neither user is connected
    seed1, _ = publish([cap["sub"], leg["sub"]], n_each=3)
    time.sleep(4)
    stub = "ws-load-test-messaging-svc-1"
    sh("docker", "stop", "-t", "1", stub)
    t0 = time.time()
    c1 = Client(cap, caps=["replay.failed"]); c1.start()
    c2 = Client(leg); c2.start()
    time.sleep(12)
    r["hydrate_down"] = {
        "capable_frames": c1.types(), "capable_socket_open": c1.closed_at is None,
        "capable_replay_failed": next(({k: v for k, v in j.items() if k in ("reason", "retryable", "retryAfterMs")} for _, j in c1.frames if j.get("type") == "replay.failed"), None),
        "capable_seconds_to_replay_failed": next((round(t - t0, 2) for t, j in c1.frames if j.get("type") == "replay.failed"), None),
        "capable_got_partial_replay": bool(c1.events()),
        "legacy_closed_by_gateway": c2.closed_at is not None, "legacy_seconds_to_close": round(c2.closed_at - t0, 2) if c2.closed_at else None,
        "legacy_got_partial_replay": bool(c2.events()),
    }
    # 2. live event while the capable client's replay is failed
    live, _ = publish([cap["sub"]], n_each=1)
    d, ok = wait_delivery([c1], live, 15)
    r["live_during_failed_replay"] = {"delivered_to_capable": ok, "seconds": d}
    # 3. dependency restored; capable client retries its hello (as retryAfterMs instructs)
    sh("docker", "start", stub); time.sleep(3)
    before = list(c1.frames)
    t1 = time.time(); c1.send_hello(None)
    d2, ok2 = wait_delivery([c1], seed1_for(seed1, cap["sub"]), 20)
    types = [j.get("type") for _, j in c1.frames[len(before):]]
    evs = [j.get("eventId") for _, j in c1.frames[len(before):] if j.get("type") == "message.created"]
    r["after_restore_retry"] = {"replayed_all_outbox_events": ok2, "seconds": round(d2, 2), "frames": types,
                               "replay_done": "replay.done" in types, "duplicate_event_frames": len(evs) - len(set(evs)),
                               "includes_live_event_exactly_once_total": sum(1 for _, j in c1.frames if j.get("eventId") in live) }
    # 4. legacy client reconnects fresh and gets everything
    c3 = Client(leg); c3.start()
    d3, ok3 = wait_delivery([c3], seed1_for(seed1, leg["sub"]), 20)
    r["legacy_reconnect"] = {"replayed_all": ok3, "seconds": round(d3, 2), "duplicates": len(c3.events()) != len({j.get("eventId") for _, j in c3.frames if j.get("type") == "message.created"})}
    stop_all([c1, c2, c3]); return r


def seed1_for(sent, sub):
    return {e: r for e, r in sent.items() if r == sub}


ALL = ["auth_expiry", "authz_stale", "kafka_outage", "redis_outage", "gateway_kill", "gateway_graceful"]

if __name__ == "__main__":
    guard()
    for name in (sys.argv[1:] or ALL):
        t0 = time.time()
        try:
            res = globals()[name]()
        except Exception as e:  # noqa: BLE001
            res = {"scenario": name, "error": repr(e)}
        res["wall_s"] = round(time.time() - t0, 1)
        print(json.dumps(res, indent=2), flush=True)
        wait_ready(120)  # leave the stack healthy for the next scenario
        seed_sentinel()
