#!/usr/bin/env python3
"""What the REAL legacy Go sticky-relay (internal/config) does with each environment value.

The relay logs `sticky_relay_started` with the parsed sweep_interval / stale_after / batch_limit /
dry_run, so running the real binary under many values gives ground truth for Go's lenient parsing
(strconv.Atoi, n > 0 else default). Each case is a throwaway, network-less container.

    gen_go_matrix.py OUT.json
"""
import json, subprocess, sys, time, uuid
from concurrent.futures import ThreadPoolExecutor

IMAGE = "task-board/sticky-relay:63ecf26b"
SECS = ["60", "5", "1", "0", "-3", "abc", "", "1.5", " 5", "5 ", "+5", "5_0", "007", "00", "1e3", "٣", "99999999", "9223372036", "0x10", "-0", "12abc"]
BATCH = ["100", "500", "501", "0", "-1", "abc", "", "1000000", "+7", "007", "7 ", " 7", "9223372036854775807", "9223372036854775808", "-9223372036854775809", "1_0"]
DRY = ["true", "True", "TRUE", "false", "1", "yes", "", " true", "true ", "t"]
LEVELS = ["debug", "DEBUG", "info", "INFO", "warn", "WARN", "warning", "error", "ERROR", "trace", "", "INFO+2", "info-1", "bogus", "Debug", " info"]


def run(env: dict):
    name = "cfgprobe-" + uuid.uuid4().hex[:10]
    base = {"STICKY_INTERNAL_TOKEN": "t", "KAFKA_BROKERS": "127.0.0.1:1", "METRICS_PORT": "8010"}
    args = ["docker", "run", "-d", "--name", name, "--network", "none", "--memory", "96m", "--pids-limit", "64"]
    for k, v in {**base, **env}.items():
        args += ["-e", f"{k}={v}"]
    subprocess.run(args + [IMAGE], check=True, capture_output=True)
    try:
        for _ in range(20):
            out = subprocess.run(["docker", "logs", name], capture_output=True, text=True).stdout
            if out.strip() or subprocess.run(["docker", "inspect", "-f", "{{.State.Running}}", name], capture_output=True, text=True).stdout.strip() == "false":
                break
            time.sleep(0.25)
        time.sleep(0.2)
        out = subprocess.run(["docker", "logs", name], capture_output=True, text=True).stdout
    finally:
        subprocess.run(["docker", "rm", "-f", name], capture_output=True)
    for line in out.splitlines():
        try:
            j = json.loads(line)
        except ValueError:
            continue
        if j.get("msg") == "sticky_relay_started":
            return {"started": True, "sweep_interval": j["sweep_interval"], "stale_after": j["stale_after"], "batch_limit": j["batch_limit"], "dry_run": j["dry_run"]}
    return {"started": False, "output": out.strip()[:300]}


jobs = []
for v in SECS:
    jobs.append(("SWEEP_INTERVAL_S", v)); jobs.append(("STALE_AFTER_S", v))
jobs += [("SWEEP_BATCH_LIMIT", v) for v in BATCH] + [("DRY_RUN", v) for v in DRY] + [("LOG_LEVEL", v) for v in LEVELS]
jobs.append(("__defaults__", ""))

def work(j):
    k, v = j
    return {"var": k, "input": v, **run({} if k == "__defaults__" else {k: v})}

with ThreadPoolExecutor(6) as ex:
    results = list(ex.map(work, jobs))
json.dump(results, open(sys.argv[1], "w"), indent=1, ensure_ascii=True)
print(len(results), "cases;", sum(r["started"] for r in results), "started")
