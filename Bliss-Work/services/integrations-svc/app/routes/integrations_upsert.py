"""`_upsert_connection` — the single write path for creating/refreshing a
connection, used only by `integrations_connect.connect_start`.

Pulled into its own file (beyond the plan's 3-file split of
routes/integrations.py) purely to keep `integrations_connect.py` under the
250-line budget; `connect_start` itself is long and wasn't shortened, since
reshaping its control flow risks changing behavior. Reads `cryptor` off the
`integrations` module (`_base.cryptor()`), not a direct import, so
`tests/test_app_credentials.py`'s `monkeypatch.setattr(integrations_route,
"cryptor", ...)` still reaches it — same reasoning as in
integrations_connect.py.
"""
from __future__ import annotations

import json

import uuid6
from sqlalchemy import text

from . import integrations as _base


async def _upsert_connection(
    db,
    *,
    org_id: str,
    user_id: str,
    provider: str,
    status: str,
    scope_kind: str,
    owner: str | None,
    display_label: str,
    access_token: str,
    metadata: dict,
    external_account_id: str | None,
    scopes: list[str],
    webhook_token: str | None,
):
    """Create or refresh a connection, encrypting everything on the way in.

    The single write path for every provider, so the encryption, the conflict
    target and the re-connect semantics can't drift between them.
    """
    cryptor = _base.cryptor
    access_enc = await cryptor().encrypt(db, org_id, access_token)
    meta_enc = await cryptor().encrypt(db, org_id, json.dumps(metadata))
    ext_enc = (
        await cryptor().encrypt(db, org_id, external_account_id) if external_account_id else None
    )
    ext_bidx = cryptor().blind_index(external_account_id) if external_account_id else None
    # Re-connecting the SAME external account refreshes the token in place
    # (partial-unique index on non-null blind index).
    #
    # The conflict target is per-ORG, so two workspaces may legitimately connect
    # the same Slack team or mailbox. 0010 added a GLOBAL unique index for the
    # one case where that is not true of the world — a WhatsApp business number —
    # and that index is now unreachable along with the provider itself.
    res = await db.execute(
        text(
            """
            INSERT INTO integration_connections
                (id, org_id, owner_user_id, created_by, scope_kind, provider, status,
                 display_label, access_token_enc, metadata_enc,
                 external_account_id_enc, external_account_id_bidx, scopes, webhook_token)
            VALUES
                (:id, :org, :owner, :creator, :scope_kind, :provider, :status,
                 :label, :access_enc, :meta_enc, :ext_enc, :ext_bidx, :scopes, :wh)
            ON CONFLICT (org_id, provider, external_account_id_bidx)
                WHERE external_account_id_bidx IS NOT NULL
            DO UPDATE SET
                access_token_enc = EXCLUDED.access_token_enc,
                metadata_enc     = EXCLUDED.metadata_enc,
                display_label    = EXCLUDED.display_label,
                -- A re-connect must not UN-confirm a live connection. What the
                -- webhook handshake proved is "Meta delivers to us for this
                -- account", and that stays true across new credentials, since
                -- webhook_token is preserved below. Meta only re-sends the
                -- handshake when the admin clicks Verify and save again — so
                -- dropping back to 'pending' here would strand a working
                -- connection with no way in the app to get it back.
                status           = CASE WHEN integration_connections.status = 'connected'
                                        THEN 'connected' ELSE EXCLUDED.status END,
                last_error       = NULL,
                -- Keep the EXISTING token on re-connect. Rotating it would
                -- silently break the webhook URL already registered in the
                -- provider's dashboard, and re-pasting a rejected token is
                -- exactly when a user re-connects.
                webhook_token    = COALESCE(integration_connections.webhook_token, EXCLUDED.webhook_token),
                updated_at       = now()
            RETURNING id, provider, status, scope_kind, display_label, scopes,
                      last_error, webhook_token, created_at, updated_at
            """
        ),
        {
            "id": str(uuid6.uuid7()),
            "org": org_id,
            "owner": owner,
            "creator": user_id,
            "scope_kind": scope_kind,
            "provider": provider,
            "status": status,
            "label": display_label,
            "access_enc": access_enc,
            "meta_enc": meta_enc,
            "ext_enc": ext_enc,
            "ext_bidx": ext_bidx,
            "scopes": scopes,
            "wh": webhook_token,
        },
    )
    return res.one()
