"""Account-deletion confirmation (auth-svc app/routes/account_deletion_service.py, event `account.deleted`).

Sent to the address the account had BEFORE it was erased. It carries no link that can do anything (the account no longer
exists), only what happened, what remains, and where to write if the person did not do it."""
from __future__ import annotations

from .templates import _action_email


def render_account_deleted_email(*, web_origin: str, support_email: str) -> tuple[str, str]:
    """Return (text_body, html_body)."""
    return _action_email(
        title="Your BlissWork account has been deleted",
        lead=(
            "Your BlissWork account was deleted at your request. Your name, e-mail address, profile photo, password and "
            "sign-in sessions have been erased and you have been signed out everywhere. Messages and tasks you "
            "wrote in a workspace stay there, shown as \u201cDeleted user\u201d."
        ),
        button="Open BlissWork",
        url=web_origin,
        note=(
            "If you did not ask for this, write to "
            + (support_email or "support")
            + " straight away. This is the only message we will send to this address about the deletion."
        ),
    )
