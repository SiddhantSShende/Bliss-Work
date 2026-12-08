"""Global FastAPI exception handlers.

Every error path through auth-svc emits the canonical JSON envelope:

    { "error": { "code": "...", "message": "...", "requestId": "...", "details": {...} } }

Without these handlers, an unhandled exception or validation error would emit
FastAPI's default shape (just `{"detail": "..."}`), which the frontend would
then have to special-case. By translating everything to the canonical shape
here, the frontend's ApiError.fromResponse parser handles all errors uniformly.

Security note: the body never includes a stack trace or internal error message
to the client. Full tracebacks go to structlog (where structured logs include
the request_id stamped by RequestIDMiddleware).
"""
from __future__ import annotations

from fastapi import FastAPI, HTTPException, Request
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse
from sqlalchemy.exc import DataError, DBAPIError, InterfaceError, OperationalError
from sqlalchemy.exc import TimeoutError as PoolTimeoutError

from .logging_config import log
from .overload import record_rejection
from .security.passwords import PasswordHashingBusy


def _error_body(code: str, message: str, request_id: str, details: dict | None = None) -> dict:
    body: dict = {"error": {"code": code, "message": message, "requestId": request_id}}
    if details:
        body["error"]["details"] = details
    return body


def _request_id(request: Request) -> str:
    # RequestIDMiddleware stamps request.state.request_id, which is the
    # canonical place to read from (the inbound header may be empty if the
    # client didn't forward one; we always have a minted id in state).
    rid = getattr(request.state, "request_id", "") if hasattr(request, "state") else ""
    return rid or request.headers.get("x-request-id") or ""


def _code_for_status(status: int) -> str:
    return {
        400: "bad_request",
        401: "unauthorized",
        403: "forbidden",
        404: "not_found",
        409: "conflict",
        422: "validation_error",
        429: "rate_limited",
        500: "internal_error",
        502: "service_unavailable",
        503: "service_unavailable",
        504: "gateway_timeout",
    }.get(status, "internal_error" if status >= 500 else "bad_request")


async def _http_exception_handler(request: Request, exc: HTTPException) -> JSONResponse:
    rid = _request_id(request)
    msg = exc.detail if isinstance(exc.detail, str) else "request failed"
    code = _code_for_status(exc.status_code)
    details = None
    if (
        isinstance(exc.detail, dict)
        and isinstance(exc.detail.get("code"), str)
        and isinstance(exc.detail.get("message"), str)
    ):
        # A domain error that names its own machine-readable code (see
        # routes/rbac_policy.py). Any other keys ride along as `details`.
        code = exc.detail["code"]
        msg = exc.detail["message"]
        extra = {k: v for k, v in exc.detail.items() if k not in ("code", "message")}
        details = extra or None
    elif not isinstance(exc.detail, str) and exc.detail is not None:
        # FastAPI sometimes carries dict detail (e.g. validation breakdowns).
        details = {"detail": exc.detail}
    body = _error_body(code, msg, rid, details)
    response = JSONResponse(status_code=exc.status_code, content=body)
    response.headers["X-Request-Id"] = rid
    if exc.headers:
        for k, v in exc.headers.items():
            response.headers[k] = v
    return response


async def _validation_exception_handler(
    request: Request, exc: RequestValidationError
) -> JSONResponse:
    rid = _request_id(request)
    # exc.errors() is a list of dicts with loc/msg/type — that's what the
    # frontend can render field-level inline errors from. Each dict also
    # carries an "input" key holding the raw submitted value verbatim, which
    # would otherwise echo a too-short/too-long password (or any other
    # sensitive field) straight back into the response body. No consumer
    # reads "input", so it's dropped for every field rather than echoed.
    # "ctx" is dropped too: for a bare exception raised inside a
    # @model_validator/@field_validator, pydantic's `.errors()` embeds the
    # raw exception OBJECT at ctx["error"] (not a string) — json.dumps can't
    # serialize that, which previously turned an ordinary 422 into an
    # unhandled 500 the first time any validator raised plain `ValueError`.
    # No consumer reads "ctx" either; `msg` already carries its text.
    fields = [
        {k: v for k, v in error.items() if k not in ("input", "ctx")} for error in exc.errors()
    ]
    body = _error_body(
        "validation_error",
        "request validation failed",
        rid,
        {"fields": fields},
    )
    response = JSONResponse(status_code=422, content=body)
    response.headers["X-Request-Id"] = rid
    return response


async def _data_error_handler(request: Request, exc: DataError) -> JSONResponse:
    """A malformed value reached Postgres as a bind parameter — most often a
    non-UUID path parameter hitting a `uuid`-typed column (asyncpg raises
    InvalidTextRepresentationError, SQLSTATE 22P02, which SQLAlchemy
    classifies as DataError; the same happens for e.g. an out-of-range
    numeric). Several routes take a raw `str` path param and pass it straight
    through to a query with no upfront validation, so a typo'd or scanned id
    used to fall through to `_unhandled_exception_handler` as a logged 500.
    `DataError` is specifically SQLAlchemy's "the driver rejected this DATA",
    distinct from `IntegrityError`/`OperationalError`/etc., so this can never
    mask a genuine server-side failure as a client error.
    """
    rid = _request_id(request)
    log.warning("malformed_value_reached_db", path=request.url.path, request_id=rid)
    body = _error_body("bad_request", "invalid request", rid)
    response = JSONResponse(status_code=400, content=body)
    response.headers["X-Request-Id"] = rid
    return response


async def _unhandled_exception_handler(request: Request, exc: Exception) -> JSONResponse:
    rid = _request_id(request)
    # Full traceback to logs only — never to the client.
    log.exception("unhandled_exception", path=request.url.path, request_id=rid)
    body = _error_body("internal_error", "internal server error", rid)
    response = JSONResponse(status_code=500, content=body)
    response.headers["X-Request-Id"] = rid
    return response


# SQLSTATEs that mean "the database cannot take this request right now" rather
# than "this request is wrong": class 08 (connection exception), 53300
# (too_many_connections), 57P01/02/03 (admin shutdown / crash shutdown /
# cannot_connect_now). asyncpg raises most of these as PostgresError subclasses,
# which SQLAlchemy surfaces as a bare DBAPIError — not OperationalError — so the
# exception TYPE alone cannot recognise them.
_UNAVAILABLE_SQLSTATES = frozenset({"53300", "57P01", "57P02", "57P03"})

# How long a client should wait before asking again. Short: these are blips.
_RETRY_AFTER_SECONDS = "2"


def _db_unavailable(exc: BaseException) -> bool:
    """True when ``exc`` is the database being unreachable or saturated.

    Deliberately NOT true for IntegrityError, ProgrammingError, DataError and the
    like: those are about the request or the code, and calling them "unavailable"
    would invite clients to retry something that will never succeed.
    """
    if isinstance(exc, (PoolTimeoutError, ConnectionError, OperationalError, InterfaceError)):
        return True
    if isinstance(exc, DBAPIError):
        if exc.connection_invalidated:
            return True
        orig = exc.orig
        code = getattr(orig, "sqlstate", None) or getattr(orig, "pgcode", None)
        return isinstance(code, str) and (code.startswith("08") or code in _UNAVAILABLE_SQLSTATES)
    return False


async def _db_error_handler(request: Request, exc: Exception) -> JSONResponse:
    """Database unreachable / pool exhausted -> an honest 503, not a 500.

    A 503 with Retry-After is what the clients' retry policy and their
    "temporarily unavailable" handling are keyed on (a 500 reads as a bug and is
    never retried). It is NOT a 401: nothing here says the caller's credentials
    were wrong. Any other database error is passed on as the 500 it always was.
    """
    if not _db_unavailable(exc):
        return await _unhandled_exception_handler(request, exc)
    rid = _request_id(request)
    if isinstance(exc, PoolTimeoutError):
        record_rejection("db_pool")
    log.warning("db_unavailable", path=request.url.path, request_id=rid, error_type=type(exc).__name__)
    body = _error_body("service_unavailable", "service temporarily unavailable", rid)
    response = JSONResponse(status_code=503, content=body)
    response.headers["X-Request-Id"] = rid
    response.headers["Retry-After"] = _RETRY_AFTER_SECONDS
    return response


async def _password_hashing_busy_handler(request: Request, exc: PasswordHashingBusy) -> JSONResponse:
    """Password-hashing capacity is exhausted: refuse fast and retryable, never as a credential failure.

    Raised before any hash starts, so it says nothing about whether the credentials are right (no account
    oracle) and it does not advance failed-login counters (an overload must not lock people out).
    """
    rid = _request_id(request)
    record_rejection("argon2_" + exc.reason)
    log.warning("password_hashing_busy", path=request.url.path, request_id=rid, reason=exc.reason)
    response = JSONResponse(
        status_code=503,
        content=_error_body(
            "service_overloaded", "too many sign-ins are in progress, retry shortly", rid
        ),
    )
    response.headers["X-Request-Id"] = rid
    response.headers["Retry-After"] = str(exc.retry_after)
    return response


def register_exception_handlers(app: FastAPI) -> None:
    """Wire the canonical handlers on the FastAPI app."""
    app.add_exception_handler(PasswordHashingBusy, _password_hashing_busy_handler)
    app.add_exception_handler(HTTPException, _http_exception_handler)
    app.add_exception_handler(RequestValidationError, _validation_exception_handler)
    app.add_exception_handler(DataError, _data_error_handler)
    # Registered by type; _db_error_handler re-checks and hands anything that is not
    # an availability problem straight back to the 500 handler.
    for exc_type in (DBAPIError, PoolTimeoutError, ConnectionError):
        app.add_exception_handler(exc_type, _db_error_handler)
    app.add_exception_handler(Exception, _unhandled_exception_handler)
