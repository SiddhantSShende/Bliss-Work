# BlissWork Documentation Gaps

**Purpose:** Record missing evidence and known limitations.

## Missing functionality documentation

- Live browser/mobile UI evidence is unavailable.
- Provider enablement and deployed feature matrix is unconfirmed.
- Exact browser and mobile OS support matrix is missing.
- Product-owner confirmation is missing for session duration and billing entitlements.

## Incomplete implementation

- Legacy/Rust parity requires runtime and migration confirmation.
- Channel moderation and message forwarding permission matrices need runtime confirmation.
- Call recording/provider behavior is unconfirmed.
- Activity and billing runtime behavior is unconfirmed.

## Missing API documentation

- Complete request/response schema catalog must be generated from each implementation and OpenAPI/route metadata.
- Frontend/backend route mismatches require deployed contract comparison.
- WebSocket event catalog is incomplete.
- Internal callback and provider payload docs must be secret-safe.

## Missing screenshots

The following real screenshots are required under `docs/blisswork/screenshots/` using synthetic data:

- login
- onboarding
- dashboard/navigation
- chat and channel
- task list/create/detail
- desktop-pinned task
- meeting list/join/active call
- mail list/compose/detail
- external account list
- notifications
- profile/settings/MFA/sessions
- organization/member/admin
- billing entitlement
- mobile login/main navigation

No fake UI image or synthetic mockup will be substituted for a real screenshot.

## Missing tests

- Cross-tenant negative suite execution
- Browser E2E suite execution
- Packaged desktop security/runtime suite
- Live billing provider scenarios
- Database migration, restore and concurrency scenarios
- WebSocket reconnect and media network tests
- Rust/legacy parity result for deployed environment

## Unverified workflows

- Microsoft/Google SSO callback
- Password/MFA/account recovery
- Live task pinning and sticky actions
- External mail delivery
- Calls and screen sharing
- Subscription handover and reconciliation
- Organization removal/purge

## Technical debt relevant to documentation

- Legacy/Rust coexistence
- Generated/release artifacts
- No public-site rendering/SEO architecture
- CSP and browser bundle hardening gaps
- Toolchain executables unavailable in the documentation environment

## Developer confirmation required

- Deployed service image selection
- Supported browser/mobile versions
- Session durations and idle behavior
- Data retention and deletion policy
- Exact role/permission matrix
- Feature enablement flags
- Public support and backup contacts

