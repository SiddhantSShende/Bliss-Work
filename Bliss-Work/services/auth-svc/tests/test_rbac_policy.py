"""The member-mutation policy matrix, pure (no database).

Who may change whom, in one table. The database-backed behaviour — locking,
transactions, audit — is in tests/integration/test_ownership_transfer.py; this
pins the decision itself so a change to it fails here first.
"""
from __future__ import annotations

import pytest

pytest.importorskip("fastapi", reason="auth-svc deps not installed locally; CI installs requirements.txt.")
from app.routes.rbac_policy import assert_member_mutation_allowed  # noqa: E402

OWNER, ADMIN, OTHER_ADMIN, MEMBER = "owner", "admin", "other-admin", "member"


def _code(actor: str, target: str, owner: str | None = OWNER) -> tuple[int, str] | None:
    try:
        assert_member_mutation_allowed(actor_id=actor, target_id=target, owner_id=owner)
    except Exception as exc:  # HTTPException
        return exc.status_code, exc.detail["code"]
    return None


@pytest.mark.parametrize(
    "actor,target,owner,expected",
    [
        (OWNER, OWNER, OWNER, (409, "OWNER_TRANSFER_REQUIRED")),
        (ADMIN, ADMIN, OWNER, (409, "SELF_ROLE_MODIFICATION_NOT_ALLOWED")),
        (MEMBER, MEMBER, OWNER, (409, "SELF_ROLE_MODIFICATION_NOT_ALLOWED")),
        (ADMIN, OWNER, OWNER, (403, "INSUFFICIENT_ROLE_PERMISSIONS")),
        (OWNER, ADMIN, OWNER, None),  # the owner administers others as any admin does
        (ADMIN, OTHER_ADMIN, OWNER, None),  # existing admin-vs-admin policy is unchanged
        (ADMIN, MEMBER, OWNER, None),
        # An org with no owner on record: the self rule still holds, nothing owner-specific.
        (ADMIN, ADMIN, None, (409, "SELF_ROLE_MODIFICATION_NOT_ALLOWED")),
        (ADMIN, OTHER_ADMIN, None, None),
    ],
)
def test_matrix(actor, target, owner, expected):
    assert _code(actor, target, owner) == expected
