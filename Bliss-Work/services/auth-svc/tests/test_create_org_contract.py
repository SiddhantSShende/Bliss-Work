"""CreateOrgRequest validation, pinned to the shared contract fixture.

`fixtures/create_org_contract.json` is generated from THIS pydantic model and is
also consumed by the Rust auth-svc (rust-services/auth-svc/src/routes/orgs.rs
tests), so the two implementations cannot drift apart silently: a change to one
side's rules fails the other side's test until the fixture is regenerated from
the Python model and Rust is brought in line.
"""
from __future__ import annotations

import json
import pathlib

import pytest
from pydantic import ValidationError

from app.schemas import CreateOrgRequest

_FIXTURE = json.loads((pathlib.Path(__file__).parent / "fixtures" / "create_org_contract.json").read_text("utf-8"))
_CASES = _FIXTURE["cases"]


def test_fixture_is_not_empty() -> None:
    assert len(_CASES) >= 60


@pytest.mark.parametrize("case", _CASES, ids=[c["name"] for c in _CASES])
def test_request_model_matches_the_contract(case: dict) -> None:
    expect = case["expect"]
    if expect["valid"]:
        m = CreateOrgRequest.model_validate(case["body"])
        assert (m.orgName, m.displayName, str(m.email)) == (expect["orgName"], expect["displayName"], expect["email"])
        return
    with pytest.raises(ValidationError) as exc:
        CreateOrgRequest.model_validate(case["body"])
    assert [[list(e["loc"]), e["type"]] for e in exc.value.errors()] == expect["fields"]


def test_a_rejected_name_never_echoes_its_input_through_the_handler() -> None:
    """The 422 handler drops `input`/`ctx`; a control-character error carries a
    ValueError in ctx, which used to be un-serialisable (a 500) before that."""
    from app.errors import _validation_exception_handler

    class _Req:  # the handler only reads request.state / headers
        state = type("S", (), {"request_id": "r1"})()
        headers: dict = {}

    with pytest.raises(ValidationError) as exc:
        CreateOrgRequest.model_validate({**_CASES[0]["body"], "orgName": "a\u0000b"})
    import asyncio
    from fastapi.exceptions import RequestValidationError

    resp = asyncio.run(_validation_exception_handler(_Req(), RequestValidationError(exc.value.errors())))  # type: ignore[arg-type]
    body = json.loads(resp.body)
    assert resp.status_code == 422
    assert "\u0000" not in json.dumps(body) and "input" not in json.dumps(body["error"]["details"]["fields"][0])
