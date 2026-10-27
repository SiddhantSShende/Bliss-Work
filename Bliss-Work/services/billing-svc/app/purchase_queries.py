"""Plain read helpers on credit_purchases, plus the PurchaseResponse DTO
mapper. Shared by app/routes/purchases.py and app/purchase_order_orchestration.py
-- kept here, rather than in either of those, so neither has to import from
the other."""
from __future__ import annotations

from sqlalchemy import text

from .config import settings
from .schemas import PurchaseResponse


async def _has_completed_purchase(db, org_id: str) -> bool:
    row = (
        await db.execute(
            text(
                "SELECT 1 FROM credit_purchases WHERE org_id = :org AND status = 'completed' LIMIT 1"
            ),
            {"org": org_id},
        )
    ).first()
    return row is not None


def _row_to_response(row) -> PurchaseResponse:
    return PurchaseResponse(
        id=str(row.id),
        status=row.status,
        credits=int(row.requested_credits or row.credits),
        baseInrCents=int(row.base_inr_cents or 0),
        gstInrCents=int(row.gst_inr_cents or 0),
        totalPayableInrCents=int(row.total_payable_inr_cents or 0),
        displayCurrency=row.display_currency,
        displayCurrencyAmount=str(row.display_currency_amount) if row.display_currency_amount is not None else None,
        gatewayOrderId=row.gateway_order_id,
        razorpayKeyId=settings.razorpay_key_id if settings.razorpay_ready else None,
        gatewayEnabled=settings.razorpay_ready,
        idempotencyKey=row.idempotency_key,
    )


async def _fetch_purchase(db, purchase_id):
    return (
        await db.execute(text("SELECT * FROM credit_purchases WHERE id = :id"), {"id": purchase_id})
    ).first()


async def _fetch_purchase_for_org(db, purchase_id: str, org_id: str):
    return (
        await db.execute(
            text("SELECT * FROM credit_purchases WHERE id = :id AND org_id = :org"),
            {"id": purchase_id, "org": org_id},
        )
    ).first()


async def _latest_attempt(db, purchase_id: str):
    return (
        await db.execute(
            text(
                "SELECT * FROM credit_purchase_attempts WHERE purchase_id = :pid "
                "ORDER BY created_at DESC LIMIT 1"
            ),
            {"pid": purchase_id},
        )
    ).first()


async def _existing_by_key(db, org_id: str, key: str):
    return (
        await db.execute(
            text(
                "SELECT * FROM credit_purchases WHERE org_id = :org AND idempotency_key = :key"
            ),
            {"org": org_id, "key": key},
        )
    ).first()
