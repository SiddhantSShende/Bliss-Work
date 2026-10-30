"""Fail-closed production config guard (``Settings._enforce_prod_safety``).

See auth-svc/tests/test_config_failclosed.py — same contract, telemetry-svc
fields. ``auth_internal_token`` is this service's forwarding token for
file-access audit events (sourced from AUTH_INTERNAL_TOKEN), distinct from
the DB/cookie checks the other services have. Pure-logic; skips cleanly if
pydantic isn't installed locally.
"""
from __future__ import annotations

import pytest

config = pytest.importorskip(
    "app.config",
    reason="telemetry-svc deps (pydantic) not installed locally; CI installs requirements.txt.",
)
Settings = config.Settings
ValidationError = pytest.importorskip("pydantic").ValidationError

# A fully-valid production config (overridable per-case). Includes a valid
# kms KEK provider config -- Phase 3C made DATA_KEK_PROVIDER=kms mandatory in
# production.
GOOD = dict(
    tb_env="production",
    data_master_passphrase="A" * 48,
    data_master_salt="B" * 24,
    data_blind_index_key="C" * 48,
    auth_internal_token="t" * 32,
    telemetry_database_url=(
        "postgresql://telemetry_user:realpw@postgres:5432/telemetrydb"
        "?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt"
    ),
    data_kek_provider="kms",
    data_kms_backend="vault-transit",
    data_kms_key_id="taskboard-dek",
    vault_addr="https://vault:8200",
    vault_token="s.xxxx",
)


def test_dev_mode_allows_defaults():
    Settings(tb_env="development")  # dev defaults accepted


def test_prod_good_config_passes():
    Settings(**GOOD)


@pytest.mark.parametrize(
    "override",
    [
        {"data_master_passphrase": "dev-master-passphrase-change-me"},
        {"data_master_salt": "dev-master-salt-change-me-16+bytes"},
        {"data_blind_index_key": "dev-blind-index-key-change-me-32+bytes"},
        {
            "telemetry_database_url": (
                "postgresql://taskboard:taskboard_dev_pw@postgres:5432/telemetrydb?sslmode=verify-full"
            )
        },
        {
            "telemetry_database_url": "postgresql://telemetry_user:realpw@postgres:5432/telemetrydb"
        },  # no sslmode
        {"auth_internal_token": ""},
        {"data_kek_provider": "kms", "data_kms_key_id": ""},
    ],
)
def test_prod_rejects_each_sentinel(override):
    with pytest.raises(ValidationError):
        Settings(**{**GOOD, **override})


# ── DATA_KEK_PROVIDER is opt-in in production: "dev" is an accepted provider;
# "kms" is opt-in and validated strictly when selected; only an unrecognized
# value is rejected outright. ────────────────────────────────────────────────


def test_prod_accepts_dev_provider():
    Settings(**{**GOOD, "data_kek_provider": "dev"})  # must not raise


def test_prod_accepts_missing_provider_default():
    good_without_provider = {k: v for k, v in GOOD.items() if k != "data_kek_provider"}
    Settings(**good_without_provider)  # must not raise


def test_prod_rejects_invalid_provider():
    with pytest.raises(ValidationError, match="DATA_KEK_PROVIDER"):
        Settings(**{**GOOD, "data_kek_provider": "not-a-real-provider"})


def test_prod_accepts_kms_provider_with_valid_kms_config():
    Settings(**GOOD)


def test_dev_mode_still_allows_dev_provider():
    Settings(tb_env="development", data_kek_provider="dev")


def test_prod_rejects_plaintext_vault_addr():
    """The DEK and the Vault token both cross VAULT_ADDR in cleartext over
    plain HTTP — see KMSKEKProvider._transit in services/shared/crypto."""
    with pytest.raises(ValidationError, match="https://"):
        Settings(**{**GOOD, "vault_addr": "http://vault:8200"})
