"""Fail-closed production config guard (``Settings._enforce_prod_safety``).

See auth-svc/tests/test_config_failclosed.py — same contract, billing-svc
fields. ``internal_token`` carries a ``validation_alias``
(BILLING_INTERNAL_TOKEN), so it's set via monkeypatch env var rather than a
kwarg, matching task-svc/integrations-svc's convention for the same reason.
Pure-logic; skips cleanly if pydantic isn't installed locally.
"""
from __future__ import annotations

import datetime

import pytest

config = pytest.importorskip(
    "app.config",
    reason="billing-svc deps (pydantic) not installed locally; CI installs requirements.txt.",
)
Settings = config.Settings
ValidationError = pytest.importorskip("pydantic").ValidationError


def _write_dummy_ca_cert(path) -> None:
    """`Settings.sqlalchemy_connect_args` passes `sslrootcert` straight to
    `ssl.create_default_context(cafile=...)`, which requires the path to
    exist and contain a real PEM certificate — it's never network-verified
    here, just parsed, so a throwaway self-signed cert is enough."""
    cryptography = pytest.importorskip("cryptography")
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import rsa
    from cryptography.x509.oid import NameOID

    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    subject = issuer = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "billing-svc-test-ca")])
    cert = (
        x509.CertificateBuilder()
        .subject_name(subject)
        .issuer_name(issuer)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(datetime.datetime.now(datetime.timezone.utc))
        .not_valid_after(datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(days=1))
        .sign(key, hashes.SHA256())
    )
    path.write_bytes(cert.public_bytes(serialization.Encoding.PEM))

GOOD = dict(
    tb_env="production",
    billing_database_url=(
        "postgresql://billing_user:realpw@postgres:5432/billingdb"
        "?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt"
    ),
)


def _set_internal_token(monkeypatch):
    monkeypatch.setenv("BILLING_INTERNAL_TOKEN", "t" * 32)


def test_dev_mode_allows_defaults():
    Settings(tb_env="development")  # dev defaults accepted, no TLS required


def test_prod_good_config_passes(monkeypatch):
    _set_internal_token(monkeypatch)
    Settings(**GOOD)


def test_prod_rejects_dev_password(monkeypatch):
    _set_internal_token(monkeypatch)
    with pytest.raises(ValidationError, match="dev password"):
        Settings(
            **{
                **GOOD,
                "billing_database_url": (
                    "postgresql://billing:billing_dev_pw@postgres:5432/billingdb"
                    "?sslmode=verify-full"
                ),
            }
        )


def test_prod_rejects_missing_sslmode(monkeypatch):
    _set_internal_token(monkeypatch)
    with pytest.raises(ValidationError, match="verify-full"):
        Settings(
            **{
                **GOOD,
                "billing_database_url": "postgresql://billing_user:realpw@postgres:5432/billingdb",
            }
        )


def test_prod_rejects_sslmode_disable(monkeypatch):
    _set_internal_token(monkeypatch)
    with pytest.raises(ValidationError, match="verify-full"):
        Settings(
            **{
                **GOOD,
                "billing_database_url": (
                    "postgresql://billing_user:realpw@postgres:5432/billingdb?sslmode=disable"
                ),
            }
        )


def test_prod_rejects_sslmode_require(monkeypatch):
    """`require` only encrypts the wire; it doesn't verify the server cert or
    hostname, so it's still MITM-able and must be rejected in production."""
    _set_internal_token(monkeypatch)
    with pytest.raises(ValidationError, match="verify-full"):
        Settings(
            **{
                **GOOD,
                "billing_database_url": (
                    "postgresql://billing_user:realpw@postgres:5432/billingdb?sslmode=require"
                ),
            }
        )


def test_prod_requires_internal_token(monkeypatch):
    monkeypatch.delenv("BILLING_INTERNAL_TOKEN", raising=False)
    with pytest.raises(ValidationError, match="BILLING_INTERNAL_TOKEN"):
        Settings(**GOOD)


def test_prod_ssl_context_enforces_hostname_verification(monkeypatch, tmp_path):
    """Even outside the fail-closed gate, verify-full must yield an SSL
    context with hostname checking and cert verification turned on."""
    _set_internal_token(monkeypatch)
    ca_path = tmp_path / "ca.crt"
    _write_dummy_ca_cert(ca_path)
    settings = Settings(
        **{
            **GOOD,
            "billing_database_url": (
                f"postgresql://billing_user:realpw@postgres:5432/billingdb"
                f"?sslmode=verify-full&sslrootcert={ca_path}"
            ),
        }
    )
    connect_args = settings.sqlalchemy_connect_args
    ssl_context = connect_args["ssl"]
    assert ssl_context.check_hostname is True
    import ssl as ssl_module

    assert ssl_context.verify_mode == ssl_module.CERT_REQUIRED
