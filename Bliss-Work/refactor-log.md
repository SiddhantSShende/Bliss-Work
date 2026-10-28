# Refactor Log

## Target: `scripts/reset_super_admin.py` (+ root shim `reset_super_admin.py`)

### 1) Analysis

- **Purpose / public surface:** CLI to provision/rotate the local Super Admin credential.
  Root `reset_super_admin.py` is a thin shim calling `scripts.reset_super_admin.main`.
  `main`, `configured_values`, `replace_admin_values`, `validate_admin_values`,
  `_new_password`, `_PASSWORD_SPECIALS` are imported directly (via `importlib`) by
  `services/auth-svc/tests/test_super_admin_provisioning.py` — load-bearing even though
  some are `_`-prefixed.
- **Dependency map:** stdlib only; shells out to `docker compose exec/up` to hash the
  password inside the `auth-svc` container (`app.security.passwords.hash_password`) and
  to restart that container. Referenced in a comment at `services/auth-svc/app/config.py:47`.
- **Code smells:** `main()` was a ~70-line god-function mixing TTY/env validation, email
  resolution, user confirmation, password generation, hashing, file write, and container
  restart (SRP violation, nesting from interleaved try/except). No dead code, no
  duplication, no magic numbers, no missing guards — error handling, atomic `.env` write
  (tempfile + `os.replace`, mode 0600), and in-memory password cleanup (`del password`)
  were already solid.
- **File plan:** file is 213 lines (well under the 250 cap) with otherwise clean
  separation; a multi-file split was judged unnecessary. Chose the minimal-risk option:
  decompose `main()` into small named helpers in the same file. No deletions (all
  references to the script are live, confirmed by repo-wide grep).

### 2) Plan (approved by user: "Minimal (recommended)")

- Extract `_check_terminal_and_env_file()`, `_resolve_email()`, `_confirm_action()`,
  `_restart_auth_svc()` out of `main()`; keep all existing public/test-facing symbols
  unchanged, same order of operations and same user-facing strings.
- No new files, no re-exports, no test changes — avoids the re-export risk a full
  multi-file split would have introduced for the `importlib`-based test.
- **Risk noted:** a full split would require `reset_super_admin.py` to re-export
  moved symbols so `services/auth-svc/tests/test_super_admin_provisioning.py`'s
  path-based `importlib` load kept working. Avoided by not splitting.
- **Preservation checklist:** run the existing test suite before/after; diff control
  flow order; confirm root shim import path unaffected; re-grep for references.

### 3) Execute

- Edited `scripts/reset_super_admin.py`: replaced the monolithic `main()` with the four
  helpers above plus a short orchestrating `main()`. Behavior, prompts, and return codes
  unchanged.

### 4) Verify

- **Files changed:** `scripts/reset_super_admin.py` only. Nothing created or deleted.
- **Signature changes:** none. All test-facing symbols (`main`, `configured_values`,
  `replace_admin_values`, `validate_admin_values`, `_new_password`,
  `_PASSWORD_SPECIALS`) are untouched; new helpers are additive and private.
- **Behavior-parity checklist:**
  - Ran `services/auth-svc/tests/test_super_admin_provisioning.py` via `unittest`
    (no `pytest` installed in this environment) — all 6 tests passed.
  - Manually diffed new `main()` against the original for identical check/prompt order
    and identical user-facing strings.
  - Root shim (`reset_super_admin.py`) and its import path unchanged.
  - **Not verified (manual check needed):** a live interactive run against a running
    `auth-svc` container — both the provision and rotate paths, and the
    restart-failure branch — since tests mock/isolate Docker calls.
- **TODOs left:** none.
- **Rules bent:** none.
