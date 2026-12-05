#!/usr/bin/env python3
"""Drive one ws-gateway load profile against the ISOLATED ws-load-test stack and verify it.

usage: ws-load-run.py --connections N [--tenants T] [--ramp S] [--hold S] [--events E] [--out FILE]

Steps: mint N synthetic identities (throwaway key) -> start a 2 s resource sampler -> run ws-loadgen
(ramp, hold, graceful close) -> while held, inject E real Kafka events addressed to known connected users plus
decoys addressed to nobody connected -> verify delivery/misdelivery from the loadgen's per-connection receipts
-> wait for the gateway to drain and check for leaked connections. Writes one JSON document.

Anything that cannot be read is reported as null / "NOT MEASURED"; nothing is estimated.
Refuses to run unless the target containers belong to the ws-load-test compose project.
"""
import argparse, json, os, random, re, statistics, subprocess, sys, threading, time, urllib.request, uuid

HERE = os.path.dirname(os.path.abspath(__file__))
KEYS = os.path.expanduser("~/ws-load-test-keys")
LOADGEN = os.path.join(HERE, "../../target/release/ws-loadgen")
GATEWAY, KAFKA, REDIS = "ws-load-test-ws-gateway-1", "ws-load-test-kafka-1", "ws-load-test-redis-1"
PORT = int(os.environ.get("WS_GATEWAY_PORT", "8090"))
TOPIC = "messaging.events.v1"


def sh(*a, timeout=60, inp=None):
    return subprocess.run(a, capture_output=True, text=True, timeout=timeout, input=inp)


def guard():
    for c in (GATEWAY, KAFKA, REDIS):
        r = sh("docker", "inspect", "-f", '{{index .Config.Labels "com.docker.compose.project"}}', c)
        if r.stdout.strip() != "ws-load-test":
            sys.exit(f"refusing: {c} is not in the ws-load-test project ({r.stdout.strip()!r} {r.stderr.strip()!r})")


def gw_metrics():
    try:
        txt = urllib.request.urlopen(f"http://127.0.0.1:{PORT}/metrics", timeout=3).read().decode()
    except Exception:
        return {}
    want = ("process_resident_memory_bytes", "process_cpu_seconds_total", "process_open_fds", "go_goroutines",
            "ws_connections", "ws_connections_shed_total", "ws_fanout_delivered_total")
    out = {}
    for line in txt.splitlines():
        if line and line[0] != "#":
            name, _, val = line.partition(" ")
            if name in want:
                out[name] = float(val)
            elif name.startswith("ws_connections_rejected_total"):
                out[name] = float(val)
    return out


def redis_info():
    r = sh("docker", "exec", REDIS, "redis-cli", "info", "memory")
    m = re.search(r"used_memory:(\d+)", r.stdout)
    c = sh("docker", "exec", REDIS, "redis-cli", "info", "clients")
    k = re.search(r"connected_clients:(\d+)", c.stdout)
    return (int(m.group(1)) if m else None, int(k.group(1)) if k else None)


def kafka_lag():
    r = sh("docker", "exec", KAFKA, "/opt/kafka/bin/kafka-consumer-groups.sh", "--bootstrap-server", "localhost:9092",
           "--describe", "--all-groups", timeout=60)
    lag = 0
    seen = False
    for line in r.stdout.splitlines():
        p = line.split()
        if len(p) >= 6 and p[0].startswith("ws-gateway") and p[5].isdigit():
            lag += int(p[5]); seen = True
    return lag if seen else None


class Sampler(threading.Thread):
    def __init__(self, interval=2.0):
        super().__init__(daemon=True)
        self.interval, self.rows, self.stop = interval, [], threading.Event()

    def run(self):
        while not self.stop.is_set():
            t0 = time.time()
            row = {"t": round(t0, 1), **gw_metrics()}
            st = sh("docker", "stats", "--no-stream", "--format", "{{.CPUPerc}}|{{.MemUsage}}", GATEWAY)
            if st.returncode == 0 and "|" in st.stdout:
                cpu, mem = st.stdout.strip().split("|")
                row["container_cpu_pct"] = float(cpu.rstrip("%"))
                row["container_mem"] = mem.split("/")[0].strip()
            row["redis_used_memory"], row["redis_clients"] = redis_info()
            self.rows.append(row)
            self.stop.wait(max(0.0, self.interval - (time.time() - t0)))


def publish(identities, events, ramp_wait, expected, decoys):
    """Inject `events` real events (recipient = a connected user) and as many decoys (recipient = nobody connected)."""
    time.sleep(ramp_wait)
    p = subprocess.Popen(
        ["docker", "exec", "-i", KAFKA, "/opt/kafka/bin/kafka-console-producer.sh", "--bootstrap-server", "localhost:9092",
         "--topic", TOPIC, "--property", "parse.key=true", "--property", "key.separator=|",
         "--producer-property", "linger.ms=5"],
        stdin=subprocess.PIPE, text=True)
    time.sleep(3)  # JVM start
    rate = 100.0
    for i in range(events * 2):
        decoy = i % 2 == 1
        target = str(uuid.uuid4()) if decoy else random.choice(identities)["sub"]
        eid = str(uuid.uuid4())
        ev = {"type": "message.created", "eventId": eid, "recipientId": target, "senderId": target,
              "conversationId": str(uuid.uuid4()), "messageId": str(uuid.uuid4()), "body": "load",
              "sentAtMs": int(time.time() * 1000)}
        (decoys if decoy else expected)[eid] = target
        p.stdin.write(f"{target}|{json.dumps(ev)}\n")
        p.stdin.flush()
        time.sleep(1.0 / rate)
    p.stdin.close()
    p.wait(timeout=30)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--connections", type=int, required=True)
    ap.add_argument("--tenants", type=int, default=10)
    ap.add_argument("--ramp", type=int, default=20)
    ap.add_argument("--hold", type=int, default=40)
    ap.add_argument("--events", type=int, default=300)
    ap.add_argument("--out")
    a = ap.parse_args()
    guard()
    if not os.path.exists(LOADGEN):
        sys.exit(f"build ws-loadgen first: {LOADGEN}")
    n = a.connections
    tok = f"{KEYS}/tokens-{n}.jsonl"
    with open(tok, "w") as f:
        subprocess.run([sys.executable, f"{HERE}/mint-tokens.py", "--tenants", str(a.tenants), "--users", str(n),
                        "--ttl", str(a.ramp + a.hold + 600)], stdout=f, check=True)
    ids = [json.loads(l) for l in open(tok)]
    rx = f"{KEYS}/rx-{n}.jsonl"

    base = gw_metrics()
    base_redis = redis_info()
    lag_before = kafka_lag()
    sampler = Sampler(); sampler.start()
    expected, decoys = {}, {}
    pub = threading.Thread(target=publish, args=(ids, a.events, a.ramp + 3, expected, decoys), daemon=True)
    pub.start()
    t0 = time.time()
    lg = subprocess.run([LOADGEN, "--url", f"ws://127.0.0.1:{PORT}/ws", "--tokens", tok, "--connections", str(n),
                         "--ramp-seconds", str(a.ramp), "--hold-seconds", str(a.hold), "--received-out", rx],
                        capture_output=True, text=True, timeout=a.ramp + a.hold + 180)
    pub.join(timeout=60)
    res = json.loads(lg.stdout) if lg.stdout.strip() else {"error": lg.stderr[-500:]}
    time.sleep(2)
    peak_during = gw_metrics()
    # Drain period: gateway must release every connection after the clients close.
    time.sleep(12)
    after = gw_metrics()
    lag_after = kafka_lag()
    sampler.stop.set(); sampler.join(timeout=10)

    # Verify delivery from the per-connection receipts.
    delivered = misdelivered = decoy_received = 0
    by_conn = {}
    if os.path.exists(rx):
        for line in open(rx):
            r = json.loads(line)
            for eid in r["event_ids"]:
                if eid in expected:
                    if expected[eid] == r["sub"]:
                        delivered += 1
                    else:
                        misdelivered += 1
                elif eid in decoys:
                    decoy_received += 1
    rows = sampler.rows
    def peak(key):
        v = [r[key] for r in rows if key in r]
        return max(v) if v else None
    out = {
        "profile": {"connections": n, "tenants": a.tenants, "ramp_s": a.ramp, "hold_s": a.hold, "events_injected": len(expected),
                    "decoys_injected": len(decoys)},
        "wall_seconds": round(time.time() - t0, 1),
        "loadgen": res,
        "delivery": {
            "expected": len(expected), "delivered_to_correct_recipient": delivered,
            "lost": len(expected) - delivered - misdelivered, "misdelivered_to_wrong_user": misdelivered,
            "decoys_received_by_anyone": decoy_received,
            "note": "latency is loadgen receive time minus the publisher's sentAtMs (stdin hand-off to kafka-console-producer, includes its linger 5 ms)",
        },
        "gateway": {
            "baseline": base, "after_drain_12s": after,
            "peak_rss_bytes": peak("process_resident_memory_bytes"), "peak_goroutines": peak("go_goroutines"),
            "peak_open_fds": peak("process_open_fds"), "peak_ws_connections": peak("ws_connections"),
            "peak_container_cpu_pct": peak("container_cpu_pct"),
            "cpu_seconds_consumed": (after.get("process_cpu_seconds_total", 0) - base.get("process_cpu_seconds_total", 0)) if after and base else None,
            "connections_leaked_after_close": after.get("ws_connections"),
            "rejected_or_shed": {k: v for k, v in after.items() if "rejected" in k or "shed" in k},
        },
        "redis": {"used_memory_before": base_redis[0], "peak_used_memory": peak("redis_used_memory"),
                  "peak_clients": peak("redis_clients")},
        "kafka_consumer_lag": {"before": lag_before, "after": lag_after},
        "postgres_connections": "NOT APPLICABLE — ws-gateway has no PostgreSQL dependency (Redis + Kafka only)",
        "samples": len(rows),
    }
    s = json.dumps(out, indent=2, default=str)
    if a.out:
        open(a.out, "w").write(s)
    print(s)


if __name__ == "__main__":
    main()
