# FAQ

**Purpose:** Answer common source-visible BlissWork questions.

**Scope:** User and administrator questions.

## What is BlissWork?

BlissWork is a team collaboration application for chats, channels, mail, tasks, projects, meetings, calls, activity and organization administration.

## Is it available as a desktop app?

Yes, source and packaged assets indicate Electron builds for Windows, macOS and Linux. Use an approved installer for your organization.

## Why cannot I see a feature?

Availability can depend on role, workspace, deployment configuration, platform or enabled provider. It may also be present in source but not verified in the deployed environment.

## Can I create a task?

If your role and deployment permit it, open Tasks and select New task. Assign users/channels and set optional scheduling/deadline fields.

## Can I attach files?

Chat, mail and task workflows contain attachment support. File limits, formats and storage policy are deployment-specific and must be confirmed.

## Why is a conversation missing?

It may be ignored or blocked, or you may no longer be a participant. Refresh and confirm workspace/channel membership.

## Why did my session expire?

The access token is short-lived and refreshes periodically. Revocation, removal or account security changes may end it earlier. Sign in again.

## Does BlissWork support SSO?

Microsoft and Google OIDC-style login implementations are present. The enabled provider and tenant policy depend on deployment.

## Is billing handled inside BlissWork?

BlissWork presents subscription entitlement state and hands billing/donation actions to an external signed experience. It does not expose a plan picker in the source-visible subscription page.

## Are screenshots available?

No live screenshots are included. A screenshot requirement list is in [DOCUMENTATION-GAPS](audit/DOCUMENTATION-GAPS.md).

## What should I do when the app is unavailable?

Check network/workspace URL, confirm service status with an administrator and provide a timestamp and sanitized request ID.

