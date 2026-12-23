"""MFA (TOTP) request/response DTOs matching the canonical TS contract."""
from __future__ import annotations

from typing import Literal

from pydantic import BaseModel, Field

from .schemas_sessions import SessionDTO


class MfaPendingDTO(BaseModel):
    """Returned by /auth/login in place of a session when a second factor is
    still owed. `pendingToken` is a short-lived, single-use, server-only
    secret (never emailed) that the client presents to mfa_challenge.py's
    verify endpoint, and — while mfa_enrolled is still false — to the
    enroll-start/enroll-confirm endpoints in mfa_totp.py (the
    restricted enrollment credential; see
    docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 7)."""

    mfaRequired: bool = True
    pendingToken: str
    methods: list[Literal["totp"]]
    # True once past the org's mfa_grace_period_ends_at with no enrollment —
    # the client must route straight into enrollment, not a challenge screen.
    enrollmentRequired: bool = False
    # Set only when this challenge was minted by accepting an invitation: the org the person just joined.
    # The challenge signs them into the org that OWNS the enrolled factor (the new membership has none), so
    # the client uses this to take them on to the org they actually came for, through the ordinary
    # MFA-gated org switch. Additive and optional.
    joinedOrgId: str | None = None


class MfaChallengeRequest(BaseModel):
    pendingToken: str = Field(min_length=1, max_length=512)
    # Exactly one of these two is set, matching whichever method the client
    # is presenting.
    totpCode: str | None = Field(default=None, min_length=6, max_length=10)
    backupCode: str | None = Field(default=None, min_length=1, max_length=32)


class MfaStepUpRequest(BaseModel):
    """Step-up re-auth shared by two consequential MFA actions — disabling MFA
    and regenerating backup codes: password + a still-valid second factor, so
    a stolen access     token alone can never perform either. Exactly one of totpCode/backupCode
    should be set — mirrors MfaChallengeRequest's two-way choice, except a password is ALSO always
    required here (an already-signed-in caller has no earlier password check
    in this flow the way a fresh login does)."""

    password: str = Field(min_length=1, max_length=256)
    totpCode: str | None = Field(default=None, min_length=6, max_length=10)
    backupCode: str | None = Field(default=None, min_length=1, max_length=32)


class TotpEnrollStartRequest(BaseModel):
    # Present only when authenticating via the restricted enrollment
    # credential (see MfaPendingDTO); absent for an ordinary Bearer-authed
    # enrollment from Settings.
    pendingToken: str | None = Field(default=None, max_length=512)


class TotpEnrollStartResponse(BaseModel):
    secret: str
    otpauthUrl: str


class TotpEnrollConfirmRequest(BaseModel):
    # The secret round-trips from enroll-start through the client rather than
    # being persisted server-side before confirmation — see mfa_totp.py.
    secret: str = Field(min_length=1, max_length=128)
    code: str = Field(min_length=6, max_length=10)
    # Present only when authenticating via the restricted enrollment
    # credential (see MfaPendingDTO); absent for an ordinary Bearer-authed
    # enrollment from Settings.
    pendingToken: str | None = Field(default=None, max_length=512)
    # Required only when this membership already has MFA enrolled — i.e. this
    # call would overwrite an existing TOTP secret rather than set up the
    # first factor. Same shape/purpose as MFA-disable's step-up: a stolen
    # Bearer token alone must not be able to hijack an already-protected
    # account's second factor. See mfa_totp.py's enroll_confirm.
    stepUp: MfaStepUpRequest | None = None


class TotpEnrollConfirmResponse(BaseModel):
    backupCodes: list[str]
    # Set only when this confirm was reached via the restricted enrollment
    # credential: enrollment mints the real session directly rather than
    # forcing a second round trip through challenge-verify.
    session: SessionDTO | None = None


class BackupCodesRegenerateResponse(BaseModel):
    backupCodes: list[str]


class OrgMfaSettingsRequest(BaseModel):
    requireMfaForAdmins: bool


class OrgMfaSettingsDTO(BaseModel):
    requireMfaForAdmins: bool
    mfaGracePeriodEndsAt: str | None = None
