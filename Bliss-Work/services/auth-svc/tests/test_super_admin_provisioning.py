from __future__ import annotations

import importlib.util
from pathlib import Path
import subprocess
import sys
import unittest


SCRIPT = Path(__file__).resolve().parents[3] / "scripts" / "reset_super_admin.py"
SPEC = importlib.util.spec_from_file_location("reset_super_admin", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
reset_super_admin = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(reset_super_admin)


class SuperAdminProvisioningTests(unittest.TestCase):
    def test_project_root_entrypoint_exists_and_refuses_non_interactive_use(self):
        project_root = Path(__file__).resolve().parents[3]
        entrypoint = project_root / "reset_super_admin.py"

        self.assertTrue(entrypoint.is_file())
        result = subprocess.run(
            [sys.executable, str(entrypoint)],
            cwd=project_root,
            input="",
            text=True,
            capture_output=True,
            check=False,
        )

        self.assertEqual(result.returncode, 2)
        self.assertIn("Run this command directly in a local terminal", result.stderr)
        self.assertNotIn("SUPER_ADMIN_PASSWORD_HASH", result.stdout + result.stderr)

    def test_configured_values_reads_only_active_super_admin_values(self):
        content = (
            "# SUPER_ADMIN_EMAIL=commented@example.com\n"
            "SUPER_ADMIN_EMAIL='admin@example.com'\n"
            "SUPER_ADMIN_PASSWORD_HASH='$argon2id$not-a-real-hash'\n"
        )

        self.assertEqual(
            reset_super_admin.configured_values(content),
            {
                "SUPER_ADMIN_EMAIL": "admin@example.com",
                "SUPER_ADMIN_PASSWORD_HASH": "$argon2id$not-a-real-hash",
            },
        )

    def test_duplicate_admin_settings_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "duplicate SUPER_ADMIN_EMAIL"):
            reset_super_admin.configured_values(
                "SUPER_ADMIN_EMAIL=one@example.com\n"
                "SUPER_ADMIN_EMAIL=two@example.com\n"
            )

    def test_env_update_preserves_other_settings_and_quotes_argon_hash(self):
        updated = reset_super_admin.replace_admin_values(
            "OTHER_SETTING=unchanged\nSUPER_ADMIN_EMAIL=old@example.com\n",
            "new@example.com",
            "$argon2id$v=19$generated",
        )

        self.assertIn("OTHER_SETTING=unchanged", updated)
        self.assertIn("SUPER_ADMIN_EMAIL=new@example.com", updated)
        self.assertIn(
            "SUPER_ADMIN_PASSWORD_HASH='$argon2id$v=19$generated'",
            updated,
        )
        self.assertEqual(updated.count("SUPER_ADMIN_EMAIL="), 1)
        reset_super_admin.validate_admin_values(
            updated,
            "new@example.com",
            "$argon2id$v=19$generated",
        )

    def test_invalid_updated_values_are_rejected_before_writing(self):
        with self.assertRaisesRegex(ValueError, "failed validation"):
            reset_super_admin.validate_admin_values(
                "SUPER_ADMIN_EMAIL=wrong@example.com\n",
                "admin@example.com",
                "not-an-argon2id-hash",
            )

    def test_password_is_generated_with_secure_classes_and_entropy(self):
        password = reset_super_admin._new_password()

        self.assertGreaterEqual(len(password), 40)
        self.assertTrue(any(char.islower() for char in password))
        self.assertTrue(any(char.isupper() for char in password))
        self.assertTrue(any(char.isdigit() for char in password))
        self.assertTrue(any(char in reset_super_admin._PASSWORD_SPECIALS for char in password))


if __name__ == "__main__":
    unittest.main()
