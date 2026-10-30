"""Support-request submission DTOs.

Separate from schemas_core.py's general grab bag because this is a single,
narrow, additive feature (the Support form) rather than part of the core auth
contract — keeps the diff obvious and easy to revert.
"""
from __future__ import annotations

from pydantic import BaseModel, Field


class SupportRequest(BaseModel):
    # Generous but bounded — this becomes the body of an email, not a free-form
    # blob; matches the kind of limit the frontend textarea already enforces.
    message: str = Field(min_length=1, max_length=4000)


class SupportRequestResponse(BaseModel):
    message: str
