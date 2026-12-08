"""scripts/chaos_dsn_guard.py: the chaos workers must refuse every database except the driver's own throwaway container.

Pure unit tests: no database, no Docker, and NO chaos worker is executed. Worker wiring is checked on the AST (the guard call
must precede every import of the app and every statement that could reach a database).
"""
from __future__ import annotations

import ast
import importlib.util
import re
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
_spec = importlib.util.spec_from_file_location("chaos_dsn_guard_under_test", SCRIPTS / "chaos_dsn_guard.py")
guard = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(guard)

HOST = "chaos-pg-1a2b3c"
GOOD = f"postgresql://postgres:hunter2-SECRET@{HOST}:5432/t"
ENV = {guard.ENV_ALLOWED_HOST: HOST}
PASSWORD = "hunter2-SECRET"


def reason(dsn, env=ENV, var="OWNER_DB"):
    with pytest.raises(guard.ChaosDsnRejected) as e:
        guard.check_dsn(dsn, var, env)
    return e.value


# --- accepted -----------------------------------------------------------------------------------------------------------

@pytest.mark.parametrize("dsn", [GOOD, f"postgres://u:p@{HOST}/t", f"postgresql+asyncpg://u:p@{HOST}:5432/t", f"postgresql://u@{HOST}/scratch"])
def test_the_isolated_throwaway_database_is_accepted(dsn):
    guard.check_dsn(dsn, "OWNER_DB", ENV)


# --- missing / malformed ------------------------------------------------------------------------------------------------

@pytest.mark.parametrize("dsn", [None, "", "   "])
def test_missing_dsn_is_rejected(dsn):
    assert reason(dsn).reason == "missing"


@pytest.mark.parametrize(
    "dsn",
    [
        "not a dsn",
        f"{HOST}:5432/t",  # no scheme
        "postgresql://",
        "postgresql://u:p@/t",  # no host
        f"postgresql://u:p@{HOST}:5432",  # no database
        f"postgresql://u:p@{HOST}:99999/t",  # port out of range
        f"postgresql://u:p@{HOST}:abc/t",  # non-numeric port
        f"mysql://u:p@{HOST}/t",  # wrong scheme
        f"postgresql://u:p@{HOST},other-host/t",  # multi-host
        f"postgresql://u:p@{HOST}/t/extra",  # path in the database name
    ],
)
def test_malformed_dsn_is_rejected(dsn):
    assert reason(dsn).reason == "malformed"


@pytest.mark.parametrize("param", ["host=postgres", "hostaddr=10.0.0.5", "dbname=taskdb", "service=prod", "port=5433"])
def test_libpq_override_parameters_cannot_repoint_an_accepted_looking_dsn(param):
    assert reason(f"{GOOD}?{param}").reason == "connection_parameter_override"


# --- production-like / shared --------------------------------------------------------------------------------------------

@pytest.mark.parametrize(
    "dsn",
    [
        f"postgresql://app:{PASSWORD}@postgres:5432/t",  # the compose service name
        f"postgresql://app:{PASSWORD}@db.prod.example.com:5432/t",  # remote FQDN
        f"postgresql://app:{PASSWORD}@10.0.0.12:5432/t",  # private IP
        f"postgresql://app:{PASSWORD}@192.168.30.200:5432/t",
        f"postgresql://app:{PASSWORD}@[::1]:5432/t",
        f"postgresql://app:{PASSWORD}@localhost:5432/t",
        f"postgresql://app:{PASSWORD}@pgbouncer:6432/t",
    ],
)
def test_production_like_or_shared_hosts_are_rejected(dsn):
    assert reason(dsn).reason in {"shared_or_remote_host", "ip_literal_host"}


@pytest.mark.parametrize("db", sorted(guard.KNOWN_APP_DATABASES) + ["TaskDB", "AUTHDB"])
def test_a_known_application_database_is_rejected_even_on_a_throwaway_looking_host(db):
    assert reason(f"postgresql://u:p@{HOST}:5432/{db}").reason == "known_application_database"


@pytest.mark.parametrize("name", ["testdb", "taskdb_test", "test", "chaos-test", "chaos-pg-xyz", "chaos-pg-1a2b3", "my-chaos-pg-1a2b3c"])
def test_looking_like_a_test_database_is_not_enough(name):
    r = reason(f"postgresql://u:p@{name}:5432/t", env={guard.ENV_ALLOWED_HOST: name})
    assert r.reason in {"not_a_chaos_throwaway_host", "known_application_database"}


def test_nothing_is_accepted_without_the_isolated_host_being_configured():
    assert reason(GOOD, env={}).reason == "isolated_host_not_configured"


def test_a_well_formed_throwaway_name_that_is_not_THE_configured_host_is_rejected():
    assert reason("postgresql://u:p@chaos-pg-ffffff:5432/t").reason == "not_the_configured_isolated_host"


def test_the_configured_host_itself_must_have_the_drivers_shape():
    assert reason("postgresql://u:p@postgres-staging:5432/t", env={guard.ENV_ALLOWED_HOST: "postgres-staging"}).reason == "not_a_chaos_throwaway_host"


# --- redaction ------------------------------------------------------------------------------------------------------------

SECRETS = (PASSWORD, "app:", "db.prod.example.com", "192.168.30.200", "10.0.0.12", HOST, "postgresql://")


@pytest.mark.parametrize(
    "dsn",
    [
        f"postgresql://app:{PASSWORD}@db.prod.example.com:5432/t",
        f"postgresql://app:{PASSWORD}@192.168.30.200:5432/t",
        f"postgresql://app:{PASSWORD}@{HOST}:abc/t",
        f"postgresql://app:{PASSWORD}@{HOST}:5432/taskdb",
        f"{GOOD}?host=postgres",
        f"postgresql://app:{PASSWORD}@[::1/t",  # urlsplit raises for this one
    ],
)
def test_error_text_never_contains_credentials_host_or_dsn(dsn, capsys):
    err = reason(dsn)
    text = str(err) + repr(err) + str(err.__cause__) + str(err.__context__ or "")
    for s in SECRETS:
        assert s not in text, s
    # and through the exit path the workers use
    with pytest.raises(SystemExit) as e:
        guard.enforce({"seed": ("OWNER_DB",)}, ["seed"], {"OWNER_DB": dsn, **ENV})
    assert e.value.code == 78
    out = capsys.readouterr()
    for s in SECRETS:
        assert s not in out.out + out.err, s
    assert "OWNER_DB" in out.err and "nothing was started" in out.err


# --- environment-wide enforcement -----------------------------------------------------------------------------------------

def test_enforce_accepts_the_driver_environment():
    guard.enforce({"seed": ("OWNER_DB",)}, ["seed"], {"OWNER_DB": GOOD, **ENV})


def test_enforce_exits_before_anything_when_the_required_dsn_is_missing(capsys):
    with pytest.raises(SystemExit) as e:
        guard.enforce({"seed": ("OWNER_DB",)}, ["seed"], ENV)
    assert e.value.code == 78
    assert "OWNER_DB: missing" in capsys.readouterr().err


def test_an_unknown_or_absent_mode_is_rejected():
    for argv in ([], ["wipe"]):
        with pytest.raises(SystemExit):
            guard.enforce({"seed": ("OWNER_DB",)}, argv, {"OWNER_DB": GOOD, **ENV})


@pytest.mark.parametrize("ambient", ["AUTH_DATABASE_URL", "DATABASE_URL", "TASK_DATABASE_URL", "TASK_DB", "APP_DB", "SOMETHING_DB_URL"])
def test_an_ambient_production_dsn_is_rejected_even_when_the_required_one_is_fine(ambient, capsys):
    env = {"OWNER_DB": GOOD, ambient: f"postgresql://app:{PASSWORD}@postgres:5432/authdb", **ENV}
    with pytest.raises(SystemExit):
        guard.enforce({"seed": ("OWNER_DB",)}, ["seed"], env)
    err = capsys.readouterr().err
    assert ambient in err and PASSWORD not in err


def test_an_ambient_dsn_that_is_also_the_throwaway_is_fine():
    guard.enforce({"seed": ("OWNER_DB",)}, ["seed"], {"OWNER_DB": GOOD, "TASK_DB": GOOD, **ENV})


# --- wiring: the guard must run before the app is imported and before any mode runs ----------------------------------------

def _first_line(tree: ast.Module, pred) -> int | None:
    lines = [n.lineno for n in ast.walk(tree) if pred(n)]
    return min(lines) if lines else None


@pytest.mark.parametrize("worker", ["chaos_worker.py", "chaos_worker_svc.py"])
def test_each_worker_calls_the_guard_before_importing_the_app_or_dispatching_a_mode(worker):
    tree = ast.parse((SCRIPTS / worker).read_text())
    top = tree.body
    guard_calls = [
        n.lineno
        for n in top
        if isinstance(n, ast.Expr)
        and isinstance(n.value, ast.Call)
        and isinstance(n.value.func, ast.Attribute)
        and n.value.func.attr == "enforce"
        and isinstance(n.value.func.value, ast.Name)
        and n.value.func.value.id == "chaos_dsn_guard"
    ]
    assert len(guard_calls) == 1, f"{worker}: expected exactly one module-level chaos_dsn_guard.enforce(...) call"
    g = guard_calls[0]
    app_import = _first_line(tree, lambda n: isinstance(n, ast.ImportFrom) and (n.module or "").split(".")[0] == "app")
    app_import_plain = _first_line(tree, lambda n: isinstance(n, ast.Import) and any(a.name.split(".")[0] == "app" for a in n.names))
    runs = _first_line(tree, lambda n: isinstance(n, ast.Call) and getattr(n.func, "attr", "") in {"run", "import_module"})
    env_reads = [
        n.lineno for n in ast.walk(tree)
        if isinstance(n, ast.Subscript) and isinstance(n.value, ast.Attribute) and n.value.attr == "environ" and n.lineno < g
        and isinstance(n.slice, ast.Constant) and n.slice.value in {"OWNER_DB", "TASK_DB", "DB"}
    ]
    assert env_reads == [], f"{worker}: reads a DSN from the environment before the guard"
    for name, line in (("app import", app_import), ("plain app import", app_import_plain), ("asyncio.run/import_module", runs)):
        assert line is None or g < line, f"{worker}: guard (line {g}) must precede the first {name} (line {line})"
    # the guard must precede EVERY top-level statement that mentions settings/db (module-level DB wiring)
    for n in top:
        src = ast.unparse(n)
        if n.lineno < g and re.search(r"\b(settings|get_engine|init_engine|create_async_engine|DELETE FROM)\b", src):
            raise AssertionError(f"{worker}: line {n.lineno} touches DB wiring before the guard")


def test_the_driver_hands_the_workers_only_its_own_container_as_the_allowed_host():
    src = (SCRIPTS / "outbox-chaos.py").read_text()
    assert '"CHAOS_ALLOWED_DB_HOST": PG' in src
    assert "chaos_dsn_guard.check_dsn(dsn, name" in src


# --- the denylist cannot drift from the real databases ----------------------------------------------------------------------

def test_every_real_database_name_is_in_the_denylist():
    sql = (Path(__file__).resolve().parents[3] / "infra/postgres/init/01-create-databases.sql").read_text()
    created = set(re.findall(r"^CREATE DATABASE\s+(\w+)\s*;", sql, re.M | re.I))
    assert created, "pattern found no CREATE DATABASE statements"
    assert created <= guard.KNOWN_APP_DATABASES, sorted(created - guard.KNOWN_APP_DATABASES)
