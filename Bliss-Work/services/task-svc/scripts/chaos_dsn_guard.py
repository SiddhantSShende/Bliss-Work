"""Fail-closed database guard for the chaos tooling (outbox-chaos.py and the workers it starts).

The workers run destructive SQL (`DELETE FROM outbox`, role creation, GRANT ... ON ALL TABLES) with whatever DSN is in their
environment. This module refuses to let ANY of that start unless every database the process could reach is the throwaway
PostgreSQL container the driver itself created for this run.

Accepted ONLY when all of these hold (nothing is accepted because a name "looks like a test"):
  * the DSN is present, parses, uses a postgres scheme, and has a single host, a database name and no libpq override
    parameters (`?host=`, `?hostaddr=`, `?service=` ... would silently re-point the connection);
  * the database name is not one of the platform's real databases (`infra/postgres/init/01-create-databases.sql`);
  * the host is not an IP literal, localhost, or a well-known shared host name;
  * the host is EXACTLY the value of CHAOS_ALLOWED_DB_HOST, which only outbox-chaos.py sets, to the container it just created,
    AND it has the driver's own `chaos-pg-<6 hex>` shape.
Without CHAOS_ALLOWED_DB_HOST nothing is accepted, so running a worker by hand against any database fails closed; to use
another isolated database, set that variable to its exact host name AND start it with the chaos-pg-<hex> naming.

Errors name the variable and a reason code ONLY. They never include the DSN, host, user or password.
"""
from __future__ import annotations

import ipaddress
import os
import re
import sys
from collections.abc import Mapping, Sequence
from urllib.parse import parse_qsl, unquote, urlsplit

ENV_ALLOWED_HOST = "CHAOS_ALLOWED_DB_HOST"
THROWAWAY_HOST = re.compile(r"^chaos-pg-[0-9a-f]{6}$")

# Every database created by infra/postgres/init/01-create-databases.sql. tests/test_chaos_dsn_guard.py fails if one is missing.
KNOWN_APP_DATABASES = frozenset(
    {"authdb", "taskdb", "messagingdb", "notificationdb", "integrationsdb", "emaildb", "telemetrydb", "stickydb", "billingdb"}
)
KNOWN_SHARED_HOSTS = frozenset(
    {"postgres", "db", "database", "pgbouncer", "postgres-primary", "postgres-replica", "localhost", "host.docker.internal"}
)
# libpq connection-string keys that can replace the host/database/credentials of a URL DSN.
_OVERRIDE_KEYS = frozenset({"host", "hostaddr", "dbname", "port", "service", "passfile", "sslrootcert", "target_session_attrs"})
_SCHEME = re.compile(r"^postgres(?:ql)?(?:\+[a-z0-9_]+)?$")
# Environment variables that hold a database connection string for any service.
_AMBIENT = re.compile(r"(?:^|_)(?:DATABASE_URL|DB_URL|DB_DSN|DSN)$|^(?:DB|OWNER_DB|TASK_DB|APP_DB)$")


class ChaosDsnRejected(ValueError):
    """The DSN is not the isolated throwaway database. `reason` is a stable code; the message carries no DSN content."""

    def __init__(self, var: str, reason: str) -> None:
        self.var, self.reason = var, reason
        super().__init__(f"{var}: {reason}")


def _is_ip(host: str) -> bool:
    try:
        ipaddress.ip_address(host)
    except ValueError:
        return False
    return True


def check_dsn(dsn: str | None, var: str = "DSN", env: Mapping[str, str] | None = None) -> None:
    """Raise ChaosDsnRejected unless `dsn` is the isolated throwaway database configured in `env`."""
    env = os.environ if env is None else env
    if dsn is None or not dsn.strip():
        raise ChaosDsnRejected(var, "missing")
    try:
        u = urlsplit(dsn.strip())
        host, port, db = u.hostname, u.port, unquote(u.path.lstrip("/"))
        query = parse_qsl(u.query, keep_blank_values=True)
    except ValueError:  # raised by urlsplit/.port; never chain it: its text can quote parts of the DSN
        raise ChaosDsnRejected(var, "malformed") from None
    if not _SCHEME.match(u.scheme.lower()) or not host or not db or "," in (u.netloc or "") or "/" in db:
        raise ChaosDsnRejected(var, "malformed")
    if port is not None and not 0 < port < 65536:
        raise ChaosDsnRejected(var, "malformed")
    if any(k.lower() in _OVERRIDE_KEYS for k, _ in query):
        raise ChaosDsnRejected(var, "connection_parameter_override")

    host = host.lower()
    if db.lower() in KNOWN_APP_DATABASES:
        raise ChaosDsnRejected(var, "known_application_database")
    if _is_ip(host):
        raise ChaosDsnRejected(var, "ip_literal_host")
    if host in KNOWN_SHARED_HOSTS or "." in host:
        raise ChaosDsnRejected(var, "shared_or_remote_host")

    allowed = env.get(ENV_ALLOWED_HOST, "")
    if not allowed:
        raise ChaosDsnRejected(var, "isolated_host_not_configured")
    if not THROWAWAY_HOST.match(allowed) or not THROWAWAY_HOST.match(host):
        raise ChaosDsnRejected(var, "not_a_chaos_throwaway_host")
    if host != allowed:
        raise ChaosDsnRejected(var, "not_the_configured_isolated_host")


def check_environment(required: Sequence[str], env: Mapping[str, str] | None = None) -> None:
    """Every variable in `required` must be present and valid, and so must EVERY other DSN-like variable that is set
    (an ambient DATABASE_URL would otherwise win over a value the worker assigns with setdefault)."""
    env = os.environ if env is None else env
    for var in required:
        check_dsn(env.get(var), var, env)
    for var in sorted(env):
        if var not in required and _AMBIENT.search(var) and env[var].strip():
            check_dsn(env[var], var, env)


def enforce(required_by_mode: Mapping[str, Sequence[str]], argv: Sequence[str], env: Mapping[str, str] | None = None) -> None:
    """Module-level entry point for a worker: call BEFORE importing the app or running any mode. Exits 78 on rejection."""
    mode = argv[0] if argv else ""
    try:
        if mode not in required_by_mode:
            raise ChaosDsnRejected("mode", "unknown_mode")
        check_environment(required_by_mode[mode], env)
    except ChaosDsnRejected as e:
        print(f"chaos guard: refusing to run: {e.var}: {e.reason} (nothing was started)", file=sys.stderr, flush=True)
        raise SystemExit(78) from None
