"""HTML + plain-text invite email rendering."""
from __future__ import annotations

from .templates_env import _env, _text_env

_HTML_TEMPLATE = _env.from_string(
    """\
<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>You're invited to {{ org_name }} on BlissWork</title>
  </head>
  <body style="margin:0;padding:0;background:#f4f5f7;font-family:Arial,Helvetica,sans-serif;color:#1a1a1a;">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#f4f5f7;padding:32px 0;">
      <tr>
        <td align="center">
          <table role="presentation" width="560" cellpadding="0" cellspacing="0"
                 style="background:#ffffff;border-radius:12px;overflow:hidden;box-shadow:0 1px 4px rgba(0,0,0,0.08);">
            <tr>
              <td style="padding:32px 40px 8px 40px;">
                <h1 style="margin:0 0 16px 0;font-size:22px;line-height:1.3;">
                  You're invited to {{ org_name }}
                </h1>
                <p style="margin:0 0 16px 0;font-size:15px;line-height:1.6;color:#444;">
                  {{ invited_by }} has invited you to join
                  <strong>{{ org_name }}</strong> on BlissWork.
                </p>
              </td>
            </tr>
            <tr>
              <td align="center" style="padding:8px 40px 24px 40px;">
                <a href="{{ invite_url }}"
                   style="display:inline-block;background:#4f46e5;color:#ffffff;text-decoration:none;
                          font-size:16px;font-weight:bold;padding:14px 32px;border-radius:8px;">
                  Accept invitation
                </a>
              </td>
            </tr>
            <tr>
              <td style="padding:0 40px 32px 40px;">
                <p style="margin:0 0 8px 0;font-size:13px;line-height:1.6;color:#666;">
                  Or paste this link into your browser:
                </p>
                <p style="margin:0 0 20px 0;font-size:13px;line-height:1.6;word-break:break-all;">
                  <a href="{{ invite_url }}" style="color:#4f46e5;">{{ invite_url }}</a>
                </p>
                <p style="margin:0;font-size:13px;line-height:1.6;color:#999;">
                  This invitation expires on <strong>{{ expires_at }}</strong>.
                </p>
              </td>
            </tr>
          </table>
        </td>
      </tr>
    </table>
  </body>
</html>
"""
)

_TEXT_TEMPLATE = _text_env.from_string(
    """\
You're invited to {{ org_name }} on BlissWork

{{ invited_by }} has invited you to join {{ org_name }} on BlissWork.

Accept your invitation:
{{ invite_url }}

This invitation expires on {{ expires_at }}.
"""
)


def render_invite_email(
    *,
    org_name: str,
    invited_by: str,
    invite_url: str,
    expires_at: str,
) -> tuple[str, str]:
    """Return (text_body, html_body)."""
    ctx = {
        "org_name": org_name,
        "invited_by": invited_by,
        "invite_url": invite_url,
        "expires_at": expires_at,
    }
    return _TEXT_TEMPLATE.render(**ctx), _HTML_TEMPLATE.render(**ctx)
