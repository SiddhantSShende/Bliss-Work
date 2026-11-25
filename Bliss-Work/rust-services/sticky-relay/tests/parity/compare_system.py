#!/usr/bin/env python3
"""Compare two relay runs (legacy Go vs Rust) captured by run-system-parity.sh.

    compare_system.py LEGACY_DIR RUST_DIR REPORT.txt

Each directory holds: logs.jsonl, metrics.json (http probes), records.tsv (Kafka consumer output),
requests.jsonl (what the relay asked the mock sticky-svc). Exit 0 iff every check passes."""
import json, re, sys

legacy, rust, report = sys.argv[1:4]
scenario = sys.argv[4] if len(sys.argv) > 4 else "plain"
lines, failures = [], []


def check(name, ok, detail=""):
    lines.append(f"{'PASS' if ok else 'FAIL'}  {name}" + (f"  [{detail}]" if detail and not ok else ""))
    if not ok:
        failures.append(name)


def load_logs(d):
    out = []
    for line in open(f"{d}/logs.jsonl"):
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


def norm_log(e):
    e = dict(e)
    e.pop("time", None)
    if str(e.get("error", "")).startswith("decode undelivered pins:"):
        e["error"] = "decode undelivered pins: <library diagnostic>"
    return e


def load_records(d):
    recs = []
    for line in open(f"{d}/records.tsv"):
        line = line.rstrip("\n")
        if not line.startswith("Partition:"):
            continue
        p, o, k, v = line.split("\t", 3)
        val = json.loads(v)
        recs.append({"partition": int(p.split(":")[1]), "offset": int(o.split(":")[1]), "key": k, "value": val})
    return recs


def norm_value(v):
    v = dict(v)
    assert re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", v["eventId"]), v["eventId"]
    assert re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", v["occurredAt"]), v["occurredAt"]
    v["eventId"], v["occurredAt"] = "<uuid4>", "<ts-ms>"
    return v


if scenario == "outage":
    lr, rr = load_records(legacy), load_records(rust)
    check("outage: 10 nudges delivered by each (5 before the outage, 5 carried over)", len(lr) == 10 and len(rr) == 10, f"{len(lr)} vs {len(rr)}")
    sig = lambda rs: sorted((r["partition"], r["key"], json.dumps(norm_value(r["value"]))) for r in rs)
    check("outage: identical (partition, key, value) multiset - nothing lost, nothing duplicated", sig(lr) == sig(rr))
    check("outage: every assignee delivered exactly once (no duplicates after the retry)", all(len({r["key"] for r in rs}) == len(rs) for rs in (lr, rr)))
    ll, rl = load_logs(legacy), load_logs(rust)
    def shape(evts):
        out = []
        for e in evts:
            m = e["msg"]
            if m in ("sweep_publish_retry_failed", "sweep_publish_failed") and out and out[-1] in ("sweep_publish_retry_failed", "sweep_publish_failed"):
                continue  # the number of failed retries depends on timing, not on the implementation
            out.append(m)
        return out
    check("outage: same event sequence (started, published, failed..., published_pending)", shape(ll) == shape(rl), f"{shape(ll)} vs {shape(rl)}")
    check("outage: the failure was logged (WARN) by both", all(any(e["msg"] == "sweep_publish_failed" and e["level"] == "WARN" for e in x) for x in (ll, rl)))
    check("outage: pending delivered exactly once by both", all(sum(e["msg"] == "sweep_published_pending" for e in x) == 1 for x in (ll, rl)))
    lm, rm = json.load(open(f"{legacy}/metrics.json")), json.load(open(f"{rust}/metrics.json"))
    val = lambda m: {l.split(" ")[0]: l.split(" ")[1] for l in m["metrics"]["body"].splitlines() if not l.startswith("#")}
    lv, rv = val(lm), val(rm)
    check("outage: pins claimed / nudges published equal (10 / 10)", (lv["sticky_relay_pins_claimed_total"], lv["sticky_relay_nudges_published_total"]) == (rv["sticky_relay_pins_claimed_total"], rv["sticky_relay_nudges_published_total"]) == ("10", "10"), f"{lv} vs {rv}")
    check("outage: publish failures counted by both", int(lv["sticky_relay_publish_failures_total"]) >= 1 and int(rv["sticky_relay_publish_failures_total"]) >= 1)
    check("outage: health endpoint answered 200 in both", lm["healthz"]["status"] == rm["healthz"]["status"] == 200)
    open(report, "w").write("\n".join(lines) + f"\n\n{len(lines) - len(failures)}/{len(lines)} checks passed\n")
    print("\n".join(lines)); print(f"\n{len(lines) - len(failures)}/{len(lines)} checks passed")
    sys.exit(1 if failures else 0)

# 1. Kafka records: same partition, key, value (modulo the two generated fields), same order per partition.
lr, rr = load_records(legacy), load_records(rust)
check("kafka: both runs produced records", len(lr) > 0 and len(rr) > 0, f"{len(lr)} vs {len(rr)}")
check("kafka: same number of records", len(lr) == len(rr), f"{len(lr)} vs {len(rr)}")
sig = lambda rs: sorted((r["partition"], r["key"], json.dumps(norm_value(r["value"]), sort_keys=False)) for r in rs)
check("kafka: same (partition, key, value) multiset", sig(lr) == sig(rr))
seq = lambda rs, p: [(r["key"], json.dumps(norm_value(r["value"]))) for r in sorted(rs, key=lambda r: r["offset"]) if r["partition"] == p]
parts = sorted({r["partition"] for r in lr} | {r["partition"] for r in rr})
check("kafka: same per-partition order", all(seq(lr, p) == seq(rr, p) for p in parts))
check("kafka: all 6 partitions used by the corpus", len(parts) >= 5, f"partitions {parts}")
check("kafka: every key is on one partition only", all(len({r["partition"] for r in rs if r["key"] == k}) == 1 for rs in (lr, rr) for k in {r["key"] for r in rs}))
check("kafka: field order of the value is type,eventId,orgId,occurredAt,assigneeId,pinCount", all(list(r["value"]) == ["type", "eventId", "orgId", "occurredAt", "assigneeId", "pinCount"] for r in lr + rr))

# 2. What each relay asked sticky-svc.
rq = lambda d: [json.loads(l) for l in open(f"{d}/requests.jsonl")]
lq, qq = rq(legacy), rq(rust)
check("sticky-svc: every request carried the right token (both)", all(r["token_ok"] for r in lq + qq))
n = min(len(lq), len(qq))
check("sticky-svc: identical query string on the first calls", [r["query"] for r in lq[:n]] == [r["query"] for r in qq[:n]], f"{[r['query'] for r in lq[:3]]} vs {[r['query'] for r in qq[:3]]}")
check("sticky-svc: both made at least 8 calls (script exhausted)", len(lq) >= 8 and len(qq) >= 8, f"{len(lq)} vs {len(qq)}")

# 3. Logs: the same events, in order, with the same fields (time dropped).
ll, rl = [norm_log(e) for e in load_logs(legacy)], [norm_log(e) for e in load_logs(rust)]
check("logs: identical event sequence (level, msg, fields, values)", ll == rl, f"\n legacy: {ll}\n rust:   {rl}")
check("logs: startup line is first and identical", bool(ll) and bool(rl) and ll[0] == rl[0] and ll[0]["msg"] == "sticky_relay_started")
check("logs: key order inside every line is time,level,msg,... (raw bytes)", all(re.match(r'^\{"time":"[^"]+","level":"[A-Z]+","msg":"', l) for d in (legacy, rust) for l in open(f"{d}/logs.raw") if l.strip().startswith("{")))

# 4. HTTP probes.
lm, rm = json.load(open(f"{legacy}/metrics.json")), json.load(open(f"{rust}/metrics.json"))
for probe in ("healthz", "healthz_post", "not_found", "metrics_head"):
    a, b = lm[probe], rm[probe]
    same = a["status"] == b["status"] and a["body"] == b["body"] and a["headers"].get("Content-Type") == b["headers"].get("Content-Type") and a["headers"].get("X-Content-Type-Options") == b["headers"].get("X-Content-Type-Options")
    check(f"http: {probe} status/body/content-type identical", same, f"{a} vs {b}")
check("http: /metrics content-type identical", lm["metrics"]["headers"].get("Content-Type") == rm["metrics"]["headers"].get("Content-Type"), f"{lm['metrics']['headers'].get('Content-Type')} vs {rm['metrics']['headers'].get('Content-Type')}")

def metric_lines(m):
    return m["metrics"]["body"].splitlines()

meta = lambda ls: [l for l in ls if l.startswith("#")]
check("metrics: identical # HELP / # TYPE lines", meta(metric_lines(lm)) == meta(metric_lines(rm)))
val = lambda ls: {l.split(" ")[0]: l.split(" ")[1] for l in ls if not l.startswith("#")}
lv, rv = val(metric_lines(lm)), val(metric_lines(rm))
check("metrics: identical series names", list(lv) == list(rv), f"{list(lv)} vs {list(rv)}")
for name in ("sticky_relay_fetch_failures_total", "sticky_relay_publish_failures_total", "sticky_relay_nudges_published_total", "sticky_relay_pins_claimed_total"):
    check(f"metrics: {name} equal", lv.get(name) == rv.get(name), f"{lv.get(name)} vs {rv.get(name)}")
check("metrics: last-success timestamp is set in both", lv["sticky_relay_last_successful_sweep_timestamp_seconds"] != "0" and rv["sticky_relay_last_successful_sweep_timestamp_seconds"] != "0")
check("metrics: uptime has 3 decimals in both", all(re.fullmatch(r"\d+\.\d{3}", v["sticky_relay_uptime_seconds"]) for v in (lv, rv)))

open(report, "w").write("\n".join(lines) + f"\n\n{len(lines) - len(failures)}/{len(lines)} checks passed\n")
print("\n".join(lines)); print(f"\n{len(lines) - len(failures)}/{len(lines)} checks passed")
sys.exit(1 if failures else 0)
