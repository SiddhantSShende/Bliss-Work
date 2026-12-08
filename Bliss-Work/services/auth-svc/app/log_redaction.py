"""Keep single-use secrets out of the access log.

Three auth-svc routes receive a single-use secret in the QUERY STRING of a GET request:
``/auth/password/reset/verify?token=``, ``/auth/invites/verify?token=`` and
``/auth/email/verify/peek?token=``. uvicorn's access logger writes the whole request target
(path AND query) to stdout, so anyone able to read the container log could read or consume an
unexpired link. The edge proxy already redacts ``token`` in its own log; this closes the same hole
behind it.

Only the VALUE of a sensitive parameter is replaced. The path, the other parameters and the status
stay, so the line is still useful for diagnostics. Nothing here touches token validation.

Applied as a ``logging.Filter`` on the ``uvicorn.access`` logger, to EVERY string argument of the
record, so it does not depend on the exact argument layout of a particular uvicorn version.
"""
from __future__ import annotations

import logging
from urllib.parse import unquote_plus

REDACTED = "[REDACTED]"

# Compared after URL-decoding and lower-casing the parameter NAME.
SENSITIVE_QUERY_PARAMS = frozenset(
    {
        "token",
        "access_token",
        "refresh_token",
        "id_token",
        "ticket",
        "session",
        "secret",
        "password",
        "code",
    }
)

ACCESS_LOGGER = "uvicorn.access"


def redact_target(target: str) -> str:
    """Return ``target`` (a request path with optional ``?query#fragment``) with the values of
    sensitive query parameters replaced. A string without a query is returned unchanged."""
    path, has_query, rest = target.partition("?")
    if not has_query:
        return target
    query, has_fragment, fragment = rest.partition("#")
    parts: list[str] = []
    for pair in query.split("&"):
        name, has_value, _value = pair.partition("=")
        if has_value and unquote_plus(name).strip().lower() in SENSITIVE_QUERY_PARAMS:
            parts.append(f"{name}={REDACTED}")
        else:
            parts.append(pair)
    out = f"{path}?{'&'.join(parts)}"
    return f"{out}#{fragment}" if has_fragment else out


class RedactSensitiveQuery(logging.Filter):
    """Never drops a record; only rewrites string arguments that carry a query string."""

    def filter(self, record: logging.LogRecord) -> bool:
        args = record.args
        if isinstance(args, tuple) and args:
            record.args = tuple(
                redact_target(a) if isinstance(a, str) and "?" in a else a for a in args
            )
        return True


def install_access_log_redaction() -> None:
    """Attach the filter to the uvicorn access logger exactly once (safe to call repeatedly)."""
    logger = logging.getLogger(ACCESS_LOGGER)
    if not any(isinstance(f, RedactSensitiveQuery) for f in logger.filters):
        logger.addFilter(RedactSensitiveQuery())
