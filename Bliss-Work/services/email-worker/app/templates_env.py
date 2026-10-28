"""Shared Jinja2 environments for the HTML + plain-text email templates."""
from __future__ import annotations

from jinja2 import Environment, select_autoescape

_env = Environment(autoescape=select_autoescape(["html"]))

# select_autoescape(["html"]) decides by FILE EXTENSION — meaningless for a
# template compiled with from_string(), which has no filename (name=None).
# Jinja's default_for_string then applies, which defaults to True: every
# from_string() template on `_env`, HTML or not, silently autoescaped. That
# was fine for the HTML halves (interpolating a name/message into markup
# genuinely needs escaping) but wrong for the PLAIN-TEXT halves below,
# which got HTML-entity-escaped too — a name like "O'Brien" or a subject
# containing "R&D" was corrupted in the text/plain MIME part of every email
# this service sends, including a user's own composed mail body (see
# render_user_mail). A separate, explicitly non-autoescaping environment for
# every _*_TEXT template fixes this without touching the HTML ones.
_text_env = Environment(autoescape=False)  # noqa: S701 — plain text, never rendered as markup
