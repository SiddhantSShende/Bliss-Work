#!/usr/bin/env python3
"""Resource-policy guard for the production compose files and deploy tooling.

Policy (2026-11-25): the VM is the resource boundary. No per-service CPU/memory caps in any
compose overlay, except doc-converter, an untrusted-document sandbox whose limits are security
controls. Application-level safeguards must remain. This exists so removed limits cannot quietly
come back, and so the safeguards cannot quietly go.

    python3 scripts/check-resource-policy.py                 # full check (needs `docker compose`)
    python3 scripts/check-resource-policy.py --no-compose    # static checks only
    python3 scripts/check-resource-policy.py --extra-compose FILE    # overlay appended to every set
    python3 scripts/check-resource-policy.py --scan-extra FILE       # extra file for the flag scan

It needs NO secrets: required `${VAR:?}` variables are given throwaway values in a temp env file
(compose never starts anything for `config`). Exit status: 0 = all pass, 1 = a check failed,
2 = could not run (e.g. compose unavailable).
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]          # .../Bliss-Work
REPO = ROOT.parent                                  # monorepo root (holds .github/)

# doc-converter's limits are a security control (untrusted-input sandbox), not a capacity guess.
SANDBOX = "doc-converter"
SANDBOX_LIMITS = {"cpus": 2.0, "memory": 1280 * 1024 * 1024, "pids": 256}

# Overlay sets, each laid over docker-compose.prod.yml (the deploy uses prod + extmail + rust.d/*).
OVERLAY_SETS = {
    "deploy (prod + extmail + rust.d/*)": ["docker-compose.extmail.yml"] + sorted(
        str(p.relative_to(ROOT)) for p in (ROOT / "docker-compose.rust.d").glob("*.yml")
    ),
    "deploy + registry": ["docker-compose.extmail.yml", "docker-compose.registry.yml"],
    "prod + recording": ["docker-compose.recording.yml"],
    "prod + crossregion": ["docker-compose.crossregion.yml"],
    "prod + billing-staging": ["docker-compose.billing-staging.yml"],
}

# Flags that impose a CPU/memory/pid ceiling when they appear in deploy tooling.
# (`--memory-reservation` is a soft memory.low floor, not a ceiling, and is allowed.)
FORBIDDEN = re.compile(
    r"(--memory(?:-swap)?[ =]|--cpus[ =]|--cpu-(?:quota|shares|period)\b|--pids-limit\b|"
    r"\bmem_limit\b|\bmemswap_limit\b|\bcpu_quota\b|\bMemoryMax\b|\bMemoryHigh\b|\bCPUQuota\b|"
    r"\bTasksMax\b|\bGOMEMLIMIT\b)"
)
SCAN_PATHS = [  # deploy/pipeline tooling (NOT test harnesses, which sandbox throwaway containers)
    ROOT / "Makefile", ROOT / "Makefile.release", ROOT / "Jenkinsfile",
    ROOT / "scripts", ROOT / "infra" / "deploy", ROOT / "infra" / "systemd", ROOT / "infra" / "host",
    REPO / ".github" / "workflows",
]
SKIP_FILES = {"check-resource-policy.py"}

results: list[tuple[bool, str]] = []


def check(ok: bool, msg: str) -> None:
    results.append((ok, msg))
    print(("  PASS  " if ok else "  FAIL  ") + msg)


def dummy_env_file() -> str:
    """Throwaway values for every `${VAR:?...}` so `compose config` can interpolate."""
    names: set[str] = set()
    for p in ROOT.glob("docker-compose*.yml"):
        names.update(re.findall(r"\$\{([A-Z][A-Z0-9_]*):\?", p.read_text()))
    for p in (ROOT / "docker-compose.rust.d").glob("*.yml"):
        names.update(re.findall(r"\$\{([A-Z][A-Z0-9_]*):\?", p.read_text()))
    f = tempfile.NamedTemporaryFile("w", suffix=".env", delete=False)
    f.write("".join(f"{n}=ci-dummy-value\n" for n in sorted(names)))
    f.close()
    return f.name


def compose_config(files: list[str], envs: list[str]) -> dict:
    cmd = ["docker", "compose"]
    for e in envs:
        cmd += ["--env-file", e]
    cmd += ["-f", "docker-compose.prod.yml"]
    for f in files:
        cmd += ["-f", f]
    cmd += ["config", "--format", "json"]
    keep = {k: v for k, v in os.environ.items()
            if k in ("PATH", "HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME") or k.startswith("DOCKER_")}
    keep.update(IMAGE_TAG="ci", REGISTRY_PREFIX="task-board")
    p = subprocess.run(cmd, cwd=ROOT, env=keep, capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError("compose config failed: " + p.stderr.strip().splitlines()[-1][:300])
    return json.loads(p.stdout)


def to_bytes(v) -> int:
    if isinstance(v, (int, float)):
        return int(v)
    m = re.fullmatch(r"(\d+(?:\.\d+)?)([kKmMgG]?)[bB]?", str(v).strip())
    if not m:
        return -1
    mult = {"": 1, "k": 1024, "m": 1024**2, "g": 1024**3}[m.group(2).lower()]
    return int(float(m.group(1)) * mult)


def limit_violations(cfg: dict) -> list[str]:
    bad = []
    for name, s in cfg.get("services", {}).items():
        lim = ((s.get("deploy") or {}).get("resources") or {}).get("limits") or {}
        if name == SANDBOX:
            continue
        if lim:
            bad.append(f"{name}: deploy.resources.limits={lim}")
        for k in ("mem_limit", "memswap_limit", "cpus", "cpu_quota", "cpu_shares", "cpuset", "pids_limit"):
            if k in s:
                bad.append(f"{name}: {k}={s[k]}")
        if "GOMEMLIMIT" in (s.get("environment") or {}):
            bad.append(f"{name}: GOMEMLIMIT set")
    return bad


OOM_ADJ_ALLOWED = {"kafka", "postgres", "redis"}   # stateful services ranked last for the OOM killer


def reservation_issues(cfg: dict) -> list[str]:
    """Reservations must be memory-only: Compose maps `reservations.cpus` to nothing at all (verified
    2026-11-26: NanoCpus=0, cpu.weight unchanged), so it only implies protection that does not exist.
    `oom_score_adj` is allowed only on the stateful services."""
    bad = []
    for name, s in cfg.get("services", {}).items():
        res = ((s.get("deploy") or {}).get("resources") or {}).get("reservations") or {}
        extra = sorted(set(res) - {"memory"})
        if extra:
            bad.append(f"{name}: reservations has {extra} (only memory is meaningful)")
        if s.get("oom_score_adj") is not None and name not in OOM_ADJ_ALLOWED:
            bad.append(f"{name}: oom_score_adj={s['oom_score_adj']} (allowed only on {sorted(OOM_ADJ_ALLOWED)})")
    return bad


def sandbox_ok(cfg: dict) -> list[str]:
    s = cfg.get("services", {}).get(SANDBOX)
    if s is None:
        return [f"{SANDBOX} service missing"]
    problems = []
    lim = ((s.get("deploy") or {}).get("resources") or {}).get("limits") or {}
    if float(lim.get("cpus", 0)) != SANDBOX_LIMITS["cpus"]:
        problems.append(f"cpus={lim.get('cpus')} (want 2)")
    if to_bytes(lim.get("memory", 0)) != SANDBOX_LIMITS["memory"]:
        problems.append(f"memory={lim.get('memory')} (want 1280M)")
    if int(lim.get("pids", 0)) != SANDBOX_LIMITS["pids"]:
        problems.append(f"pids={lim.get('pids')} (want 256)")
    if not s.get("read_only"):
        problems.append("read_only is not true")
    if "ALL" not in (s.get("cap_drop") or []):
        problems.append("cap_drop does not include ALL")
    return problems


def flag_scan(extra: list[str]) -> list[str]:
    hits = []
    files: list[Path] = []
    for base in SCAN_PATHS:
        if base.is_file():
            files.append(base)
        elif base.is_dir():
            files += [p for p in base.rglob("*") if p.is_file() and p.suffix in (".sh", ".yml", ".yaml", ".service", ".timer", ".py", ".mk", "")
                      or p.name in ("Makefile", "Jenkinsfile")]
    files += [Path(e) for e in extra]
    for p in files:
        if p.name in SKIP_FILES or "node_modules" in p.parts:
            continue
        try:
            lines = p.read_text(errors="ignore").splitlines()
        except OSError:
            continue
        for i, line in enumerate(lines, 1):
            s = line.strip()
            if not FORBIDDEN.search(line) or s.startswith(("#", "//", "*", ";")):
                continue
            if SANDBOX in line:        # the doc-converter sandbox flags mirrored in CI
                continue
            hits.append(f"{p}:{i}: {s[:120]}")
    return hits


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--no-compose", action="store_true", help="skip `docker compose config` checks")
    ap.add_argument("--extra-compose", action="append", default=[], help="overlay appended to every set (for testing)")
    ap.add_argument("--scan-extra", action="append", default=[], help="extra file for the flag scan (for testing)")
    a = ap.parse_args()

    print("== resource-policy checks (VM is the boundary; doc-converter is the one sandbox)")
    envfile = None
    if not a.no_compose:
        envs = []
        for e in (".env.example", ".env.prod.example"):
            if (ROOT / e).is_file():
                envs.append(str(ROOT / e))
        envfile = dummy_env_file()
        envs.append(envfile)               # last, so it wins over the blank example values
        try:
            for label, files in OVERLAY_SETS.items():
                files = [f for f in files if (ROOT / f).is_file()] + a.extra_compose
                cfg = compose_config(files, envs)
                v = limit_violations(cfg)
                check(not v, f"[{label}] no CPU/memory/pid caps outside {SANDBOX}" + ("" if not v else " -> " + "; ".join(v[:4])))
                ri = reservation_issues(cfg)
                check(not ri, f"[{label}] reservations are memory-only; oom_score_adj only on stateful services" + ("" if not ri else " -> " + "; ".join(ri[:4])))
                if label.startswith("deploy (") or "recording" in label:
                    sp = sandbox_ok(cfg)
                    check(not sp, f"[{label}] {SANDBOX} keeps 2 CPU / 1280M / 256 pids, read-only, cap_drop ALL" + ("" if not sp else " -> " + "; ".join(sp)))
                if label.startswith("deploy ("):
                    svc = cfg["services"]
                    k = svc.get("kafka", {})
                    kenv = k.get("environment") or {}
                    vols = {(v.get("source"), v.get("target")) for v in k.get("volumes", [])}
                    check(kenv.get("KAFKA_LOG_DIRS") == "/var/lib/kafka/data" and ("kafkadata", "/var/lib/kafka/data") in vols
                          and bool(kenv.get("CLUSTER_ID")),
                          "kafka: KAFKA_LOG_DIRS on the kafkadata volume and CLUSTER_ID pinned (persistence)")
                    rcmd = " ".join(map(str, svc.get("redis", {}).get("command", [])))
                    check(re.search(r"--maxmemory\s+2gb\b", rcmd) is not None and "noeviction" in rcmd,
                          "redis: --maxmemory 2gb with noeviction (admission control)")
                    pcmd = " ".join(map(str, svc.get("postgres", {}).get("command", [])))
                    check("max_connections=200" in pcmd, "postgres: max_connections=200 (connection budget)")
        except (RuntimeError, FileNotFoundError, json.JSONDecodeError) as e:
            print(f"  ERROR  could not evaluate compose: {e}")
            return 2
        finally:
            if envfile:
                os.unlink(envfile)

    ex = (ROOT / ".env.prod.example").read_text() if (ROOT / ".env.prod.example").is_file() else ""
    check(re.search(r"^WS_MAX_CONNECTIONS=12000\s*$", ex, re.M) is not None, "ws-gateway: WS_MAX_CONNECTIONS=12000 (admission control)")
    otel = ROOT / "infra" / "observability" / "otel-collector.yaml"
    ot = otel.read_text() if otel.is_file() else ""
    check(re.search(r"memory_limiter:\s*\n(?:\s*#.*\n|\s*check_interval:.*\n)*\s*limit_mib:\s*\d+", ot) is not None,
          "otel-collector: memory_limiter with an absolute limit_mib (backpressure)")
    hits = flag_scan(a.scan_extra)
    check(not hits, "deploy/pipeline tooling sets no CPU/memory/pid limit flags" + ("" if not hits else " -> " + "; ".join(hits[:3])))

    failed = [m for ok, m in results if not ok]
    print(f"\n{len(results) - len(failed)} passed, {len(failed)} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
