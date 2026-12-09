"""The complimentary-grant CLI records WHO ran it. A uid with no passwd entry (``docker exec -u 1000``, an arbitrary
``--user``, a minimal image) makes ``getpass.getuser()`` raise; the CLI used to crash with it, so the operator could not
act and no audit line was written. It must fall back to the numeric uid, never to an empty or invented name."""
from __future__ import annotations

import getpass
import os

import pytest

from app.jobs import grant_complimentary as job


def test_operator_uses_the_account_name_when_there_is_one(monkeypatch):
    monkeypatch.setattr(getpass, "getuser", lambda: "alice")
    assert job._operator() == "platform-owner-cli:alice"


@pytest.mark.parametrize("exc", [OSError("No username set in the environment"), KeyError("getpwuid(): uid not found: 1000")])
def test_operator_falls_back_to_the_numeric_uid_when_passwd_has_no_entry(monkeypatch, exc):
    def boom():
        raise exc

    monkeypatch.setattr(getpass, "getuser", boom)
    monkeypatch.setattr(os, "getuid", lambda: 1000)
    assert job._operator() == "platform-owner-cli:uid:1000"
    assert job._operator("CTO approval #7") == "platform-owner-cli:uid:1000; authority: CTO approval #7"
