"""UI-facing summary serializer for OAuth app credentials.

Split out of `app_credentials.py` to keep that module focused on
load/save/delete of credentials; this module only formats them for the
setup UI. Re-exported from `app_credentials.py` so `app_credentials.describe_all`
keeps working.
"""
from __future__ import annotations

from sqlalchemy import text

from .app_credentials import VENDORS, _env_fallback, providers_for
from crypto import cryptor


async def describe_all(db, org_id: str) -> list[dict]:
    """Non-secret summary of every vendor, for the setup UI.

    NEVER returns client_secret. Returns the client_id, which is not secret (it
    is in the authorize URL the user's browser follows) and is the only way the
    admin can confirm which app is wired up without re-pasting it.
    """
    rows = (
        await db.execute(
            text(
                """
                SELECT id, vendor, client_id_enc, tenant, pubsub_topic, updated_at
                  FROM provider_app_credentials
                 WHERE org_id = :org
                """
            ),
            {"org": org_id},
        )
    ).all()
    by_vendor = {r.vendor: r for r in rows}

    out: list[dict] = []
    for vendor in VENDORS:
        row = by_vendor.get(vendor)
        fallback = _env_fallback(vendor)
        if vendor == "microsoft":
            out.append(
                {
                    "vendor": vendor,
                    "configured": fallback is not None,
                    "source": "server" if fallback else None,
                    "clientId": fallback.client_id if fallback else "",
                    "tenant": fallback.tenant if fallback else None,
                    "pubsubTopic": None,
                    "updatedAt": None,
                    "providers": providers_for(vendor),
                }
            )
            continue
        if row is not None:
            client_id = await cryptor().decrypt(db, org_id, bytes(row.client_id_enc))
            out.append(
                {
                    "vendor": vendor,
                    "configured": True,
                    "source": "org",
                    "clientId": client_id or "",
                    "tenant": row.tenant,
                    "pubsubTopic": row.pubsub_topic,
                    "updatedAt": row.updated_at.isoformat(),
                    "providers": providers_for(vendor),
                }
            )
        else:
            out.append(
                {
                    "vendor": vendor,
                    "configured": fallback is not None,
                    "source": "server" if fallback else None,
                    "clientId": fallback.client_id if fallback else "",
                    "tenant": fallback.tenant if fallback else None,
                    "pubsubTopic": None,
                    "updatedAt": None,
                    "providers": providers_for(vendor),
                }
            )
    return out
