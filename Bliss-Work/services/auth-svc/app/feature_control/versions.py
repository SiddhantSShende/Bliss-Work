"""Version parsing/comparison for the desktop version policy.

The desktop reports ``app.getVersion()`` (package.json — ``0.3.27``); the Store manifest carries the same number with
a trailing ``.0`` (``0.3.27.0``). Both parse. Anything else — empty, ``latest``, ``1.2``, a git sha — is UNPARSEABLE
and the policy answers "unknown", which never restricts (see resolve.version_state).
"""
from __future__ import annotations

import re

_VERSION_RE = re.compile(r"^(\d{1,6})\.(\d{1,6})\.(\d{1,6})(?:\.(\d{1,6}))?(?:[-+][0-9A-Za-z.+-]{0,40})?$")


def parse_version(value: object) -> tuple[int, int, int, int] | None:
    if not isinstance(value, str):
        return None
    m = _VERSION_RE.match(value.strip())
    if not m:
        return None
    major, minor, patch, build = m.groups()
    return (int(major), int(minor), int(patch), int(build or 0))


def is_valid_version(value: object) -> bool:
    return parse_version(value) is not None


def compare(a: tuple[int, int, int, int], b: tuple[int, int, int, int]) -> int:
    return (a > b) - (a < b)


_RUNTIME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$")


def valid_runtime(value: object) -> str | None:
    """An Expo runtime version is an opaque label (``1.0.0``, a fingerprint hash, ``exposdk:57.0.0``-style is NOT
    accepted: ``:`` is outside the alphabet). Anything outside the alphabet is treated as not reported."""
    if isinstance(value, str) and _RUNTIME_RE.match(value.strip()):
        return value.strip()
    return None
