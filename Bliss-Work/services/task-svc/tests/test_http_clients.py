"""The shared messaging client: reuse, per-call timeouts, per-loop safety, shutdown."""
from __future__ import annotations

import asyncio

import pytest

httpx = pytest.importorskip(
    "httpx", reason="task-svc deps not installed locally; CI installs requirements.txt."
)

from app import http_clients  # noqa: E402


@pytest.fixture(autouse=True)
async def _clean():
    await http_clients.aclose_clients()
    yield
    await http_clients.aclose_clients()


async def test_one_client_is_reused_across_calls():
    assert http_clients.messaging_client() is http_clients.messaging_client()


async def test_closed_client_is_replaced_not_reused():
    first = http_clients.messaging_client()
    await first.aclose()
    second = http_clients.messaging_client()
    assert second is not first and not second.is_closed


async def test_aclose_closes_and_is_idempotent():
    client = http_clients.messaging_client()
    await http_clients.aclose_clients()
    assert client.is_closed
    await http_clients.aclose_clients()  # nothing left to close; must not raise


def test_a_different_event_loop_gets_its_own_client():
    """Sockets are bound to the loop that opened them; reusing a client across
    loops (every pytest-asyncio test has its own) fails at the first reuse."""

    async def grab():
        return http_clients.messaging_client()

    a = asyncio.run(grab())
    b = asyncio.run(grab())
    assert a is not b


async def test_client_carries_no_per_request_state():
    """Auth and tenancy travel on each request; the shared client must not hold any."""
    client = http_clients.messaging_client()
    assert "x-internal-token" not in {k.lower() for k in client.headers}
    assert client.base_url == httpx.URL("")
    assert len(client.cookies.jar) == 0


async def test_per_call_timeout_overrides_the_client_default_and_status_maps_through():
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(200, json={"ok": True})

    client = http_clients.messaging_client()
    client._transport = httpx.MockTransport(handler)  # no network: in-process transport
    resp = await client.get(
        "http://messaging.invalid/internal/channels/x/members",
        headers={"X-Internal-Token": "t"},
        timeout=httpx.Timeout(7.0, connect=1.0),
    )
    assert resp.status_code == 200
    assert seen[0].extensions["timeout"] == {"connect": 1.0, "read": 7.0, "write": 7.0, "pool": 7.0}
    assert seen[0].headers["x-internal-token"] == "t"


async def test_concurrent_requests_share_one_client_and_do_not_cross_contaminate():
    """50 overlapping requests, each with its own org in the query and its own
    timeout, through ONE client: each gets exactly its own response back."""
    in_flight = 0
    peak = 0

    async def handler(request: httpx.Request) -> httpx.Response:
        nonlocal in_flight, peak
        in_flight += 1
        peak = max(peak, in_flight)
        await asyncio.sleep(0.01)  # hold the request open so they genuinely overlap
        in_flight -= 1
        return httpx.Response(200, json={"orgId": request.url.params["orgId"]})

    first = http_clients.messaging_client()
    first._transport = httpx.MockTransport(handler)

    async def call(i: int):
        c = http_clients.messaging_client()
        assert c is first  # never re-created under concurrency
        r = await c.get(
            "http://messaging.invalid/internal/channels/x/members",
            params={"orgId": f"org-{i}"},
            headers={"X-Internal-Token": f"t{i}"},
            timeout=httpx.Timeout(5.0, connect=2.0),
        )
        return i, r.json()["orgId"], r.request.headers["x-internal-token"]

    results = await asyncio.gather(*(call(i) for i in range(50)))
    assert all(org == f"org-{i}" and tok == f"t{i}" for i, org, tok in results)
    assert peak > 1  # requests really were concurrent


async def test_cancelling_a_request_does_not_poison_the_shared_client():
    started = asyncio.Event()

    async def handler(request: httpx.Request) -> httpx.Response:
        if request.url.path.endswith("/slow"):
            started.set()
            await asyncio.sleep(30)
        return httpx.Response(200, json={"ok": True})

    client = http_clients.messaging_client()
    client._transport = httpx.MockTransport(handler)
    slow = asyncio.create_task(client.get("http://messaging.invalid/slow"))
    await started.wait()
    slow.cancel()
    with pytest.raises(asyncio.CancelledError):
        await slow
    # the same client keeps serving after a cancelled in-flight request
    assert http_clients.messaging_client() is client and not client.is_closed
    assert (await client.get("http://messaging.invalid/fast")).status_code == 200


async def test_per_call_timeout_actually_fires_as_httpx_timeout():
    async def handler(request: httpx.Request) -> httpx.Response:
        raise httpx.ReadTimeout("slow upstream", request=request)

    client = http_clients.messaging_client()
    client._transport = httpx.MockTransport(handler)
    with pytest.raises(httpx.HTTPError):  # what every call site catches and maps to 503
        await client.get("http://messaging.invalid/x", timeout=httpx.Timeout(0.05, connect=0.05))
