"""Plain read helpers on support_donations, plus the DonationResponse DTO mapper.
Shared by app/routes/donations.py and app/routes/donation_confirmation.py.

Every query is scoped to the caller's (org_id, user_id) from the verified JWT, so a
donation is only ever visible to the user who made it, in the organization they made
it in -- there is no query by id alone."""
from __future__ import annotations

import uuid

from fastapi import HTTPException
from sqlalchemy import text

from .auth import Principal
from .schemas import DonationResponse


def parse_donation_id(value: str) -> str:
    """A path/query id as a canonical UUID string, or 404 -- the column is a uuid, so
    anything else would reach Postgres as a type error and surface as a 500."""
    try:
        return str(uuid.UUID(value))
    except ValueError:
        raise HTTPException(status_code=404, detail="donation not found") from None


def _iso(value) -> str | None:
    return value.isoformat() if value is not None else None


def _donation_to_response(row) -> DonationResponse:
    settled = row.status != "pending"
    return DonationResponse(
        id=str(row.id),
        status=row.status,
        amountUsd=str(row.amount_usd),
        amountMinor=int(row.amount_minor),
        currency=row.currency,
        amountRefundedMinor=int(row.amount_refunded_minor),
        aeivReference=row.aeiv_order_id,
        # AEIV's payment reference; rows of the earlier direct flow carry Razorpay's id in gateway_payment_id.
        transactionReference=(row.payment_reference or row.gateway_payment_id) if settled else None,
        createdAt=_iso(row.created_at),
        completedAt=_iso(row.completed_at),
        updatedAt=_iso(row.updated_at),
        provider=row.payment_provider,
    )


async def _fetch_donation(db, donation_id: str, principal: Principal):
    return (
        await db.execute(
            text(
                "SELECT * FROM support_donations "
                "WHERE id = :id AND user_id = :user_id AND org_id = :org_id"
            ),
            {"id": parse_donation_id(donation_id), "user_id": principal.user_id, "org_id": principal.org_id},
        )
    ).first()


async def _list_donations(db, principal: Principal, limit: int, before: str | None):
    """Newest first, keyset-paged on (created_at, id). `before` is the id of the last
    row of the previous page; one that isn't the caller's own yields an empty page."""
    params = {"user_id": principal.user_id, "org_id": principal.org_id, "limit": limit}
    cursor = ""
    if before is not None:
        cursor = (
            "AND (created_at, id) < (SELECT created_at, id FROM support_donations "
            "WHERE id = :before AND user_id = :user_id AND org_id = :org_id) "
        )
        params["before"] = parse_donation_id(before)
    return (
        await db.execute(
            text(
                "SELECT * FROM support_donations WHERE user_id = :user_id AND org_id = :org_id "
                f"{cursor}ORDER BY created_at DESC, id DESC LIMIT :limit"
            ),
            params,
        )
    ).all()
