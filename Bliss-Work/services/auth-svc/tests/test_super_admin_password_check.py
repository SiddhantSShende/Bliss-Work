from __future__ import annotations

import importlib.util
import io
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[3] / "verify_super_admin_password.py"
SPEC = importlib.util.spec_from_file_location("verify_super_admin_password", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
verify_password = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verify_password)


class TTYStringIO(io.StringIO):
    def isatty(self) -> bool:
        return True


class SuperAdminPasswordCheckTests(unittest.TestCase):
    def test_non_interactive_use_is_refused_before_prompt_or_docker(self):
        stdout = io.StringIO()
        stderr = io.StringIO()

        with (
            patch.object(verify_password.sys, "stdin", io.StringIO("")),
            patch.object(verify_password.sys, "stdout", stdout),
            patch.object(verify_password.sys, "stderr", stderr),
            patch.object(verify_password.getpass, "getpass") as prompt,
            patch.object(verify_password.subprocess, "run") as docker,
        ):
            result = verify_password.main()

        self.assertEqual(result, 2)
        self.assertEqual(stdout.getvalue(), "")
        self.assertIn("Run this command directly", stderr.getvalue())
        prompt.assert_not_called()
        docker.assert_not_called()

    def test_verifies_against_running_container_and_prints_only_match(self):
        stdout = TTYStringIO()
        stderr = TTYStringIO()
        docker_result = subprocess.CompletedProcess(
            args=["docker"], returncode=0, stdout="MATCH\n", stderr=""
        )
        secret = "synthetic-test-password-never-in-argv"

        with (
            patch.object(verify_password.sys, "stdin", TTYStringIO()),
            patch.object(verify_password.sys, "stdout", stdout),
            patch.object(verify_password.sys, "stderr", stderr),
            patch.object(verify_password.getpass, "getpass", return_value=secret),
            patch.object(verify_password.subprocess, "run", return_value=docker_result) as docker,
        ):
            result = verify_password.main()

        self.assertEqual(result, 0)
        self.assertEqual(stdout.getvalue(), "MATCH\n")
        self.assertEqual(docker.call_args.kwargs["input"], secret + "\n")
        self.assertNotIn(secret, docker.call_args.args[0])
        self.assertIn("exec", docker.call_args.args[0])
        self.assertIn("auth-svc", docker.call_args.args[0])
        self.assertIn("verify_password_async", docker.call_args.args[0][-1])

    def test_prints_no_match_when_active_container_verifier_rejects_password(self):
        stdout = TTYStringIO()
        docker_result = subprocess.CompletedProcess(
            args=["docker"], returncode=0, stdout="NO MATCH\n", stderr=""
        )

        with (
            patch.object(verify_password.sys, "stdin", TTYStringIO()),
            patch.object(verify_password.sys, "stdout", stdout),
            patch.object(verify_password.sys, "stderr", TTYStringIO()),
            patch.object(verify_password.getpass, "getpass", return_value="synthetic-wrong"),
            patch.object(verify_password.subprocess, "run", return_value=docker_result),
        ):
            result = verify_password.main()

        self.assertEqual(result, 0)
        self.assertEqual(stdout.getvalue(), "NO MATCH\n")


if __name__ == "__main__":
    unittest.main()
