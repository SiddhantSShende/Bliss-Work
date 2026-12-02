from __future__ import annotations

from fastapi import APIRouter

from . import (
    balance,
    donation_confirmation,
    donation_payments,
    donations,
    internal,
    internal_donations,
    packages,
    pricing,
    purchase_resolution,
    purchases,
    razorpay_webhook,
)

router = APIRouter(prefix="/api/v1/billing")
router.include_router(balance.router)
router.include_router(packages.router)
router.include_router(pricing.router)
router.include_router(purchases.router)
router.include_router(purchase_resolution.router)
router.include_router(donations.router)
router.include_router(donation_payments.router)
router.include_router(donation_confirmation.router)

# Razorpay's webhook caller can't send a bearer token, and shouldn't be
# nested under /api/v1/billing's implied "authenticated API" shape — kept as
# its own router at a distinct, stable path, same separation rationale as
# internal_router below.
razorpay_webhook_router = razorpay_webhook.router

# Not nested under /api/v1/billing: internal.py's own prefix
# (/internal/v1/billing) marks it as service-to-service, X-Internal-Token
# auth, never JWT/principal auth — kept as a separate router so the two
# auth models are never accidentally merged under one prefix.
internal_router = internal.router
internal_donations_router = internal_donations.router

__all__ = ["router", "internal_router", "internal_donations_router", "razorpay_webhook_router"]
