from __future__ import annotations

from urllib.parse import parse_qs, urlsplit, urlunsplit
import ssl

from pydantic import Field, model_validator
from pydantic_settings import BaseSettings, SettingsConfigDict



class Settings(BaseSettings):
    """All configuration is sourced from the environment (12-factor)."""

    model_config = SettingsConfigDict(env_file=None, extra="ignore")

    billing_database_url: str = "postgresql://billing:billing_dev_pw@postgres:5432/billingdb"
    kafka_brokers: str = "kafka:9092"

    jwks_url: str = "http://auth-svc:8001/.well-known/jwks.json"
    jwt_issuer: str = "task-board"

    web_origin: str = "http://localhost:5173"
    trusted_proxy_hops: int = 1

    log_level: str = "info"
    port: int = 8010

    tb_env: str = "development"

    @model_validator(mode="after")
    def _enforce_prod_safety(self) -> "Settings":
        if self.tb_env.strip().lower() not in {"production", "prod"}:
            return self
        problems: list[str] = []
        if "billing_dev_pw" in self.billing_database_url:
            problems.append("BILLING_DATABASE_URL still uses the dev password")
        if "sslmode=verify-full" not in self.billing_database_url:
            problems.append("BILLING_DATABASE_URL must use sslmode=verify-full in production")
        if not self.internal_token:
            problems.append("BILLING_INTERNAL_TOKEN must be set in production")
        if problems:
            raise ValueError(
                "refusing to start in production with insecure configuration:\n  - "
                + "\n  - ".join(problems)
            )
        return self

    # This service's own /internal/* secret — validated against the caller's
    # X-Internal-Token (see app/routes/internal.py), mirroring task-svc's
    # TASK_INTERNAL_TOKEN. auth-svc is the only caller today (BILLING_INTERNAL_TOKEN
    # in its own config.py), and this is BILLING_INTERNAL_TOKEN in THIS service's
    # env — the two must be the same value, but each service validates its own.
    internal_token: str = Field(default="", validation_alias="BILLING_INTERNAL_TOKEN")

    # Where to ask "is this debit covered by an exemption?". The policy lives in
    # auth-svc's admin surface (the only place Super Admin grants are made), and
    # billing enforces it before charging. Empty token disables the check, which
    # is the correct behaviour for a deployment that has not enabled exemptions.
    auth_internal_base: str = Field(default="http://auth-svc:8001", validation_alias="AUTH_INTERNAL_BASE")
    auth_internal_token: str = Field(default="", validation_alias="AUTH_INTERNAL_TOKEN")

    # Donation abuse guards (app/routes/donations.py). Both count only rows this user created.
    # This gates creation only; internal AEIV snapshots, webhooks and history remain available.
    donations_enabled: bool = Field(default=True, validation_alias="DONATIONS_ENABLED")
    donation_max_per_hour: int = Field(default=10, ge=1, validation_alias="DONATION_MAX_PER_HOUR")
    # While a donor's earlier donation is still pending and younger than this, a second one is refused
    # (409, naming the open one) instead of creating another: they continue to pay the first.
    donation_open_minutes: int = Field(default=30, ge=1, validation_alias="DONATION_OPEN_MINUTES")
    # Largest single donation we accept, in whole USD. The AEIV contract allows up to 1,000,000, but the
    # card gateway's per-transaction limit is lower (INR 5 lakh when last reported, roughly USD 5,500), and a
    # larger amount only fails at checkout. OWNER DECISION: set this to the limit AEIV confirms; the default
    # is deliberately below it. A donation above it is refused HERE with a clear message, not at the gateway.
    donation_max_usd: int = Field(default=5000, ge=1, le=1_000_000, validation_alias="DONATION_MAX_USD")

    # Razorpay payment gateway — OFF by default (see app/razorpay.py). Real
    # outbound calls only happen when razorpay_enabled is true AND both
    # credentials are non-empty. Never log/echo these; never send to frontend.
    # No separate sandbox/production host (unlike the former Cashfree
    # integration) -- Razorpay distinguishes test vs live purely by which
    # key pair is configured.
    razorpay_enabled: bool = Field(default=False, validation_alias="RAZORPAY_ENABLED")
    razorpay_key_id: str = Field(default="", validation_alias="RAZORPAY_KEY_ID")
    razorpay_key_secret: str = Field(default="", validation_alias="RAZORPAY_KEY_SECRET")
    razorpay_webhook_secret: str = Field(default="", validation_alias="RAZORPAY_WEBHOOK_SECRET")
    checkout_return_url: str = Field(
        default="http://localhost:5173/billing/purchase/return",
        validation_alias="CHECKOUT_RETURN_URL",
    )

    @property
    def razorpay_config_errors(self) -> list[str]:
        """Names (never values) of required Razorpay settings that are missing
        while the integration is enabled. Empty when disabled or complete.

        The webhook secret is required as soon as the gateway is enabled:
        creating orders without it would take money we could never verify a
        webhook for, so readiness must fail closed."""
        if not self.razorpay_enabled:
            return []
        missing: list[str] = []
        if not self.razorpay_key_id:
            missing.append("RAZORPAY_KEY_ID")
        if not self.razorpay_key_secret:
            missing.append("RAZORPAY_KEY_SECRET")
        if not self.razorpay_webhook_secret:
            missing.append("RAZORPAY_WEBHOOK_SECRET")
        return missing

    @property
    def razorpay_ready(self) -> bool:
        return self.razorpay_enabled and not self.razorpay_config_errors

    @property
    def sqlalchemy_url(self) -> str:
        url = self._strip_query(self.billing_database_url)
        if url.startswith("postgresql+asyncpg://"):
            return url
        if url.startswith("postgresql://"):
            return "postgresql+asyncpg://" + url[len("postgresql://"):]
        if url.startswith("postgres://"):
            return "postgresql+asyncpg://" + url[len("postgres://"):]
        return url

    @property
    def sqlalchemy_connect_args(self) -> dict[str, object]:
        ssl_context = self._ssl_context_from_database_url(self.billing_database_url)
        connect_args: dict[str, object] = {"server_settings": {"statement_timeout": "30000"}}
        if ssl_context is not None:
            connect_args["ssl"] = ssl_context
        return connect_args

    @staticmethod
    def _strip_query(url: str) -> str:
        parts = urlsplit(url)
        return urlunsplit((parts.scheme, parts.netloc, parts.path, "", parts.fragment))

    @staticmethod
    def _ssl_context_from_database_url(url: str) -> ssl.SSLContext | None:
        query = parse_qs(urlsplit(url).query)
        sslmode = query.get("sslmode", [""])[0]
        if not sslmode or sslmode == "disable":
            return None
        cafile = query.get("sslrootcert", [""])[0]
        context = ssl.create_default_context(cafile=cafile) if cafile else ssl.create_default_context()
        context.check_hostname = sslmode == "verify-full"
        context.verify_mode = ssl.CERT_REQUIRED
        return context


settings = Settings()
