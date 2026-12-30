#!/usr/bin/env python3
"""Regression check: the RESOLVED production compose model must carry TB_ENV=production into every
service that has a production-only fail-closed guard (ws-gateway Redis TLS refusal, auth-svc config).

Uses only .env.prod.example plus synthetic placeholder values for required-but-empty variables, so no
real secret is read. Needs the docker CLI (compose v2) but starts no container.
Exit 0 = pass, 1 = failed assertion, 2 = could not resolve the model.
"""
import json, os, re, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MUST_BE_PRODUCTION = ("ws-gateway", "auth-svc")


def resolve(env_text):
    """Resolve the model from a TEMP COPY of the compose file whose `.env.prod` (the file the services'
    `env_file:` entries read) is the synthetic example, never the real secrets file."""
    import shutil
    tmp = tempfile.mkdtemp(prefix="composecheck-")
    try:
        shutil.copy(os.path.join(ROOT, "docker-compose.prod.yml"), tmp)
        envp = os.path.join(tmp, ".env.prod")
        with open(envp, "w") as f:
            f.write(env_text)
        for _ in range(200):
            p = subprocess.run(["docker", "compose", "-f", "docker-compose.prod.yml", "--env-file", envp, "config", "--format", "json"],
                               cwd=tmp, capture_output=True, text=True)
            if p.returncode == 0:
                return json.loads(p.stdout)
            m = re.search(r"required variable (\w+) is missing a value", p.stderr)
            if not m:
                sys.stderr.write(p.stderr[-400:])
                return None
            with open(envp, "a") as f:
                f.write(f"\n{m.group(1)}=synthetic-placeholder-not-a-secret\n")
        return None
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    text = open(os.path.join(ROOT, ".env.prod.example")).read()
    model = resolve(text)
    if model is None:
        print("could not resolve compose model"); return 2
    bad = []
    for svc in MUST_BE_PRODUCTION:
        v = (model["services"][svc].get("environment") or {}).get("TB_ENV")
        print(f"{svc}: TB_ENV={v}")
        if v != "production":
            bad.append(svc)
    for svc, c in model["services"].items():
        e = c.get("environment") or {}
        if str(e.get("REDIS_TLS_SKIP_VERIFY", "")) == "1":
            bad.append(f"{svc}: REDIS_TLS_SKIP_VERIFY=1 in prod model")
    print("FAIL: " + ", ".join(bad) if bad else "PASS")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
