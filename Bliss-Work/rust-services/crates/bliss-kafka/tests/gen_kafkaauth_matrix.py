#!/usr/bin/env python3
"""What the REAL legacy sticky-relay binary (which calls shared/kafkaauth.Validate before building
any client) does with each KAFKA_* environment. Each case is a throwaway, network-less container.

    gen_kafkaauth_matrix.py CA_DIR OUT.json
"""
import json, subprocess, sys, time, uuid
from concurrent.futures import ThreadPoolExecutor

IMAGE = "task-board/sticky-relay:63ecf26b"
CA_DIR, OUT = sys.argv[1], sys.argv[2]
BASE = {"STICKY_INTERNAL_TOKEN": "t", "KAFKA_BROKERS": "127.0.0.1:1", "METRICS_PORT": "8010"}


def run(env):
    name = "kauth-" + uuid.uuid4().hex[:10]
    args = ["docker", "run", "-d", "--name", name, "--network", "none", "--memory", "96m", "--pids-limit", "64", "-v", f"{CA_DIR}:/ca:ro"]
    for k, v in {**BASE, **env}.items():
        args += ["-e", f"{k}={v}"]
    subprocess.run(args + [IMAGE], check=True, capture_output=True)
    try:
        out = ""
        for _ in range(30):
            out = subprocess.run(["docker", "logs", name], capture_output=True, text=True).stdout
            if "sticky_relay_started" in out or "kafka security config invalid" in out or "config error" in out:
                break
            time.sleep(0.2)
    finally:
        subprocess.run(["docker", "rm", "-f", name], capture_output=True)
    for line in out.splitlines():
        try:
            j = json.loads(line)
        except ValueError:
            continue
        if j.get("msg") == "sticky_relay_started":
            return {"started": True}
        if j.get("msg") == "kafka security config invalid":
            return {"started": False, "error": j.get("error")}
    return {"started": None, "output": out[:300]}


cases = []
def add(**env): cases.append(env)

for p in [None, "", " ", "plaintext", "PLAINTEXT", " plaintext ", "\tPlaintext\t", "ssl", "SSL", "Sasl_Ssl", "SASL_SSL", "sasl_plaintext", "SASL_PLAINTEXT", "SASL", "tls", "plain text",
          "Ünï", "ß", "a\"b", "a\\b", "x" * 40, "SSL ", " ssl", "ssl "]:
    add(**({} if p is None else {"KAFKA_SECURITY_PROTOCOL": p}))
CREDS = [{}, {"KAFKA_SASL_USERNAME": "u"}, {"KAFKA_SASL_PASSWORD": "p"}, {"KAFKA_SASL_USERNAME": "u", "KAFKA_SASL_PASSWORD": "p"}, {"KAFKA_SASL_USERNAME": " ", "KAFKA_SASL_PASSWORD": " "}]
MECHS = [None, "", "PLAIN", "plain", " scram-sha-256 ", "SCRAM-SHA-256", "scram-sha-512", "SCRAM-SHA-1", "foo", "SCRAM_SHA_256", "ßx"]
for proto in ("SASL_PLAINTEXT", "sasl_ssl"):
    for c in CREDS:
        for m in MECHS:
            env = {"KAFKA_SECURITY_PROTOCOL": proto, **c}
            if m is not None: env["KAFKA_SASL_MECHANISM"] = m
            if proto.lower() == "sasl_ssl": env["KAFKA_SSL_CA_LOCATION"] = "/ca/valid.pem"
            cases.append(env)
for ca in [None, "", "/ca/valid.pem", "/ca/missing.pem", "/ca/empty.pem", "/ca/garbage.pem", "/ca/garbage_then_valid.pem", "/ca", "relative.pem", "/ca/valid.pem "]:
    for proto in ("SSL", "SASL_SSL", "SASL_PLAINTEXT", "PLAINTEXT"):
        env = {"KAFKA_SECURITY_PROTOCOL": proto, "KAFKA_SASL_USERNAME": "u", "KAFKA_SASL_PASSWORD": "p"}
        if ca is not None: env["KAFKA_SSL_CA_LOCATION"] = ca
        cases.append(env)
# Ordering of checks: bad CA vs missing creds vs bad mechanism under SASL_SSL.
cases += [
    {"KAFKA_SECURITY_PROTOCOL": "SASL_SSL", "KAFKA_SSL_CA_LOCATION": "/ca/missing.pem"},
    {"KAFKA_SECURITY_PROTOCOL": "SASL_SSL", "KAFKA_SSL_CA_LOCATION": "/ca/missing.pem", "KAFKA_SASL_USERNAME": "u", "KAFKA_SASL_PASSWORD": "p", "KAFKA_SASL_MECHANISM": "bad"},
    {"KAFKA_SECURITY_PROTOCOL": "SASL_SSL", "KAFKA_SSL_CA_LOCATION": "/ca/valid.pem", "KAFKA_SASL_MECHANISM": "bad"},
    {"KAFKA_SECURITY_PROTOCOL": "PLAINTEXT", "KAFKA_SASL_MECHANISM": "bad", "KAFKA_SSL_CA_LOCATION": "/ca/missing.pem"},
    {"KAFKA_SECURITY_PROTOCOL": "SSL", "KAFKA_SASL_MECHANISM": "bad"},
]

def work(env): return {"env": env, **run(env)}
with ThreadPoolExecutor(6) as ex:
    results = list(ex.map(work, cases))
json.dump(results, open(OUT, "w"), indent=1, ensure_ascii=True)
print(len(results), "cases;", sum(1 for r in results if r["started"] is True), "started;", sum(1 for r in results if r["started"] is False), "refused;", sum(1 for r in results if r["started"] is None), "inconclusive")
