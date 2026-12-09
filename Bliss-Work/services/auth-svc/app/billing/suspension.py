"""Confines OWNERS/ADMINS of a suspended organization to what billing needs.

The shared guard (services/shared/authz_version) refuses every MEMBER of a suspended
organization in every service, and — for services that don't opt in — admins too.
auth-svc and notification-svc opt in (``allow_admins``), because a suspended
organization is brought back from the subscription page. So in auth-svc the admin
exception is deliberately narrow: this middleware answers 403 ORG_SUSPENDED for
everything outside the allowlist below. Enforced here, on the server, never by a
frontend redirect.
"""
from __future__ import annotations

import re

from starlette.middleware.base import BaseHTTPMiddleware
from starlette.responses import JSONResponse

# (method, anchored pattern). Billing + the hand-over, identity basics, sign-out.
# Anchored on purpose: a bare prefix such as "/auth/me" would also match
# "/auth/members" — exactly the class of mistake this list must not make.
ADMIN_ALLOWLIST: tuple[tuple[str, re.Pattern], ...] = tuple(
    (m, re.compile(p))
    for m, p in (
        ("GET", r"^/auth/billing/status$"),
        ("POST", r"^/auth/billing/(handover|refresh)$"),
        ("GET", r"^/auth/me$"),
        ("GET", r"^/auth/orgs$"),                     # the org picker (an admin may belong to other orgs)
        ("GET", r"^/auth/orgs/mine$"),                # the org picker's real route: GET /auth/orgs is not a route
        ("POST", r"^/auth/refresh$"),
        ("POST", r"^/auth/logout$"),
        ("POST", r"^/auth/orgs/[^/]+/switch$"),
        ("GET", r"^/auth/sessions$"),
        ("GET", r"^/\.well-known/[^/]+$"),
        ("GET", r"^/(healthz|readyz)$"),
    )
)


def admin_path_allowed(method: str, path: str) -> bool:
    m = method.upper()
    return any(m == am and pat.match(path) for am, pat in ADMIN_ALLOWLIST)


class SuspendedOrgMiddleware(BaseHTTPMiddleware):
    def __init__(self, app, *, is_suspended) -> None:
        super().__init__(app)
        self._is_suspended = is_suspended  # async (org_id) -> bool, fails OPEN

    async def dispatch(self, request, call_next):
        principal = getattr(request.state, "principal", None)
        if principal is not None and "super_admin" not in principal.roles \
                and not admin_path_allowed(request.method, request.url.path) \
                and await self._is_suspended(principal.org_id):
            return JSONResponse(
                status_code=403,
                content={"error": {"code": "ORG_SUSPENDED",
                                   "message": "this organization's subscription is suspended; renew it from Settings → Subscription"}},
            )
        return await call_next(request)
