"""Plain read helpers on support_donations, plus the DonationResponse DTO
mapper. Shared by app/routes/donations.py and
app/routes/donation_confirmation.py."""
from __future__ import annotations

from sqlalchemy import text

from .auth import Principal
from .config import settings
from .schemas import DonationResponse


def _donation_to_response(row) -> DonationResponse:
    return DonationResponse(
        id=str(row.id),
        amountUsd=str(row.amount_usd),
        amountInrPaise=int(row.amount_inr_paise),
        status=row.status,
        gatewayOrderId=row.gateway_order_id,
        razorpayKeyId=settings.razorpay_key_id if settings.razorpay_ready else None,
        gatewayEnabled=settings.razorpay_ready,
    )


async def _fetch_donation(db, donation_id: str, principal: Principal):
    return (
        await db.execute(
            text(
                "SELECT * FROM support_donations "
                "WHERE id = :id AND user_id = :user_id AND org_id = :org_id"
            ),
            {"id": donation_id, "user_id": principal.user_id, "org_id": principal.org_id},
        )
    ).first()
