# Account deletion: operational behaviour (finding MSA-10)

Audience: engineers, privacy/legal reviewers and operators. Scope: a single person deleting their own account (organisation-wide deletion is a different subject: [../ORGANISATION_DELETION_COVERAGE.md](../ORGANISATION_DELETION_COVERAGE.md)). Status update 2026-12-30: committed in `f47bfff4`; all file paths cited below were checked against the tree on 2026-12-30; deployment of the code and of migration 0048 is **Unverified** (no production access), and the statements "not deployed" / "not applied" below are dated 2026-12-23.

Status: implemented in auth-svc (Python), the web/desktop app and the shared
client. Not yet deployed. The Rust auth-svc is NOT ported (it is not deployed;
see "Known gaps"). This document is the contract the privacy policy text must
follow: promise only what is listed under "Erased" and disclose everything
under "Retained".

## 1. User-facing flow

Settings -> "Delete my account" (component
`packages/app/src/features/DeleteAccountSection.tsx`, i18n namespace
`accountDeletion`, 9 locales).

1. The dialog calls the preflight endpoint. If deletion is blocked it lists
   each blocking workspace and the action required, and links to the
   organisation page. No form is shown.
2. Otherwise the user enters the current password, a TOTP or backup code if
   they have MFA enrolled, and types the confirmation phrase
   `DELETE MY ACCOUNT` (the button stays disabled until it matches).
3. On success the app shows a toast, signs the user out and navigates to
   `/login`. The deletion is immediate: there is no grace period and no undo.
4. The dialog tells the user that desktop activity recorded for their workspace is NOT erased by deleting the account and points to the Privacy Policy for retention. (There is no per-person erase page: an earlier draft linked to "Activity & privacy", which does not exist in this scope.)

## 2. API

Router: `services/auth-svc/app/routes/account_deletion.py` (logic in
`account_deletion_service.py`, schemas in `app/schemas_account.py`).

### GET /auth/account/delete/preflight

Authenticated. Returns `{canDelete, mfaRequired, confirmationPhrase, blockers[]}`
where each blocker is `{reason, orgId, orgName}`. Read-only.

### POST /auth/account/delete

Authenticated, same-origin enforced (`enforce_origin`, as password change),
rate limited to 5 requests per 60 s per client (`app/rate_limit.py`). Body:

| Field | Required | Notes |
|---|---|---|
| `password` | yes | Current password. |
| `totpCode` / `backupCode` | only when any membership has MFA | Reuses `mfa_service.require_identity_step_up`. |
| `confirmation` | yes | `DELETE MY ACCOUNT`, compared case- and whitespace-forgivingly, checked server-side. |

Returns `204` and clears the refresh cookie. Failures:

| Status | Code / reason | Meaning |
|---|---|---|
| 401 | (none) | Wrong password or wrong MFA code. Counts toward the same lockout counter as login and password change. |
| 403 | `ACCOUNT_DELETION_MFA_REQUIRED` | MFA enrolled but no code supplied. |
| 403 | `ACCOUNT_DELETION_NOT_ALLOWED` | Super-admin accounts are excluded. |
| 400 | `ACCOUNT_DELETION_CONFIRMATION` | Confirmation phrase missing or wrong. |
| 409 | `ACCOUNT_DELETION_BLOCKED` | Preconditions failed. `details.blockers[]` as above; `details.reason` is the first blocker's reason and `message` is user-facing. |
| 429 | locked | Identity is locked out (Retry-After set). |

Blocker reasons:

- `owner_transfer_required`: the user is the workspace Owner and other active
  members exist. Transfer ownership first.
- `last_admin`: the user is the last active admin of a workspace that still
  has other active members. Promote another admin first.
- `sole_member`: the user is the only member of a workspace. Use the existing
  delete-workspace flow first.
- `workspace_deletion_pending`: the user owns a workspace already scheduled
  for deletion. The Owner row cannot be removed while the workspace is live
  (migration 0027/0028 guard triggers), so the account can only be deleted
  after the workspace purge has run.

Idempotency and races: the identity row and every org admin lock are taken
with `SELECT ... FOR UPDATE` in a fixed order (identity, then org admin locks
sorted by org id, then writes, then audit rows). A second submit after
success returns 204 without re-verifying credentials and without repeating
any side effect. Credential failures raise before any write, and the lockout
counter is committed separately (`record_failed_attempts`).

## 3. What happens in the single transaction

All steps run in one database transaction; any failure rolls everything back.

1. Lock identity, verify confirmation phrase, password and MFA.
2. Lock memberships and org admin rows; recompute blockers; refuse with 409
   if any.
3. Capture the old email address (needed for the confirmation email and for
   invite scrubbing).
4. For every membership (one `users` row per workspace): set status
   `removed` using the existing member lifecycle helper, emit the existing
   `user.removed` event, end sessions, then anonymise the row (section 4).
5. Delete the user's `user_tokens` (device/push/verification tokens) and
   `mfa_backup_codes`; revoke all `refresh_tokens`.
6. Scrub invites (section 4).
7. Update the identity: random unusable `email_bidx`, `password_hash` set to
   an unverifiable marker, `deleted_at = now()`, `last_user_id` cleared; bump
   `authz_version` so live access tokens (max 300 s) are rejected.
8. Enqueue the `account.deleted` confirmation email to the OLD address on
   topic `auth.events` (existing outbox path).
9. Write one minimal audit entry per workspace (`account_deleted`, no
   metadata, opaque user id only).

Nothing is hard-deleted: rows are anonymised in place, so history (tasks,
messages, comments, audit) keeps referential integrity and renders the author
as "Deleted user".

## 4. Erased and replaced data (auth-svc)

| Data | Treatment |
|---|---|
| Display name (`display_name_enc`, `display_name`) | Replaced with "Deleted user". |
| Username | Replaced with `deleted-<random hex>` (unique). |
| Email (`email_enc`, `email`, `users.email_bidx`) | Replaced with `deleted-<random>@deleted.invalid` (RFC 2606 reserved domain, never routable). Blind index randomised, so the original address can register again in the same or any workspace. |
| `identities.email_bidx` | Randomised. The old address is free for a new signup. |
| Avatar | `avatar_enc` set to NULL. Avatars are stored in the database, not as files, so there is no file to delete. |
| Password hash | Replaced with an unverifiable marker; the account cannot sign in. |
| MFA secret, enrolment state, backup codes | Cleared / deleted. |
| Theme and preference blobs (`theme_prefs`) | Cleared. |
| Device / push / other `user_tokens` | Deleted. |
| Refresh tokens | All revoked (rows remain, see retained table). |
| Invites sent by the user | Pending ones revoked. |
| Invites accepted by or addressed to the old email | Email replaced with a tombstone; pending ones revoked. |
| Membership | Status `removed`, `anonymised_at` set. A database trigger (migration 0048) and an application check refuse to reactivate an anonymised row; the person must be invited again and gets a fresh account. |

The directory, `/auth/users` and by-id lookups return the tombstone ("Deleted
user") without error. Anonymised users are excluded from the active
directory.

Migration: `services/auth-svc/migrations/0048_account_deletion.sql` (adds
`identities.deleted_at`, `users.anonymised_at` and the reactivation guard
trigger); rollback `services/auth-svc/rollback/0048_account_deletion_down.sql`.
It has not been applied to any persistent database. Applying it is a
deployment step requiring owner authorisation.

## 5. Retained data (must be disclosed accurately in the privacy policy)

| Store | What remains | Why / owner decision |
|---|---|---|
| auth-svc `audit_log` | Rows carrying the opaque user id, including earlier login/session events whose metadata contains IP address and user agent, plus one `account_deleted` row per workspace (no metadata). | The log is append-only and hash-chained (migration 0029); rows cannot be edited without breaking verification. Retention period and legal basis are an OWNER/LEGAL decision. The new rows are PII-free. |
| auth-svc opaque ids | `billing_handover_tokens.admin_id`, `subscription_seat_requests.admin_id`, `org_owner_assignments`, `admin_exemptions.user_id`. | Opaque identifiers with no name or email; needed for subscription and ownership history. |
| auth-svc `refresh_tokens` | Revoked rows (token hashes only). | Kept as replay-detection evidence until expiry; removed by the existing prune job. |
| auth-svc outbox | The old email address inside the `account.deleted` event until `expiresAt` (24 h) plus the cadence of the existing `redact_expired_secrets` job. | Needed so email-worker can send the confirmation. The address is stripped before Kafka publication (`SECRET_EVENT_TYPES`) and redacted afterwards. |
| Invites to third parties | Addresses of people the user invited remain on the workspace's invite records (revoked if pending). | Belong to the workspace, not the deleted user. |
| Workspace content | Tasks, messages, comments and files the user created remain in the workspace, attributed to "Deleted user". | Workspace data is controlled by the workspace owner (see DPA). |
| Desktop activity telemetry (telemetry-svc) | Activity rows keyed by the opaque user id. | Not touched by account deletion. There is no per-person erase in the app (see TELEMETRY.md §11 and the privacy policy). Whether account deletion should also purge telemetry is an owner decision. |
| Downstream projections | messaging-svc / task-svc `user_projection` name copies; messaging email copy; notification-svc device tokens and own inbox. | Cleared by the new `user.anonymised` consumers once those services are deployed (section 8). |

## 6. Known gaps and owner decisions

1. Downstream erasure is PARTIAL: see section 8 for the per-service status. Implemented and tested (not deployed): messaging-svc, task-svc, notification-svc. NOT implemented: the active Rust services (integrations-svc, sticky-svc, telemetry-svc), ws-gateway's replay buffer, and several tables inside messaging-svc. The privacy policy states exactly what is and is not removed.
2. Sole Owner of a workspace: deletion needs the workspace to be deleted and
   purged first (`workspace_deletion_pending`). The purge executor is
   currently unscheduled in production, so such users cannot self-delete until
   ops schedules it or the owner chooses another flow.
3. A member whose current workspace is suspended cannot reach the endpoint
   (suspended-org allowlist); they must switch workspaces first.
4. Super-admin accounts are excluded by design.
5. The Rust auth-svc has no equivalent route or migration. It is not deployed
   (Makefile parse-time guard). Port before it is ever enabled.
6. Mobile: no screen. The endpoint is usable from mobile, but the UI is not
   built.
7. Audit-log IP/user-agent retention follows the platform's documented audit retention; account deletion does not shorten it.
8. Non-English `accountDeletion` strings were written by the engineer and need
   native review.
9. The tombstone display name "Deleted user" is stored in English in the
   database; clients may localise it at render time.

## 7. Tests

- `services/auth-svc/tests/integration/test_account_deletion.py` (25 tests):
  blockers, credential/MFA/confirmation checks, anonymisation, re-registration
  of the same email, idempotency, session/refresh revocation, directory
  rendering, tenancy, audit and outbox content, reactivation refusal.
- `services/email-worker/tests/test_account_deleted_notice.py` (4 tests).
- `packages/shared/src/api/client.accountDeletion.test.ts` (5 tests).
- `packages/app/src/features/DeleteAccountSection.test.tsx` (18 tests).

## 8. Cross-service map and status (Phase 1, 2026-12-23)

Event contract (verified in `auth-svc/app/events/outbox.py` and the deletion tests): topic `auth.events`, key = userId, one `user.anonymised {eventId, orgId, occurredAt, userId, displayName:"Deleted user", username:"deleted-<hex>"}` per membership, emitted after `user.removed` in the **same transaction** (so `occurredAt` can be equal). No email travels on it. Kafka retention is the broker default of 7 days; earlier `user.created` events (which carry the email) stay on `auth.events`/consumer dead letters until they expire.

| Service (runtime) | Holds | Decision | Status |
|---|---|---|---|
| auth-svc (Python) | identity, membership, tokens, MFA, invites | anonymise / erase (sections 3-4) | **Implemented, tested** (25 integration tests) |
| messaging-svc (Go) | `user_projection` name + email copy; Redis cache `mc:up:*` | overwrite with tombstone, email set to NULL, inactive, cache invalidated | **Implemented, tested** against a real Postgres (`TestHandle_UserAnonymised_*`) |
| messaging-svc messages, channel messages, call chat/notes, files | user-authored content | retain, shown as "Deleted user" (workspace data) | by design |
| messaging-svc internal mail `from_name/from_address`, external mailbox `ext_mail_*` (IMAP/OAuth secrets, mirrored mail), `message_forwards.forwarded_to_external` (phone), `consumer_dead_letters` | personal data | erase for the user | **NOT implemented** |
| task-svc (Python) | `user_projection` name copy, `availability_hidden` | overwrite with tombstone; delete the roster-hide rows | **Implemented, tested** (5 integration tests incl. same-millisecond ordering, delayed `user.created`, idempotency) |
| task-svc tasks, comments, reviews | user-authored | retain as "Deleted user" | by design |
| task-svc recurring schedules owned by the user | behaviour | cancel? owner decision | **NOT implemented** |
| notification-svc (Go) | `device_tokens`, the user's own `notifications` | delete (per membership for the inbox; device tokens are per person) | **Implemented, tested** (`TestUserAnonymised_*`) |
| notification-svc others' `notifications.text` quoting the user | text built from names/bodies; no actor id column | schema change, a retention window, or disclose | **NOT implemented — disclosed in the policy** |
| integrations-svc (Rust is the active runtime) | live OAuth refresh tokens, plaintext `display_label` (account name/email), `provider_identities` | erase + revoke tokens | **NOT implemented** (Rust, cannot be compiled on this host) |
| sticky-svc / sticky-relay (Rust active) | pins by assignee id (opaque) | close open pins | **NOT implemented** |
| telemetry-svc (Rust active) | activity events (90 d), sessions with IP prefix/UA, daily rollups (indefinite), ingest tokens, devices | kept per the documented retention (`docs/TELEMETRY.md` §3); the identifier no longer maps to a name | **No per-person erase** (the whole record is erased when the ORGANISATION is deleted — see `ORGANISATION_DELETION_COVERAGE.md`) |
| ws-gateway (Go, Redis) | `outbox:user:<id>` replay buffer (24 h) | delete key | **NOT implemented** (expires on its own) |
| billing-svc (decommissioned) | opaque ids, financial records | retain | owner decision on retention |
| email-worker | opaque ids only | none needed | n/a |
| Client devices | local cache (`taskboard-cache.json`, sticky state, settings) | cleared by sign-out? **not verified** | open |

Tests run on this host (disposable Postgres, no route off-host): task-svc `tests/integration/test_user_projection_ordering.py` (8 passed), messaging-svc `./internal/kafka` and `./internal/events` (pass), notification-svc `./internal/consumer`, `./internal/push` (pass). Retries and partial failures: a failing write leaves the event unconsumed so Kafka redelivers it (`TestHandle_UserCreated_*` pattern, unchanged); the handlers are idempotent. There is **no end-to-end harness** that runs auth-svc and a consumer together; each consumer is tested against the envelope shape above. An end-to-end run against disposable infrastructure remains to do.

Needs a Rust twin before it protects production: `R/task-svc`, `R/messaging-svc` are not the active runtime today, but the active Rust services above are the ones still holding data.

## 9. Related documentation

[../ORGANISATION_DELETION_COVERAGE.md](../ORGANISATION_DELETION_COVERAGE.md) (per-service/datastore matrix for organisation purge; the account-level and organisation-level paths are kept separate on purpose: different triggers, event types `user.anonymised` vs `org.deleted`, and different status) · [LEGAL_IDENTITY_AND_STORE_BLOCKERS.md](LEGAL_IDENTITY_AND_STORE_BLOCKERS.md) (I-13) · [../TELEMETRY.md](../TELEMETRY.md) (section 11 and retention) · [../operations/MICROSOFT_STORE_READINESS.md](../operations/MICROSOFT_STORE_READINESS.md). Code cites this file from `packages/shared/src/api/accountDeletion.ts`, `services/auth-svc/app/routes/account_deletion.py`, `account_deletion_service.py` and `services/notification-svc/internal/consumer/consumer.go`; section numbers 1-8 are stable.

Last verified 2026-12-30 (paths, migration and test file names exist; behaviour not re-run).
