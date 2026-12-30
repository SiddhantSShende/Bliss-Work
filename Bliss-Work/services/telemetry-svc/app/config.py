from __future__ import annotations

import re
import ssl
from urllib.parse import parse_qs, urlsplit, urlunsplit

from pydantic import model_validator
from pydantic_settings import BaseSettings, SettingsConfigDict


class Settings(BaseSettings):
    """All configuration is sourced from the environment (12-factor).

    telemetry-svc owns the member activity record: sessions, the raw event
    stream and the daily rollups. It stores NO names and NO email addresses —
    only user ids, which the client joins against auth-svc's directory. That is
    deliberate: a compromise of this database, which by its nature holds the most
    behaviourally revealing data in the product, yields nothing directly
    identifying on its own.
    """

    model_config = SettingsConfigDict(env_file=None, extra="ignore")

    telemetry_database_url: str = (
        "postgresql://taskboard:taskboard_dev_pw@postgres:5432/telemetrydb"
    )
    kafka_brokers: str = "kafka:9092"

    jwks_url: str = "http://auth-svc:8001/.well-known/jwks.json"
    jwt_issuer: str = "task-board"

    web_origin: str = "http://localhost:5173"
    # How many reverse-proxy hops sit in front of this service. Every per-IP
    # control counts this many entries in from the RIGHT of X-Forwarded-For, so
    # it must equal the number of proxies that APPEND to that header before us.
    # 1 = the Caddy edge, the only thing that can reach this service (it
    # publishes no ports). See app/net.py — too HIGH starts trusting
    # client-supplied entries, which is how a per-IP limiter becomes bypassable.
    trusted_proxy_hops: int = 1

    log_level: str = "info"

    port: int = 8006

    # auth-svc's internal API, where every file open/download is reported to the
    # hash-chained audit log that backs the member-detail Security tab (see
    # app/audit_forward.py). The secret is auth-svc's own AUTH_INTERNAL_TOKEN —
    # the one it validates its callers against — not a telemetry secret.
    auth_internal_base: str = "http://auth-svc:8001"
    auth_internal_token: str = ""

    # messaging-svc's internal API: where the SERVER's record of who was in which call
    # comes from (app/meeting_sync.py). A different callee, hence its own secret.
    # Unset token => the sync reports "unavailable" and meeting time reads zero; it never
    # falls back to what a client claims. Deliberately NOT a startup failure.
    messaging_internal_base: str = "http://messaging-svc:8004"
    messaging_internal_token: str = ""
    meeting_sync_enabled: bool = True
    # Re-read this far behind the stored cursor on every pull. messaging-svc stamps a stint
    # with its transaction's now(), so a long transaction can commit a row timestamped
    # BEFORE one the cursor has already passed; the overlap catches it (upserts are idempotent).
    meeting_sync_overlap_s: int = 300
    meeting_sync_page_size: int = 500
    meeting_sync_max_pages: int = 40
    # An open stint is counted to the last successful pull, never beyond, and never longer
    # than this from its start (a meeting whose "left" we never learn of must not run forever).
    meeting_stint_max_hours: int = 8

    # task-svc's internal API: asked whether a person may attribute activity to a task (app/task_check.py).
    # task-svc validates this caller with its OWN secret, TASK_INTERNAL_TOKEN.
    task_internal_base: str = "http://task-svc:8002"
    task_internal_token: str = ""

    # Redis for distributed rate limiting (honest across pods). Empty = in-process
    # fallback (per-pod, fails open). slowapi_storage_uri overrides redis_url for
    # the slowapi limiter specifically; usually set both to the same redis:// URL.
    # Mirrors auth-svc/app/config.py — see app/rate_limit.py for why it matters
    # here in particular: ingest is the highest-QPS surface in the product.
    redis_url: str = ""
    slowapi_storage_uri: str = ""

    # ── Retention & session semantics ───────────────────────────────────────────
    # 90 days of raw events, daily rollups kept forever. `raw_retention_days`
    # drives BOTH the prune job and how far ahead partitions are pre-created, so
    # the two can never disagree about what "expired" means.
    raw_retention_days: int = 90
    partition_days_ahead: int = 30

    # How far back the per-event detail surfaces may be BROWSED. Distinct from
    # raw_retention_days, and deliberately much shorter: the timeline and the
    # session list are the intrusive views — a minute-by-minute record of one
    # named person — and there is no operational reason to scroll a quarter of
    # them. Aggregates (summary, org summary, export) are NOT bounded by this;
    # they answer "how has this workload trended", which needs the longer arc.
    #
    # Retention is unchanged. Nothing here deletes anything; the data stays in
    # the database for reports and for lawful requests, it just is not
    # browsable in the app. Enforced server-side by CLAMPING rather than
    # rejecting, so an old client asking for more silently gets the window
    # instead of an error.
    visible_window_days: int = 7

    # Executable names (comma-separated, case-insensitive) that ARE BlissWork. The
    # desktop reports every foreground application as an `app.focus` span,
    # including BlissWork's own window, but time spent in BlissWork is in-app
    # activity (route.dwell, tasks, chat…), not "outside". These spans still count
    # toward active time and stay in the unfiltered record; the Outside Activity
    # view and Top Applications leave them out. A dev build runs as `electron.exe`
    # — add it here to match.
    in_app_executables: str = "blisswork.exe"

    # A client heartbeats every 60s while visible. Three missed beats (plus a
    # little slack for a slow network) is the point at which we call a session
    # over — the timeout is what resolves a killed tab or a closed laptop lid,
    # neither of which sends anything on the way out.
    session_timeout_seconds: int = 180
    sweeper_interval_seconds: int = 60

    # Nothing else runs `app.jobs.rollup` (it's a standalone CLI, meant for a
    # cron/backfill) — without this, activity_daily.by_hour (the "When They
    # Work" heatmap's only source) never gets populated at all. Rolling up
    # today and yesterday every tick is cheap (idempotent upsert) and self-heals
    # any downtime; it doesn't replace a real nightly cron for the >90-day
    # history prune.py refuses to drop without a rollup row.
    rollup_interval_seconds: int = 900

    # Rollups key on a `date`, which is only unambiguous once you name a zone.
    # Default UTC; set to the org's working timezone so "Monday" in the charts
    # means what an admin in that timezone expects. Changing this later requires
    # recomputing rollups, so decide while the history is short.
    rollup_timezone: str = "UTC"

    # ── First-beat inflation guard ──────────────────────────────────────────────
    # A beacon for a session the server has not seen carries counters (activeMs /
    # idleMs) the server cannot check against an earlier beat. They used to be
    # stored as claimed — up to 24 h each, from a single request. A real client's
    # first beat holds at most one flush interval (30 s) of accrual, so credit is
    # capped well above that and no further. Time the client genuinely observed
    # beyond the cap is not lost: it arrives as cursor intervals, which are
    # validated against the wall clock rather than trusted as a counter.
    first_beat_max_credit_ms: int = 120_000
    # A client opening more sessions than this per minute is minting ids to get
    # fresh first-beat credit; further first beats are credited nothing.
    max_new_sessions_per_minute: int = 10
    # Cap on cursor intervals ONE person may store per rolling 24 h. An honest
    # client emits a few hundred per device per day (the engine rolls ACTIVE over
    # every 5 minutes and rest states every 15); this leaves an order of magnitude
    # of headroom for several devices and still stops a hostile token from turning
    # the 60-requests-a-minute limit into millions of stored rows.
    max_intervals_per_user_day: int = 10_000
    # How long activity_intervals are kept. Separate from raw_retention_days because
    # the table is not partitioned and is far denser than the events (hundreds to a
    # couple of thousand rows per person per day), so an operator may want it shorter.
    # Intervals are only ever the INPUT to the reconciled figures; once a day is
    # reconciled the daily row is what is kept.
    interval_retention_days: int = 90
    # Rows DERIVED from the old beacon/OS counters (legacy_os, legacy_renderer, server_derived) are kept
    # for less time than cursor rows. Measured: they run 960-1,920 rows per 8 h device-day against 57-105
    # for the cursor engine, i.e. roughly 90% of the table, and they are only a fallback input. Once the
    # day is reconciled the activity_daily row is what reports use; this only bounds how long the
    # recomputable input is kept. Never longer than interval_retention_days (prune takes the smaller).
    derived_interval_retention_days: int = 30
    # How many distinct device ids ONE person may report from in 30 days. A device id is random and
    # chosen by the client, so without a cap each new one is free and each is a new voice in the
    # cross-device union. Real people have a handful (laptop, phone, a couple of browsers).
    max_devices_per_user: int = 20

    # Clock-skew clamp for client-supplied timestamps. A device with a wrong
    # clock must not be able to write rows into a partition that no longer
    # exists (or does not exist yet), nor bury real activity a year in the past.
    max_clock_skew_future_seconds: int = 300
    max_clock_backdate_seconds: int = 86_400

    # ── At-rest column encryption (envelope: per-org DEK wrapped by a KEK) ──────
    # IDENTICAL field names + dev defaults to auth/task/integrations so the shared
    # Cryptor and the key-rotation tooling work uniformly across every service.
    data_kek_provider: str = "dev"
    data_master_passphrase: str = "dev-master-passphrase-change-me"
    data_master_salt: str = "dev-master-salt-change-me-16+bytes"
    data_kek_version: int = 1
    data_blind_index_key: str = "dev-blind-index-key-change-me-32+bytes"
    data_dek_cache_ttl_seconds: float = 300.0
    data_kms_backend: str = "vault-transit"
    data_kms_key_id: str = ""
    vault_addr: str = ""
    vault_token: str = ""

    tb_env: str = "development"

    @model_validator(mode="after")
    def _validate_rollup_timezone(self) -> "Settings":
        # rollup_timezone is interpolated into SQL text by the rollup and prune jobs
        # (AT TIME ZONE '<tz>' cannot take a bind parameter), so it must be a plain
        # IANA name: letters, digits and _ + - / only. Anything else fails startup.
        if not re.fullmatch(r"[A-Za-z0-9_+\-/]{1,64}", self.rollup_timezone):
            raise ValueError("ROLLUP_TIMEZONE must be an IANA timezone name (e.g. UTC, Asia/Kolkata)")
        return self

    @model_validator(mode="after")
    def _validate_interval_retention(self) -> "Settings":
        if self.interval_retention_days < 1:
            raise ValueError("INTERVAL_RETENTION_DAYS must be at least 1")
        if self.derived_interval_retention_days < 1:
            raise ValueError("DERIVED_INTERVAL_RETENTION_DAYS must be at least 1")
        if self.derived_interval_retention_days > self.interval_retention_days:
            raise ValueError(
                "DERIVED_INTERVAL_RETENTION_DAYS must not exceed INTERVAL_RETENTION_DAYS"
            )
        return self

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
        if not self.auth_internal_token or self.auth_internal_token.startswith("dev-internal-token"):
            problems.append(
                "AUTH_INTERNAL_TOKEN must be set to a real value (file-access audit forwarding)"
            )
        if "taskboard_dev_pw" in self.telemetry_database_url:
            problems.append("TELEMETRY_DATABASE_URL still uses the dev password")
        if "sslmode=verify-full" not in self.telemetry_database_url:
            problems.append("TELEMETRY_DATABASE_URL must use sslmode=verify-full in production")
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

    @property
    def in_app_executable_names(self) -> list[str]:
        """`in_app_executables` as lowercase names, ready to compare with lower(target_id)."""
        return sorted({n.strip().lower() for n in self.in_app_executables.split(",") if n.strip()})

    @property
    def sqlalchemy_url(self) -> str:
        """Convert a plain postgresql:// URL to the asyncpg driver URL."""
        url = self._strip_query(self.telemetry_database_url)
        if url.startswith("postgresql+asyncpg://"):
            return url
        if url.startswith("postgresql://"):
            return "postgresql+asyncpg://" + url[len("postgresql://"):]
        if url.startswith("postgres://"):
            return "postgresql+asyncpg://" + url[len("postgres://"):]
        return url

    @property
    def sqlalchemy_connect_args(self) -> dict[str, object]:
        ssl_context = self._ssl_context_from_database_url(self.telemetry_database_url)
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
        if cafile:
            context = ssl.create_default_context(cafile=cafile)
        else:
            context = ssl.create_default_context()

        context.check_hostname = sslmode == "verify-full"
        context.verify_mode = ssl.CERT_REQUIRED
        return context


settings = Settings()
