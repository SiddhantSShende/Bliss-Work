"""The member-mutation policy matrix, pure (no database).

Who may change whom, in one table. The database-backed behaviour — locking,
transactions, audit — is in tests/integration/test_ownership_transfer.py; this
pins the decision itself so a change to it fails here first.
"""
from __future__ import annotations

import pytest

pytest.importorskip("fastapi", reason="auth-svc deps not installed locally; CI installs requirements.txt.")
from app.routes.rbac_policy import assert_admin_governance, assert_member_mutation_allowed  # noqa: E402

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


def _decide(action: str, actor: str, target: str, *, target_is_admin: bool, owner: str | None = OWNER):
    """The two checks `set_status_tx` / `change_role_tx` run, in their order."""
    try:
        assert_member_mutation_allowed(actor_id=actor, target_id=target, owner_id=owner)
        assert_admin_governance(
            actor_id=actor,
            owner_id=owner,
            target_is_admin=target_is_admin,
            grants_admin=action == "grant_admin",
            peer_action=action in ("suspend", "remove"),
            target_id=target,
        )
    except Exception as exc:  # HTTPException
        return exc.status_code, exc.detail["code"]
    return None


GOV = (403, "ADMIN_MANAGEMENT_REQUIRES_OWNER")
OWNER_UNTOUCHABLE = (403, "INSUFFICIENT_ROLE_PERMISSIONS")


@pytest.mark.parametrize("action", ["suspend", "remove"])
@pytest.mark.parametrize("actor", [OWNER, ADMIN, OTHER_ADMIN])
def test_any_admin_can_suspend_or_remove_another_admin_or_a_member(action, actor):
    target = OTHER_ADMIN if actor != OTHER_ADMIN else ADMIN
    assert _decide(action, actor, target, target_is_admin=True) is None
    assert _decide(action, actor, MEMBER, target_is_admin=False) is None


@pytest.mark.parametrize("action", ["suspend", "remove", "demote", "reactivate", "grant_admin"])
@pytest.mark.parametrize("actor", [ADMIN, OTHER_ADMIN, MEMBER])
def test_nobody_but_a_transfer_touches_the_owner(action, actor):
    assert _decide(action, actor, OWNER, target_is_admin=True) == OWNER_UNTOUCHABLE
    assert _decide(action, OWNER, OWNER, target_is_admin=True) == (409, "OWNER_TRANSFER_REQUIRED")


@pytest.mark.parametrize("action", ["demote", "reactivate", "grant_admin"])
def test_demote_reactivate_and_grant_admin_stay_owner_only(action):
    assert _decide(action, ADMIN, OTHER_ADMIN, target_is_admin=action != "grant_admin") == GOV
    assert _decide(action, OWNER, OTHER_ADMIN, target_is_admin=action != "grant_admin") is None


def test_peer_action_never_lets_an_admin_grant_admin():
    with pytest.raises(Exception) as ei:
        assert_admin_governance(
            actor_id=ADMIN, owner_id=OWNER, target_is_admin=False, grants_admin=True, peer_action=True
        )
    assert ei.value.detail["code"] == "ADMIN_MANAGEMENT_REQUIRES_OWNER"


@pytest.mark.parametrize("actor", [ADMIN, OTHER_ADMIN, MEMBER])
def test_peer_action_refuses_the_owner_even_without_the_earlier_check(actor):
    """Defense in depth: the exemption itself never admits the Owner as target."""
    with pytest.raises(Exception) as ei:
        assert_admin_governance(
            actor_id=actor, owner_id=OWNER, target_is_admin=True, peer_action=True, target_id=OWNER
        )
    assert (ei.value.status_code, ei.value.detail["code"]) == OWNER_UNTOUCHABLE
