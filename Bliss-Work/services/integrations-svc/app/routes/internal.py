"""Private service-to-service endpoints (shared-secret authenticated).

NOT under /api/v1 (no JWT) and edge-blocked by Caddy (any path containing an
/internal/ segment 404s at the WAF), so these are private-network only. Auth is
the X-Internal-Token shared secret (constant-time compare), matching the pattern
used across the other services.

messaging-svc calls /internal/messages/send when a Bliss-Work message is
forwarded OUT to an external platform (outbound-to-external forward): we decrypt
the connection's token, send via the provider, and mirror the send into
provider_activity so it shows up in the unified hub.
"""
from __future__ import annotations

import httpx
import uuid6
from fastapi import APIRouter, Header, HTTPException, status
from internal_auth import internal_token_matches
from pydantic import BaseModel
from sqlalchemy import text

from .. import outbound
from ..config import settings
from crypto import cryptor
from ..db import session, set_org_context
from ..events import emit_activity_created
from ..logging_setup import log
from ..providers import httpclient
from resilience import CircuitOpenError

from .internal_claims import _claim_message_send, _resolve_message_send

router = APIRouter()


class SendReq(BaseModel):
    orgId: str
    connectionId: str
    target: str  # channel id / handle / email address on the external platform
    text: str
    #: Mail providers only (gmail). Optional so messaging-svc's Go
    #: struct needs no change — chat providers ignore it, and mail falls back to
    #: outbound.DEFAULT_SUBJECT rather than sending an empty subject (which is
    #: far more likely to be filtered as spam).
    subject: str | None = None
    #: The Bliss-Work message being forwarded — messaging-svc's stable id for
    #: it, carried unchanged on every copy/redelivery of the same forward
    #: event, which is exactly what makes it usable as an idempotency key (see
    #: 0015_message_send_idempotency.sql, mirroring MailSendReq.mailId below).
    #: Optional only so a caller mid-rollout without it degrades to the old
    #: unprotected behaviour rather than failing closed; a real caller should
    #: always send it.
    messageId: str | None = None


class SendResp(BaseModel):
    status: str
    externalId: str | None = None
    # The authoritative provider of the connection, so the caller (messaging-svc)
    # tags the forward edge's platform from the server, not client input.
    provider: str | None = None


# Connection never established / never got a pool slot: the far side saw no part
# of the request, so these are provably "not sent" (same set resilience.py treats
# as safe to retry for a non-idempotent call).
_NOT_SENT_ERRORS = (httpx.ConnectError, httpx.ConnectTimeout, httpx.PoolTimeout)


def _provider_refused_or_never_reached(exc: BaseException) -> bool:
    """True when a transport-level `exc` proves the provider did NOT act on the
    send, so the claim can be resolved 'failed' and a later attempt may retry.

      * the provider ANSWERED with an HTTP error status (HTTPStatusError). Slack,
        Gmail and Graph all surface a 4xx/5xx response this way; it is a verdict,
        not a lost answer. (providers.microsoft already treats a 503/504
        response as definitive for the same reason.)
      * the connection was never established (_NOT_SENT_ERRORS).

    What is left — a read/write timeout, a dropped connection or any other error
    after the request went out — is the genuinely ambiguous case that must stay
    'sending'.
    """
    return isinstance(exc, (httpx.HTTPStatusError, *_NOT_SENT_ERRORS))


def _nothing_sent(exc: BaseException) -> bool:
    """For an UNCLASSIFIED exception (the catch-all): True only if provably
    nothing was put on the wire. Every provider call fetches its HTTP client via
    providers.httpclient.shared() in the same expression that issues the
    request, so "shared() was never asked for" proves the failure came from our
    own code (or a dependency such as the KMS) before the provider was
    contacted. Anything later is unknowable and must stay 'sending'."""
    return not httpclient.request_issued()


def _not_sent_http_status(exc: BaseException) -> int:
    """HTTP status for a send the provider definitely did not perform: a 4xx
    answer will repeat, so tell the caller to give up (400); everything else
    (a 5xx answer, a failed connect, a pre-contact fault) is worth retrying
    (502)."""
    if isinstance(exc, httpx.HTTPStatusError) and exc.response.status_code < 500:
        return status.HTTP_400_BAD_REQUEST
    return status.HTTP_502_BAD_GATEWAY


def _require_internal(token: str | None) -> None:
    if not internal_token_matches(token, settings.internal_token):
        raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail="unauthorized")


@router.post("/messages/send", response_model=SendResp)
async def internal_send(
    body: SendReq, x_internal_token: str | None = Header(default=None)
) -> SendResp:
    """Forward one Bliss-Work message out to a connected Slack/Teams/Gmail
    integration via outbound.send_via_connection, then mirror the send into
    provider_activity.

    Idempotent on body.messageId (see 0015_message_send_idempotency.sql): the
    SAME message_id is claimed at most once, and every repeat call — a Kafka
    redelivery, two workers racing, a caller retrying after losing the
    response — replays the recorded outcome instead of sending a second real
    Slack/Teams message or Gmail mail. Mirrors internal_send_mail's
    claim/resolve shape exactly, including leaving the claim in place (409)
    rather than guessing when an ambiguous network fault hits the provider
    call itself — see internal_send_mail's docstring and _claim_message_send.
    """
    _require_internal(x_internal_token)

    async with session() as db:
        # Trusted caller supplied the org — scope RLS to it (not bypass).
        await set_org_context(db, body.orgId)
        row = (
            await db.execute(
                text(
                    """
                    SELECT provider, access_token_enc, metadata_enc, owner_user_id, created_by
                      FROM integration_connections
                     WHERE id = :id AND org_id = :o AND status = 'connected'
                    """
                ),
                {"id": body.connectionId, "o": body.orgId},
            )
        ).one_or_none()
        if row is None:
            raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="connection not found")

        token = await cryptor().decrypt(
            db, body.orgId, bytes(row.access_token_enc) if row.access_token_enc else None
        )
        if not token:
            raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="connection has no token")

        if body.messageId:
            claim = await _claim_message_send(db, body.messageId, body.orgId)
            if claim == "sent":
                return SendResp(status="sent", externalId=None, provider=row.provider)
            if claim == "in_progress":
                # 409, not 503: this is never "integrations-svc is unhealthy,
                # fail fast and fall back" — a run of these must not let a
                # caller's own breaker open and resend a message that may
                # already be on its way through the winning attempt (mirrors
                # internal_send_mail's identical 409 choice).
                raise HTTPException(
                    status_code=status.HTTP_409_CONFLICT,
                    detail="this message is already being sent by another attempt",
                )

        # Provider dispatch lives in outbound.py so this path and any future
        # caller (an in-app reply to a mention) can never drift apart.
        httpclient.reset_request_issued()
        try:
            result = await outbound.send_via_connection(
                db, body.orgId, row, target=body.target, text=body.text, subject=body.subject
            )
        except outbound.OutboundUnsupported as exc:
            # Nothing about this will work on a retry — the connection is
            # misconfigured or the provider has no outbound path. Still safe
            # to mark 'failed': the provider was never called.
            if body.messageId:
                await _resolve_message_send(db, body.messageId, body.orgId, "failed")
            raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail=str(exc)) from exc
        except outbound.OutboundError as exc:
            if exc.ambiguous:
                if body.messageId:
                    log.error(
                        "message_send_outcome_unknown",
                        message_id=body.messageId,
                        org=body.orgId,
                        error=str(exc),
                    )
                raise HTTPException(
                    status_code=status.HTTP_409_CONFLICT,
                    detail="message send outcome unknown; needs manual review",
                ) from exc
            # Definitive one way or the other before the provider call
            # completed — safe to let a later attempt reclaim and retry.
            if body.messageId:
                await _resolve_message_send(db, body.messageId, body.orgId, "failed")
            if exc.is_auth_error:
                # Documented in gmail.py/microsoft.py: a 401 here is NOT a
                # broken connection — re-arm token_expires_at so
                # refresh_worker's next sweep (within 60s) renews it, instead
                # of waiting out the token's original, now-wrong expiry.
                # _resolve_message_send's commit above reset the
                # transaction-local app.org_id GUC, so it's set again here.
                await set_org_context(db, body.orgId)
                await db.execute(
                    text(
                        "UPDATE integration_connections SET token_expires_at = now() "
                        "WHERE id = :id"
                    ),
                    {"id": body.connectionId},
                )
                await db.commit()
            # 502 signals "try again" to messaging-svc; 400 would make it give
            # up on a message that a token refresh would have delivered.
            code = (
                status.HTTP_502_BAD_GATEWAY
                if exc.retryable
                else status.HTTP_400_BAD_REQUEST
            )
            raise HTTPException(status_code=code, detail=str(exc)) from exc
        except CircuitOpenError as exc:
            # The breaker short-circuits BEFORE any request is made — the
            # provider was definitely not contacted this time, so this is
            # safe to mark 'failed' and let a later attempt reclaim.
            if body.messageId:
                await _resolve_message_send(db, body.messageId, body.orgId, "failed")
            raise HTTPException(status_code=status.HTTP_502_BAD_GATEWAY, detail=str(exc)) from exc
        except (httpx.HTTPError, OSError) as exc:
            if _provider_refused_or_never_reached(exc):
                # The provider answered with an HTTP error status, or the
                # request never left — definitive. Resolve 'failed' so the
                # claim does not sit 'sending' (answering 409 to every retry
                # forever) and a later attempt can proceed.
                if body.messageId:
                    await _resolve_message_send(db, body.messageId, body.orgId, "failed")
                raise HTTPException(
                    status_code=_not_sent_http_status(exc),
                    detail="the provider did not accept the message",
                ) from exc
            # AMBIGUOUS: a network fault on the provider call itself (every
            # provider send here runs idempotent=False — see slack.py/
            # gmail.py/microsoft.py — so a ReadTimeout etc. surfaces as the
            # raw httpx exception rather than a *Error subclass). The provider
            # may have already accepted the send, so the claim from above is
            # deliberately left 'sending' rather than 'failed': marking it
            # failed would let a redelivery reclaim and resend a message that
            # may already be sitting on the far side. Same 409-not-502/503
            # reasoning as internal_send_mail's identical except clause.
            if body.messageId:
                log.error(
                    "message_send_outcome_unknown", message_id=body.messageId, org=body.orgId,
                    error=str(exc),
                )
            raise HTTPException(
                status_code=status.HTTP_409_CONFLICT,
                detail="message send outcome unknown; needs manual review",
            ) from exc
        except Exception as exc:  # noqa: BLE001 - catch-all: never strand the claim
            # Anything unclassified (a bug, a KMS fault, a malformed provider
            # reply). Before: it escaped as a bare 500 with the row left
            # 'sending', so every retry answered 409 forever. Now: if nothing
            # was ever put on the wire it is safe to resolve 'failed'; if a
            # request may have gone out we cannot know, so it stays 'sending'
            # and answers the same 409 as the ambiguous case above (never a 5xx
            # a caller's breaker could read as "fall back to something else").
            log.error(
                "message_send_unexpected_error", message_id=body.messageId, org=body.orgId,
                error=repr(exc),
            )
            if _nothing_sent(exc):
                if body.messageId:
                    await _resolve_message_send(db, body.messageId, body.orgId, "failed")
                raise HTTPException(
                    status_code=status.HTTP_502_BAD_GATEWAY,
                    detail="message send failed before the provider was contacted",
                ) from exc
            raise HTTPException(
                status_code=status.HTTP_409_CONFLICT,
                detail="message send outcome unknown; needs manual review",
            ) from exc
        external_id = result.external_id

        if body.messageId:
            await _resolve_message_send(db, body.messageId, body.orgId, "sent")
            # _resolve_message_send's own commit above reset the
            # transaction-local app.org_id GUC, so it's set again here for
            # the activity mirror below.
            await set_org_context(db, body.orgId)

        owner = str(row.owner_user_id) if row.owner_user_id else None
        activity_id = str(uuid6.uuid7())
        body_enc = await cryptor().encrypt(db, body.orgId, body.text)
        peer_enc = await cryptor().encrypt(db, body.orgId, body.target)
        await db.execute(
            text(
                """
                INSERT INTO provider_activity
                    (id, org_id, owner_user_id, connection_id, provider, direction,
                     kind, peer_enc, body_enc, status, occurred_at)
                VALUES
                    (:id, :o, :owner, :c, :p, 'outbound', :kind, :peer, :b, 'sent', now())
                """
            ),
            {
                "id": activity_id,
                "o": body.orgId,
                "owner": owner,
                "c": body.connectionId,
                "p": row.provider,
                "peer": peer_enc,
                "b": body_enc,
                # 'email' for gmail, 'message' for chat platforms — the
                # hub and the mentions feed both branch on this.
                "kind": result.kind,
            },
        )
        recipient = str(row.created_by) if row.created_by else owner
        await emit_activity_created(
            db, org_id=body.orgId, recipient_id=recipient, activity_id=activity_id,
            connection_id=body.connectionId, provider=row.provider, kind=result.kind,
            direction="outbound",
        )
        await db.commit()

    return SendResp(status="sent", externalId=external_id, provider=row.provider)
