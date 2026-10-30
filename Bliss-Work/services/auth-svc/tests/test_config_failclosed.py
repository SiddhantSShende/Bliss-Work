"""Fail-closed production config guard (``Settings._enforce_prod_safety``).

When ``TB_ENV=production`` the service MUST refuse to boot if any dev sentinel
remains (crypto keys, dev DB password, non-TLS DB, insecure cookie, missing
internal token, half-configured KMS). In dev/test (no ``TB_ENV``) the defaults are
fine and nothing is enforced. These are pure-logic checks against the real
production ``Settings`` model; skip cleanly if pydantic isn't installed locally.
"""
from __future__ import annotations

import pytest

config = pytest.importorskip(
    "app.config",
    reason="auth-svc deps (pydantic) not installed locally; CI installs requirements.txt.",
)
Settings = config.Settings
ValidationError = pytest.importorskip("pydantic").ValidationError

# A fully-valid production config (overridable per-case). Defaults to a valid
# kms KEK provider config so override-based tests exercise the kms-specific
# checks; "dev" is an equally accepted provider -- see the tests below.
GOOD = dict(
    tb_env="production",
    data_master_passphrase="A" * 48,
    data_master_salt="B" * 24,
    data_blind_index_key="C" * 48,
    auth_database_url=(
        "postgresql://auth_user:realpw@postgres:5432/authdb"
        "?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt"
    ),
    cookie_secure=True,
    data_kek_provider="kms",
    data_kms_backend="vault-transit",
    data_kms_key_id="taskboard-dek",
    vault_addr="https://vault:8200",
    vault_token="s.xxxx",
)


def test_dev_mode_allows_defaults(monkeypatch):
    monkeypatch.delenv("AUTH_INTERNAL_TOKEN", raising=False)
    # No TB_ENV => development => dev defaults are accepted, no raise.
    Settings(tb_env="development")


def test_prod_good_config_passes(monkeypatch):
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    Settings(**GOOD)  # must not raise


@pytest.mark.parametrize(
    "override",
    [
        {"data_master_passphrase": "dev-master-passphrase-change-me"},
        {"data_master_salt": "dev-master-salt-change-me-16+bytes"},
        {"data_blind_index_key": "dev-blind-index-key-change-me-32+bytes"},
        {"auth_database_url": "postgresql://taskboard:taskboard_dev_pw@postgres:5432/authdb?sslmode=verify-full"},
        {"auth_database_url": "postgresql://auth_user:realpw@postgres:5432/authdb"},  # no sslmode
        {"cookie_secure": False},
        {"data_kek_provider": "kms", "data_kms_key_id": ""},  # kms without key id
    ],
)
def test_prod_rejects_each_sentinel(monkeypatch, override):
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    with pytest.raises(ValidationError):
        Settings(**{**GOOD, **override})


# ── DATA_KEK_PROVIDER is opt-in in production: "dev" (DevKEKProvider) is an
# accepted provider as long as the dev-sentinel checks above already reject
# its default passphrase/salt; "kms" is opt-in and validated strictly when
# selected. Only an unrecognized value is rejected outright. ─────────────────


def test_prod_accepts_dev_provider(monkeypatch):
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    Settings(**{**GOOD, "data_kek_provider": "dev"})  # must not raise


def test_prod_accepts_missing_provider_default(monkeypatch):
    """Leaving DATA_KEK_PROVIDER unset defaults to 'dev', same as ec9aec6 and
    earlier -- an unconfigured provider is the accepted historical default,
    not a startup failure."""
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    good_without_provider = {k: v for k, v in GOOD.items() if k != "data_kek_provider"}
    Settings(**good_without_provider)  # must not raise


def test_prod_rejects_invalid_provider(monkeypatch):
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    with pytest.raises(ValidationError, match="DATA_KEK_PROVIDER"):
        Settings(**{**GOOD, "data_kek_provider": "not-a-real-provider"})


def test_prod_accepts_kms_provider_with_valid_kms_config(monkeypatch):
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    Settings(**GOOD)  # GOOD already sets data_kek_provider="kms" + valid vault fields


def test_dev_mode_still_allows_dev_provider(monkeypatch):
    monkeypatch.delenv("AUTH_INTERNAL_TOKEN", raising=False)
    # Non-production: the dev provider (the default) must remain unaffected.
    Settings(tb_env="development", data_kek_provider="dev")


def test_prod_requires_internal_token(monkeypatch):
    monkeypatch.delenv("AUTH_INTERNAL_TOKEN", raising=False)
    with pytest.raises(ValidationError):
        Settings(**GOOD)


def test_prod_kms_happy_path(monkeypatch):
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    Settings(
        **{
            **GOOD,
            "data_kek_provider": "kms",
            "data_kms_backend": "vault-transit",
            "data_kms_key_id": "taskboard-dek",
            "vault_addr": "https://vault:8200",
            "vault_token": "s.xxxx",
        }
    )


def test_prod_rejects_plaintext_vault_addr(monkeypatch):
    """The DEK and the Vault token both cross VAULT_ADDR in cleartext over
    plain HTTP — see KMSKEKProvider._transit in services/shared/crypto."""
    monkeypatch.setenv("AUTH_INTERNAL_TOKEN", "t" * 32)
    with pytest.raises(ValidationError, match="https://"):
        Settings(**{**GOOD, "vault_addr": "http://vault:8200"})
