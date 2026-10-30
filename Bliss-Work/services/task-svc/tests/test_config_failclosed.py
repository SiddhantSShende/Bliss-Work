"""Fail-closed production config guard (``Settings._enforce_prod_safety``).

See auth-svc/tests/test_config_failclosed.py — same contract, task-svc fields.
``internal_token`` (this service's OWN /internal/* secret) is populated from
TASK_INTERNAL_TOKEN, and ``messaging_internal_token`` (used to call
messaging-svc) from MESSAGING_INTERNAL_TOKEN — two distinct per-callee secrets
since docs/AUTH_AUTHZ_REMEDIATION_PLAN.md Phase 2, so both are set via
monkeypatch rather than a kwarg. Pure-logic; skips cleanly if pydantic isn't
installed locally.
"""
from __future__ import annotations

import pytest

config = pytest.importorskip(
    "app.config",
    reason="task-svc deps (pydantic) not installed locally; CI installs requirements.txt.",
)
Settings = config.Settings
ValidationError = pytest.importorskip("pydantic").ValidationError

GOOD = dict(
    tb_env="production",
    data_master_passphrase="A" * 48,
    data_master_salt="B" * 24,
    data_blind_index_key="C" * 48,
    task_database_url=(
        "postgresql://task_user:realpw@postgres:5432/taskdb"
        "?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt"
    ),
    # Phase 3C: DATA_KEK_PROVIDER=kms is now mandatory in production, so a
    # "good" config must include valid kms settings too.
    data_kek_provider="kms",
    data_kms_backend="vault-transit",
    data_kms_key_id="taskboard-dek",
    vault_addr="https://vault:8200",
    vault_token="s.xxxx",
)


def _set_both_internal_tokens(monkeypatch):
    monkeypatch.setenv("TASK_INTERNAL_TOKEN", "t" * 32)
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
        {"task_database_url": "postgresql://taskboard:taskboard_dev_pw@postgres:5432/taskdb?sslmode=verify-full"},
        {"task_database_url": "postgresql://task_user:realpw@postgres:5432/taskdb"},  # no sslmode
        {"data_kek_provider": "kms", "data_kms_key_id": ""},
    ],
)
def test_prod_rejects_each_sentinel(monkeypatch, override):
    _set_both_internal_tokens(monkeypatch)
    with pytest.raises(ValidationError):
        Settings(**{**GOOD, **override})


def test_prod_requires_internal_token(monkeypatch):
    monkeypatch.setenv("MESSAGING_INTERNAL_TOKEN", "m" * 32)
    monkeypatch.delenv("TASK_INTERNAL_TOKEN", raising=False)
    with pytest.raises(ValidationError):
        Settings(**GOOD)


def test_prod_requires_messaging_internal_token(monkeypatch):
    monkeypatch.setenv("TASK_INTERNAL_TOKEN", "t" * 32)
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
    """Leaving DATA_KEK_PROVIDER unset defaults to 'dev', the accepted
    historical default."""
    _set_both_internal_tokens(monkeypatch)
    good_without_provider = {k: v for k, v in GOOD.items() if k != "data_kek_provider"}
    Settings(**good_without_provider)  # must not raise


def test_prod_rejects_invalid_provider(monkeypatch):
    _set_both_internal_tokens(monkeypatch)
    with pytest.raises(ValidationError, match="DATA_KEK_PROVIDER"):
        Settings(**{**GOOD, "data_kek_provider": "not-a-real-provider"})


def test_prod_accepts_kms_provider_with_valid_kms_config(monkeypatch):
    _set_both_internal_tokens(monkeypatch)
    Settings(**GOOD)  # GOOD already sets data_kek_provider="kms" + valid vault fields


def test_dev_mode_still_allows_dev_provider():
    # Non-production: the dev provider (the default) must remain unaffected.
    Settings(tb_env="development", data_kek_provider="dev")


def test_prod_rejects_plaintext_vault_addr(monkeypatch):
    """The DEK and the Vault token both cross VAULT_ADDR in cleartext over
    plain HTTP — see KMSKEKProvider._transit in services/shared/crypto."""
    _set_both_internal_tokens(monkeypatch)
    with pytest.raises(ValidationError, match="https://"):
        Settings(**{**GOOD, "vault_addr": "http://vault:8200"})
