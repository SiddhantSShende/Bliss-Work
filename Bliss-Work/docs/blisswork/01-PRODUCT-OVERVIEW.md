# Product Overview

**Purpose:** Describe the BlissWork product and the source-visible capabilities supported by this repository.

**Scope:** Web, Electron desktop, React Native mobile, and backend services.

## Prerequisites

For normal use, an administrator provides the production URL, account invitation or login credentials, and enabled integrations.

## Product summary

BlissWork is an enterprise collaboration workspace. The shared React application provides direct chats, channels, mail-style messaging, tasks, projects, meetings and calls, analytics, organization administration, billing handoff, activity reporting, and external-mail workflows. An Electron client packages the same application and adds pinned task windows and desktop integrations. A separate Expo mobile application provides native login and collaboration functionality.

## Confirmed modules

| Module | Evidence |
|---|---|
| Authentication and organizations | Login, onboarding, invitations, password reset, MFA, sessions, organizations, and roles |
| Messaging | Direct conversations, channels, mail, attachments, reactions, forwarding, presence, and notifications |
| Tasks | Allocation, acknowledgement, completion, leave/ignore, projects, schedules, deadlines, reviews, reassignment, analytics, export |
| Meetings | Calendar, meeting details, join links, LiveKit/WebRTC calls, participant controls, call chat and notes |
| Activity | Session and work activity timelines, organization/member rollups, Excel export |
| Billing | Subscription entitlement view and purchase/donation webhook integration |
| Integrations | Slack, Gmail, Microsoft Teams/Outlook and external mail/provider workflows |
| Desktop | Electron shell, pinned tasks, sticky chat windows, notifications, meeting/call windows, auto-update |
| Administration | Member and organization management, role changes, suspension/removal, operator pricing |

**Verification status:** IMPLEMENTED AND VERIFIED where source evidence exists; runtime availability varies by deployment.

## Primary workflows

```mermaid
flowchart LR
    A[Member signs in] --> B[Select organization]
    B --> C{Module}
    C --> D[Chat or channel]
    C --> E[Create or receive task]
    C --> J[Schedule or join meeting]
    C --> F[Read or send mail]
    C --> G[View analytics/activity]
    E --> H[Acknowledge or ignore]
    H --> I[Complete or leave]
```

## Platform support

| Platform | Implementation |
|---|---|
| Web | Vite/React/TypeScript application |
| Desktop | Electron 42, Windows NSIS/APPX, macOS DMG/ZIP, Linux AppImage/deb |
| Mobile | Expo/React Native project |

Exact browser and mobile OS support matrices are not confirmed. Desktop macOS builds require build and notarization on macOS.

## Limitations

- No public marketing/content route architecture was identified.
- Deployment enablement is not assumed for billing, external mail, LiveKit, recording or integrations.
- Screenshots and live UI behavior remain to be verified.

## Related documents

[Technical architecture](02-TECHNICAL-ARCHITECTURE.md), [features](03-FEATURES-AND-MODULES.md), [user manual](14-USER-MANUAL.md), [feature inventory](audit/FEATURE-INVENTORY.md).

