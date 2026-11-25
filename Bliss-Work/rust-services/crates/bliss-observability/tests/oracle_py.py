#!/usr/bin/env python3
"""Renders each case with the REAL structlog pipeline of the Python services
(`shared_logging_setup.configure_logging`), inside the legacy image. The only substitution is the
clock (TimeStamper reads datetime.now), so the timestamp is deterministic.

stdin: case list (gen_cases.py). stdout: [{name, line}, ...]."""
import datetime, io, json, sys, types
sys.path.insert(0, "/app")
import structlog
import structlog.processors as sp
from shared_logging_setup import configure_logging

cases = json.load(sys.stdin)
cur = {"dt": None}


class FakeDT(datetime.datetime):
    @classmethod
    def now(cls, tz=None):
        return cur["dt"]


sp.datetime = types.SimpleNamespace(datetime=FakeDT, timezone=datetime.timezone)
configure_logging("debug")
log = structlog.get_logger("oracle")
out = []
for c in cases:
    secs, nanos = c["secs"], c["nanos"]
    # Python datetimes carry microseconds: the Rust side passes whole microseconds to this dialect.
    base = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc) + datetime.timedelta(seconds=secs, microseconds=nanos // 1000)
    cur["dt"] = base
    structlog.contextvars.clear_contextvars()
    if c["context"]:
        structlog.contextvars.bind_contextvars(**c["context"])
    method = {"warn": "warning"}.get(c["level"], c["level"])
    kwargs = {k: v for k, v in c["fields"]}
    if "event" in kwargs:
        # `log.info("m", event="x")` is a Python TypeError (two values for `event`): not a valid call.
        out.append({"name": c["name"], "skipped": "kwarg named event is a TypeError in Python"})
        continue
    buf = io.StringIO()
    structlog.configure(logger_factory=structlog.PrintLoggerFactory(file=buf), cache_logger_on_first_use=False)
    getattr(structlog.get_logger("oracle"), method)(c["msg"], **kwargs)
    line = buf.getvalue().rstrip("\n")
    out.append({"name": c["name"], "line": line})
json.dump(out, sys.stdout, ensure_ascii=True, indent=1)
