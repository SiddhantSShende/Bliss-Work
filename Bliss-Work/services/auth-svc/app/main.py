"""auth-svc — identity keystone. FastAPI app, lifespan, CORS, routing."""
from __future__ import annotations

import asyncio
import os
from contextlib import asynccontextmanager

from fastapi import FastAPI
from fastapi.middleware.cors import CORSMiddleware

from prometheus_fastapi_instrumentator import Instrumentator
from slowapi.errors import RateLimitExceeded
from slowapi.middleware import SlowAPIMiddleware

from . import audit_archive, multiproc
from .authz_publish import AuthzPublishMiddleware, publisher as authz_publisher
from .config import settings
from crypto import init_cryptor
from db_pool_metrics import run_pool_sampler
from .db import engine, run_migrations
from .errors import register_exception_handlers
from .events.poller import OutboxPoller
from .overload import AdmissionControlMiddleware, loop_lag
from .feature_control import admin_routes as feature_control_admin_routes
from .feature_control import client_routes as feature_control_client_routes
from .routing.consumer import RoutingConsumer
from .routing.reporter import CapacityReporter
from .logging_config import configure_logging, log
from .middleware import (
    BodySizeLimitMiddleware,
    PrincipalMiddleware,
    RequestIDMiddleware,
    SecurityHeadersMiddleware,
)
from .rate_limit import SensitiveRateLimitMiddleware, limiter, rate_limit_handler
from .routes import account_deletion as account_deletion_routes
from .routes import aeiv_webhook as aeiv_webhook_routes
from .routes import auth as auth_routes
from .routes import billing as billing_routes
from .routes import captcha as captcha_routes
from .routes import email_verify as email_verify_routes
from .routes import internal as internal_routes
from .routes import internal_file_audit as internal_file_audit_routes
from .routes import internal_setting_audit as internal_setting_audit_routes
from .routes import invites as invite_routes
from .routes import invites_batch as invite_batch_routes
from .routes import jwks as jwks_routes
from .routes import members as member_routes
from .routes import mfa_challenge as mfa_challenge_routes
from .routes import mfa_totp as mfa_totp_routes
from .routes import org_lifecycle as org_routes
from .routes import ownership as ownership_routes
from .routes import password_reset as password_reset_routes
from .routes import sessions as sessions_routes
from .routes import super_admin as super_admin_routes
from .routes import support as support_routes
from .admin.db import dispose_engines as dispose_admin_engines
from .admin.internal import router as admin_internal_router
from .admin.routes import router as admin_router
from .security.keys import jwks  # warm key load
from .tracing import setup_tracing
from tracing import shutdown_tracing

configure_logging(settings.log_level)

_poller = OutboxPoller()
# Cross-site routing: the consumer keeps this site's copy of the routing
# directory in step with every peer, and the reporter publishes this site's
# storage position so peers can place organisations without querying us.
#
# The reporter is NOT multi-site-only: `place_org` (routing/placement.py)
# always reads this site's own row out of `site_capacity` before placing an
# org, even with no peers configured, so it must keep reporting regardless of
# `site_endpoints`. The consumer, however, only applies events replicated FROM
# a peer site — with `site_endpoints` empty there is no peer to redirect a
# user to even if an event arrived, so it is started only when at least one
# peer is actually configured.
_routing_consumer = RoutingConsumer()
_capacity_reporter = CapacityReporter()


_authz_stop = asyncio.Event()


@asynccontextmanager
async def lifespan(app: FastAPI):
    log.info("auth_svc_starting")
    # Event-loop lag sampling: overload metrics, and lets the authorization guard tell a starved loop
    # apart from an unreachable Redis (see security/auth_dep.py).
    loop_lag.start()
    await run_migrations()
    # Fail fast if the signing key cannot be loaded.
    jwks()
    # Build the at-rest column-encryption Cryptor (per-org DEK envelope). Fails
    # fast if the KEK/blind-index secrets are misconfigured.
    init_cryptor(settings)
    # Production-safety warnings (don't crash dev): a missing internal token means
    # the internal endpoints reject every caller; an http-on-prod cookie leaks the
    # refresh token. Surface these loudly so a misconfigured deploy is obvious.
    if not os.getenv("AUTH_INTERNAL_TOKEN"):
        log.warning("auth_internal_token_unset", detail="internal service endpoints will reject all callers")
    if settings.web_origin.startswith("https://") and not settings.cookie_secure:
        log.warning("cookie_secure_false_behind_tls", detail="set COOKIE_SECURE=true so refresh cookies are TLS-only")
    # WEB_CONCURRENCY > 1 (see app/multiproc.py): every worker serves requests, but exactly one per
    # container runs the singleton background workers, and metrics are merged across workers.
    leader = multiproc.is_leader()
    mp_stop = asyncio.Event()
    mp_tasks: list[asyncio.Task] = []
    if multiproc.multiprocess():
        mp_tasks = [asyncio.create_task(multiproc.reaper(mp_stop)), asyncio.create_task(run_pool_sampler(mp_stop))]
        log.info("multiprocess_worker", workers=multiproc.workers(), leader=leader)
    _routing_consumer_started = False
    _authz_task = _archive_task = None
    if leader:
        await _poller.start()
        _routing_consumer_started = bool(settings.site_endpoint_map)
        if _routing_consumer_started:
            await _routing_consumer.start()
        else:
            log.info("routing_consumer_skipped", detail="no site_endpoints configured")
        await _capacity_reporter.start()
        _authz_task = asyncio.create_task(authz_publisher.run(_authz_stop)) if authz_publisher.enabled else None
        _archive_task = asyncio.create_task(audit_archive.run(_authz_stop))
    log.info("auth_svc_ready")
    try:
        yield
    finally:
        _authz_stop.set()
        if _authz_task is not None:
            await _authz_task
        if _archive_task is not None:
            await _archive_task
        if leader:
            await _capacity_reporter.stop()
            if _routing_consumer_started:
                await _routing_consumer.stop()
            await _poller.stop()
        mp_stop.set()
        for t in mp_tasks:
            await t
        await loop_lag.stop()
        await dispose_admin_engines()
        await engine.dispose()
        shutdown_tracing(log=log)  # flush any buffered spans (no-op when disabled)
        log.info("auth_svc_stopped")


_prod = settings.tb_env.strip().lower() in {"production", "prod"}
# Defense-in-depth: no interactive docs / OpenAPI schema in prod. The edge already
# 404s these, but disabling them here also covers the private network and dev-mode
# leaks. Kept on outside production for developer convenience.
app = FastAPI(
    title="auth-svc",
    lifespan=lifespan,
    docs_url=None if _prod else "/docs",
    redoc_url=None if _prod else "/redoc",
    openapi_url=None if _prod else "/openapi.json",
)

# Canonical-shape exception handlers (HTTPException, validation, Exception).
register_exception_handlers(app)

# slowapi: wire the limiter singleton, the exception handler, and the
# SlowAPIMiddleware (which evaluates the @limiter.limit decorators).
app.state.limiter = limiter
app.add_exception_handler(RateLimitExceeded, rate_limit_handler)

def _configure_middleware(app: FastAPI, prod: bool) -> None:
    # Middleware order: Starlette runs them inside-out, so the *last* add_middleware
    # call is the outermost wrapper. We want CORS outermost (so CORS headers land
    # even on 429/500 responses), then security headers, then request-id (innermost
    # so it tags structlog before any handler runs and is visible to nested logs).
    # Innermost: publishes changed authorization versions to Redis before any
    # successful mutating response leaves (app/authz_publish.py).
    app.add_middleware(AuthzPublishMiddleware)
    app.add_middleware(SlowAPIMiddleware)
    # Verifies the bearer token and caches the Principal on request.state, so
    # SlowAPI (added above, therefore INNER, therefore runs after this) can bucket
    # by user instead of falling through to IP for everyone. Deliberately placed
    # INSIDE SensitiveRateLimitMiddleware: the tight per-IP budgets on the
    # credential endpoints must be spent before we do any signature work, or the
    # limiter stops protecting the thing it is in front of.
    # Runs AFTER PrincipalMiddleware has identified the caller (Starlette runs the
    # last-added middleware first, so it is added just before it, i.e. inside it).
    from .billing.suspension import SuspendedOrgMiddleware
    from .security.auth_dep import _authz_guard

    app.add_middleware(SuspendedOrgMiddleware, is_suspended=_authz_guard.org_suspended)
    app.add_middleware(PrincipalMiddleware)
    # Tight per-IP limits on login/orgs/refresh (runs just outside SlowAPI, after
    # RequestID so its 429 carries the request id).
    app.add_middleware(SensitiveRateLimitMiddleware)
    app.add_middleware(RequestIDMiddleware)
    app.add_middleware(SecurityHeadersMiddleware)
    app.add_middleware(BodySizeLimitMiddleware)
    # Admission control sits just inside CORS (so a refusal still carries CORS headers and the browser can
    # read the 503) and outside everything that costs CPU (rate limiting, token verification, routing).
    app.add_middleware(
        AdmissionControlMiddleware,
        max_inflight=settings.max_inflight_requests,
        priority_reserve=settings.max_inflight_priority_reserve,
        priority_paths=frozenset({"/auth/login", "/auth/me", "/auth/refresh"}),
    )
    # CORS allowlist: the web origin (exact) + Electron desktop origins — file://,
    # app://, and the literal `null` Chromium sends from a file:// document — are
    # allowed in every environment. Loopback (localhost/127.0.0.1) origins are
    # allowed ONLY outside production, so a page on a victim's localhost can't make
    # credentialed calls to the prod API.
    cors_origin_regex = (
        r"^(app://.*|file://.*|null)$"
        if prod
        else r"^(app://.*|file://.*|null|https?://(localhost|127\.0\.0\.1)(:\d+)?)$"
    )
    app.add_middleware(
        CORSMiddleware,
        allow_origins=[settings.web_origin],
        allow_origin_regex=cors_origin_regex,
        allow_methods=["*"],
        allow_headers=["*"],
        allow_credentials=True,  # auth-svc needs the refresh cookie
        expose_headers=["X-Request-Id", "Retry-After"],
        max_age=600,  # let the browser cache preflight OPTIONS responses
    )


def _register_routers(app: FastAPI) -> None:
    app.include_router(jwks_routes.router)
    app.include_router(captcha_routes.router)
    app.include_router(auth_routes.router)
    app.include_router(billing_routes.router)
    app.include_router(aeiv_webhook_routes.router)
    app.include_router(invite_routes.router)
    app.include_router(invite_batch_routes.router)
    app.include_router(member_routes.router)
    app.include_router(org_routes.router)
    app.include_router(ownership_routes.router)
    app.include_router(password_reset_routes.router)
    app.include_router(account_deletion_routes.router)
    app.include_router(email_verify_routes.router)
    app.include_router(mfa_totp_routes.router)
    app.include_router(mfa_challenge_routes.router)
    app.include_router(sessions_routes.router)
    app.include_router(super_admin_routes.router)
    app.include_router(support_routes.router)
    app.include_router(admin_router)
    app.include_router(feature_control_admin_routes.router)
    app.include_router(feature_control_client_routes.router)
    app.include_router(admin_internal_router)
    app.include_router(internal_routes.router)
    app.include_router(internal_file_audit_routes.router)
    app.include_router(internal_setting_audit_routes.router)


_configure_middleware(app, _prod)

# OpenTelemetry distributed tracing — no-op unless OTEL_EXPORTER_OTLP_ENDPOINT is
# set, so dev runs without a collector are unchanged. Wired after the middleware
# stack so the FastAPI instrumentor wraps the fully assembled app.
setup_tracing(app)

# Prometheus /metrics — HTTP RED metrics (request count, latency, in-progress).
# instrument() installs the middleware; expose() mounts the scrape endpoint
# (unauthenticated — Prometheus scrapes it directly; not in the OpenAPI schema).
# should_group_status_codes=False keeps the exact numeric status label (401/429/…)
# so security alerts can tell credential-stuffing (401) from rate-limit (429).
Instrumentator(should_group_status_codes=False).instrument(app).expose(app, include_in_schema=False)

_register_routers(app)
