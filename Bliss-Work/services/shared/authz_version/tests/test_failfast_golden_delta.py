"""The three fail-fast sequences on which the CURRENT guard differs from rust-services' checked-in
``bliss-authz/tests/data/python_golden.json`` - and why that is intended.

The checked-in golden was captured from the LEGACY guard (sticky-svc image 63ecf26b), which re-armed the fail-fast
window on every request it refused while the window was open, so steady traffic kept a RECOVERED Redis "down". The
current guard arms the window only on a failure of Redis itself (see authz_version.py, module docstring), i.e. it
probes again one window later whatever the traffic; that is the Go twin's behaviour and the Rust default
(``FailFastPolicy::ProbeAfterWindow``). The other two sequences and all 5,336 decision cases are byte-identical.

These are the exact sequences of oracle_py.py (default 1.0 s window, strict POST claims). Do NOT "fix" this file by
re-arming: that would re-introduce the outage-extension bug. When the Rust golden is regenerated from the current
guard, its sequences must equal EXPECTED below, and python_parity.rs must use ProbeAfterWindow for them.
"""
from __future__ import annotations

import pytest

from authz_version import AuthzError, AuthzGuard

pytestmark = pytest.mark.asyncio(loop_scope="function")

STRICT = {"roles": ["org_admin"], "av": 5, "sub": "u1", "org_id": "o1"}
DOWN = "503:redis_unreachable"

# name -> (steps, expected result per step)
SEQUENCES = {
    # Redis down at 0.0 (window to 1.0); up again by 0.5; the request at 0.5 is refused WITHOUT extending the window,
    # so the request at 1.2 (> 1.0) probes Redis and succeeds. Legacy: 0.5 re-armed the window to 1.5, so 1.2 failed.
    "request_inside_window_after_recovery": (
        [(0.0, "down"), (0.5, "up"), (1.2, "up")], [DOWN, DOWN, "ok"],
    ),
    # Legacy: every request refused re-armed the window, so traffic every 0.4 s kept failing for as long as it lasted.
    "steady_traffic_every_0_4s_after_recovery": (
        [(0.0, "down")] + [(round(0.4 * k, 1), "up") for k in range(1, 11)] + [(6.0, "up")],
        [DOWN, DOWN, DOWN] + ["ok"] * 9,
    ),
    # Failure at 0.0 and again at 1.1 (a real probe failure re-arms the window to 2.1); up from 1.5. 2.2 > 2.1 probes.
    "second_failure_extends_window": (
        [(0.0, "down"), (1.1, "down"), (1.5, "up"), (2.2, "up"), (2.5, "up")], [DOWN, DOWN, DOWN, "ok", "ok"],
    ),
}


class Stub:
    def __init__(self):
        self.state = "up"

    async def mget(self, *keys):
        if self.state == "down":
            raise ConnectionError("down")
        return ["1", None, None]


@pytest.mark.parametrize("name", sorted(SEQUENCES))
async def test_current_guard_probes_after_one_window_regardless_of_traffic(name):
    steps, expected = SEQUENCES[name]
    stub, t = Stub(), {"now": 0.0}
    guard = AuthzGuard(stub, service=f"golden-delta-{name}", clock=lambda: t["now"])  # default fail_fast_seconds
    got = []
    for when, state in steps:
        t["now"], stub.state = when, state
        try:
            await guard.check(dict(STRICT), "POST")
            got.append("ok")
        except AuthzError as e:
            got.append(f"{e.status_code}:{e.reason}")
    assert got == expected


async def test_default_window_is_one_second_as_in_the_golden():
    from authz_version import AuthzGuard as G

    assert G(Stub(), service="w")._fail_fast == 1.0
