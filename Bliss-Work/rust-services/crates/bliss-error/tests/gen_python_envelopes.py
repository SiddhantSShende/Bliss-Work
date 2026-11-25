#!/usr/bin/env python3
"""Golden error envelopes from the REAL sticky-svc handlers (app/errors.py), run inside the
legacy sticky-svc image: a tiny FastAPI app with the production `register_exception_handlers`
and one route per case, driven by Starlette's TestClient. No network, no database.

    gen_python_envelopes.py OUT.json
"""
import json, sys
from typing import Annotated
from fastapi import FastAPI, HTTPException, Query
from fastapi.testclient import TestClient
from pydantic import BaseModel, Field
from app.errors import register_exception_handlers

app = FastAPI()
register_exception_handlers(app)


class Body(BaseModel):
    title: str = Field(min_length=1, max_length=5)
    count: int
    optional: int | None = None


@app.get("/http/{status}")
async def http(status: int, kind: str = "str"):
    if kind == "str":
        raise HTTPException(status, "something specific")
    if kind == "dict":
        raise HTTPException(status, {"reason": "locked", "retryAfter": 30})
    if kind == "list":
        raise HTTPException(status, ["a", "b"])
    if kind == "headers":
        raise HTTPException(status, "slow down", headers={"Retry-After": "7", "X-Extra": "1"})
    if kind == "none":
        raise HTTPException(status)
    raise AssertionError(kind)


@app.post("/validate")
async def validate(body: Body, limit: Annotated[int, Query(ge=1, le=500)] = 100):
    return {"ok": True}


@app.get("/boom")
async def boom():
    raise RuntimeError("secret internal detail that must never reach the client")


cases = []
c = TestClient(app, raise_server_exceptions=False)


def rec(name, resp, rid_header=None):
    cases.append({
        "name": name, "request_id_header": rid_header, "status": resp.status_code,
        "body": resp.json(), "raw_body": resp.text, "content_type": resp.headers.get("content-type"),
        "x_request_id": resp.headers.get("x-request-id"),
        "retry_after": resp.headers.get("retry-after"), "x_extra": resp.headers.get("x-extra"),
    })


for status in (400, 401, 403, 404, 405, 409, 410, 413, 415, 418, 422, 429, 500, 501, 502, 503, 504):
    rec(f"http_{status}_str", c.get(f"/http/{status}"))
rec("http_404_dict", c.get("/http/404?kind=dict"))
rec("http_403_list", c.get("/http/403?kind=list"))
rec("http_429_headers", c.get("/http/429?kind=headers"))
rec("http_400_none_detail", c.get("/http/400?kind=none"))
rec("http_401_with_request_id", c.get("/http/401", headers={"X-Request-Id": "req-abc-123"}), "req-abc-123")
rec("validation_missing_and_wrong_type", c.post("/validate", json={"title": "", "count": "x"}))
rec("validation_query_range", c.post("/validate?limit=9999", json={"title": "ok", "count": 1}))
rec("validation_bad_json", c.post("/validate", content=b"{not json", headers={"content-type": "application/json"}))
rec("validation_empty_body", c.post("/validate"))
rec("unhandled_500", c.get("/boom"))
rec("unhandled_500_with_request_id", c.get("/boom", headers={"X-Request-Id": "rid-9"}), "rid-9")
import http
phrases = {str(s.value): s.phrase for s in http.HTTPStatus if s.value >= 400}
json.dump({"cases": cases, "phrases": phrases}, open(sys.argv[1], "w"), indent=1, ensure_ascii=False)
print(f"{len(cases)} envelopes")
