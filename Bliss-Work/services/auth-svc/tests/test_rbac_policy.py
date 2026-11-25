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
        (ADMIN, OTHER_ADMIN, OWNER, None),  # an admin administers another admin exactly as the Owner does
        (ADMIN, MEMBER, OWNER, None),
        # An org with no owner on record: the self rule still holds, nothing owner-specific.
        (ADMIN, ADMIN, None, (409, "SELF_ROLE_MODIFICATION_NOT_ALLOWED")),
        (ADMIN, OTHER_ADMIN, None, None),
    ],
)
def test_matrix(actor, target, owner, expected):
    assert _code(actor, target, owner) == expected


ACTIONS = ["promote", "demote", "suspend", "reactivate", "remove"]
OWNER_UNTOUCHABLE = (403, "INSUFFICIENT_ROLE_PERMISSIONS")


@pytest.mark.parametrize("action", ACTIONS)
@pytest.mark.parametrize("actor", [OWNER, ADMIN, OTHER_ADMIN])
def test_owner_and_admins_have_identical_authority_over_admins_and_members(action, actor):
    """Every member-management action is open to the Owner and to any admin alike,
    whether the target is an admin or an ordinary member. The policy takes no
    "is the actor the Owner" input for these actions at all, so there is nothing
    that could make an admin weaker than the Owner."""
    admin_target = OTHER_ADMIN if actor != OTHER_ADMIN else ADMIN
    assert _code(actor, admin_target) is None, action
    assert _code(actor, MEMBER) is None, action


@pytest.mark.parametrize("actor", [ADMIN, OTHER_ADMIN, MEMBER])
def test_nobody_but_a_transfer_touches_the_owner(actor):
    assert _code(actor, OWNER) == OWNER_UNTOUCHABLE


def test_the_owner_acting_on_themself_is_sent_to_the_transfer_flow():
    assert _code(OWNER, OWNER) == (409, "OWNER_TRANSFER_REQUIRED")


def test_the_owner_exception_is_about_the_target_not_the_actor():
    """Swapping who the Owner is moves the protection with them."""
    assert _code(ADMIN, OTHER_ADMIN, owner=OTHER_ADMIN) == OWNER_UNTOUCHABLE
    assert _code(OTHER_ADMIN, ADMIN, owner=OTHER_ADMIN) is None


def test_the_owner_only_governance_rule_is_gone():
    import app.routes.rbac_policy as policy

    assert not hasattr(policy, "assert_admin_governance")
    assert not hasattr(policy, "ADMIN_MANAGEMENT_REQUIRES_OWNER")
