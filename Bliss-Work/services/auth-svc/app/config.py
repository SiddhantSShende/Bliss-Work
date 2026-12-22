"""Environment-driven configuration (12-factor)."""
from __future__ import annotations

import os
import ssl
from urllib.parse import parse_qs, urlsplit, urlunsplit

from pydantic import Field, model_validator
from pydantic_settings import BaseSettings, SettingsConfigDict


class Settings(BaseSettings):
    model_config = SettingsConfigDict(env_file=None, extra="ignore")

    # Database
    auth_database_url: str = "postgresql://taskboard:taskboard_dev_pw@postgres:5432/authdb"

    # Kafka
    kafka_brokers: str = "kafka:9092"

    # JWT / signing
    jwt_issuer: str = "task-board"
    # 5 minutes, not 15: verify_bearer (security/auth_dep.py) is purely
    # stateless with no revocation check, so logout cannot invalidate an
    # already-issued access token — only the refresh-token family. Shortening
    # the TTL bounds that residual window instead of adding a cross-service
    # revocation store (every JWT-verifying service — 5 Python/Go services —
    # would need one). Logout revokes the refresh-token family; an access
    # token issued just before logout may remain valid until it expires. See
    # docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 8.
    jwt_access_ttl_seconds: int = 300
    jwt_refresh_ttl_seconds: int = 2592000
    jwt_private_key_path: str = "/keys/ed25519_private.pem"
    jwt_public_key_path: str = "/keys/ed25519_public.pem"
    jwt_kid: str = "dev-ed25519-1"
    jwks_url: str = "http://auth-svc:8001/.well-known/jwks.json"

    # ── Super Admin (platform-wide, single operator credential) ──────────────
    # Deliberately NOT a row in `users`/`orgs` and NOT created by any
    # registration endpoint — the only way to set this credential is for
    # whoever controls the deployment's environment to configure it here.
    # Empty (the default) disables the surface entirely: routes/super_admin.py
    # answers 503 rather than silently accepting any password.
    #
    # SUPER_ADMIN_PASSWORD_HASH is an Argon2id hash (see security/passwords.py),
    # never the plaintext password. For local setup, use
    # reset_super_admin.py from the project root to provision or rotate it safely.
    super_admin_email: str = ""
    super_admin_password_hash: str = ""
    # Longer than jwt_access_ttl_seconds (5 min): this surface has no refresh
    # token (no `users` row to rotate one against), so a short TTL would force
    # a re-login every few minutes. Still bounded, and the only mitigation
    # logout has — see routes/super_admin.py.
    super_admin_session_ttl_seconds: int = 3600

    # ── Admin Panel read models ───────────────────────────────────────────────
    # The admin API lives in auth-svc because the Super Admin credential and its
    # JWKS-verified role already do. It reads the platform's analytics from the
    # OWNING services' databases instead of copying them: authdb (accounts),
    # telemetrydb (activity), and billingdb (credits/revenue) when that service
    # is deployed. These are READ-ONLY, cross-service connections used only by
    # routes gated on require_super_admin.
    #
    # Empty means "derive the same host/credentials as auth_database_url with
    # this database name". That keeps local development working with the dev
    # role already configured, while production can set the explicit URLs to
    # least-privileged read roles. A database that is absent or unreachable is
    # reported as unavailable by /admin/v1/* — never as zero-filled fake data.
    admin_telemetry_database_url: str = Field(
        default="", validation_alias="TELEMETRY_DATABASE_URL"
    )
    admin_billing_database_url: str = Field(
        default="", validation_alias="BILLING_DATABASE_URL"
    )

    # Public URLs
    web_origin: str = "http://localhost:5173"
    invite_base_url: str = "http://localhost:5173/invite"

    # ── billing-svc (credit enforcement on membership/role changes) ───────────
    # OPTIONAL, same "feature unavailable" posture as other cross-service bases
    # in this repo: a deployment that leaves this unset gets the pre-billing-svc
    # behavior (membership/role changes always allowed) rather than a hard
    # dependency on a service that may not exist in every deployment yet.
    billing_internal_base: str = ""
    billing_internal_token: str = Field(default="", validation_alias="BILLING_INTERNAL_TOKEN")

    # ── AEIV billing (sole commercial billing authority) ──────────────────────
    # AEIV owns plans, prices, checkout, Razorpay and payment truth. BlissWork
    # only consumes verified entitlements. Secrets are never logged or sent to
    # the browser. Format: "kid:secret,kid2:secret2" (>= 32 chars each).
    #   AEIV_EVENT_SECRETS: keys AEIV signs events with (accept ALL).
    #   AEIV_API_SECRETS:   keys BlissWork signs hand-over tokens / pull calls
    #                       with (the FIRST one signs).
    aeiv_billing_origin: str = "https://aeivinternational.com"
    aeiv_billing_page_url: str = "https://aeivinternational.com/billing/blisswork"
    aeiv_api_base: str = "https://aeivinternational.com/billing/api/integrations/blisswork"
    aeiv_event_secrets: str = ""
    aeiv_api_secrets: str = ""
    # A subscription confers paid access only after payment evidence (`payment.reference`) from a signed AEIV event or
    # signed pull was recorded for it (billing/snapshot_rules.py). Turn this off ONLY if AEIV's real payloads do not
    # carry a payment reference and the owner accepts relying on `grants_access` + status alone.
    aeiv_require_payment_evidence: bool = Field(default=True, validation_alias="AEIV_REQUIRE_PAYMENT_EVIDENCE")
    aeiv_max_seats: int = Field(default=10000, ge=1, le=100000, validation_alias="AEIV_MAX_SEATS")
    # Seats are SOLD up to these totals per subscription: AEIV's catalogue (`maxQuantity`) caps BLISS_SEAT_MONTHLY and BLISS_SEAT_ANNUAL at 1000
    # and its add-seats token refuses `additional_qty` above 1000 or a total above 1000. `aeiv_max_seats` above is only the sanity bound for a
    # quantity inside a snapshot (AEIV's snapshot validator allows up to 10000); a seat PURCHASE is limited by the plan's own ceiling.
    aeiv_max_seats_monthly: int = Field(default=1000, ge=1, le=100000, validation_alias="AEIV_MAX_SEATS_MONTHLY")
    aeiv_max_seats_annual: int = Field(default=1000, ge=1, le=100000, validation_alias="AEIV_MAX_SEATS_ANNUAL")
    # Kill switch for NEW additional-seat purchases (the add_seats hand-over and the Add seats action). OFF unless an operator turns it on.
    # It stops nothing that already happened: a purchase that was paid is still received, validated and reconciled, ordinary
    # subscription management is unaffected, and so is every other kind of hand-over (docs/aeiv-seat-final-remediation.md, section 8).
    aeiv_add_seats_enabled: bool = Field(default=False, validation_alias="AEIV_ADD_SEATS_ENABLED")
    # What a payment reference must look like to count as payment evidence. The contract (4.2) says it is the Razorpay
    # payment_id; Razorpay's own ids are `pay_...` (orders are `order_...`, invoices `inv_...`), so an AEIV order id, a
    # checkout-session id or an invoice id never qualifies. Override only once AEIV documents its exact reference format.
    aeiv_payment_reference_pattern: str = Field(default=r"^pay_[A-Za-z0-9]{1,60}$", validation_alias="AEIV_PAYMENT_REFERENCE_PATTERN")
    # ── Permanent-deletion safeguards (app/billing/deletion.py, backup_verification.py) ──────────────────────────────
    # Directory holding backup MANIFESTS (see backup_verification.py for the schema). EMPTY = no verification facility is
    # configured, and permanent deletion stays blocked: there is no "assume a backup exists" mode.
    billing_backup_manifest_dir: str = Field(default="", validation_alias="BILLING_BACKUP_MANIFEST_DIR")
    billing_backup_max_age_hours: int = Field(default=26, ge=1, le=24 * 30, validation_alias="BILLING_BACKUP_MAX_AGE_HOURS")
    billing_backup_verify_timeout_seconds: int = Field(default=600, ge=1, le=3600, validation_alias="BILLING_BACKUP_VERIFY_TIMEOUT_SECONDS")
    # The verified evidence must still be this fresh when the irreversible purge runs (a lock wait must not stretch it).
    billing_backup_evidence_ttl_seconds: int = Field(default=300, ge=1, le=3600, validation_alias="BILLING_BACKUP_EVIDENCE_TTL_SECONDS")
    # Ed25519 PUBLIC key (PEM) that signs backup manifests and restore evidence (the private key stays on the backup host). Without it nothing is
    # trusted and deletion stays blocked. Restore evidence is MANDATORY: there is no setting that turns it off.
    billing_backup_manifest_pubkey_file: str = Field(default="", validation_alias="BILLING_BACKUP_MANIFEST_PUBKEY_FILE")
    billing_backup_restore_test_max_age_hours: int = Field(default=24 * 8, ge=1, le=24 * 90, validation_alias="BILLING_BACKUP_RESTORE_TEST_MAX_AGE_HOURS")
    # AEIV deletion notices (app/billing/aeiv_deletion_notice.py)
    billing_aeiv_notice_max_attempts: int = Field(default=12, ge=1, le=100, validation_alias="BILLING_AEIV_NOTICE_MAX_ATTEMPTS")
    # Public app URL AEIV validates `return_url` against (BLISSWORK_APP_URL).
    blisswork_app_url: str = ""
    # How far behind the feed's head the replay starts: AEIV can commit an event with a LOWER id after a
    # higher one was already served, so every run re-reads this much already-read feed (deduplicated).
    aeiv_feed_lookback_minutes: int = Field(default=120, ge=5, le=10080, validation_alias="AEIV_FEED_LOOKBACK_MINUTES")
    # Policy (configuration, not code).
    billing_trial_days: int = 7
    billing_trial_member_limit: int = 9
    billing_renewal_reminder_days: int = 3
    billing_recovery_hours: int = 48
    billing_deletion_days: int = 7
    billing_deletion_warning_hours: int = 24

    # ── doc-converter (Office Document Sandbox) ───────────────────────────────
    # OPTIONAL, same "feature unavailable" posture as billing_internal_base:
    # unset disables .xlsx/.xls bulk-invite import (TXT/CSV import is unaffected,
    # it never touches this). Reached over the `converter` internal-only Docker
    # network, the same way messaging-svc already does for chat-attachment
    # previews — see services/messaging-svc/internal/convert/client.go.
    doc_converter_base: str = Field(default="", validation_alias="AUTH_SVC_DOC_CONVERTER_URL")

    # ── Observability (admin monitoring page, /admin/v1/monitoring/*) ────────
    # OPTIONAL, same posture as billing_internal_base: unset means the
    # monitoring endpoints report `available: false` instead of erroring, so a
    # deployment that never enabled the `observability` compose profile isn't
    # broken by this. In-network compose DNS names, not the host-published
    # 127.0.0.1 ports (those are for a human's browser, not this service).
    prometheus_url: str = Field(default="http://prometheus:9090", validation_alias="PROMETHEUS_URL")
    alertmanager_url: str = Field(default="http://alertmanager:9093", validation_alias="ALERTMANAGER_URL")
    # Public URL for the "open in Grafana" link the admin UI renders — NOT used
    # for any server-to-server call, so it's fine for this to be the
    # browser-reachable host:port rather than the in-network name.
    grafana_public_url: str = Field(default="http://localhost:3000", validation_alias="GRAFANA_PUBLIC_URL")

    # Base URLs for the emailed password-reset and email-verification links.
    # These MUST point at the WEB app (browser), not the desktop app — the
    # emailed link opens in a browser. `?token=<raw>` is appended.
    reset_password_url: str = "http://localhost:5173/reset-password"
    verify_email_url: str = "http://localhost:5173/verify-email"

    # Single-use email-token TTLs. Reset is short (an emailed secret that grants
    # a password change); verification is longer (lower-risk, higher-latency).
    reset_token_ttl_minutes: int = 30
    email_verify_ttl_hours: int = 48

    # Login hardening. After `login_max_failed_attempts` bad passwords an account
    # is locked for `lockout_minutes` (throttles password-spraying that rotates
    # IPs, which per-IP rate limits don't catch). require_email_verification, when
    # true, blocks login until the email is confirmed (default off so a brand-new
    # org admin and pre-existing prod users are never locked out on rollout).
    login_max_failed_attempts: int = 8
    lockout_minutes: int = 15
    require_email_verification: bool = False

    # ── MFA (TOTP) ────────────────────────────────────────────────────────────
    # Lifetime of the server-only "MFA pending" token minted after a correct
    # password when a second factor is still owed. Short: it exists only to
    # ferry the caller from POST /auth/login to the challenge-verify endpoint
    # in the same page load. See docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 7.
    mfa_pending_ttl_minutes: int = 5
    # When an org toggles require_mfa_for_admins on, non-enrolled admins get
    # this many days' warning (banner, not a lockout) before login starts
    # blocking at the password step until they enroll.
    mfa_grace_period_days: int = 14

    # How long a requested org deletion stays cancellable before the purge job
    # will act on it. Long enough that a mistake is caught by a human coming
    # back on Monday, and long enough that at least one nightly backup was taken
    # while the data still existed — the purge is scheduled after the backup for
    # exactly that reason. Lowering this below one day removes both properties.
    org_delete_grace_days: int = 7

    # ── CAPTCHA (login + account creation) ───────────────────────────────────
    # Off switch for dev/CI/automated tooling (scripts/security-authz.ts, the
    # e2e seed step) that cannot solve an image challenge — production sets
    # this true. When false, /auth/captcha still works but login/create_org
    # skip the check entirely rather than silently accepting any value.
    captcha_enabled: bool = True
    captcha_length: int = 6
    captcha_ttl_seconds: int = 300
    # Wrong guesses allowed against ONE captcha_id before it is invalidated
    # outright (forcing a fresh fetch) — independent of, and in addition to,
    # the per-IP rate limits on /auth/captcha, /auth/login and /auth/orgs.
    captcha_max_attempts: int = 5
    # Per-IP budget for GET /auth/captcha itself (requests/minute) — wired into
    # rate_limit.py's existing _SENSITIVE_LIMITS rather than a second limiter,
    # since fetching a challenge is otherwise free and would itself become a
    # DoS/enumeration vector without a budget.
    captcha_rate_limit_per_minute: int = 20
    # Client platforms whose /auth/login skips the CAPTCHA (comma-separated,
    # lower-case; empty = nobody is exempt). A product decision: macOS and iOS
    # sign-ins are not challenged. The platform is DECLARED by the client
    # (LoginRequest.clientPlatform) and cannot be verified, so this is a policy
    # switch rather than a control a hostile client has to honour — setting it
    # empty puts the CAPTCHA back on every platform without a code change.
    # Never applies to /auth/orgs.
    captcha_exempt_platforms: str = "macos,ios"

    # Redis for distributed rate limiting (honest across pods). Empty = in-process
    # fallback (per-pod, fails open). slowapi_storage_uri overrides redis_url for
    # the slowapi limiter specifically; usually set both to the same redis:// URL.
    redis_url: str = ""
    slowapi_storage_uri: str = ""

    # Refresh-cookie security. `secure` MUST be True in production so the cookie
    # is only sent over TLS; driven by env (COOKIE_SECURE) so a prod deploy flips
    # it without a code change instead of relying on someone remembering to edit
    # cookies.py. samesite "lax" works when the web app and auth-svc share a
    # registrable domain; set "none" (with secure=True) for cross-site.
    cookie_secure: bool = False
    cookie_samesite: str = "lax"

    # ── At-rest column encryption (envelope: per-org DEK wrapped by a KEK) ──────
    # provider: "dev" (Argon2id-derived master KEK from a passphrase) or "kms".
    data_kek_provider: str = "dev"
    data_master_passphrase: str = "dev-master-passphrase-change-me"
    data_master_salt: str = "dev-master-salt-change-me-16+bytes"
    data_kek_version: int = 1
    # Static app-wide key for the email blind index (HMAC). Treat like the JWT
    # private key; rotating it requires re-indexing every email.
    data_blind_index_key: str = "dev-blind-index-key-change-me-32+bytes"
    data_dek_cache_ttl_seconds: float = 300.0
    # KMS (only when data_kek_provider="kms"): aws-kms | gcp-kms | vault-transit.
    data_kms_backend: str = "vault-transit"
    data_kms_key_id: str = ""
    # Vault Transit (when data_kms_backend="vault-transit"); data_kms_key_id is the
    # transit key name (e.g. "taskboard-dek").
    vault_addr: str = ""
    vault_token: str = ""

    # Argon2 password-hash params (env-tunable; 0 = library default).
    argon2_time_cost: int = 0
    argon2_memory_kib: int = 0
    argon2_parallelism: int = 0

    # Password-hashing bulkhead (app/security/passwords.py). Argon2id is deliberately expensive (64 MiB,
    # parallelism 4, ~130 ms and ~0.5 CPU-s per verify with the defaults), so an unbounded number of
    # hashes in flight both exhausts memory/CPU and queues every other request behind them.
    #   argon2_max_concurrent  hashes allowed to RUN at once, on a dedicated thread pool (not the shared
    #                          default executor that every other asyncio.to_thread uses)
    #   argon2_max_queue       further hashes allowed to WAIT; beyond running + queue a request is refused
    #   argon2_queue_wait_s    longest a waiting hash may wait before being refused
    # Refusals are 503 + Retry-After. running + queue is also the most logins that can hold a pooled DB
    # connection at once (a login takes a ticket before its connection - see passwords._Bulkhead.admit),
    # so keep it well below the DB pool (5 + 5 overflow): a surge must not take the whole pool.
    # Size argon2_max_concurrent to the CPUs the pod really has: each verify uses `parallelism` threads.
    argon2_max_concurrent: int = 2
    argon2_max_queue: int = 2
    argon2_queue_wait_s: float = 1.0
    # Separate admission class for workspace creation (POST /auth/orgs): its own hash thread(s) and bounded
    # queue, used only for hashing a NEW owner's password, and only before a DB connection is taken. Defaults
    # admit about 25 simultaneous creations per process (1 running + 24 waiting, about 35 ms each with the
    # production Argon2 profile, so the last waiter starts after about 0.9 s); the next one is refused with the
    # same 503 service_overloaded as before. Measured on the disposable stack (production Argon2 profile): a
    # simultaneous burst of 16 all succeeded, of 32 about 29 succeeded, with at most 7 pooled DB connections
    # in use (the previous in-transaction hash used all 10 for the whole burst). The in-flight bound
    # (max_inflight_requests) is the outer limit either way.
    argon2_signup_max_concurrent: int = 1
    argon2_signup_max_queue: int = 24
    argon2_signup_queue_wait_s: float = 3.0

    # Overload protection (app/overload.py): requests beyond this many in flight are refused at once with
    # 503 + Retry-After instead of queueing without bound. 0 disables.
    # Sizing rule: sustainable req/s per replica x the latency you will tolerate. Measured in the isolated load
    # test (one replica, 4 CPUs): with 128 admitted, overload latency for admitted requests rose to 2-19 s; with
    # 32 it stayed near 0.4-0.5 s, shedding the excess immediately. Raise it only if a replica really can
    # serve more concurrent requests (more CPU per replica, a multi-process deployment).
    max_inflight_requests: int = 32
    # Login priority under saturation: of the max_inflight_requests places, this many are kept for sign-in and
    # session continuity (/auth/login, /auth/me, /auth/refresh); every other path is refused first. 0 = off (the
    # previous behaviour: one shared bound, first come first served). The total bound does not change.
    max_inflight_priority_reserve: int = 0
    # Event-loop lag (seconds) above which this process describes itself as overloaded.
    overload_lag_threshold_s: float = 0.1

    # How many reverse-proxy hops sit in front of this service. Every per-IP
    # control counts this many entries in from the RIGHT of X-Forwarded-For, so
    # it must equal the number of proxies that APPEND to that header before us.
    # 1 = the Caddy edge, which is the only thing that can reach these services.
    # See app/net.py — setting this too high starts trusting client-supplied
    # entries, which is how a per-IP limiter becomes bypassable.
    trusted_proxy_hops: int = 1

    # Misc
    log_level: str = "info"

    # Deployment environment. When "production"/"prod", _enforce_prod_safety below
    # HARD-FAILS at startup on any leftover dev sentinel (crypto keys, dev DB
    # password, non-TLS DB, insecure cookie, missing internal token, half-configured
    # KMS) so a misconfigured prod deploy can never silently run on guessable
    # secrets. The dev/test path (no TB_ENV) keeps the convenient defaults untouched.
    tb_env: str = "development"

    @model_validator(mode="after")
    def _enforce_prod_safety(self) -> "Settings":
        if self.tb_env.strip().lower() not in {"production", "prod"}:
            return self
        problems: list[str] = []
        if self.data_master_passphrase == "dev-master-passphrase-change-me":
            problems.append("DATA_MASTER_PASSPHRASE is still the dev default")
        if self.data_master_salt == "dev-master-salt-change-me-16+bytes":
            problems.append("DATA_MASTER_SALT is still the dev default")
        if self.data_blind_index_key == "dev-blind-index-key-change-me-32+bytes":
            problems.append("DATA_BLIND_INDEX_KEY is still the dev default")
        if "taskboard_dev_pw" in self.auth_database_url:
            problems.append("AUTH_DATABASE_URL still uses the dev password")
        if urlsplit(self.auth_database_url).username == "taskboard":
            problems.append(
                "AUTH_DATABASE_URL must not use the taskboard superuser role "
                "— use the least-privileged auth_user role (superuser bypasses Row-Level Security)"
            )
        if "sslmode=verify-full" not in self.auth_database_url:
            problems.append("AUTH_DATABASE_URL must use sslmode=verify-full in production")
        if not self.cookie_secure:
            problems.append("COOKIE_SECURE must be true behind TLS in production")
        if not os.getenv("AUTH_INTERNAL_TOKEN"):
            problems.append("AUTH_INTERNAL_TOKEN must be set in production")
        if self.billing_internal_base and not self.billing_internal_token:
            problems.append("BILLING_INTERNAL_TOKEN must be set in production when BILLING_INTERNAL_BASE is")
        # dev is an accepted production provider (see DevKEKProvider) as long as
        # the sentinel checks above already reject its default passphrase/salt;
        # kms is opt-in and, once selected, validated strictly below.
        if self.data_kek_provider not in ("dev", "kms"):
            problems.append(
                f"DATA_KEK_PROVIDER must be 'dev' or 'kms' (got {self.data_kek_provider!r})"
            )
        elif self.data_kek_provider == "kms":
            if not self.data_kms_key_id:
                problems.append("DATA_KMS_KEY_ID must be set when DATA_KEK_PROVIDER=kms")
            if self.data_kms_backend == "vault-transit" and not (self.vault_addr and self.vault_token):
                problems.append("VAULT_ADDR and VAULT_TOKEN are required for vault-transit KMS")
            # The DEK and the Vault token both cross this connection on every
            # wrap/unwrap (crypto.py's KMSKEKProvider._transit). httpx.Client's
            # default verify=True already does full chain + hostname
            # verification for an https:// URL, so scheme is the only thing
            # left to enforce here — plain HTTP would put both on the wire in
            # cleartext.
            if (
                self.data_kms_backend == "vault-transit"
                and self.vault_addr
                and not self.vault_addr.startswith("https://")
            ):
                problems.append(f"VAULT_ADDR must use https:// in production (got {self.vault_addr!r})")
        if problems:
            raise ValueError(
                "refusing to start in production with insecure configuration:\n  - "
                + "\n  - ".join(problems)
            )
        return self

    def aeiv_seat_ceiling(self, plan_type: str | None) -> int:
        """The most seats AEIV sells on one subscription of this plan (its catalogue's `maxQuantity`). An unknown plan gets the
        lower of the two, so a seat purchase is never offered beyond what AEIV would accept."""
        if plan_type == "monthly":
            return self.aeiv_max_seats_monthly
        if plan_type == "annual":
            return self.aeiv_max_seats_annual
        return min(self.aeiv_max_seats_monthly, self.aeiv_max_seats_annual)

    @property
    def sqlalchemy_url(self) -> str:
        """SQLAlchemy async requires the asyncpg driver."""
        url = self.auth_database_url
        if url.startswith("postgresql+asyncpg://"):
            return self._strip_query(url)
        if url.startswith("postgresql://"):
            return "postgresql+asyncpg://" + self._strip_query(url[len("postgresql://") :])
        if url.startswith("postgres://"):
            return "postgresql+asyncpg://" + self._strip_query(url[len("postgres://") :])
        return self._strip_query(url)

    @property
    def sqlalchemy_connect_args(self) -> dict[str, object]:
        """Build asyncpg connect args from libpq-style SSL query params."""
        ssl_context = self._ssl_context_from_database_url(self.auth_database_url)
        connect_args: dict[str, object] = {"server_settings": {"statement_timeout": "30000"}}
        if ssl_context is not None:
            connect_args["ssl"] = ssl_context
        return connect_args

    # ── Admin Panel cross-database read models (see app/admin/db.py) ──────────
    def _admin_read_url(self, explicit: str, database: str) -> str:
        """Resolve an admin read database URL.

        Prefer the explicit env value. Otherwise reuse auth_database_url's
        host/credentials with a different database name, so a dev deployment
        works out of the box; production should set the explicit variables to
        read-only roles scoped to each database.
        """
        if explicit.strip():
            return explicit
        parts = urlsplit(self.auth_database_url)
        # Preserve sslmode/sslrootcert: dropping them would silently downgrade
        # the analytics connection to plaintext in a TLS-only deployment.
        return urlunsplit((parts.scheme, parts.netloc, f"/{database}", parts.query, parts.fragment))

    @classmethod
    def _as_sqlalchemy_url(cls, url: str) -> str:
        if url.startswith("postgresql+asyncpg://"):
            converted = url
        elif url.startswith("postgresql://"):
            converted = "postgresql+asyncpg://" + url[len("postgresql://") :]
        elif url.startswith("postgres://"):
            converted = "postgresql+asyncpg://" + url[len("postgres://") :]
        else:
            converted = url
        # asyncpg does not understand libpq's sslmode query parameter; the SSL
        # semantics are translated into a connect_arg instead.
        return cls._strip_query(converted)

    @property
    def admin_telemetry_sqlalchemy_url(self) -> str:
        return self._as_sqlalchemy_url(
            self._admin_read_url(self.admin_telemetry_database_url, "telemetrydb")
        )

    @property
    def admin_billing_sqlalchemy_url(self) -> str:
        return self._as_sqlalchemy_url(
            self._admin_read_url(self.admin_billing_database_url, "billingdb")
        )

    def admin_read_connect_args(self, url: str) -> dict[str, object]:
        ssl_context = self._ssl_context_from_database_url(url)
        connect_args: dict[str, object] = {"server_settings": {"statement_timeout": "30000"}}
        if ssl_context is not None:
            connect_args["ssl"] = ssl_context
        return connect_args

    @property
    def admin_telemetry_connect_args(self) -> dict[str, object]:
        return self.admin_read_connect_args(
            self._admin_read_url(self.admin_telemetry_database_url, "telemetrydb")
        )

    @property
    def admin_billing_connect_args(self) -> dict[str, object]:
        return self.admin_read_connect_args(
            self._admin_read_url(self.admin_billing_database_url, "billingdb")
        )

    # ── Multi-site placement and routing ─────────────────────────────────────
    #
    # Org data is partitioned by site and never replicated: an organisation has
    # one home site, chosen at signup, and stays there. These settings are what
    # this deployment knows about the wider mesh. See docs/CROSS-REGION.md.

    # THIS deployment's site id. It is stamped on every org placed here and on
    # every invite minted here, so it must match the site name used by the
    # region bridge and by every peer's `site_endpoints`.
    site_id: str = "site-a"

    # site → PUBLIC base URL, comma-separated: "site-a=https://a...,site-b=https://b..."
    #
    # Explicit configuration rather than anything derived from an event, because
    # these addresses are where a user's BROWSER is sent. A redirect target
    # taken from a peer's message would be an open redirect with a routing
    # decision's name on it.
    site_endpoints: str = ""

    # Placement candidates, nearest-first, for requests with no geographic hint.
    # Empty means "this site only", which is the correct single-site behaviour.
    placement_candidates: str = ""

    # This site's HARD storage ceiling. Placement refuses to assign anywhere once
    # the emptiest site reaches its own ceiling — that is a provisioning event,
    # not a routing decision, and it pages rather than silently overfilling a
    # disk. 100,000 GB is the worked example from the design.
    site_storage_ceiling_gb: int = 100_000

    # How often this site publishes its storage position to its peers, and how
    # long a peer's last report stays usable. A site that has gone quiet for
    # longer than the second number is treated as UNKNOWN by placement rather
    # than as its last cheerful value — a stale "40% full" is how new orgs get
    # routed into a site that died an hour ago.
    site_capacity_report_seconds: int = 60
    site_capacity_max_age_seconds: int = 900

    # Optional outbound webhook for capacity alerts (Slack/PagerDuty). Empty
    # means log-only, which is not silent: every alert is written at ERROR with
    # a structured payload, and that log line is the record. The webhook is the
    # convenience on top of it — see routing/notify.py.
    ops_alert_webhook_url: str = ""

    @property
    def site_endpoint_map(self) -> dict[str, str]:
        """Parsed `site_endpoints`. Malformed entries are dropped rather than
        fatal: a missing endpoint degrades one site's redirects to a retryable
        503, while refusing to boot takes out the site that is still healthy."""
        out: dict[str, str] = {}
        for part in self.site_endpoints.split(","):
            name, sep, url = part.partition("=")
            if sep and name.strip() and url.strip():
                out[name.strip()] = url.strip()
        return out

    @property
    def captcha_exempt_platform_set(self) -> frozenset[str]:
        return frozenset(
            s.strip().lower() for s in self.captcha_exempt_platforms.split(",") if s.strip()
        )

    @property
    def placement_candidate_list(self) -> list[str]:
        return [s.strip() for s in self.placement_candidates.split(",") if s.strip()]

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
        if cafile:
            context = ssl.create_default_context(cafile=cafile)
        else:
            context = ssl.create_default_context()

        context.check_hostname = sslmode == "verify-full"
        context.verify_mode = ssl.CERT_REQUIRED
        return context


settings = Settings()
