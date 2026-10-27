"""Device-label and IP-coarsening helpers for user_sessions rows.

Split out of `sessions.py`: pure string/IP functions with no DB or clock, so
they can be read and tested without the session lifecycle around them.
"""
from __future__ import annotations

import ipaddress

# Ordered longest-first so "Edge" is not reported as "Chrome" (its UA contains
# both) and "Chrome" is not reported as "Safari" (ditto). Deliberately coarse:
# the goal is a label an admin can read ("Chrome · Windows"), not a fingerprint.
_BROWSERS = (("Edg/", "Edge"), ("OPR/", "Opera"), ("Firefox/", "Firefox"),
             ("Chrome/", "Chrome"), ("Safari/", "Safari"))
_PLATFORMS = (("Windows", "Windows"), ("Macintosh", "macOS"), ("Mac OS X", "macOS"),
              ("Android", "Android"), ("iPhone", "iOS"), ("iPad", "iPadOS"),
              ("Linux", "Linux"))


def device_label(user_agent: str | None, source: str) -> str:
    """A short, non-identifying description of the client, e.g. "Chrome · Windows".

    This — not the raw user agent — is what the UI renders. The raw UA is a
    fingerprint and stays encrypted; this is two words from a fixed vocabulary.
    """
    if source == "desktop":
        base = "BlissWork Desktop"
    else:
        base = next((name for token, name in _BROWSERS if user_agent and token in user_agent), "Browser")
    platform = next((name for token, name in _PLATFORMS if user_agent and token in user_agent), None)
    return f"{base} · {platform}" if platform else base


def ip_prefix(ip: str | None) -> str | None:
    """Coarsen an address to a /24 (v4) or /48 (v6).

    Enough to notice "they signed in from somewhere new" without decrypting
    anything, and not enough to identify a household. The full address is stored
    encrypted alongside for the cases where an investigation genuinely needs it.
    """
    if not ip:
        return None
    try:
        address = ipaddress.ip_address(ip.strip())
    except ValueError:
        return None
    prefix_length = 24 if address.version == 4 else 48
    return f"{ipaddress.ip_network(f'{address}/{prefix_length}', strict=False).network_address}/{prefix_length}"
