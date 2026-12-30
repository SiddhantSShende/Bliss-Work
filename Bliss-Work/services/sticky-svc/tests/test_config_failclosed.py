"""Production must refuse to start on leftover dev sentinels (sticky-svc mirror of auth-svc / email-worker tests)."""
from __future__ import annotations

import pytest

config = pytest.importorskip("app.config", reason="sticky-svc deps (pydantic) not installed locally; CI installs requirements.txt.")
Settings = config.Settings

GOOD_DB = "postgresql://sticky_user:not-the-dev-password@postgres:5432/stickydb?sslmode=verify-full"


def test_development_accepts_dev_defaults():
    assert Settings(tb_env="development").tb_env == "development"


@pytest.mark.parametrize("env", ["production", "prod", " Production "])
def test_production_rejects_the_dev_password(env):
    with pytest.raises(ValueError, match="dev password"):
        Settings(tb_env=env, sticky_database_url="postgresql://taskboard:taskboard_dev_pw@postgres:5432/stickydb?sslmode=verify-full", STICKY_INTERNAL_TOKEN="x" * 32)


def test_production_requires_verify_full_tls():
    with pytest.raises(ValueError, match="sslmode=verify-full"):
        Settings(tb_env="production", sticky_database_url="postgresql://sticky_user:p@postgres:5432/stickydb", STICKY_INTERNAL_TOKEN="x" * 32)


def test_production_requires_an_internal_token():
    with pytest.raises(ValueError, match="INTERNAL_TOKEN"):
        Settings(tb_env="production", sticky_database_url=GOOD_DB, STICKY_INTERNAL_TOKEN="")


def test_production_accepts_a_real_configuration():
    s = Settings(tb_env="production", sticky_database_url=GOOD_DB, STICKY_INTERNAL_TOKEN="x" * 32)
    assert s.tb_env == "production"
