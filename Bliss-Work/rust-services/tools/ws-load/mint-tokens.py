#!/usr/bin/env python3
"""Mint synthetic EdDSA JWTs for the isolated ws-load stack (throwaway key only).

usage: mint-tokens.py --tenants T --users N [--ttl S] [--keys DIR] > tokens.jsonl
Each line: {"token","sub","org_id"}. Identities are random UUIDs; nothing here maps
to a real user. Refuses a key path that is not under a ws-load-test-keys directory.
"""
import argparse, json, os, sys, time, uuid
import jwt  # PyJWT

ap = argparse.ArgumentParser()
ap.add_argument("--tenants", type=int, default=4)
ap.add_argument("--users", type=int, required=True)
ap.add_argument("--ttl", type=int, default=3600)
ap.add_argument("--keys", default=os.path.expanduser("~/ws-load-test-keys"))
a = ap.parse_args()
if "ws-load-test-keys" not in os.path.abspath(a.keys):
    sys.exit("refusing: key dir must be the throwaway ws-load-test-keys directory")
key = open(os.path.join(a.keys, "test_private.pem"), "rb").read()
orgs = [str(uuid.uuid4()) for _ in range(a.tenants)]
now = int(time.time())
for i in range(a.users):
    org = orgs[i % a.tenants]
    sub = str(uuid.uuid4())
    tok = jwt.encode({"iss": "task-board", "sub": sub, "org_id": org, "username": f"loaduser{i}",
                      "roles": ["member"], "av": 1, "iat": now, "exp": now + a.ttl, "sid": str(uuid.uuid4())},
                     key, algorithm="EdDSA", headers={"kid": "ws-load-test-1"})
    print(json.dumps({"token": tok, "sub": sub, "org_id": org}))
