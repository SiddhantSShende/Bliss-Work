"""One donation's status, for the page the donor returns to from AEIV.

Read-only. It shows what billing-svc has recorded from AEIV's verified events and pull snapshots and
NOTHING else: returning from AEIV's checkout (or any browser callback) settles nothing, so there is no
"confirm" route and no way for a request here to change a donation. While a donation is still pending
the donor sees "waiting for confirmation" until the signed event (or the next reconciliation pass) lands.
"""
from __future__ import annotations

from fastapi import APIRouter, HTTPException

from ..auth import Principal, PrincipalDep
from ..db import session
from ..donation_queries import _donation_to_response, _fetch_donation
from ..schemas import DonationResponse

router = APIRouter()


@router.get("/donations/{donation_id}", response_model=DonationResponse)
async def get_donation(donation_id: str, principal: Principal = PrincipalDep) -> DonationResponse:
    async with session() as db:
        row = await _fetch_donation(db, donation_id, principal)
    if row is None:
        raise HTTPException(status_code=404, detail="donation not found")
    return _donation_to_response(row)
