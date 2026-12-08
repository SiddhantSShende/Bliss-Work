#!/usr/bin/env python3
"""Outbox failure injection with LIVE worker processes against REAL PostgreSQL and REAL Kafka, on a Docker --internal network.

Runs the real task-svc OutboxPoller (offline wheelhouse environment) in separate OS processes. Faults are injected from outside with
docker stop/start/restart/kill. Correctness is verified from the Kafka topic itself (not from the worker's own counters).

usage: outbox-chaos.py [kafka_restart pg_restart worker_kill pg_connection_exhaustion pool_exhaustion_inprocess ack_ambiguity
       sigterm_mid_batch_healthy sigterm_broker_paused delayed_delivery_short delayed_delivery_long]
Nothing here touches production: it creates and removes its own network and containers (prefix `chaos-`).
"""
import json
import os
import subprocess
import sys
import time
import uuid

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import chaos_dsn_guard  # noqa: E402
SVC = os.path.dirname(HERE)
REPO = os.path.abspath(os.path.join(SVC, "../.."))
WH = os.path.expanduser(os.environ.get("TASK_SVC_WHEELHOUSE", "~/.cache/bliss-wheelhouse/task-svc-cp313-linux-amd64"))
IMG = "python:3.13-slim@sha256:2b7445fb71ca9cb15e9aab053fe8cb3162796f8e1d92ada12a49c766a811bc1e"
ID = uuid.uuid4().hex[:6]
SVC = os.environ.get("CHAOS_SVC")   # billing | sticky | integrations: drive THAT service's real poller instead of task-svc's
PROXY = bool(os.environ.get("CHAOS_PROXY"))
PX = f"chaos-proxy-{uuid.uuid4().hex[:6]}"
NET, PG, KF, TB = f"chaos-net-{ID}", f"chaos-pg-{ID}", f"chaos-kafka-{ID}", f"chaos-tb-{ID}"
OWNER = f"postgresql://postgres:t@{PG}:5432/t"
APP = OWNER if os.environ.get("CHAOS_SVC") else f"postgresql://task_app:app-pw@{PG}:5432/t"


def sh(*a, timeout=120, check=False):
    r = subprocess.run(a, capture_output=True, text=True, timeout=timeout)
    if check and r.returncode:
        raise RuntimeError(f"{a}: {r.stderr[-400:]}")
    return r


SITE = os.path.expanduser(f"~/.cache/bliss-svc-site/{SVC}-svc-cp313") if SVC else None
PYBIN = "python" if SVC else "/tmp/venv/bin/python"
WSCRIPT = "chaos_worker_svc.py" if SVC else "chaos_worker.py"


def base_env():
    if not SVC:
        return {}
    shared = ":".join(f"/src/services/shared/{d}" for d in os.listdir(os.path.join(REPO, "services/shared")) if os.path.exists(os.path.join(REPO, "services/shared", d, "pyproject.toml")))
    return {"CHAOS_SVC": SVC, "DB": OWNER, "PYTHONPATH": f"/src/services/{SVC}-svc:{shared}:/site", "PYTHONDONTWRITEBYTECODE": "1"}


def tb(*cmd, detach=False, timeout=120, env=None):
    env = {"CHAOS_ALLOWED_DB_HOST": PG, **base_env(), **(env or {})}   # the ONLY database the in-container workers may touch
    a = ["docker", "exec"] + (["-d"] if detach else []) + [e for k, v in (env or {}).items() for e in ("-e", f"{k}={v}")] + [TB] + list(cmd)
    return sh(*a, timeout=timeout)


def mem_guard():
    avail = int([ln for ln in open("/proc/meminfo") if ln.startswith("MemAvailable")][0].split()[1]) / 1048576
    if avail < 6:
        sys.exit(f"memguard: {avail:.1f} GiB available")


def setup():
    mem_guard()
    for dsn, name in ((OWNER, "OWNER"), (APP, "APP")):   # the driver's own DSNs must pass the same guard the workers apply
        chaos_dsn_guard.check_dsn(dsn, name, {"CHAOS_ALLOWED_DB_HOST": PG})
    sh("docker", "network", "create", "--internal", NET, check=True)
    sh("docker", "run", "-d", "--name", PG, "--network", NET, "-e", "POSTGRES_PASSWORD=t", "-e", "POSTGRES_DB=t",
       "postgres:17-alpine", "-c", "max_connections=30", "-c", "superuser_reserved_connections=3", "-c", "fsync=off", check=True)
    sh("docker", "run", "-d", "--name", KF, "--network", NET, "--network-alias", ("kafka-real" if PROXY else "kafka"), "-e", "KAFKA_NODE_ID=1", "-e", "KAFKA_PROCESS_ROLES=broker,controller",
       "-e", "KAFKA_LISTENERS=PLAINTEXT://:9092,CONTROLLER://:9093", "-e", "KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://kafka:9092", "-e", "KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER",
       "-e", "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT", "-e", f"KAFKA_CONTROLLER_QUORUM_VOTERS=1@{'kafka-real' if PROXY else 'kafka'}:9093",
       "-e", "KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1", "-e", "KAFKA_AUTO_CREATE_TOPICS_ENABLE=false", "-e", "KAFKA_LOG_DIRS=/tmp/kraft",
       "apache/kafka:3.9.0", check=True)
    if PROXY:   # network-level fault injection: this container carries the broker's advertised name `kafka`
        sh("docker", "run", "-d", "--rm", "--name", PX, "--network", NET, "--network-alias", "kafka", "-v", f"{REPO}:/src:ro", IMG,
           "python", "/src/services/task-svc/scripts/chaos_tcp_proxy.py", check=True)
    sh("docker", "run", "-d", "--rm", "--name", TB, "--network", NET, "-v", f"{REPO}:/src:ro", "-v", f"{WH}:/wh:ro", *(["-v", f"{SITE}:/site:ro"] if SVC else []), "-w", "/tmp", IMG, "sleep", "3600", check=True)
    for _ in range(60):
        if sh("docker", "exec", PG, "pg_isready", "-U", "postgres", "-d", "t").returncode == 0:
            break
        time.sleep(1)
    for _ in range(90):
        if sh("docker", "exec", KF, "/opt/kafka/bin/kafka-topics.sh", "--bootstrap-server", "localhost:9092", "--list").returncode == 0:
            break
        time.sleep(2)
    sh("docker", "exec", KF, "/opt/kafka/bin/kafka-topics.sh", "--bootstrap-server", "localhost:9092", "--create", "--topic", "tasks", "--partitions", "3", check=True)
    if SVC:
        out = tb(PYBIN, f"/src/services/task-svc/scripts/{WSCRIPT}", "migrate", timeout=180)
        assert "migrated" in out.stdout, (out.stdout + out.stderr)[-800:]
        return
    inst = tb("sh", "-ec", "python -m venv /tmp/venv && . /tmp/venv/bin/activate && PIP='pip install -q --disable-pip-version-check --root-user-action=ignore --no-index --find-links /wh' && "
              "$PIP --require-hashes -r /src/services/task-svc/wheelhouse.lock.txt && cp -r /src/services/shared /tmp/shared && "
              "find /tmp/shared -type d \\( -name build -o -name '*.egg-info' -o -name __pycache__ \\) -prune -exec rm -rf {} + && "
              "for p in /tmp/shared/*/; do [ -f $p/pyproject.toml ] && $PIP --no-build-isolation --no-deps --force-reinstall $p >/dev/null; done; echo INSTALLED", timeout=300)
    assert "INSTALLED" in inst.stdout, inst.stderr[-500:]
    env = {"OWNER_DB": OWNER, "TASK_DB": APP}
    out = tb("/tmp/venv/bin/python", "/src/services/task-svc/scripts/chaos_worker.py", "migrate", env=env, timeout=120)
    assert "migrated" in out.stdout, out.stderr[-600:]
    sh("docker", "exec", PG, "psql", "-U", "postgres", "-d", "t", "-c", "GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO task_app", check=True)


def teardown():
    for c in (TB, KF, PG, PX):
        sh("docker", "rm", "-f", "-v", c)
    sh("docker", "network", "rm", NET)


def pg(sql):
    return sh("docker", "exec", PG, "psql", "-U", "postgres", "-d", "t", "-At", "-c", sql).stdout.strip()


def stats():
    r = pg("SELECT count(*) FILTER (WHERE published_at IS NOT NULL), count(*) FILTER (WHERE published_at IS NULL AND dead_lettered_at IS NULL), count(*) FILTER (WHERE dead_lettered_at IS NOT NULL), "
           "count(*) FILTER (WHERE lease_owner IS NOT NULL AND published_at IS NULL), coalesce(max(publish_attempts),0) FROM outbox").split("|")
    return dict(zip(("published", "pending", "dead", "leased_unpublished", "max_attempts"), map(int, r))) if len(r) == 5 else {}


def seed(n):
    out = tb(PYBIN, f"/src/services/task-svc/scripts/{WSCRIPT}", "seed", str(n), env={"OWNER_DB": OWNER})
    assert "seeded" in out.stdout, out.stderr[-500:]


def start_worker(name, extra_env=None):
    tb("sh", "-c", f"nohup sh -c 'echo $$ > /tmp/{name}.pid; exec {PYBIN} /src/services/task-svc/scripts/{WSCRIPT} worker' > /tmp/{name}.log 2>&1 &",
       env={"TASK_DB": APP, "KAFKA": "kafka:9092", "TASK_SVC_OUTBOX_CONCURRENT_PUBLISH": os.environ.get("TASK_SVC_OUTBOX_CONCURRENT_PUBLISH", "0"), **(extra_env or {})})
    time.sleep(1)


def kill_workers(sig="KILL"):
    tb("sh", "-c", f"for f in /tmp/*.pid; do [ -f $f ] && kill -{sig} $(cat $f) 2>/dev/null; rm -f $f; done; true")


def signal_workers(sig):
    """Signal every worker but KEEP the pid files (kill_workers removes them) so workers_alive() can keep watching."""
    tb("sh", "-c", f"for f in /tmp/*.pid; do [ -f $f ] && kill -{sig} $(cat $f) 2>/dev/null; done; true")


def workers_alive():
    """Live workers only: `kill -0` also succeeds on an exited-but-unreaped zombie (the toolbox's PID 1 is `sleep`, which never reaps),
    so a process whose /proc state is Z (or that has no /proc entry) does not count."""
    out = tb("sh", "-c", "n=0; for f in /tmp/*.pid; do [ -f $f ] || continue; p=$(cat $f); "
             "if kill -0 $p 2>/dev/null && ! grep -q '^State:.*Z' /proc/$p/status 2>/dev/null; then n=$((n+1)); fi; done; echo $n").stdout.strip()
    return int(out or 0)


def wait_for(pred, timeout, step=1.0):
    t0 = time.time()
    while time.time() - t0 < timeout:
        if pred():
            return round(time.time() - t0, 1)
        time.sleep(step)
    return None


def verify_kafka(total, per_key=None):
    res = _verify_kafka(total)
    if res["missing"]:
        time.sleep(8)
        res = _verify_kafka(total)
        res["retried_once"] = True
    return res


def _verify_kafka(total):
    """Read the real topic: every row present (>=1 time), per-key FIRST-occurrence order intact, duplicates counted."""
    out = sh("docker", "exec", KF, "/opt/kafka/bin/kafka-console-consumer.sh", "--bootstrap-server", "localhost:9092", "--topic", "tasks", "--from-beginning",
             "--timeout-ms", "10000", "--property", "print.key=true", "--property", "key.separator=|", timeout=60).stdout
    seen, first_order, dups, all_by_key = {}, {}, 0, {}
    for line in out.splitlines():
        if "|" not in line:
            continue
        k, v = line.split("|", 1)
        try:
            j = json.loads(v)
        except ValueError:
            continue
        i = j["i"]
        all_by_key.setdefault(k, []).append(j["seq"])
        if i in seen:
            dups += 1
        else:
            seen[i] = True
            first_order.setdefault(k, []).append(j["seq"])
    ordered = all(s == sorted(s) and s == list(range(len(s))) for s in first_order.values())
    return {"distinct_rows_in_kafka": len(seen), "expected": total, "missing": total - len(seen), "duplicate_deliveries": dups,
            "per_key_first_occurrence_ordered_and_gapless": ordered,
            # stricter: EVERY delivery incl. duplicates never goes backwards within a key (a stale re-delivery after a newer row would show here)
            "per_key_all_deliveries_non_decreasing": all(a == sorted(a) for a in all_by_key.values())}


def run(name, total=400):
    res = {"scenario": name, "concurrent_publish": os.environ.get("TASK_SVC_OUTBOX_CONCURRENT_PUBLISH", "0")}
    seed(total)
    return res


def kafka_restart():
    total = int(os.environ.get("CHAOS_ROWS", "400"))
    r = run("kafka_restart", total)
    r["rows"] = total
    start_worker("A")
    wait_for(lambda: stats().get("published", 0) >= 100, 60, 0.1)
    sh("docker", "stop", "-t", "2", KF)
    r["published_at_fault"] = stats()["published"]
    time.sleep(15)
    r["during_outage"] = {**stats(), "worker_alive": workers_alive() == 1}
    sh("docker", "start", KF)
    r["converged_s_after_kafka_start"] = wait_for(lambda: stats().get("pending", 1) == 0, 150)
    r["final"] = stats()
    r["worker_alive_at_end"] = workers_alive() == 1
    r["worker_log_error_lines"] = int(tb("sh", "-c", "grep -c outbox_poll_error /tmp/A.log || true").stdout.strip() or 0)
    r["kafka_end_offsets"] = sh("docker", "exec", KF, "/opt/kafka/bin/kafka-get-offsets.sh", "--bootstrap-server", "localhost:9092", "--topic", "tasks").stdout.split()
    r["worker_log_tail"] = tb("sh", "-c", "tail -c 600 /tmp/A.log").stdout
    r["kafka"] = verify_kafka(total)
    kill_workers("TERM")
    return r


def pg_restart():
    r = run("pg_restart")
    start_worker("A")
    wait_for(lambda: stats().get("published", 0) >= 60, 60)
    r["published_at_fault"] = stats()["published"]
    sh("docker", "restart", "-t", "1", PG)  # data lives in the container's anonymous volume, so it survives the restart
    r["pg_back_s"] = wait_for(lambda: sh("docker", "exec", PG, "pg_isready", "-U", "postgres", "-d", "t").returncode == 0, 60)
    r["converged_s_after_pg_back"] = wait_for(lambda: stats().get("pending", 1) == 0, 150)
    r["final"] = stats()
    r["worker_alive_at_end"] = workers_alive() == 1
    r["worker_log_error_lines"] = int(tb("sh", "-c", "grep -c outbox_poll_error /tmp/A.log || true").stdout.strip() or 0)
    r["kafka"] = verify_kafka(400)
    kill_workers("TERM")
    return r


def worker_kill():
    r = {"scenario": "worker_kill_and_replica", "concurrent_publish": os.environ.get("TASK_SVC_OUTBOX_CONCURRENT_PUBLISH", "0")}
    seed(6000)
    start_worker("A")
    start_worker("B")
    r["replicas_running"] = workers_alive()
    wait_for(lambda: stats().get("published", 0) >= 300, 60, 0.2)
    kill_workers("KILL")
    r["killed_with_pending"] = stats()
    time.sleep(2)
    start_worker("C")
    r["converged_s_after_kill"] = wait_for(lambda: stats().get("pending", 1) == 0, 150)
    r["final"] = stats()
    r["leases_stuck_after"] = stats()["leased_unpublished"]
    r["kafka"] = verify_kafka(6000)
    kill_workers("TERM")
    return r


def pg_connection_exhaustion():
    r = run("pg_connection_exhaustion", 300)
    holder = "import asyncpg,asyncio,os\nasync def main():\n cs=[]\n for _ in range(int(os.environ['N'])):\n  try:\n   cs.append(await asyncpg.connect(os.environ['DSN']))\n  except Exception as e:\n   print('limit reached:',type(e).__name__,flush=True); break\n print('held',len(cs),flush=True)\n await asyncio.sleep(int(os.environ['SECS']))\nasyncio.run(main())\n"
    tb("sh", "-c", f"cat > /tmp/holder.py <<'PY'\n{holder}PY")
    # non-superuser limit = max_connections(30) - reserved(3) = 27; hold 27 so the worker cannot connect at all
    tb("sh", "-c", "nohup /tmp/venv/bin/python /tmp/holder.py > /tmp/holder.log 2>&1 &", env={"DSN": APP.replace("postgresql://", "postgresql://"), "N": "40", "SECS": "40"})
    time.sleep(4)
    r["held"] = tb("sh", "-c", "cat /tmp/holder.log").stdout.strip()
    r["pg_connections_during"] = pg("SELECT count(*) FROM pg_stat_activity WHERE datname='t'")
    start_worker("A")
    time.sleep(20)
    r["during_exhaustion"] = {**stats(), "worker_alive": workers_alive() == 1, "pg_connections": pg("SELECT count(*) FROM pg_stat_activity WHERE datname='t'")}
    r["error_lines_during"] = int(tb("sh", "-c", "grep -c outbox_poll_error /tmp/A.log || true").stdout.strip() or 0)
    r["recovered_s_after_holder_released"] = wait_for(lambda: stats().get("pending", 1) == 0, 120)
    r["final"] = stats()
    r["pg_connections_after"] = pg("SELECT count(*) FROM pg_stat_activity WHERE datname='t'")
    r["kafka"] = verify_kafka(300)
    kill_workers("TERM")
    return r


def log_events(name):
    out = tb("sh", "-c", f"grep -h '^{{' /tmp/{name}.log 2>/dev/null || true").stdout
    ev = []
    for line in out.splitlines():
        try:
            ev.append(json.loads(line))
        except ValueError:
            pass
    return ev


def err_lines(name):
    return int(tb("sh", "-c", f"grep -c outbox_poll_error /tmp/{name}.log || true").stdout.strip() or 0)


def worker_pool_exhaustion_inprocess():
    """The worker's OWN SQLAlchemy pool (5+5) is fully checked out by other code in the same process for 40 s (pool_timeout is 30 s)."""
    r = run("pool_exhaustion_inprocess", 3000)
    r["rows"] = 3000
    start_worker("A", {"CHAOS_POOL_HOG_S": "40", "CHAOS_POOL_HOG_DELAY": "1.0"})
    wait_for(lambda: any(e.get("injected") == "pool_exhausted" for e in log_events("A")), 150, 0.5)
    r["at_exhaustion"] = stats()
    time.sleep(20)
    r["mid_exhaustion"] = {**stats(), "worker_alive": workers_alive() == 1, "pg_connections": pg("SELECT count(*) FROM pg_stat_activity WHERE datname='t'")}
    wait_for(lambda: any(e.get("injected") == "pool_released" for e in log_events("A")), 60, 0.5)
    r["at_release"] = stats()
    r["error_lines_total"] = err_lines("A")
    r["converged_s_after_release"] = wait_for(lambda: stats().get("pending", 1) == 0 and stats().get("leased_unpublished", 1) == 0, 150)
    r["final"] = stats()
    r["worker_alive_at_end"] = workers_alive() == 1
    r["injection_events"] = [e for e in log_events("A") if "injected" in e]
    r["worker_log_error_tail"] = tb("sh", "-c", "grep -h -o 'outbox_poll_error[^}]*' /tmp/A.log | cut -c1-200 | tail -3").stdout
    r["kafka"] = verify_kafka(3000)
    kill_workers("TERM")
    return r


def ack_ambiguity():
    """The broker WRITES a record but the worker is told the send failed (3 batches). Real broker, real PG; fault injected at the sender seam."""
    r = run("ack_ambiguity", 600)
    r["rows"] = 600
    start_worker("A", {"CHAOS_ACK_LOSS_BATCHES": "3"})
    r["converged_s"] = wait_for(lambda: stats().get("pending", 1) == 0 and stats().get("leased_unpublished", 1) == 0, 150)
    r["final"] = stats()
    r["injection_events"] = [e for e in log_events("A") if "injected" in e]
    r["error_lines"] = err_lines("A")
    r["kafka"] = verify_kafka(600)
    kill_workers("TERM")
    return r


def sigterm_mid_batch_healthy():
    r = run("sigterm_mid_batch_healthy", 6000)
    r["rows"] = 6000
    start_worker("A")
    wait_for(lambda: stats().get("published", 0) >= 300, 60, 0.1)
    signal_workers("TERM")       # SIGTERM, not KILL: the worker's own stop path runs
    r["exit_s"] = wait_for(lambda: workers_alive() == 0, 30, 0.1)
    time.sleep(0.5)
    r["at_exit"] = stats()
    r["log_events"] = log_events("A")
    r["exit_clean_logged"] = any(e.get("event") == "worker_stopped" for e in r["log_events"])
    start_worker("B")
    r["converged_s_after_replacement_start"] = wait_for(lambda: stats().get("pending", 1) == 0 and stats().get("leased_unpublished", 1) == 0, 150)
    r["final"] = stats()
    r["kafka"] = verify_kafka(6000)
    kill_workers("TERM")
    return r


def sigterm_broker_paused():
    """SIGTERM while a batch is genuinely in flight: the broker is frozen (docker pause), so send_and_wait cannot complete."""
    r = run("sigterm_broker_paused", 1000)
    r["rows"] = 1000
    start_worker("A")
    wait_for(lambda: stats().get("published", 0) >= 100, 60, 0.1)
    try:
        sh("docker", "pause", KF)
        r["in_flight"] = wait_for(lambda: stats().get("leased_unpublished", 0) > 0, 30, 0.2)
        r["at_sigterm"] = stats()
        signal_workers("TERM")
        r["exit_s_while_broker_frozen"] = wait_for(lambda: workers_alive() == 0, 45, 0.5)
        r["worker_still_alive_after_45s"] = workers_alive() == 1
        if r["worker_still_alive_after_45s"]:
            kill_workers("KILL")      # what `docker stop` does after its grace period
            r["killed_with_KILL_like_docker_stop"] = True
        r["log_events"] = log_events("A")
        r["at_unfreeze"] = stats()
    finally:
        sh("docker", "unpause", KF)
    start_worker("B")
    r["converged_s_after_replacement_start"] = wait_for(lambda: stats().get("pending", 1) == 0 and stats().get("leased_unpublished", 1) == 0, 200)
    r["final"] = stats()
    r["kafka"] = verify_kafka(1000)
    kill_workers("TERM")
    return r


def _delayed(pause_s, replicas, rows, label):
    r = run(label, rows)
    r["rows"] = rows
    r["pause_s"] = pause_s
    r["replicas"] = replicas
    for n in "AB"[:replicas]:
        start_worker(n)
    wait_for(lambda: stats().get("published", 0) >= 200, 60, 0.1)
    samples = []
    try:
        sh("docker", "pause", KF)
        t0 = time.time()
        r["at_pause"] = stats()
        while time.time() - t0 < pause_s:
            time.sleep(min(10, pause_s - (time.time() - t0)) if pause_s - (time.time() - t0) > 0 else 0)
            samples.append({"t": round(time.time() - t0, 1), **stats(), "workers_alive": workers_alive(),
                            "lease_left_s": pg("SELECT round(max(extract(epoch from lease_until - now()))::numeric,1) FROM outbox WHERE lease_owner IS NOT NULL AND published_at IS NULL")})
    finally:
        sh("docker", "unpause", KF)
    r["during_pause"] = samples
    r["converged_s_after_unpause"] = wait_for(lambda: stats().get("pending", 1) == 0 and stats().get("leased_unpublished", 1) == 0, 200)
    r["final"] = stats()
    r["workers_alive_at_end"] = workers_alive()
    r["error_lines"] = {n: err_lines(n) for n in "AB"[:replicas]}
    r["kafka"] = verify_kafka(rows)
    kill_workers("TERM")
    return r


def delayed_delivery_short():
    """Acks delayed 15 s (< 30 s lease, < producer request timeout): no failure expected."""
    return _delayed(15, 1, 2000, "delayed_delivery_15s")


def delayed_delivery_long():
    """Acks delayed 50 s (> 30 s lease and > 40 s producer request timeout), two replicas: exercises timeout + lease expiry + drain lock."""
    return _delayed(50, 2, 2000, "delayed_delivery_50s_2_replicas")



def ack_loss_network():
    """NETWORK-LEVEL ack loss: via the TCP proxy the broker receives and WRITES a produce request but the acknowledgement never
    reaches the worker (real aiokafka request-timeout path). Expect: the batch is retried after the timeout, nothing lost, the
    written-but-unacknowledged rows are republished (duplicates), per-key first-occurrence order intact, no stuck lease."""
    assert PROXY, "run with CHAOS_PROXY=1"
    total = 400
    r = run("ack_loss_network", total)
    r["rows"] = total
    start_worker("A")
    wait_for(lambda: stats().get("published", 0) >= 100, 60, 0.1)
    sh("docker", "exec", PX, "touch", "/tmp/drop")            # responses from the broker now vanish
    t0 = time.time()
    r["leased_during_loss"] = wait_for(lambda: stats().get("leased_unpublished", 0) > 0, 30, 0.2)
    time.sleep(50)    # longer than the producer request timeout (40 s); no probing through the broker while its responses are dropped
    r["during_loss"] = stats()
    r["worker_log_tail_during_loss"] = tb("sh", "-c", "tail -c 600 /tmp/A.log").stdout
    sh("docker", "exec", PX, "rm", "-f", "/tmp/drop")          # the network heals; the worker's request times out and is retried
    r["converged_s_after_heal"] = wait_for(lambda: stats().get("pending", 1) == 0 and stats().get("leased_unpublished", 1) == 0, 150)
    r["total_s_from_loss"] = round(time.time() - t0, 1)
    r["final"] = stats()
    r["error_lines"] = err_lines("A")
    r["kafka"] = verify_kafka(total)
    kill_workers("TERM")
    return r


def frozen_broker_renewal_and_shutdown():
    """Frozen broker (docker pause) for the SERVICE's real poller: (1) the in-flight batch's lease must stay alive past the 30 s lease
    (renewal) while publishing is blocked; (2) SIGTERM while blocked must exit within a bound and leave no lease; (3) the replacement
    recovers everything after the broker thaws: nothing lost, per-key first-occurrence order intact, duplicates only for rows the
    frozen worker had written but not acknowledged."""
    total = 600
    r = run("frozen_broker_renewal_and_shutdown", total)
    r["rows"] = total
    r["svc"] = SVC or "task-svc"
    start_worker("A")
    wait_for(lambda: stats().get("published", 0) >= 100, 60, 0.1)
    samples = []
    try:
        sh("docker", "pause", KF)
        r["in_flight"] = wait_for(lambda: stats().get("leased_unpublished", 0) > 0, 30, 0.2)
        r["at_freeze"] = stats()
        t0 = time.time()
        for _ in range(4):
            time.sleep(10)
            samples.append({"t": round(time.time() - t0, 1), "leased_unpublished": stats()["leased_unpublished"],
                            "lease_left_s": pg("SELECT round(max(extract(epoch from lease_until - now()))::numeric,1) FROM outbox WHERE lease_owner IS NOT NULL AND published_at IS NULL")})
        r["during_freeze"] = samples            # t=40 s is past the 30 s lease: only renewal keeps it > 0
        signal_workers("TERM")
        r["exit_s_while_frozen"] = wait_for(lambda: workers_alive() == 0, 30, 0.25)
        r["leased_after_exit"] = stats()["leased_unpublished"]
        if workers_alive():
            kill_workers("KILL")
            r["needed_kill"] = True
        r["log_events"] = log_events("A")
    finally:
        sh("docker", "unpause", KF)
    start_worker("B")
    r["converged_s_after_replacement"] = wait_for(lambda: stats().get("pending", 1) == 0 and stats().get("leased_unpublished", 1) == 0, 150)
    r["final"] = stats()
    r["kafka"] = verify_kafka(total)
    kill_workers("TERM")
    return r

ALL = {"kafka_restart": kafka_restart, "pg_restart": pg_restart, "worker_kill": worker_kill, "pg_connection_exhaustion": pg_connection_exhaustion,
       "pool_exhaustion_inprocess": worker_pool_exhaustion_inprocess, "ack_ambiguity": ack_ambiguity, "sigterm_mid_batch_healthy": sigterm_mid_batch_healthy,
       "sigterm_broker_paused": sigterm_broker_paused, "delayed_delivery_short": delayed_delivery_short, "delayed_delivery_long": delayed_delivery_long, "ack_loss_network": ack_loss_network, "frozen_broker_renewal_and_shutdown": frozen_broker_renewal_and_shutdown}

if __name__ == "__main__":
    names = sys.argv[1:] or list(ALL)
    try:
        setup()
        for n in names:
            # fresh Kafka topic contents per scenario
            sh("docker", "exec", KF, "/opt/kafka/bin/kafka-topics.sh", "--bootstrap-server", "localhost:9092", "--delete", "--topic", "tasks")
            time.sleep(3)
            sh("docker", "exec", KF, "/opt/kafka/bin/kafka-topics.sh", "--bootstrap-server", "localhost:9092", "--create", "--topic", "tasks", "--partitions", "3")
            t0 = time.time()
            try:
                res = ALL[n]()
            except Exception as e:  # noqa: BLE001
                res = {"scenario": n, "error": repr(e)}
            res["wall_s"] = round(time.time() - t0, 1)
            print(json.dumps(res, indent=1), flush=True)
            kill_workers("KILL")
    finally:
        teardown()
