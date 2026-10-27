"""HTTP-calling OAuth token operations for Gmail + Microsoft Graph.

Split out of `oauth.py` to keep that module I/O-free (its own docstring
requires that — see `config_for`). This module performs the actual token
exchange/refresh/revoke/identity-fetch network calls. Re-exported from
`oauth.py` so `oauth.exchange_code(...)` attribute-style calls keep working.
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import NoReturn

import httpx

from resilience import retry_async

from . import httpclient
from .oauth import OAuthConfig, OAuthError, _oauth_breaker

_TIMEOUT = 10.0


def _raise_for_token_status(r: httpx.Response) -> NoReturn:
    """Classify a non-200 token-endpoint response.

    5xx and 429 are the endpoint throttling or unhealthy, not rejecting this
    specific code/refresh-token — raising via raise_for_status() keeps them as
    a plain httpx.HTTPStatusError, which resilience.is_transient() recognizes
    (letting retry_async retry a 5xx) and which callers like refresh_worker's
    `except oauth.OAuthError` does NOT catch, so it falls into their generic
    "transient, try again later" handling instead of being marked a definitive,
    terminal failure. Everything else (400 invalid_grant, 401, ...) is a real
    answer from the provider about this exact request and stays an OAuthError.
    """
    if r.status_code >= 500 or r.status_code == 429:
        r.raise_for_status()
    try:
        body = r.json()
        msg = body.get("error_description") or body.get("error") or r.text
    except Exception:  # noqa: BLE001
        msg = r.text
    raise OAuthError(f"{r.status_code}: {msg}")


async def exchange_code(cfg: OAuthConfig, code: str, verifier: str, redirect_uri: str) -> dict:
    """Swap an authorization code for tokens. Returns the token response
    ({access_token, refresh_token?, expires_in, scope, ...})."""

    async def _attempt() -> dict:
        r = await httpclient.shared().post(
            cfg.token_endpoint,
            data={
                "client_id": cfg.client_id,
                "client_secret": cfg.client_secret,
                "code": code,
                "redirect_uri": redirect_uri,
                "grant_type": "authorization_code",
                "code_verifier": verifier,
            },
            headers={"Accept": "application/json"},
            timeout=_TIMEOUT,
        )
        if r.status_code == 200:
            return r.json()
        _raise_for_token_status(r)

    # idempotent=False: authorization codes are single-use by spec. A
    # ReadTimeout after the provider already consumed the code must not be
    # retried with the same code — the retry would just fail with
    # invalid_grant instead of surfacing the original transient error.
    return await retry_async(_attempt, attempts=3, breaker=_oauth_breaker, idempotent=False)


async def refresh_access_token(cfg: OAuthConfig, refresh_token: str) -> dict:
    """Exchange a refresh token for a fresh access token. Google keeps the same
    refresh token; Microsoft rotates it (returns a new one to store). Raises
    OAuthError on a definitive failure (e.g. invalid_grant = revoked)."""

    async def _attempt() -> dict:
        r = await httpclient.shared().post(
            cfg.token_endpoint,
            data={
                "client_id": cfg.client_id,
                "client_secret": cfg.client_secret,
                "refresh_token": refresh_token,
                "grant_type": "refresh_token",
                # Microsoft wants scope on refresh; Google ignores it.
                "scope": " ".join(cfg.scopes),
            },
            headers={"Accept": "application/json"},
            timeout=_TIMEOUT,
        )
        if r.status_code == 200:
            return r.json()
        _raise_for_token_status(r)

    # idempotent=False: Microsoft rotates the refresh token on every use (and
    # Google's is single-use per exchange in effect), so a ReadTimeout after
    # the provider already consumed this token must not be retried with the
    # same (now-stale) token — that would fail with invalid_grant and mark a
    # live connection as errored instead of surfacing the original timeout.
    return await retry_async(_attempt, attempts=3, breaker=_oauth_breaker, idempotent=False)


async def revoke_google_token(token: str) -> None:
    """Revoke a Google OAuth grant using its documented token-revocation API."""
    response = await httpclient.shared().post(
        "https://oauth2.googleapis.com/revoke",
        data={"token": token},
        timeout=_TIMEOUT,
    )
    response.raise_for_status()


@dataclass(frozen=True)
class Identity:
    """Who a connected account belongs to.

    `account_id`/`label` identify the CONNECTION; `handles` are the identifiers
    an inbound message can use to tag this person, which is what mention
    detection matches against.
    """

    account_id: str
    label: str
    handles: tuple[tuple[str, str], ...] = ()  # (handle_kind, value)


async def fetch_identity(cfg: OAuthConfig, access_token: str) -> Identity:
    """Resolve the connected account's identity from the userinfo/Graph endpoint."""

    async def _attempt() -> dict:
        r = await httpclient.shared().get(
            cfg.userinfo_endpoint,
            headers={"Authorization": f"Bearer {access_token}"},
            timeout=_TIMEOUT,
        )
        r.raise_for_status()
        return r.json()

    info = await retry_async(_attempt, attempts=3, breaker=_oauth_breaker)
    account_id = info.get(cfg.identity_field) or info.get(cfg.identity_name_field) or ""
    label = info.get(cfg.identity_name_field) or account_id or cfg.name

    # Order-preserving dedupe: Graph often returns the same string in `mail` and
    # `userPrincipalName`, and storing it twice would just be two rows fighting
    # over one unique index.
    handles: list[tuple[str, str]] = []
    seen: set[str] = set()
    for kind, field_name in cfg.identity_handle_fields:
        value = str(info.get(field_name) or "").strip()
        if value and value.lower() not in seen:
            seen.add(value.lower())
            handles.append((kind, value))

    return Identity(account_id=str(account_id), label=str(label), handles=tuple(handles))
