"""Fail-closed production config guard (``Settings._enforce_prod_safety``).

See auth-svc/tests/test_config_failclosed.py — same contract,
integrations-svc fields. ``internal_token`` and ``messaging_internal_token``
carry a ``validation_alias`` (INTEGRATIONS_INTERNAL_TOKEN /
MESSAGING_INTERNAL_TOKEN), so they're set via monkeypatch env vars rather than
kwargs, matching task-svc's convention for the same reason. Pure-logic; skips
cleanly if pydantic isn't installed locally.
"""
from __future__ import annotations

import pytest

config = pytest.importorskip(
    "app.config",
    reason="integrations-svc deps (pydantic) not installed locally; CI installs requirements.txt.",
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
    integrations_database_url=(
        "postgresql://integrations_user:realpw@postgres:5432/integrationsdb"
        "?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt"
    ),
    public_base_url="https://app.example.test",
    data_kek_provider="kms",
    data_kms_backend="vault-transit",
    data_kms_key_id="taskboard-dek",
    vault_addr="https://vault:8200",
    vault_token="s.xxxx",
)


def _set_both_internal_tokens(monkeypatch):
    monkeypatch.setenv("INTEGRATIONS_INTERNAL_TOKEN", "t" * 32)
    monkeypatch.setenv("MESSAGING_INTERNAL_TOKEN", "m" * 32)


def test_dev_mode_allows_defaults():
    Settings(tb_env="development")  # dev defaults accepted


def test_prod_good_config_passes(monkeypatch):
    _set_both_internal_tokens(monkeypatch)
    Settings(**GOOD)


@pytest.mark.parametrize(
    "override",
    [
        {"data_master_passphrase": "dev-master-passphrase-change-me"},
        {"data_master_salt": "dev-master-salt-change-me-16+bytes"},
        {"data_blind_index_key": "dev-blind-index-key-change-me-32+bytes"},
        {
            "integrations_database_url": (
                "postgresql://taskboard:taskboard_dev_pw@postgres:5432/integrationsdb?sslmode=verify-full"
            )
        },
        {
            "integrations_database_url": "postgresql://integrations_user:realpw@postgres:5432/integrationsdb"
        },  # no sslmode
        {"public_base_url": ""},
        {"data_kek_provider": "kms", "data_kms_key_id": ""},
    ],
)
def test_prod_rejects_each_sentinel(monkeypatch, override):
    _set_both_internal_tokens(monkeypatch)
    with pytest.raises(ValidationError):
        Settings(**{**GOOD, **override})


def test_prod_requires_internal_token(monkeypatch):
    monkeypatch.setenv("MESSAGING_INTERNAL_TOKEN", "m" * 32)
    monkeypatch.delenv("INTEGRATIONS_INTERNAL_TOKEN", raising=False)
    with pytest.raises(ValidationError):
        Settings(**GOOD)


def test_prod_requires_messaging_internal_token(monkeypatch):
    monkeypatch.setenv("INTEGRATIONS_INTERNAL_TOKEN", "t" * 32)
    monkeypatch.delenv("MESSAGING_INTERNAL_TOKEN", raising=False)
    with pytest.raises(ValidationError):
        Settings(**GOOD)


# ── DATA_KEK_PROVIDER is opt-in in production: "dev" is an accepted provider;
# "kms" is opt-in and validated strictly when selected; only an unrecognized
# value is rejected outright. ────────────────────────────────────────────────


def test_prod_accepts_dev_provider(monkeypatch):
    _set_both_internal_tokens(monkeypatch)
    Settings(**{**GOOD, "data_kek_provider": "dev"})  # must not raise


def test_prod_accepts_missing_provider_default(monkeypatch):
    _set_both_internal_tokens(monkeypatch)
    good_without_provider = {k: v for k, v in GOOD.items() if k != "data_kek_provider"}
    Settings(**good_without_provider)  # must not raise


def test_prod_rejects_invalid_provider(monkeypatch):
    _set_both_internal_tokens(monkeypatch)
    with pytest.raises(ValidationError, match="DATA_KEK_PROVIDER"):
        Settings(**{**GOOD, "data_kek_provider": "not-a-real-provider"})


def test_prod_accepts_kms_provider_with_valid_kms_config(monkeypatch):
    _set_both_internal_tokens(monkeypatch)
    Settings(**GOOD)


def test_dev_mode_still_allows_dev_provider():
    Settings(tb_env="development", data_kek_provider="dev")


def test_prod_rejects_plaintext_vault_addr(monkeypatch):
    """The DEK and the Vault token both cross VAULT_ADDR in cleartext over
    plain HTTP — see KMSKEKProvider._transit in services/shared/crypto."""
    _set_both_internal_tokens(monkeypatch)
    with pytest.raises(ValidationError, match="https://"):
        Settings(**{**GOOD, "vault_addr": "http://vault:8200"})
