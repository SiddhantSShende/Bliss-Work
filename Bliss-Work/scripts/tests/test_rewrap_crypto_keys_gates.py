"""Regression test: scripts/rewrap-crypto-keys.py verify-before-commit gates must be real checks.

They used to be `assert` statements, which `python -O` / PYTHONOPTIMIZE removes: a bad re-wrap could then be
committed unverified. This drives migrate_db() with a fake connection holding one org whose stored email blind
index does NOT match the OLD key, and requires a hard failure with and without -O.

Needs: pytest, cryptography, argon2-cffi, asyncpg (importable; no database is contacted).
"""
from __future__ import annotations

import asyncio
import hashlib
import importlib.util
import os
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "rewrap-crypto-keys.py"

ENV = {
    "OLD_MASTER_PASSPHRASE": "old-pass-for-test-only",
    "OLD_MASTER_SALT": "old-salt-for-test-only-16bytes",
    "OLD_BLIND_INDEX_KEY": "old-bik-for-test-only",
    "NEW_MASTER_PASSPHRASE": "new-pass-for-test-only",
    "NEW_MASTER_SALT": "new-salt-for-test-only-16bytes",
    "NEW_BLIND_INDEX_KEY": "new-bik-for-test-only",
}

HARNESS = textwrap.dedent(
    '''
    import asyncio, hashlib, importlib.util, os, sys, struct
    for k, v in {env!r}.items():
        os.environ[k] = v
    spec = importlib.util.spec_from_file_location("rewrap", {script!r})
    m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)

    ORG = "11111111-1111-1111-1111-111111111111"
    old_k = m.kek(m.OLD_PASSPHRASE, m.OLD_SALT)
    dek = os.urandom(32)
    n = os.urandom(12)
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    email_enc = m._HEADER.pack(1, 1) + n + AESGCM(dek).encrypt(n, b"a@example.com", ORG.encode())
    old_bik = hashlib.sha256(m.OLD_BIK.encode()).digest()
    good = m.bidx(old_bik, "a@example.com")
    stored = {stored!r} == "tampered" and bytes(32) or good

    class Tx:
        async def __aenter__(self): return self
        async def __aexit__(self, *a): return False

    class Conn:
        def __init__(self): self.executed = []; self.wrapped = m.wrap(old_k, ORG, dek)
        async def fetch(self, sql, *a):
            if "FROM org_keys" in sql:
                return [{{"org_id": ORG, "key_version": 1, "wrapped_dek": self.wrapped}}]
            if "FROM users" in sql:
                return [{{"id": "u1", "org_id": ORG, "email_enc": email_enc, "email_bidx": stored}}]
            return []
        async def fetchval(self, sql, *a):
            if "information_schema" in sql:
                return 1 if "'users'" in sql else None
            return 0
        async def execute(self, sql, *a):
            self.executed.append(sql)
            if "UPDATE org_keys" in sql: self.wrapped = a[0]
        def transaction(self): return Tx()
        async def close(self): pass

    conn = Conn()
    async def fake_connect(db): return conn
    m.connect = fake_connect
    try:
        asyncio.run(m.migrate_db("authdb", {apply!r}))
    except RuntimeError as e:
        print("RAISED", e); sys.exit(3)
    print("OK", len(conn.executed)); sys.exit(0)
    '''
)


def run(stored: str, apply: bool, optimized: bool) -> subprocess.CompletedProcess:
    code = HARNESS.format(env=ENV, script=str(SCRIPT), stored=stored, apply=apply)
    cmd = [sys.executable] + (["-O"] if optimized else []) + ["-c", code]
    return subprocess.run(cmd, capture_output=True, text=True, env={**os.environ, **ENV})


@pytest.mark.parametrize("optimized", [False, True], ids=["normal", "python-O"])
def test_tampered_blind_index_aborts_even_under_python_O(optimized):
    r = run("tampered", apply=False, optimized=optimized)
    assert r.returncode == 3, (r.stdout, r.stderr)
    assert "stored bidx != OLD-key bidx" in r.stdout


@pytest.mark.parametrize("optimized", [False, True], ids=["normal", "python-O"])
def test_consistent_data_dry_run_and_apply_succeed(optimized):
    for apply in (False, True):
        r = run("good", apply=apply, optimized=optimized)
        assert r.returncode == 0, (r.stdout, r.stderr)


def test_no_assert_statements_left_in_script():
    import ast

    tree = ast.parse(SCRIPT.read_text())
    assert [n.lineno for n in ast.walk(tree) if isinstance(n, ast.Assert)] == []
