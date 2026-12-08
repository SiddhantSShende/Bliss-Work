"""Authenticated connection-management API for external integrations.

Endpoints (all under /api/v1, JWT-verified, org-scoped via RLS):
  GET    /integrations                         → list connections (no tokens)
  POST   /integrations/{provider}/connect/start→ token-paste: store encrypted &
                                                  return the connection; OAuth:
                                                  return an authorize URL
  DELETE /integrations/{id}                     → revoke + purge stored tokens

Credentials for token-paste providers are encrypted with the per-org envelope
Cryptor before they ever touch the database; tokens are never returned to a client.
"""
from __future__ import annotations

from fastapi import APIRouter
from sqlalchemy import text

from ..auth import PrincipalDep, Principal
from ..config import settings
from crypto import cryptor  # noqa: F401 — re-export: integrations_connect.py calls _base.cryptor()
from ..db import session, set_org_context
from ..providers import get_provider, oauth, slack  # noqa: F401 — re-export surface for tests
from ..schemas import ConnectionOut

router = APIRouter()


def _webhook_url(provider: str, token: str | None) -> str | None:
    """The URL to paste into the provider's dashboard for THIS connection.

    None for providers that don't receive webhooks, and for pre-existing
    connections created before per-connection tokens existed — those keep
    working on the bare /ext/{provider}/webhook path.
    """
    spec = get_provider(provider)
    if not token or spec is None or not spec.receives_webhooks:
        return None
    return f"{settings.public_base_url.rstrip('/')}/ext/{provider}/webhook/{token}"


def _row_to_out(r) -> ConnectionOut:
    # webhook_token is only selected on some queries; treat its absence as
    # None rather than requiring every SELECT to carry it.
    token = getattr(r, "webhook_token", None)
    return ConnectionOut(
        id=str(r.id),
        provider=r.provider,
        status=r.status,
        scopeKind=r.scope_kind,
        displayLabel=r.display_label,
        scopes=list(r.scopes or []),
        lastError=r.last_error,
        webhookUrl=_webhook_url(r.provider, token),
        createdAt=r.created_at.isoformat(),
        updatedAt=r.updated_at.isoformat(),
    )


@router.get("/integrations", response_model=list[ConnectionOut])
async def list_integrations(principal: Principal = PrincipalDep) -> list[ConnectionOut]:
    async with session() as db:
        await set_org_context(db, principal.org_id)
        res = await db.execute(
            text(
                """
                SELECT c.id, c.provider, c.status, c.scope_kind, c.display_label, c.scopes,
                       c.last_error, c.webhook_token, c.metadata_enc, c.created_at, c.updated_at
                  FROM integration_connections c
                 WHERE c.status <> 'revoked'
                   AND (c.owner_user_id = :uid OR c.owner_user_id IS NULL)
                 ORDER BY c.created_at DESC
                """
            ),
            {"uid": principal.user_id},
        )
        rows = res.all()  # materialized — safe to run decrypt queries next

        # No connection's metadata_enc is decrypted here. WhatsApp was the only
        # provider that needed a value read back out of it (its verify token,
        # for pasting into Meta); that blob otherwise holds access tokens and
        # signing secrets, so leaving it sealed is the correct resting state.
        return [_row_to_out(r) for r in rows]


# Split into sibling files to keep this one under ~250 lines; re-exported here
# so `app.routes.integrations.<name>` attribute access (used by main.py's
# route registration trigger-by-import and by tests that monkeypatch this
# module's globals before calling these functions) keeps working exactly as
# before the split.
from .integrations_connect import _SCOPE_FOR, connect_start  # noqa: E402,F401
from .integrations_disconnect import _best_effort_provider_revocation, disconnect  # noqa: E402,F401
from .integrations_upsert import _upsert_connection  # noqa: E402,F401
