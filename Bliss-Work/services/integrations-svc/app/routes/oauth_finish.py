"""`_finish` — send the browser back to whichever client started the OAuth
flow, plus its small app-URL/desktop-return helpers.

Split out of `oauth.py` to keep that module focused on `oauth_callback` and
the state-lookup/error-redirect logic. Re-exported from `oauth.py` so
`from app.routes.oauth import _finish, _DESKTOP_RETURN` (used directly by
tests/test_oauth_return.py) keeps working.
"""
from __future__ import annotations

import html

from fastapi import Response
from fastapi.responses import HTMLResponse, RedirectResponse

from ..config import settings
from ..providers import oauth

#: The ONLY non-web return target. Stored by connect_start as a mode, never as
#: a client-supplied URL — see the open-redirect note there.
_DESKTOP_RETURN = "taskboard://oauth"


#: Where each provider's connect/disconnect UI actually lives. The generic
#: multi-provider "Integrations" hub this redirects to was deleted along with
#: its only consumer (commit 7add122) and never rebuilt, so every provider
#: falls back to this now nonexistent path. That fallback is harmless in
#: practice: with no UI to start a connect flow for gmail/teams/slack, their
#: OAuth callback is not reachable today either — but it is kept rather than
#: deleted so a future provider's launch is "add one line here", not "first
#: notice the redirect is broken".
_APP_PATH_FOR_PROVIDER: dict[str, str] = {}
_DEFAULT_APP_PATH = "/app/integrations"


def _app_url(provider: str, suffix: str) -> str:
    path = _APP_PATH_FOR_PROVIDER.get(provider, _DEFAULT_APP_PATH)
    return settings.web_origin.rstrip("/") + path + suffix


def _finish(
    provider: str, redirect_after: str | None, params: str, state: str | None = None
) -> Response:
    """Send the browser back to whichever client started the flow.

    Web gets a plain 302 into the SPA. Desktop gets an HTML interstitial rather
    than a redirect, for two reasons: browsers routinely refuse to auto-navigate
    a 3xx into an unregistered custom scheme, and the flow ends in a tab the app
    cannot close — so the user needs to be told it worked and that they can go
    back to BlissWork.
    """
    if redirect_after != _DESKTOP_RETURN:
        response: Response = RedirectResponse(_app_url(provider, params), status_code=302)
    else:
        target = f"{_DESKTOP_RETURN}{params}"
        escaped = html.escape(target, quote=True)
        response = HTMLResponse(
            f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta http-equiv="refresh" content="0;url={escaped}">
<title>Returning to BlissWork…</title>
<style>
 body{{font:16px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;
       display:grid;place-items:center;min-height:100vh;margin:0;
       background:#f7f7fb;color:#2a2440;text-align:center}}
 a{{color:#6d5bf0;font-weight:600}}
</style></head>
<body><main>
  <h1>All set</h1>
  <p>Returning you to BlissWork…</p>
  <p><a href="{escaped}">Open BlissWork</a></p>
  <p style="color:#6b6580;font-size:14px">You can close this tab.</p>
</main></body></html>""",
            status_code=200,
        )
    if state:
        response.delete_cookie(
            key=oauth.browser_session_cookie_name(state), path="/ext", httponly=True, samesite="lax"
        )
    return response
