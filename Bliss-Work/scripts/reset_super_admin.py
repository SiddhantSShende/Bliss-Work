#!/usr/bin/env python3
"""Securely rotate or provision the local Super Admin credential.

Run from a real local terminal. The generated password is displayed once after
the local .env is updated; it is never passed in argv or written to disk/logs.
"""
from __future__ import annotations

import os
import re
import secrets
import string
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ENV_FILE = ROOT / ".env"
_EMAIL_RE = re.compile(r"^[^@\s]+@[^@\s]+\.[^@\s]+$")
_KEY_RE = re.compile(r"^\s*(?:export\s+)?(SUPER_ADMIN_EMAIL|SUPER_ADMIN_PASSWORD_HASH)\s*=")
_HASH_CODE = (
    "import sys; from app.security.passwords import hash_password; "
    "print(hash_password(sys.stdin.readline().rstrip('\\n')))"
)
_PASSWORD_SPECIALS = "!@#$%^&*()-_=+"


def _value_from_env_line(line: str) -> str:
    value = line.split("=", 1)[1].strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in {"'", '"'}:
        value = value[1:-1]
    elif " #" in value:
        value = value.split(" #", 1)[0].rstrip()
    return value


def configured_values(content: str) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in content.splitlines():
        if not line.lstrip().startswith("#"):
            match = _KEY_RE.match(line)
            if match:
                key = match.group(1)
                if key in values:
                    raise ValueError(f".env contains duplicate {key} entries")
                values[key] = _value_from_env_line(line)
    return values


def replace_admin_values(content: str, email: str, password_hash: str) -> str:
    replacements = {
        "SUPER_ADMIN_EMAIL": f"SUPER_ADMIN_EMAIL={email}",
        # Single quotes keep Compose from interpolating Argon2's `$` characters.
        "SUPER_ADMIN_PASSWORD_HASH": f"SUPER_ADMIN_PASSWORD_HASH='{password_hash}'",
    }
    lines = content.splitlines()
    found: set[str] = set()
    for index, line in enumerate(lines):
        if line.lstrip().startswith("#"):
            continue
        match = _KEY_RE.match(line)
        if match:
            key = match.group(1)
            if key in found:
                raise ValueError(f".env contains duplicate {key} entries")
            lines[index] = replacements[key]
            found.add(key)

    for key in ("SUPER_ADMIN_EMAIL", "SUPER_ADMIN_PASSWORD_HASH"):
        if key not in found:
            if lines and lines[-1] != "":
                lines.append("")
            lines.append(replacements[key])
    return "\n".join(lines) + "\n"


def validate_admin_values(content: str, email: str, password_hash: str) -> None:
    values = configured_values(content)
    if (
        not _EMAIL_RE.fullmatch(email)
        or values.get("SUPER_ADMIN_EMAIL") != email
        or values.get("SUPER_ADMIN_PASSWORD_HASH") != password_hash
        or not password_hash.startswith("$argon2id$")
    ):
        raise ValueError("Updated Super Admin settings failed validation.")


def _new_password() -> str:
    alphabet = string.ascii_letters + string.digits + _PASSWORD_SPECIALS
    chars = [
        secrets.choice(string.ascii_lowercase),
        secrets.choice(string.ascii_uppercase),
        secrets.choice(string.digits),
        secrets.choice(_PASSWORD_SPECIALS),
    ]
    chars.extend(secrets.choice(alphabet) for _ in range(36))
    secrets.SystemRandom().shuffle(chars)
    return "".join(chars)


def _write_env(content: str) -> None:
    fd, temporary_name = tempfile.mkstemp(prefix=".env.admin-", dir=ROOT)
    temporary = Path(temporary_name)
    try:
        os.fchmod(fd, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as output:
            output.write(content)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, ENV_FILE)
        os.chmod(ENV_FILE, 0o600)
    finally:
        temporary.unlink(missing_ok=True)


def _hash_in_auth_container(password: str) -> str:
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
                _HASH_CODE,
            ],
            cwd=ROOT,
            input=password + "\n",
            text=True,
            capture_output=True,
            check=False,
        )
    except OSError as exc:
        raise RuntimeError("Could not run Docker Compose; start the local auth-svc first.") from exc
    if result.returncode != 0:
        raise RuntimeError(
            "Could not create the Argon2 hash in auth-svc. Start the local auth-svc and retry."
        )
    password_hash = result.stdout.strip()
    if not password_hash.startswith("$argon2id$"):
        raise RuntimeError("auth-svc returned an invalid password-hash format.")
    return password_hash


def _check_terminal_and_env_file() -> str | None:
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        return "Run this command directly in a local terminal; redirected I/O is refused."
    if ENV_FILE.is_symlink() or not ENV_FILE.is_file():
        return "Expected a regular, non-symlink .env file in the project root."
    return None


def _resolve_email(values: dict[str, str]) -> tuple[str, str] | str:
    """Return (email, action) on success, or an error message."""
    existing_email = values.get("SUPER_ADMIN_EMAIL", "").strip()
    email = existing_email
    if not email:
        email = input("Super Admin email to provision: ").strip()
    if not _EMAIL_RE.fullmatch(email):
        return "The configured Super Admin email is invalid; correct .env before retrying."
    action = "rotate" if existing_email else "provision"
    return email, action


def _confirm_action(email: str, action: str) -> bool:
    print(f"This will {action} the local Super Admin credential for {email}.")
    return input("Continue? [y/N] ").strip().lower() in {"y", "yes"}


def _restart_auth_svc() -> subprocess.CompletedProcess[str] | None:
    try:
        return subprocess.run(
            [
                "docker",
                "compose",
                "up",
                "-d",
                "--no-deps",
                "--force-recreate",
                "auth-svc",
            ],
            cwd=ROOT,
            text=True,
            capture_output=True,
            check=False,
        )
    except OSError:
        return None


def main() -> int:
    environment_error = _check_terminal_and_env_file()
    if environment_error:
        print(environment_error, file=sys.stderr)
        return 2

    content = ENV_FILE.read_text(encoding="utf-8")
    try:
        values = configured_values(content)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 2

    resolved = _resolve_email(values)
    if isinstance(resolved, str):
        print(resolved, file=sys.stderr)
        return 2
    email, action = resolved

    if not _confirm_action(email, action):
        print("No changes made.")
        return 0

    password = _new_password()
    try:
        password_hash = _hash_in_auth_container(password)
        updated = replace_admin_values(content, email, password_hash)
        validate_admin_values(updated, email, password_hash)
        _write_env(updated)
    except (RuntimeError, ValueError, OSError) as exc:
        del password
        print(str(exc), file=sys.stderr)
        return 1

    restarted = _restart_auth_svc()

    print("\nNew Super Admin password (shown once; store it in your password manager):")
    print(password)
    del password
    if restarted is None or restarted.returncode != 0:
        print(
            "\nCredential updated in .env, but auth-svc did not restart. "
            "Run `docker compose up -d --no-deps --force-recreate auth-svc` before signing in.",
            file=sys.stderr,
        )
        return 1
    print("\nCredential saved to the mode-0600 .env and auth-svc was recreated.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
