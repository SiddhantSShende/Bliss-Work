"""POST /integrations/{provider}/connect/start — split out of integrations.py.

Shares the ONE `router` object defined in `integrations.py` (imported below),
so `main.py`'s `include_router(router)` call needs no change.

Dependency lookups (`session`, `set_org_context`, `cryptor`) are read off the
`integrations` module (`_base.session()` etc.) rather than imported directly
into this file's own namespace: `tests/test_app_credentials.py` monkeypatches
those names on `app.routes.integrations` and calls `connect_start` via that
module, so this function must keep reading them from there for the patches to
take effect, exactly as before the split.
"""
from __future__ import annotations

import secrets

from fastapi import HTTPException, Request, Response, status
from sqlalchemy import text
from sqlalchemy.exc import IntegrityError

from . import integrations as _base
from .integrations import router, _row_to_out
from .integrations_upsert import _upsert_connection
from .. import app_credentials
from ..auth import PrincipalDep, Principal
from ..providers import get_provider, oauth, slack
from ..schemas import ConnectStartOut

# Token-paste providers share an app-wide credential (a bot token / business
# number) → org-wide. OAuth providers connect a single user's account → per-user.
_SCOPE_FOR = {"token_paste": "org", "oauth2_code": "user"}


@router.post("/integrations/{provider}/connect/start", response_model=ConnectStartOut)
async def connect_start(
    provider: str,
    request: Request,
    response: Response,
    principal: Principal = PrincipalDep,
) -> ConnectStartOut:
    spec = get_provider(provider)
    if spec is None:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="unknown provider")

    # External Integrations is an enterprise-only entitlement (see the `plan`
    # claim's doc comment in auth.py and migrations/0006_org_plan.sql) — this
    # is the ONE place that gate needs enforcing: both branches below (OAuth
    # and token-paste) create a new connection through this function, and the
    # OAuth callback cannot complete without the oauth_states row only this
    # branch inserts, so refusing it here closes both paths.
    #
    if principal.plan != "enterprise":
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="External Integrations requires the enterprise plan",
        )

    # Parsed up front because BOTH branches need it now: token-paste reads the
    # credentials, OAuth reads `returnTo`.
    try:
        body = await request.json()
    except Exception:  # noqa: BLE001 — an absent/!json body is simply "no options"
        body = {}
    if not isinstance(body, dict):
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="invalid body")

    if spec.auth_kind == "oauth2_code":
        # Authorization-code + PKCE. Teams uses BlissWork's centrally
        # configured Microsoft app; Google may use this org's own app.
        vendor = app_credentials.vendor_for(provider)
        verifier, challenge = oauth.new_pkce()
        state = secrets.token_urlsafe(32)
        browser_session = secrets.token_urlsafe(32)
        redirect_uri = oauth.redirect_uri_for(provider)
        # Where to send the browser once the provider redirects back. NEVER
        # store a client-supplied URL here — that would be an open redirect
        # signed by our own OAuth state. The client picks a MODE and we map it
        # to one of two server-known destinations.
        redirect_after = (
            "taskboard://oauth" if str(body.get("returnTo", "")) == "desktop" else "/app/integrations"
        )
        async with _base.session() as db:
            await _base.set_org_context(db, principal.org_id)  # FIRST — RLS + org_keys
            creds = await app_credentials.load(db, principal.org_id, vendor) if vendor else None
            cfg = oauth.config_for(provider, creds)
            if cfg is None:
                detail = (
                    f"{spec.label} isn't set up for this workspace yet. "
                    f"Add your {vendor or 'provider'} OAuth app credentials first."
                )
                raise HTTPException(
                    status_code=status.HTTP_409_CONFLICT,
                    detail=detail,
                )
            verifier_enc = await _base.cryptor().encrypt(db, principal.org_id, verifier)
            # Snapshot the credentials actually resolved for THIS flow, not
            # just a pointer to their row: app_credentials.save() upserts in
            # place, so a secret rotated mid-consent would otherwise still be
            # visible to the callback through app_credential_id alone (see
            # 0014_oauth_state_credential_snapshot.sql). Encrypted the same
            # way code_verifier_enc already is.
            client_id_enc = await _base.cryptor().encrypt(db, principal.org_id, cfg.client_id)
            client_secret_enc = await _base.cryptor().encrypt(db, principal.org_id, cfg.client_secret)
            await db.execute(
                text(
                    """
                    INSERT INTO oauth_states
                        (state, org_id, owner_user_id, provider, code_verifier_enc,
                         redirect_after, app_credential_id, client_id_enc,
                         client_secret_enc, tenant, browser_session_hash, expires_at)
                    VALUES (:s, :o, :u, :p, :v, :r, :ac, :cid, :csec, :tenant, :bsh,
                            now() + interval '10 minutes')
                    """
                ),
                {
                    "s": state,
                    "o": principal.org_id,
                    "u": principal.user_id,
                    "p": provider,
                    "v": verifier_enc,
                    "r": redirect_after,
                    # Copied to the resulting connection for refresh-token
                    # compatibility with existing workspace app registrations.
                    "ac": creds.id if creds else None,
                    "cid": client_id_enc,
                    "csec": client_secret_enc,
                    "tenant": creds.tenant if creds else None,
                    "bsh": oauth.browser_session_hash(browser_session),
                },
            )
            await db.commit()
        response.set_cookie(
            key=oauth.browser_session_cookie_name(state),
            value=browser_session,
            max_age=600,
            httponly=True,
            secure=redirect_uri.startswith("https://"),
            samesite="lax",
            path="/ext",
        )
        return ConnectStartOut(authorizeUrl=oauth.authorize_url(cfg, state, challenge, redirect_uri))

    # Token-paste connections are org-wide (scope_kind "org", owner_user_id
    # NULL — see _SCOPE_FOR) and can silently overwrite the org's existing
    # credential for this provider (the ON CONFLICT upsert in
    # _upsert_connection). Gated the same way the org's OAuth app credentials
    # already are (routes/app_creds.py put/delete_app_credentials) — any
    # member creating or replacing a shared, org-wide integration credential
    # needs org_admin. The OAuth branch above is per-USER (owner_user_id =
    # principal.user_id) and stays self-service.
    if "org_admin" not in principal.roles:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN, detail="org_admin role required"
        )

    # ── token-paste connect (body already parsed above) ───────────────────────
    missing = [f.key for f in spec.fields if not str(body.get(f.key, "")).strip()]
    if missing:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=f"missing credentials: {', '.join(missing)}",
        )

    scope_kind = _SCOPE_FOR[spec.auth_kind]
    owner = None if scope_kind == "org" else principal.user_id
    primary_val = str(body.get(spec.primary_field, "")) if spec.primary_field else ""
    # Keep only the declared fields, so we never persist stray client input.
    creds = {f.key: str(body.get(f.key, "")) for f in spec.fields}

    # Validate the credential against the provider where we can, and resolve the
    # external account identity (used as the connection label + dedupe key).
    display_label = spec.label
    external_account_id: str | None = None
    if provider == "slack":
        try:
            info = await slack.auth_test(primary_val)
        except slack.SlackError as exc:
            raise HTTPException(
                status_code=status.HTTP_400_BAD_REQUEST,
                detail=f"Slack rejected the token: {exc}",
            ) from exc
        except Exception as exc:  # network/timeout — not the user's fault
            raise HTTPException(
                status_code=status.HTTP_502_BAD_GATEWAY,
                detail="couldn't reach Slack to validate the token",
            ) from exc
        display_label = str(info.get("team") or spec.label)
        external_account_id = info.get("team_id")
    # Every remaining provider is connected the moment its credentials check
    # out. WhatsApp was the only one that landed 'pending' — it needed Meta's
    # webhook handshake to prove the inbound path worked before it could claim
    # to be ready — and nothing creates a pending row now.
    initial_status = "connected"

    async with _base.session() as db:
        await _base.set_org_context(db, principal.org_id)  # FIRST — RLS + org_keys

        try:
            row = await _upsert_connection(
                db,
                org_id=principal.org_id,
                user_id=principal.user_id,
                provider=provider,
                status=initial_status,
                scope_kind=scope_kind,
                owner=owner,
                display_label=display_label,
                access_token=primary_val,
                metadata=creds,
                external_account_id=external_account_id,
                scopes=list(spec.default_scopes),
                webhook_token=secrets.token_urlsafe(32),
            )
        except IntegrityError:
            # The only bespoke translation here was for uq_whatsapp_account_global
            # (two workspaces claiming one business number). That index is partial
            # on provider = 'whatsapp', and WhatsApp can no longer be connected, so
            # it is unreachable — but the rollback still matters: leaving the
            # session dirty would fail every later statement on it.
            await db.rollback()
            raise
        await db.commit()
        return ConnectStartOut(connection=_row_to_out(row))
