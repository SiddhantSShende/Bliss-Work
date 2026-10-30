"""Support form submission.

Reuses the SAME transactional pipeline as password-reset/invite/verification
mail (auth-svc outbox -> Kafka `auth.events` -> email-worker -> the one
deployment-wide SMTP account) instead of the general Mail-compose/relay path.
That path's recipient is picked by classifying the `to` address against
`user_projection` (see messaging-svc's splitMailDelivery) — correct for mail
composed to an arbitrary address, but wrong for a fixed destination, which is
what produced the "not queued" false negative this endpoint exists to avoid.

The recipient here is fixed server-side and never taken from the request.
"""
from __future__ import annotations

from fastapi import APIRouter, Depends

from ..db import engine
from ..events.outbox import TOPIC_AUTH, build_event, enqueue_event
from ..logging_config import log
from ..schemas_support import SupportRequest, SupportRequestResponse
from ..security.auth_dep import Principal, get_principal
from ..security.origin import enforce_origin
from .. import service

router = APIRouter(prefix="/auth/support", tags=["support"])

# Fixed, server-side only — never accepted from the client (requirement: "do
# not accept arbitrary recipient addresses from frontend requests").
SUPPORT_RECIPIENT = "siddhant.shende@consultrnr.com"


@router.post(
    "",
    response_model=SupportRequestResponse,
    dependencies=[Depends(enforce_origin)],
)
async def submit_support_request(
    body: SupportRequest,
    principal: Principal = Depends(get_principal),
) -> SupportRequestResponse:
    async with engine.begin() as conn:
        await service.set_org_guc(conn, principal.org_id)
        dto = await service.user_dto(conn, principal.user_id)
        reply_to = dto.email if dto and dto.emailVerified and dto.email else None

        event = build_event(
            "support.requested",
            principal.org_id,
            userId=principal.user_id,
            username=principal.username,
            replyTo=reply_to,
            recipient=SUPPORT_RECIPIENT,
            message=body.message,
        )
        await enqueue_event(conn, topic=TOPIC_AUTH, kafka_key=principal.user_id, event=event)

    log.info("support_request_queued", user_id=principal.user_id, org_id=principal.org_id)
    return SupportRequestResponse(message="Your support request has been submitted.")
