#!/usr/bin/env python3
"""Runs the REAL `authz_version.AuthzGuard` (the code the Python services import) over generated
cases against a REAL Redis, and over deterministic fail-fast sequences (stub client + fake clock).

Env: ORACLE_REDIS (a live redis URL), ORACLE_REDIS_DOWN (a URL nothing listens on).
stdout: JSON {"cases": [...], "sequences": [...]}. Run inside the legacy sticky-svc image."""
import asyncio, itertools, json, os, random, sys

sys.path.insert(0, "/app")
from prometheus_client import REGISTRY
from redis import asyncio as aioredis
import authz_version
from authz_version import AuthzError, AuthzGuard, build_guard

UP, DOWN = os.environ["ORACLE_REDIS"], os.environ["ORACLE_REDIS_DOWN"]
rnd = random.Random(20261118)

MISSING = object()
ROLES = [MISSING, None, [], ["member"], ["org_admin"], ["super_admin"], ["org_admin", "member"], ["member", "org_admin"], "org_admin", "super_admin", "member",
         ["Org_Admin"], ["super_admin", "org_admin"], [5, "org_admin"], {"org_admin": 1}, {"member": 1}, 5]
AVS = [MISSING, 1, 2, 3, 5, 6, 10, True, False, 0, -1, "5", None, 1.0, 2.0, 7.5, 9223372036854775807, 2**63]
SUBS = ["u1", "u2", "user-é日", "", None, 5, MISSING, "x" * 200]
ORGS = ["o1", "o2", "", None, MISSING, 7]
METHODS = ["GET", "get", "HEAD", "OPTIONS", "POST", "put", "DELETE", "", None, "PATCH", "Options"]
VERS = [None, None, None, "1", "2", "3", "4", "5", "6", "010", " 5", "5 ", "+5", "5_0", "abc", "", "-1", "0", "5.0", "0x5", "5__0", "99999999999999999999999"]


def claims_of(roles, av, sub, org):
    c = {}
    for k, v in (("roles", roles), ("av", av), ("sub", sub), ("org_id", org)):
        if v is not MISSING:
            c[k] = v
    return c


def gen_cases():
    cases = []
    # a dense core: every role x av x method on a fixed healthy state, and on a stale state
    for roles, av, method in itertools.product(ROLES, AVS, ["GET", "POST", "get", "", None, "HEAD"]):
        cases.append(dict(claims=claims_of(roles, av, "u1", "o1"), method=method, sentinel=True, ver="5", org_flag=False, allow=False, redis="up"))
    for _ in range(3500):
        cases.append(dict(
            claims=claims_of(rnd.choice(ROLES), rnd.choice(AVS), rnd.choice(SUBS), rnd.choice(ORGS)), method=rnd.choice(METHODS),
            sentinel=rnd.random() < 0.8, ver=rnd.choice(VERS), org_flag=rnd.random() < 0.25, allow=rnd.random() < 0.4,
            redis="down" if rnd.random() < 0.05 else "up"))
    return cases


def py_str(v):
    return str(v or "")


async def run_case(i, c, r):
    service = f"s{i}"
    claims = c["claims"]
    keys = {}
    if c["redis"] == "up":
        await r.flushdb()
        if c["sentinel"]:
            keys[authz_version.SENTINEL_KEY] = "1"
        if c["ver"] is not None:
            keys[authz_version.KEY_PREFIX + py_str(claims.get("sub"))] = c["ver"]
        if c["org_flag"]:
            keys[authz_version.ORG_KEY_PREFIX + str(claims.get("org_id") or "-")] = "1"
        for k, v in keys.items():
            await r.set(k, v)
    guard = build_guard(UP if c["redis"] == "up" else DOWN, environment="development", service=service, allow_admins=c["allow"])
    try:
        await guard.check(claims, c["method"])
        outcome = {"ok": True}
    except AuthzError as e:
        outcome = {"ok": False, "cls": type(e).__name__, "status": e.status_code, "code": e.code, "reason": e.reason}
    except Exception as e:  # noqa: BLE001
        outcome = {"ok": False, "cls": "EXC:" + type(e).__name__}
    await guard._redis.aclose()
    metrics = {}
    for fam in REGISTRY.collect():
        for s in fam.samples:
            if s.name == "authz_check_total" and s.labels.get("service") == service:
                metrics[s.labels["result"]] = int(s.value)
    return {**c, "keys": keys, "outcome": outcome, "metrics": metrics}


class Stub:
    """A redis stand-in whose behaviour the sequence drives."""
    def __init__(self):
        self.state = "up"
        self.values = [None, None, None]

    async def mget(self, *keys):
        if self.state == "down":
            raise ConnectionError("down")
        return list(self.values)


async def run_sequences():
    out = []
    healthy = [ "1", None, None ]
    def seq(name, steps, strict_claims, member_claims):
        return name, steps, strict_claims, member_claims
    strict = {"roles": ["org_admin"], "av": 5, "sub": "u1", "org_id": "o1"}
    member = {"roles": ["member"], "av": 5, "sub": "u1", "org_id": "o1"}
    scenarios = {
        # Redis fails once, then recovers; requests arrive at the listed times (seconds).
        "recover_without_traffic_in_window": (strict, "POST", [(0.0, "down"), (1.5, "up")]),
        "request_inside_window_after_recovery": (strict, "POST", [(0.0, "down"), (0.5, "up"), (1.2, "up")]),
        "steady_traffic_every_0_4s_after_recovery": (strict, "POST", [(0.0, "down")] + [(round(0.4 * k, 1), "up") for k in range(1, 11)] + [(6.0, "up")]),
        "member_get_degraded_allow_in_window": (member, "GET", [(0.0, "down"), (0.3, "up"), (1.5, "up")]),
        "second_failure_extends_window": (strict, "POST", [(0.0, "down"), (1.1, "down"), (1.5, "up"), (2.2, "up"), (2.5, "up")]),
    }
    for name, (claims, method, steps) in scenarios.items():
        stub, t = Stub(), {"now": 0.0}
        stub.values = [ "1", None, None ]
        counts = {}
        orig = authz_version._CHECKS
        guard = AuthzGuard(stub, service="seq", clock=lambda: t["now"])
        results = []
        for when, state in steps:
            t["now"], stub.state = when, state
            before = {s.labels["result"]: s.value for fam in REGISTRY.collect() for s in fam.samples if s.name == "authz_check_total" and s.labels.get("service") == "seq"}
            try:
                await guard.check(claims, method)
                res = "ok"
            except AuthzError as e:
                res = f"{e.status_code}:{e.reason}"
            after = {s.labels["result"]: s.value for fam in REGISTRY.collect() for s in fam.samples if s.name == "authz_check_total" and s.labels.get("service") == "seq"}
            delta = {k: int(v - before.get(k, 0)) for k, v in after.items() if v != before.get(k, 0)}
            results.append({"t": when, "redis": state, "result": res, "count": delta})
        out.append({"name": name, "claims": claims, "method": method, "steps": results})
    return out


async def main():
    r = aioredis.from_url(UP, decode_responses=True)
    cases = gen_cases()
    done = []
    for i, c in enumerate(cases):
        done.append(await run_case(i, c, r))
    await r.aclose()
    seqs = await run_sequences()
    json.dump({"cases": done, "sequences": seqs}, sys.stdout, ensure_ascii=True, separators=(",", ":"))


asyncio.run(main())
