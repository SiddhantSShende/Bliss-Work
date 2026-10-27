"""DELETE /integrations/{id} — split out of integrations.py.

Shares the ONE `router` object defined in `integrations.py`.

`cryptor` is read off the `integrations` module (`_base.cryptor()`), not
imported directly: `tests/test_provider_revocation.py` does
`monkeypatch.setattr(integrations, "cryptor", ...)` then calls
`integrations._best_effort_provider_revocation(...)` directly, so this
function must keep reading `cryptor` from that module for the patch to take
effect, exactly as before the split. `oauth`/`slack` are looked up via plain
imports — tests patch attributes on those shared provider modules directly
(e.g. `integrations.oauth.revoke_google_token`), which works regardless of
which file imports them.
"""
from __future__ import annotations

from fastapi import HTTPException, Response, status
from sqlalchemy import text

from . import integrations as _base
from .integrations import router
from ..auth import PrincipalDep, Principal
from ..logging_setup import log
from ..providers import oauth, slack


async def _best_effort_provider_revocation(
    db, org_id: str, provider: str, access_token_enc: bytes | None, refresh_token_enc: bytes | None
) -> None:
    if provider == "gmail":
        token_enc = refresh_token_enc or access_token_enc
        revoke = oauth.revoke_google_token
    elif provider == "slack":
        token_enc = access_token_enc
        revoke = slack.revoke_token
    else:
        log.info("provider_token_revocation_unsupported", provider=provider)
        return
    if not token_enc:
        return
    try:
        token = await _base.cryptor().decrypt(db, org_id, bytes(token_enc))
        if token:
            await revoke(token)
    except Exception as exc:  # noqa: BLE001 — local credential purge must still complete
        log.warning("provider_token_revocation_failed", provider=provider, error=str(exc))


@router.delete("/integrations/{conn_id}")
async def disconnect(conn_id: str, principal: Principal = PrincipalDep) -> Response:
    # A user's own (owner_user_id = uid) connection is always theirs to
    # disconnect. An org-wide one (owner_user_id IS NULL — a token-paste
    # credential shared by the whole org, see _SCOPE_FOR) needs org_admin,
    # same as creating one now does in connect_start — otherwise any member
    # could sever the org's Slack/WhatsApp connection for everyone. Folded
    # into the WHERE (rather than checked separately) so a non-admin member
    # gets the same "connection not found" a nonexistent id would, instead of
    # a 403 that confirms an org-wide connection exists.
    is_admin = "org_admin" in principal.roles
    async with _base.session() as db:
        await _base.set_org_context(db, principal.org_id)
        row = (
            await db.execute(
                text(
                    """
                    SELECT provider, access_token_enc, refresh_token_enc
                      FROM integration_connections
                     WHERE id = :id
                       AND (owner_user_id = :uid OR (owner_user_id IS NULL AND :is_admin))
                    """
                ),
                {"id": conn_id, "uid": principal.user_id, "is_admin": is_admin},
            )
        ).one_or_none()
        if row is None:
            raise HTTPException(
                status_code=status.HTTP_404_NOT_FOUND, detail="connection not found"
            )
        await _best_effort_provider_revocation(
            db,
            principal.org_id,
            row.provider,
            bytes(row.access_token_enc) if row.access_token_enc else None,
            bytes(row.refresh_token_enc) if row.refresh_token_enc else None,
        )
        res = await db.execute(
            text(
                """
                UPDATE integration_connections
                   SET status = 'revoked',
                       access_token_enc = NULL,
                       refresh_token_enc = NULL,
                       metadata_enc = NULL,
                       external_account_id_enc = NULL,
                       external_account_id_bidx = NULL,
                       updated_at = now()
                 WHERE id = :id
                   AND (owner_user_id = :uid OR (owner_user_id IS NULL AND :is_admin))
                   AND access_token_enc IS NOT DISTINCT FROM :access_enc
                """
            ),
            {
                "id": conn_id,
                "uid": principal.user_id,
                "is_admin": is_admin,
                "access_enc": row.access_token_enc,
            },
        )
        await db.commit()
    if res.rowcount == 0:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="connection not found")
    return Response(status_code=status.HTTP_204_NO_CONTENT)
