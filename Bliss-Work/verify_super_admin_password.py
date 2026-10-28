#!/usr/bin/env python3
"""Compare a local password prompt with the running auth-svc configuration."""
from __future__ import annotations

import getpass
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
VERIFY_IN_CONTAINER = (
    "import asyncio, sys; "
    "from app.config import settings; "
    "from app.security.passwords import verify_password_async; "
    "password = sys.stdin.readline().rstrip('\\n'); "
    "matched = asyncio.run(verify_password_async(settings.super_admin_password_hash, password)); "
    "print('MATCH' if matched else 'NO MATCH')"
)


def main() -> int:
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        print("Run this command directly in a local terminal.", file=sys.stderr)
        return 2

    password = getpass.getpass("Current Super Admin password: ", stream=sys.stderr)
    try:
        result = subprocess.run(
            [
                "docker",
                "compose",
                "exec",
                "-T",
                "auth-svc",
                "python",
                "-c",
                VERIFY_IN_CONTAINER,
            ],
            cwd=ROOT,
            input=password + "\n",
            text=True,
            capture_output=True,
            check=False,
        )
    except OSError:
        print("Could not contact the running auth-svc.", file=sys.stderr)
        return 1
    finally:
        del password

    outcome = result.stdout.strip()
    if result.returncode != 0 or outcome not in {"MATCH", "NO MATCH"}:
        print("Could not verify against the running auth-svc.", file=sys.stderr)
        return 1
    print(outcome)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
