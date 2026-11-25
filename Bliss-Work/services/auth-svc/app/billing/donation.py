"""AEIV-hosted donations ("Design 1"): the hand-over token and the event routing.

BlissWork records the donation and signs its amount into a hand-over token; AEIV hosts the
checkout, takes the payment and reports the outcome with signed `donation.*` events. This module
holds no Razorpay code and no payment decision: it builds the token claims exactly as AEIV's
contract specifies, and forwards verified snapshots to billing-svc (which owns the donation rows).

Token: the SAME format and key set as checkout/manage (`signing.mint_handover_token`); only the
claims differ. `purpose` is exactly "donation", the amount is integer USD cents, and one `jti`
belongs to one donation. Nothing from the browser is ever signed: the caller passes values read
from billing-svc's own record."""
from __future__ import annotations

import re
import uuid

TOKEN_TTL_SECONDS = 600  # the contract allows at most 900; we use 600
MIN_AMOUNT_MINOR = 100
MAX_AMOUNT_MINOR = 100_000_000  # the contract ceiling; billing-svc enforces the (lower) operational limit
CURRENCY = "USD"
EVENT_TYPES = frozenset({"donation.paid", "donation.partially_refunded", "donation.refunded", "donation.disputed"})
RETURN_PATH = "/app/settings?donation=return"  # informational only: it never settles anything

_ORG_ID = re.compile(r"^[A-Za-z0-9_.:-]{1,64}$")


class InvalidDonationClaims(ValueError):
    """The values cannot form a token AEIV would accept. Never shown to the user verbatim."""


def build_claims(*, donation_id: str, amount_minor: int, org_id: str, org_name: str, admin_user_id: str,
                 admin_email: str, jti: str, now: int, app_url: str = "") -> dict:
    if isinstance(amount_minor, bool) or not isinstance(amount_minor, int) \
            or not MIN_AMOUNT_MINOR <= amount_minor <= MAX_AMOUNT_MINOR:
        raise InvalidDonationClaims("amount_minor must be an integer of USD cents within the contract range")
    try:
        did = str(uuid.UUID(str(donation_id)))
    except ValueError as exc:
        raise InvalidDonationClaims("donation_id must be a UUID") from exc
    org_name = str(org_name or "").strip()[:200]
    if not _ORG_ID.match(str(org_id)) or not org_name or not 1 <= len(str(admin_user_id)) <= 64 \
            or not admin_email or not 8 <= len(jti) <= 64:
        raise InvalidDonationClaims("identity claims out of range")
    claims = {
        "purpose": "donation", "org_id": str(org_id), "org_name": org_name,
        "admin_user_id": str(admin_user_id), "admin_email": str(admin_email), "jti": jti,
        "iat": now, "exp": now + TOKEN_TTL_SECONDS,
        "donation_id": did, "amount_minor": amount_minor, "currency": CURRENCY,
    }
    base = (app_url or "").rstrip("/")
    if base.startswith("https://"):  # AEIV ignores anything else; we build it, the browser never supplies it
        claims["return_url"] = base + RETURN_PATH
    return claims
