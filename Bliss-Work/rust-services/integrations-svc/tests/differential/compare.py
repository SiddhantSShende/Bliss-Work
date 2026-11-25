"""Diff two driver transcripts (legacy vs Rust). Every difference is either fixed in the Rust code
or listed in ACCEPTED with a written reason; anything else fails the run."""
from __future__ import annotations

import json
import re
import sys

# (scenario, step-name-regex, json-path-regex, reason). Keep this list SHORT and justified.
ACCEPTED: list[tuple[str, str, str, str]] = [
    ("disconnect", "garbage_id", r".*",
     "D-I1: a non-UUID connection id reaches Postgres as a bad bind parameter in the legacy and surfaces as an "
     "unhandled 500 (which also bypasses the security-header middleware). Rust answers the intended 404 "
     "'connection not found'. A 500 for garbage input is a legacy defect; no caller depends on it."),
    ("http_edges", "delete_app_credentials_collection", r".*",
     "D-I1: DELETE on the bare app-credentials path is a disconnect with id 'app-credentials' in the legacy "
     "(unhandled 500). Rust gives the same route semantics with the 404 of D-I1."),
    ("http_edges", "healthz|readyz", r"\.headers\.retry-after",
     "D-I2: slowapi (headers_enabled) stamps Retry-After on SUCCESS responses; no client reads it on 2xx. Rust emits "
     "X-RateLimit-* and sends Retry-After only on 429 (bucket compatibility is D-06)."),
    ("http_edges", "bad_content_length", r"\.(body|headers\.content-type)",
     "D-I5: a syntactically invalid Content-Length is rejected by the HTTP server layer (uvicorn answers a text/plain "
     "'Invalid HTTP request received.' body, hyper an empty body); both answer 400. No application contract."),
    ("infra", "phases", r"infra\.redis_outage\.(healthz|readyz)",
     "D-I4: with Redis down the legacy's slowapi storage error is not swallowed for undecorated routes, so /healthz "
     "and /readyz answer 500 (liveness/readiness probes fail for a dependency the service does not need to serve). "
     "Rust fails open like its peers and keeps answering 200. Improvement, intentional."),
]


def deep_diff(a, b, path=""):
    if type(a) is not type(b):
        yield path, a, b
        return
    if isinstance(a, dict):
        for key in sorted(set(a) | set(b)):
            if key not in a:
                yield f"{path}.{key}", "<absent>", b[key]
            elif key not in b:
                yield f"{path}.{key}", a[key], "<absent>"
            else:
                yield from deep_diff(a[key], b[key], f"{path}.{key}")
    elif isinstance(a, list):
        if len(a) != len(b):
            yield f"{path}[len]", len(a), len(b)
        for i, (x, y) in enumerate(zip(a, b)):
            yield from deep_diff(x, y, f"{path}[{i}]")
    elif a != b:
        yield path, a, b


def accepted(scenario, step, path):
    for sc, st, pa, reason in ACCEPTED:
        if sc == scenario and re.fullmatch(st, step or "") and re.fullmatch(pa, path):
            return reason
    return None


def main(legacy_path, rust_path, report_path):
    legacy = {s["scenario"]: s for s in json.load(open(legacy_path))}
    rust = {s["scenario"]: s for s in json.load(open(rust_path))}
    totals = {"scenarios": 0, "steps": 0, "identical_steps": 0, "accepted": 0, "unexpected": 0, "db_sections_compared": 0}
    report = []
    for name in legacy:
        totals["scenarios"] += 1
        if name not in rust:
            report.append({"scenario": name, "error": "missing in rust"})
            totals["unexpected"] += 1
            continue
        a, b = legacy[name], rust[name]
        # steps
        steps_a, steps_b = a.get("steps", []), b.get("steps", [])
        if len(steps_a) != len(steps_b):
            report.append({"scenario": name, "error": f"step count {len(steps_a)} != {len(steps_b)}"})
            totals["unexpected"] += 1
        for sa, sb in zip(steps_a, steps_b):
            totals["steps"] += 1
            label = sa.get("step") or next(iter(sa))
            diffs = list(deep_diff(sa, sb))
            if not diffs:
                totals["identical_steps"] += 1
                continue
            for path, x, y in diffs:
                reason = accepted(name, label, path)
                if reason:
                    totals["accepted"] += 1
                    report.append({"scenario": name, "step": label, "path": path, "legacy": x, "rust": y, "accepted": reason})
                else:
                    totals["unexpected"] += 1
                    report.append({"scenario": name, "step": label, "path": path, "legacy": x, "rust": y})
        for section in ("provider_log", "db", "events"):
            if section in a or section in b:
                totals["db_sections_compared"] += 1
                for path, x, y in deep_diff(a.get(section), b.get(section), section):
                    reason = accepted(name, section, path)
                    entry = {"scenario": name, "section": section, "path": path, "legacy": x, "rust": y}
                    if reason:
                        entry["accepted"] = reason
                        totals["accepted"] += 1
                    else:
                        totals["unexpected"] += 1
                    report.append(entry)
    # Infrastructure-failure phases (Kafka/Redis outage, graceful shutdown), when both ran.
    import os
    lp, rp = legacy_path.replace(".json", ".phases.json"), rust_path.replace(".json", ".phases.json")
    if os.path.exists(lp) and os.path.exists(rp):
        totals["scenarios"] += 1
        for path, x, y in deep_diff(json.load(open(lp)), json.load(open(rp)), "infra"):
            reason = accepted("infra", "phases", path)
            entry = {"scenario": "infra_failures", "path": path, "legacy": x, "rust": y}
            if reason:
                entry["accepted"] = reason
                totals["accepted"] += 1
            else:
                totals["unexpected"] += 1
            report.append(entry)
    json.dump({"totals": totals, "differences": report}, open(report_path, "w"), indent=1, default=str)
    print(json.dumps(totals))
    for entry in report:
        if "accepted" not in entry:
            print(json.dumps(entry, default=str)[:600])
    return 1 if totals["unexpected"] else 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:4]))
