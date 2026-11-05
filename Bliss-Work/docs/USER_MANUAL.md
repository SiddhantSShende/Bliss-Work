# BlissWork User Manual

**Document status:** Source-reviewed draft; live UI review and product-owner confirmation are still required.

This manual describes user-facing features found in the BlissWork web, desktop, and mobile application code. It does not replace deployment-specific instructions from your workspace administrator.

An older single-file manual was retired in the 2026-11-04 documentation cleanup (its keyboard-shortcut table is in section 3); this file was assembled on 2026-11-05 from the former `docs/user-manual/01…08-*.md` and `README.md` files, which remain in git history (`git show 8e2fe50a:Bliss-Work/docs/user-manual/<file>`).

## Contents

1. [Product overview and document information](#1-product-overview)
2. [Getting started](#2-getting-started)
3. [Dashboard and navigation](#3-dashboard-and-navigation)
4. [Module documentation](#4-module-documentation)
5. [Step-by-step workflows](#5-step-by-step-workflows)
6. [Reports and exports](#6-reports-and-exports)
7. [Errors and troubleshooting](#7-errors-and-troubleshooting)
8. [FAQs and support](#8-faqs-and-support)
9. [Feature inventory, open questions and screenshot checklist](FEATURE_INVENTORY.md)

## Evidence and wording

- **Code verified** means a route, control, validation, or behavior is present in source. It does not mean a live deployment was exercised.
- **Test evidence** means a test exists for the behavior. The tests were not run as part of this documentation task.
- **UI verified** is reserved for a feature inspected in a running application. No screen could be opened during this review.
- **Partially verified** means the UI or backend implementation exists, but runtime availability, complete permissions, or configuration has not been confirmed.
- **[To be confirmed]** identifies product or deployment details that could not be verified from the available evidence.

Where visible labels are quoted, they are from the English locale unless noted. Labels may change with a future release or localization.

## Using this manual

Start with [Getting started](#2-getting-started), then use the module matching the task you want to complete. If a button is missing or a step differs in your deployment, check your role and workspace settings, then contact your workspace administrator. Deployment access and support contacts have not been confirmed.

The code-level inventory, the unresolved product-owner questions and the screenshot requirements are in [FEATURE_INVENTORY.md](FEATURE_INVENTORY.md).

## Document information

| Item | Value |
|---|---|
| Product | BlissWork |
| Document version | 0.1 (draft) |
| Last updated | 2026-10-22; consistency review 2026-11-05 (see below) |
| Prepared by | [To be confirmed] |
| Review owner | [To be confirmed] |

---

## 1. Product Overview

> **Draft manual cover**
>
> ![BlissWork logo](../assets/logo.png)
>
> # BlissWork
> **User Manual — Document version 0.1 (draft)**
>
> Company shown in the application UI: **AEIV Global Private Limited**. Legal/company attribution: **[To be confirmed]**.
>
> Product version: **[To be confirmed]**. The repository root manifest declares `0.1.0`; desktop release versions are managed separately, so that value is not treated as a confirmed deployed product version.

### 1.1 Document information

| Version | Date | Revision |
|---|---|---|
| 0.1 | 2026-10-22 | Initial source-reviewed draft. Live screens, deployment-specific behavior, access requirements, and support information remain to be confirmed. |

**Author/responsible team:** [To be confirmed]
**Next review:** [To be confirmed]

### 1.2 Purpose and audience

This manual helps workspace members and administrators use the features represented in the BlissWork application. It is intended for people who use the web app, desktop app, or mobile app, including organization administrators who manage members and workspace settings.

The manual uses plain-language instructions and the English labels present in the source code. Some functions depend on the user's role, the deployment configuration, device permissions, or enabled services.

### 1.3 Scope and product overview

BlissWork is a team collaboration product with:

- Direct messages, channels, message attachments, reactions, and notifications.
- Tasks assigned to people or channels, task status actions, projects, schedules, and task analytics.
- Mail-style messaging, drafts, attachments, and mailbox folders.
- Meetings and live audio/video calls, with call chat, notes, participant controls, and optional recording features.
- Member directories, organization administration, account security, and member activity views.
- Web, Electron desktop, and React Native mobile clients.

The web and desktop clients share the main application code. The mobile application has its own navigation and screens; feature parity is not assumed.

### 1.4 Terminology

| Term | Meaning in this manual |
|---|---|
| Workspace / organization | The organization context in which members, channels, tasks, and other data are shown. The UI uses both “workspace” and “organization.” |
| Member | A user with membership in a workspace. |
| Admin / organization admin | A workspace role with administrative controls. The application displays “Admin”; some internal permission names use `org_admin`. |
| Task allocator | The person who creates/sends a task. |
| Assignee | A person or channel member who receives a task. |
| Acknowledge | The assignee's action to accept an allocated task. |
| Leave / withdraw | Task actions that stop a person's participation; the exact action depends on task state and screen. |
| MFA / two-factor authentication | An additional sign-in check using an authenticator code or a backup code. |
| TOTP | A time-based one-time code generated by an authenticator app. |
| Activity record | Activity and session information shown to the member and, for other members, workspace admins. |
| UI verified | Inspected in a running app. No feature was UI verified for this draft. |

### 1.5 Requirements

#### Confirmed in repository material

| Client/access method | Confirmed information |
|---|---|
| Web | The application is built as a browser app. The local developer URL in the repository is `http://localhost:5173`; this is not a production workspace URL. A production access URL must be supplied by the administrator. |
| Desktop | Installer assets/documentation exist for Windows 10/11 64-bit, macOS 11 or later, and Linux AppImage or Debian package. The install guide notes the current builds may be unsigned and may trigger operating-system warnings. Follow only the approved installation instructions from your organization. |
| Mobile | Android and iOS client code and native project assets exist. Minimum OS versions, supported devices, and store distribution details are **[To be confirmed]**. |
| Network and services | Normal use relies on access to the deployed application and its configured services. Calls, live updates, and notifications may require real-time network access. Exact firewall, proxy, VPN, and endpoint requirements are deployment-specific and **[To be confirmed]**. |

#### Recommendations and unconfirmed requirements

- Use a currently supported browser version and keep the browser or desktop app updated. The exact supported browser/version matrix is **[To be confirmed]**.
- Allow microphone, camera, and screen-sharing permissions only when you intend to use those call features.
- Confirm with your administrator whether your deployment enables billing, integrations, call recording, document previews, or activity collection.
- Desktop build prerequisites such as Node.js and native development tools are for developers/builders, not end users.

### 1.6 Known limitations in this draft

- No running application was available for screen inspection.
- The organization URL, browser support matrix, mobile OS floor, support contact, session-expiry duration, and deployed product version are not confirmed.
- Some APIs exist without a corresponding user-facing route or navigation entry in the inspected clients; those are identified as unverified rather than documented as generally available.
- Tests were located but not executed for this task.

---

## 2. Getting Started

### 2.1 Open BlissWork

Use the workspace URL provided by your organization. The repository's `http://localhost:5173` address is for local development only; it is not a general sign-in link.

BlissWork has web, desktop, and mobile clients. Desktop installation packages are present for Windows, macOS, and Linux; use the download/installation instructions approved by your administrator. Mobile minimum OS versions and distribution links are **[To be confirmed]**.

### 2.2 Sign in

1. Open the organization's BlissWork sign-in page.
2. Enter your **Email** and **Password**.
3. Complete the **Security check** if the sign-in page requests it. CAPTCHA answers are case-sensitive; use **Refresh security check** if the challenge is unclear.
4. Select **Sign in**.
5. If your account requires two-factor authentication, enter the code from your authenticator app, or choose the backup-code option.

The web login UI reports `Invalid email or password`, a security-check error, rate limiting, a server response, or a connectivity problem as separate cases. Do not repeatedly retry after a rate-limit message; wait before trying again.

### 2.3 Create a workspace

The web application has a **Need a workspace? / Create one** path. The onboarding form shows:

- **Organization name**
- **Your name**
- **Email**
- **Password**
- A security check when requested

The visible password rule is at least 10 characters and must include a letter, a number, and a special character; passwords on the server's list of common passwords are also refused. Select **Create organization** to submit. A successful creation outcome depends on deployment policy and is not runtime verified. The mobile login screen directs workspace creation to the web application; a mobile creation form was not found.

### 2.4 Join by invitation

1. Open the invitation link sent by your organization.
2. Check that the displayed workspace and invited email address are correct.
3. Enter the required **Username**, **Display name**, and **Password**.
4. Select **Join workspace**.

An absent, expired, or invalid invitation cannot be accepted; ask the inviter or an administrator for a current invitation. The invitation acceptance screen's exact live behavior has not been inspected.

### 2.5 Forgot or reset a password

1. On the sign-in page, select **Forgot password?**.
2. Enter your email and select **Send reset link**.
3. Check your email for the reset message. The UI says the link expires after 30 minutes; check spam/junk if it is not received.
4. Open the link, enter a new password, and select **Update password**.
5. Return to sign-in and use the new password.

The reset confirmation is intentionally phrased so it does not disclose whether an email address has an account. Request another link if the existing link is invalid or expired.

### 2.6 Email verification

If BlissWork shows an email-verification banner, use **Resend** and then open the confirmation link from your email. The banner can be dismissed for the current session. If the link is expired, return to the app and request a new one.

### 2.7 Profile and first-time setup

After signing in, open your profile menu and choose **Edit profile** to review your display name and profile photo. Some identity values, such as email and username, are read-only in the profile UI. See [Account and settings](#4-module-documentation).

If your organization requires MFA for administrators, a banner may direct you to **Settings > Security**. Complete setup before the workspace's enforcement deadline.

### 2.8 Sign out and session expiry

Use **Sign out** in the account menu when finished on a shared device. Use **Settings > Active sessions** to end a session on a device you no longer use or recognize.

Per the source code, the application renews its short-lived access credential in the background (about every five minutes), and the server's longer-lived sign-in credential lasts 30 days from its last renewal; there is no separate idle sign-out timer in the web, desktop or mobile client. Signing out, ending the session under **Settings > Active sessions**, or an administrator removing you ends it earlier, and an end may take up to about five minutes to reach already-issued access credentials. Deployment-specific values may differ **[To be confirmed]**. If a session expires, sign in again. If MFA is required, complete the second-factor step.

### 2.9 Sign-in troubleshooting

| Message/symptom | What to try |
|---|---|
| `Invalid email or password` | Check the email spelling and password; use **Forgot password?** if needed. |
| `Security check required` / `Incorrect security check` | Complete or refresh the challenge; remember that upper/lower case differs. |
| `Too many attempts` | Wait for the stated interval before retrying. |
| `Can't reach the server` | Check the workspace URL and network/VPN, then ask the administrator whether the service is available. |
| MFA code rejected | Check the authenticator's current code or use an unused backup code. |
| Invitation is invalid or expired | Request a fresh invitation from the inviter or workspace admin. |
| Reset link expired | Request a new reset link from the sign-in page. |

See [Errors and troubleshooting](#7-errors-and-troubleshooting) for more help.

---

## 3. Dashboard and Navigation

### 3.1 Web and desktop layout

The authenticated application shell contains a top bar, section navigation, a contextual list pane for sections that have lists, and the main content pane. On narrower screens, the list and detail panes take turns using the available width. The navigation and most application sections are shared between web and desktop clients.

The app's default `/app` route sends the user to **Analytics**. The web/desktop navigation labels in the English UI are:

| Label | Opens |
|---|---|
| Analytics | Workspace overview and activity/task analytics views |
| Mail | Mail folders and messages |
| Meetings | Meeting calendar and meeting details |
| Chats | Direct conversations |
| Tasks | Task categories and projects |
| Channels | Channel list and conversations |
| Members | Workspace member directory and activity |
| Org | Organization/workspace information and membership |
| Settings | Profile preferences, activity, security, sessions, and billing entry points |

### 3.2 Top bar and account controls

Source code shows top-bar controls for the organization switcher, search, notifications, and profile/account menu. The web interface also has an invite shortcut; desktop routes the invite shortcut to Mail instead of showing the web invitation page.

The account menu includes **Edit profile**, **Settings**, **Light mode**, **Dark mode**, and **Sign out**. The organization switcher changes the active workspace. Exact icon placement and responsive visibility should be checked in a running deployment.

### 3.3 Notifications and status indicators

- Unread badges can appear on Mail, Tasks, Chats, and Channels navigation items.
- The notification panel has unread/read feeds, **Mark read**, **Load more**, and a retry state.
- Notification rows can navigate to the related feature. Some activity is also surfaced as in-app banners or meeting notices.
- Mobile tab badges show unread chat, task, mail, or channel counts, with the mobile tab count capped at `99+`.

The panel's contents depend on activity and workspace configuration. No live notification was verified.

### 3.4 Search

Use the search control in the top bar. Search results are grouped as **People**, **Channels**, **Chats**, and **Tasks**. The search screen has empty and no-match states. Search across mail or meetings was not established by the inspected UI.

### 3.5 Mobile navigation

The mobile app has five bottom tabs: **Home**, **Chats**, **Tasks**, **Meetings**, and **More**. The **More** area provides additional entry points, including Mail, Channels, Members, Org, account/profile, settings, and activity. Exact menu contents vary by role and have not been verified on a device.

### 3.6 Theme and language

Light and dark appearance controls are present. Theme preference behavior is supported in client code; actual appearance may follow a saved user preference.

English is the production-ready UI language according to the localization documentation. Other locale catalogs exist but are gated from production pending review; the mobile UI currently has no localization integration. A language selector may appear in development or future builds but should not be expected in every production deployment.

### Keyboard shortcuts

Carried over from the earlier single-file manual; **[To be confirmed]** against the running release.

| Shortcut | Action |
|---|---|
| `Esc` | Close the active dialog or modal window |
| `Enter` | Send the message in chat / confirm the dialog action |
| `Shift + Enter` | Insert a new line in the message composer |

---

## 4. Module Documentation

The sections below describe source-visible screens and controls. Since a running UI was unavailable, labels and workflows are **code verified**, not live-UI verified. Fields or rules not established from the source are marked for confirmation.

### 4.1 Authentication, onboarding, and invitations

**Navigation:** signed-out routes `/login`, `/onboarding`, `/invite`, `/forgot-password`, `/reset-password`, `/verify-email`, and `/mfa-challenge`.

**Who uses it:** existing members, invited users, and people creating a workspace. An organization admin can send workspace invitations. The app has separate platform-operator sign-in routes; these are not ordinary user sign-in.

**Controls and fields:** **Email**, **Password**, **Show password**, **Forgot password?**, **Sign in**, CAPTCHA **Security check**, **Refresh security check**, **Create organization**, **Send reset link**, **Update password**, **Confirm your email**, and MFA **Verify**. Invitation acceptance asks for **Username**, **Display name**, and **Password**. Onboarding asks for **Organization name**, **Your name**, **Email**, and **Password**.

**Rules/outcomes:** password policy shown in the UI requires 10 or more characters, a letter, a number, and a special character. Invitation and reset links can expire. MFA accepts an authenticator code or backup code when required. See [Getting started](#2-getting-started).

**Errors:** invalid credentials, invalid/expired links, CAPTCHA errors, too many attempts, server failure, or inability to reach the service. See [Troubleshooting](#7-errors-and-troubleshooting).

### 4.2 Analytics and dashboard

**Navigation:** **Analytics** (`/app/analytics`); project/channel analytics use `/app/analytics/projects/:projectId` and `/app/analytics/:channelId`. On mobile, the landing page is **Home**.

**Purpose:** show workspace overview and available task/project/channel or member-activity summaries. Analytics may display activity time, events, sessions, application usage, recent activity, trends, or task/project summaries depending on page and data.

**Controls:** overview cards/charts and links into more detailed analytics; date-period controls are visible in activity/report surfaces. Exact default filters and metric definitions require product confirmation.

**Access:** workspace activity and member activity have role-dependent visibility; members can view their own record and admins can view workspace/member activity. Task analytics' complete role matrix is **[To be confirmed]**.

**Empty/error states:** no activity in selected periods can result in empty charts. Retry or change the date range if data cannot load.

### 4.3 Mail

**Navigation:** **Mail** (`/app/mail`); mobile Mail is available from **More** and mail-related chat tabs.

**Mailboxes:** **Inbox**, **Sent**, **Drafts**, **Deleted**, and **Favorites** are represented in the current UI. Use **All** or **Unread** to filter the list and **Check for new mail** to refresh. A person filter can narrow the list.

**Compose fields and controls:** **To**, optional **Cc / Bcc**, **Subject**, **Message**, **Attach**, **Remove all**, **Send**, **Close**, and **Discard**. Recipient addresses can be selected from suggestions or typed. Invalid-looking addresses block sending; subject length is limited, but the exact limit is not specified in this manual. Attachments can be previewed/opened/downloaded; uploads show progress and failure messages.

**Reading and message actions:** open a row to view sender, recipients, body, and attachments. Available actions include **Reply**, **Reply all**, **Forward**, **Download**, **Restore**, delete/remove, and **Add to Favorites** / **Remove from Favorites**. Bcc visibility follows the normal blind-copy behavior described by the UI. Deleting/restoring affects the current user's copy; deleted mail is retained for a limited time according to the UI.

**Drafts:** closing a compose window keeps the draft; **Discard** deletes that draft. A sent or discarded draft may no longer open.

**Errors:** `This mail could not be opened. It may have been removed.`, invalid address, too-long subject, upload failure/size limit, and failed send/restore/delete. Retry after checking connectivity and recipient data.

### 4.4 Chats and messaging

**Navigation:** **Chats** (`/app/chats`). Direct chat details are held in application state; older deep links may use `/app/chats/:conversationId`.

**Purpose:** one-to-one member conversations, with live presence/unread indicators and message history.

**Controls/actions found in source:** start a new chat, compose/send, reply in a thread, react, mark/read status, message actions, search, open profile, forward to a BlissWork chat/channel, and open a call. Attachment, media, location-share, and call controls can appear in conversation context. Message action availability may depend on message type and platform.

**Errors:** an ignored or unavailable conversation may not appear in the list; message or attachment errors should show a retry/failure state. Exact message-size/file-type limits are deployment-dependent or **[To be confirmed]**.

### 4.5 Channels

**Navigation:** **Channels** (`/app/channels`) and `/app/channels/:channelId`.

**Purpose:** group discussion. Channel details can expose members, files, and settings on mobile and channel-related actions on web/desktop.

**Controls/actions:** create channel, open channel, send/reply/react to messages, view members/files, invite/add people, leave, and (for authorized channel moderators) manage members, roles, or blocks. Exact public/private join choices and all moderation controls depend on the channel implementation and permissions; verify in your deployment.

**Roles:** channel owner/admin controls exist in source. Organization admins can have broader management access. A complete role-by-role matrix is **[To be confirmed]**.

**Errors:** unavailable channel, blocked/removed membership, failed member load, or permission errors. Ask a workspace/channel admin if you cannot open a channel or expected controls are missing.

### 4.6 Tasks

**Navigation:** **Tasks** (`/app/tasks` redirects to `/app/tasks/allocated`). The list includes **My tasks**, **Allocated to me**, **Available**, **Completed**, **Left**, **Ignored**, and **Missed** views. Projects are available under the Tasks area.

**Create fields:** **Task Title**, **Description**, **Assign to**, **People**, **Channels**, optional **Deadline**, and allocation timing. The form supports immediate, scheduled, and recurring allocation. Schedule controls include start date/time, repeat interval/type, weekdays/monthly rule, occurrence count/end date, and deadline settings. The exact controls depend on the chosen allocation mode.

**Actions:** **New task**, **Create Task**, **Acknowledge**, **Ignore**, **Complete**, **Leave**, **Pin task / Unpin task**, participant add/withdraw, **Reassign**, and review actions such as **Write review** or **Edit review**. Some actions are available only in the matching task state.

**Validation:** a task needs a title and at least one recipient; a selected project/channel/recipient must be valid. Schedule and deadline dates/times must be valid and in the future where required. Invalid recurring weekdays, date ranges, occurrence counts, or deadlines produce validation messages.

**State:** tasks can be allocated, acknowledged, ignored, completed, left, missed, and reviewed. A deadline passing before completion can move a task to **Missed**. Allocators can review completed work. Reassignment and participant management have state/permission constraints.

**Mobile difference:** the inspected mobile assignment form provides title, description, and assignee selection; it does not show priority or due-date fields.

### 4.7 Projects

**Navigation:** project lists/workspaces are within Tasks; project route is `/app/tasks/projects/:projectId`.

**Create fields:** **Project Name** and one or more **Channels**. The UI says a project channel must have at least two members. Project completion is a separate action and can be irreversible; the confirmation says a completed project cannot be reopened.

**Actions:** create project, open linked project channel, view tasks created/assigned, and **Complete Project** after confirmation. Empty projects display a no-tasks state. Project lookup or channel membership sync may fail; retry or contact an admin if the task was saved but channel membership was not updated.

### 4.8 Meetings and calls

**Navigation:** **Meetings** (`/app/meetings`) provides a calendar/list and meeting details (`/app/meetings/:callId`). Live call windows use `/call/:callId`; invite links use `/join`.

**Scheduling:** the meeting form includes title, audio/video mode, date/time, duration, invited people/channels, and schedule/repeat options where available. Exact field validation and availability depend on the selected form and client.

**Call controls:** call UI can provide microphone mute, camera, screen share, participants, chat, notes, invite/add people, picture-in-picture, minimize, and end-call controls. **End for everyone** is distinct from leaving where shown. Recording is deployment/browser dependent and is not guaranteed available.

**Join behavior:** invalid/expired/revoked links, ended meetings, lack of roster access, missing camera/microphone permission, and connection timeouts are represented in source. Ask the organizer for a valid invite if a link is expired or revoked.

### 4.9 Members and organization

**Members navigation:** **Members** (`/app/members`), workspace activity (`/app/members/activity`), and member detail (`/app/members/:userId`).

**Directory:** search teammates; member rows can show presence/last-seen state and a message action.

**Member detail tabs:** **Overview**, **Activity**, **Analytics**, **Sessions**, **Admin**, and **Security**. The member profile can show email, username, role, status, email verification, joined/removed dates, and last-seen information. The source also contains audit-log event labels for workspace/member actions; the exact visible location and filters need confirmation. Admin actions in source include **Make admin**, **Demote to member**, **Suspend**, **Remove**, **Reactivate**, and signing out a member session. These controls are permission-gated; the exact live availability must be verified.

**Organization:** **Org** (`/app/org`) includes organization/membership views and a leave-workspace action. Leaving can be restricted if it is the only workspace or the last administrator. Some lifecycle actions are destructive and require confirmation/step-up.

**Invitations:** on web, `/app/invite` shows **Invite teammates**, email, role, **Send**, pending invitation list, and revoke controls. The UI says invitations are admins-only. On desktop, that route redirects to Mail. Mobile exposes a Members area; invite controls may not be present there.

**Workspace security and deletion:** organization admins can choose **Require two-factor authentication for admins** (**Turn on** / **Turn off**). Enabling it starts a grace period; unenrolled admins are warned and are later required to enroll at sign-in. In the **Danger zone**, **Delete this workspace…** requires typing the exact workspace identifier before **Delete workspace** is enabled. Everyone is signed out immediately; workspace messages, files, tasks, and activity are scheduled for permanent deletion after a grace period. An admin can use **Cancel deletion** before the displayed deadline. Confirm all consequences and consult the administrator before proceeding.

### 4.10 Activity and analytics records

**Navigation:** admins can use Members > **Workspace activity** and member detail tabs; users can find their own record under **Settings > Your activity** (web and desktop at `/app/settings/activity`; on mobile, **Settings > Your activity**).

**Visible report content:** activity overview, active/idle time, sessions, recorded events/actions, recent activity, top applications, trend charts, and session information may appear, depending on deployment data and permissions.

**Privacy/access:** repository documentation states that users can read their own activity record and organization admins can read other members' records and org-wide views. Activity data has multiple sources, including service events and client/device reports; consult the organization policy before treating client-reported detail as authoritative.

**Export:** **Export** / **Export .xlsx** can generate activity workbooks with Summary, Daily, and Sessions sheets. Date filters use the user's local time zone according to the UI. See [Reports and exports](#6-reports-and-exports).

### 4.11 Account, profile, and settings

**Profile:** `/app/profile` / **Edit profile**. Fields include **Display name**, **Email**, and **Username**; email/username are read-only in the observed code. **Change photo** accepts JPG, PNG, or WebP; unsupported types or failed image processing show errors. **Save changes** saves profile edits.

**Settings:** `/app/settings` includes appearance/theme and notification-related settings. The Contact us card displays the support email address. Members can also open **Donate to BlissWork** for a $1, $5, $10, $25, or custom USD donation when billing and the payment gateway are configured; checkout shows the converted INR amount. **Request On-Prem Deployment** and **Customizable Support** submit organization details to BlissWork for review; on-prem deployments are paid and customization may be chargeable, with pricing and timelines determined after review. The About area can show a build/version identifier and desktop update actions when the host provides them.

**Security:** `/app/settings/security` provides MFA enrollment/status, backup-code regeneration, disable actions, and password change. Sensitive actions can ask for a password, authenticator code, or backup code.

**Active sessions:** `/app/settings/sessions` lists signed-in devices and offers **Sign out** and **Sign out of all other sessions**. Confirm before revoking; the device must sign in again.

### 4.12 Billing and platform pricing

**Organization billing:** `/app/settings/billing` displays **Credits & Billing**, balance, monthly cost per member, credit packages, and transaction history when billing is configured. Source UI says only organization admins can view it. If billing is not set up, a **Billing unavailable** message appears. Credit purchases are admin-only; one-time donations are offered to all signed-in users from Settings when the shared Razorpay gateway is ready.

**Platform pricing:** `/app/operator/pricing` is an unlinked, platform-operator-only route for global pricing and credit-package catalog management. It is not a normal workspace user feature. Do not attempt to access it unless explicitly authorized as a platform operator.

The separate `/super-admin/login` and `/super-admin/dashboard` routes are platform-operator surfaces outside ordinary workspace sign-in. They are not user self-service screens and are not covered as an operational procedure here.

### 4.13 Task stickies

**Web:** browser stickies may appear over authenticated app pages for pinned tasks. Source includes pin/unpin, drag/reposition, and collapse/expand controls. Local position persistence is code evidence; cross-device synchronization is not confirmed.

**Desktop:** Electron has native sticky task windows. Exact OS-level behavior, note limits, and supported interactions should be confirmed against the installed version; existing documentation describes a five-note cap, but this needs a current release check.

**Mobile:** no equivalent desktop-style sticky overlay was established.

### 4.14 Integrations, attachments, and previews

**User-facing integrations:** a connected-account integration settings screen was not found in the current main navigation. The backend has provider-connection/OAuth and credential APIs, but availability and UI exposure are deployment-dependent. Do not assume Slack, Gmail, or Microsoft Teams account linking is available.

**External forwarding:** chat message actions include a WhatsApp forwarding handoff in source. It opens WhatsApp with text prepared; it is not proof that a message was delivered. Attachment forwarding through this handoff is not established.

**Attachments and previews:** chat/mail/channel attachment handling and file viewing are present. Office-document preview depends on an optional conversion service; if unavailable, use the available download/open action. Exact file-size and file-type limits are **[To be confirmed]**.

### 4.15 Mobile client

**Navigation:** Home, Chats, Tasks, Meetings, and More bottom tabs. More contains additional workspace/account sections. The mobile client has separate screen implementations; compare labels and actions with [Feature inventory](FEATURE_INVENTORY.md).

**Mobile-specific verified code paths:** sign-in/MFA; home dashboard and recent task/member sheets; chat and channel screens; task list/detail/create/assign; meeting scheduling/detail/call overlays; mail list/detail/compose; members, profile, org switcher, activity, MFA, sessions, and settings. Device permissions may be required for camera, microphone, location sharing, notifications, file selection, and screen security.

The mobile **Settings** screen includes notification/privacy controls, **Your activity**, **Help & Support > Contact**, and **About BlissWork** entry points. The support link's target is awaiting owner confirmation.

**Not established:** exact minimum Android/iOS versions, all administrative controls, feature parity with web/desktop, and runtime permission prompts.

---

## 5. Step-by-Step Workflows

These steps reflect source-visible flows. Check that the relevant controls are available to your role before starting.

### 5.1 Create and assign a task

**Prerequisites:** sign in to the correct workspace; identify at least one person or channel to receive the task.

1. Open **Tasks** and choose **New task**.
2. Enter **Task Title** and add a **Description** if needed.
3. Under **Assign to**, choose one or more people and/or channels.
4. Optionally set a deadline or choose an immediate, scheduled, or recurring allocation.
5. Review the recipients and timing, then select **Create Task**.

**Expected result:** the task appears in the task views appropriate to the allocator and recipients. Scheduled tasks appear at the selected time. A missing title/recipient or invalid date produces an error and prevents creation.

### 5.2 Respond to an assigned task

1. Open **Tasks > Allocated to me** or **Available**.
2. Open the task and read its description and deadline.
3. Choose **Acknowledge** to accept it or **Ignore** to decline it.
4. Once acknowledged, use **Complete** when finished, or **Leave** if you must stop participating.

**Expected result:** the task moves into the corresponding state view and the allocator is notified of relevant changes. Actions are state-dependent; if a button is not available, refresh the task or ask the allocator.

### 5.3 Review a completed task

1. Open **Tasks > My tasks** or the task list where you allocated the work.
2. Open the completed item and review its timeline.
3. Choose **Write review** (or **Edit review** if one exists).
4. Provide a rating and feedback if those fields are shown, then save.

Rating range and exact feedback field validation should be confirmed in the live UI.

### 5.4 Search, filter, and page through tasks

1. Use the top-bar search to find people, channels, chats, or tasks.
2. Open **Tasks** and choose a category such as **My tasks**, **Allocated to me**, or **Missed**.
3. Use the available task filter/search controls, including people/channels where shown.
4. Use **Previous**, **Next**, or **Load more** to navigate additional results.
5. Clear filters when the expected task is not shown.

Search does not imply that every module (for example, Mail) is included.

### 5.5 Create a project

1. Open **Tasks** and choose the project creation action.
2. Enter **Project Name**.
3. Select one or more eligible channels. The UI requires at least one channel and says a project channel needs at least two members.
4. Select **Create Project**.
5. Open the project to view its tasks or linked channel.

Use **Complete Project** only when the project is finished. The confirmation warns that completion cannot be reversed.

### 5.6 Send and manage Mail

1. Open **Mail** and select **New Mail**.
2. Enter one or more **To** recipients. Use **Cc / Bcc** if needed.
3. Enter **Subject** and **Message**.
4. Optionally select **Attach** and wait for upload completion.
5. Select **Send**.

To reply, use **Reply** or **Reply all** on the message. To forward, choose **Forward**. To preserve an unfinished composition, close it so it remains a draft; use **Discard** only when you intend to delete it.

If **Send** is unavailable, correct invalid recipient addresses, shorten an overlong subject, or resolve attachment failures.

### 5.7 Add an attachment and download/open it

1. In a chat or mail composer, choose the attachment control (for example **Attach** or the paperclip).
2. Select the file using the system file picker.
3. Confirm that the file appears in the attachment tray and wait for upload completion.
4. Send the message when ready.
5. To retrieve a received attachment, open the message and choose **Open**, **Preview**, or **Download** where available.

Exact supported types, maximum size, and mobile storage behavior depend on deployment/client and require confirmation. Do not attach confidential information unless allowed by your organization.

### 5.8 Start or schedule a meeting/call

1. Open **Meetings** and choose the schedule/new-meeting action.
2. Enter the meeting title and choose audio/video options.
3. Set the date/time and duration if scheduling for later.
4. Add people and/or channels as invitees where available.
5. Review the meeting details and submit.
6. At meeting time, open its detail and choose the join action. Grant microphone/camera access only as needed.

The form may report an invalid time, too many invitees, or unavailable channel members. Use the organizer's invitation link if you are not on the meeting roster.

### 5.9 Use meeting controls

During a call, use **Mute**, **Camera**, **Share**, **People**, **Chats**, and **Notes** where available. Use **End call** to leave/end the meeting; **End for everyone** has a broader effect and should only be used when authorized and intended. Recording may be disabled by browser or deployment configuration.

### 5.10 Invite a teammate

1. On web, open **Invite teammates** (`/app/invite`).
2. Enter the teammate's **Email** and choose **Role** if the selector is available.
3. Select **Send**.
4. Review **Pending invites** and copy/revoke an invitation as needed.

The UI identifies invitations as admin-only. If you do not see this screen or action, ask an organization admin. Desktop may redirect the invite route to Mail.

### 5.11 Manage a member

1. Open **Members** and search for the teammate.
2. Open the member detail and choose the relevant tab.
3. In **Admin**, select an available role/access action such as **Make admin**, **Demote to member**, **Suspend**, **Remove**, or **Reactivate**.
4. Read and confirm the dialog before proceeding.

These actions may sign the member out or revoke workspace access. Self-management and last-admin changes are restricted in the source. Ask another administrator if a control is unavailable.

### 5.12 Export tasks or activity

1. Open the task list or member/workspace activity view.
2. Select **Export**.
3. Choose a supported scope/date range if the dialog offers it.
4. Select **Export** or **Export .xlsx**.
5. Save the generated workbook.

See [Reports and exports](#6-reports-and-exports) for confirmed scopes and workbook content. If the period contains no activity, the app may return an empty-result notice instead of a file.

### 5.13 Switch workspace or leave one

Use the organization switcher to change the active workspace. To leave, open **Org**, select the relevant organization, and choose **Leave** if shown. Confirm carefully: leaving removes your access. The UI prevents leaving the only workspace and the last-admin workspace; ask an admin to transfer ownership or membership first.

### 5.14 Update profile and secure the account

1. Open your profile menu and choose **Edit profile**.
2. Update **Display name** and/or **Change photo**, then select **Save changes**.
3. Open **Settings > Security** to enroll in MFA or change the password.
4. Open **Settings > Active sessions** to sign out a lost/old device.

MFA disable/backup-code regeneration can require step-up verification. Keep backup codes private and store them securely.

### 5.15 Pin or unpin a task sticky

Use **Pin task** on a task where that control appears. On web, a pinned task may display as a movable browser overlay; on desktop, the app may display a native sticky. Choose **Unpin** to remove the overlay without assuming that the task itself is deleted. Availability and desktop note limits need release verification.

### 5.16 Delete or remove content

The UI provides actions to discard a draft, remove/delete a mail copy, leave/remove a member, and leave a channel. These actions do not all have the same effect. Read each confirmation. A general delete-task action was not established in the main task UI and is not documented as available.

### 5.17 Request or cancel workspace deletion

**Organization-admin only; destructive.** Deletion signs everyone out and permanently destroys workspace messages, files, tasks, and activity after a grace period.

1. Open **Org**.
2. In the **Danger zone**, select **Delete this workspace…**.
3. Read the warning and type the exact workspace identifier shown.
4. Select **Delete workspace** only if the organization owner has approved deletion.
5. To reverse a pending request before its displayed deadline, return to **Org** and select **Cancel deletion**.

The grace-period length is deployment/service-controlled and not specified in this manual. If the workspace is already scheduled for deletion and the cancel action is missing, contact an administrator immediately.

---

## 6. Reports and Exports

### 6.1 Task export

The Tasks view contains an **Export** action and a dialog titled **Export tasks to Excel**. Select a **Which tasks** scope:

- **All my tasks**
- **Allocated by me**
- **Assigned to me**

Then choose **Past week**, **Past month**, **Past year**, **All time**, or **Custom range**. A custom range requires both **From** and **To** dates. The UI says exported times use your device's local timezone and creates one row per person the task was allocated to.

The service maps these choices to `sent`, `received`, or `all`, accepts ISO-8601 bounds, caps returned records at 5,000, and is rate-limited. Invalid scope/date values produce validation errors. Exact workbook columns and role restrictions still require confirmation.

**If the export is empty or fails:** verify the scope/date range, confirm tasks exist in that period, retry after checking connectivity, and contact an administrator if the same failure continues.

### 6.2 Activity export

The member/workspace activity interface has **Export** / **Export .xlsx** actions and a date-range form with **From**, **To**, and **Custom range**. The UI describes one row per member/day with active and idle time, sessions, recorded actions, and the most-used section, using the user's timezone.

Source locale strings name three workbook sheets:

1. **Summary**
2. **Daily**
3. **Sessions**

Available columns include member/email, day, active/idle, sessions, actions, first/last seen, top section, device, start/end, end reason, and network. Actual columns can vary by report and selected scope.

Members can view their own activity record. Organization-wide reports and other members' records are documented as admin-only in the repository's telemetry documentation. The exact export-dialog entry point for each role should be verified in the running app.

**Empty report:** the UI message is `No activity in that period — nothing to export.` Choose a wider date range or confirm that activity is being collected.

### 6.3 Analytics screens

Analytics views include workspace overview, project and channel analytics, and member activity summaries. They may show active time, sessions, event counts, application usage, recent activity, work-time patterns, and task/project summaries. They are interactive views, not a confirmed downloadable report in every case.

Chart definitions, default period, data retention window, and the full access matrix are **[To be confirmed]**. Use the screen's own filters where available and note that no activity can result in an empty chart.

### 6.4 Downloading an export safely

1. Choose the correct organization and report scope.
2. Limit the date range to the information needed.
3. Start the export and save the `.xlsx` file to an approved location.
4. Treat exported member and activity information as confidential workspace data.
5. If no file is created, check the download shelf/folder and the app's error message before retrying.

### 6.5 Export status and permissions

The source defines success, no-data, and failure feedback for activity export. Task exports can fail validation or due to rate limits. Access depends on the report and role; report controls being visible in source does not prove access in every deployment. Ask your workspace administrator if the export action is missing or access is denied.

---

## 7. Errors and Troubleshooting

Messages below are from application English strings or error states found in source. A cause marked **possible** has not been confirmed from a live incident.

| Error or symptom | Location | Cause | Resolution steps | Escalation |
|---|---|---|---|---|
| `Invalid email or password` | Sign in | Possible: incorrect email/password or wrong workspace login page. | Check the email and workspace URL; use **Forgot password?** if needed. | Workspace administrator if the account may be disabled. |
| `Security check required` / `Incorrect security check` | Sign in/onboarding | Challenge is required or answer did not match; case matters. | Refresh the challenge and enter it exactly as shown. | Administrator if it repeats on a supported client. |
| `Too many attempts` | Sign in, MFA, password change | Request throttling or repeated incorrect attempts. | Wait for the UI's stated interval, then retry once. | Administrator if the account remains blocked. |
| `Can't reach the server` | Sign in | Possible: network, VPN, DNS, or authentication service unavailable. | Check the workspace URL and network; retry after service availability is confirmed. | Workspace administrator/support. |
| `This link is invalid or has expired.` | Password reset/email verification | Link is missing, expired, already used, or malformed. | Request a fresh reset/verification message. | Administrator if a new link also fails. |
| `Invite expired` / `Invalid invite` | Invitation acceptance | Invitation is expired, revoked, or token is missing. | Ask the inviter/admin to send a new invitation. | Organization admin. |
| `Couldn't load notifications` | Notification panel | Possible: temporary connection or notification-service error. | Select **Try again**; check connection. | Administrator if notifications remain unavailable. |
| `This mail could not be opened. It may have been removed.` | Mail detail | Mail is no longer available to this mailbox or failed to load. | Return to the list and refresh; check Deleted or ask the sender to resend. | Administrator if repeated for multiple messages. |
| `This does not look like an email address` | Mail composer | Recipient address is invalid. | Correct or remove the recipient chip. | Not usually required. |
| `Subject is … characters — the limit is …` | Mail composer | Subject exceeds the displayed limit. | Shorten the subject and retry. | Administrator if the displayed limit is unclear. |
| `Could not attach …` / `… is larger than …` | Mail/chat attachment | Upload failed or file exceeds a configured limit. | Check file size/type and connection; retry with an allowed file. | Administrator if an allowed file repeatedly fails. |
| `Couldn't create the project` / `Give the project a name` | Project creation | Required name/channel missing or a service failure. | Enter a project name, select an eligible channel, then retry. | Administrator if channel eligibility or service error persists. |
| `Choose a future date and time` / `The deadline must be in the future` | Task scheduling | Schedule/deadline is invalid or in the past. | Select a future date/time and review schedule/deadline order. | Administrator if timezone behavior appears incorrect. |
| `Couldn't acknowledge/complete/leave the task` | Task action | Possible: task changed state, deadline passed, permission changed, or service/network failure. | Refresh the task and check its current state; retry only if the action remains available. | Allocator/admin if state or assignment is unexpected. |
| `Project lookup failed. Retry, or continue creating the task.` | Task create form | Project list lookup failed. | Retry lookup; verify the project or create without it if appropriate. | Workspace admin if repeated. |
| `The task was saved, but project channel membership could not be updated.` | Project/task flow | Task creation succeeded but a follow-up channel update failed. | Check the task, then ask an admin to review project channel membership. | Organization admin. |
| `This meeting isn't available` / `This meeting has ended` | Meeting detail/join | Link invalid, meeting ended, user no longer on roster, or meeting unavailable. | Return to Meetings; ask the organizer for a valid invitation if needed. | Meeting organizer/admin. |
| `Camera/microphone blocked` / `Camera unavailable` | Call | Device permission denied or camera/microphone unavailable. | Allow the required permission in the OS/browser and rejoin. | Device administrator if policy blocks access. |
| `Couldn't load billing information.` / `Billing unavailable` | Billing | Service error or billing not configured in this deployment. | Retry; if unavailable persists, ask an organization admin. | Billing/workspace administrator. |
| Activity export reports no rows | Activity export | Selected date range has no recorded activity. | Widen the date range and check collection/settings. | Administrator if expected data is missing. |
| A menu or admin button is missing | Any role-gated view | Possible: current role, workspace configuration, or client difference. | Confirm active organization and ask an admin to check access. | Organization admin. |
| App looks different from this guide | Any screen | Version, localization, platform, or deployment differs. | Check the app version and use the relevant client instructions. | Product/support contact **[To be confirmed]**. |

### 7.1 General recovery

1. Record the exact message, page, time, client (web/desktop/mobile), and workspace.
2. Do not include passwords, one-time codes, backup codes, cookies, or private message content in a support request.
3. Refresh once if the screen offers **Retry**. Avoid repeated submissions for actions that may create or send content.
4. If the issue affects access or multiple users, contact the workspace administrator through your approved support channel.

---

## 8. FAQs and Support

### Frequently asked questions

#### Where do I get the correct BlissWork link?

Use the workspace URL supplied by your organization. The repository's localhost URL is for development. A production login URL was not confirmed.

#### I cannot sign in. What should I do?

Check the email and workspace URL, follow the security-check prompt, and use **Forgot password?** if needed. Wait if the application reports too many attempts. See [Getting started](#2-getting-started).

#### Why can I not invite or manage a teammate?

The invitation screen and member administration controls are role-gated. Ask an organization admin to verify your role and the workspace's policy.

#### Why do I not see a task or project?

Confirm the active workspace, task category, people/channel filters, and date/schedule state. A task can appear in different categories after acknowledge, ignore, complete, leave, or miss transitions.

#### Can I delete a task?

A general task deletion action was not established in the main user-facing task routes. Task state actions and project completion are documented; availability of any administrative delete function is **[To be confirmed]**.

#### Can I restore deleted Mail?

The Mail UI shows a Deleted folder and a **Restore** action; source UI text describes deleted mail as retained for 90 days. Confirm the message is still within the retention period and restore it from the appropriate mailbox view.

#### Why is a report empty?

The selected date range may contain no activity or tasks. Widen the range and confirm you selected the intended member/scope. Activity data may also depend on deployment settings.

#### Can I connect Slack, Gmail, or Teams?

The backend has integration/OAuth API code, but a corresponding user-facing connection screen was not found in the main navigation. Availability is **[To be confirmed]**; ask your administrator rather than entering credentials into an unverified screen.

#### Does WhatsApp forwarding confirm delivery?

No. The UI source indicates a WhatsApp handoff; it does not confirm that the recipient received or read the message.

#### Does BlissWork record activity?

Yes. Per the source code (reviewed 2026-11-05; not confirmed against a running deployment): BlissWork keeps an activity record. It includes sign-ins and workspace switches, messages sent and task actions (recorded by the servers), the sections you visit and for how long, and **active / idle / away / in-meeting time worked out from keyboard and pointer activity** — only times and state labels, never what you type, where the pointer is, screenshots, window titles or page addresses. On the **Windows** desktop app it also records the name of the application in the foreground (not its window title or file path) and when the computer is idle. This measurement is **on by default for every workspace**; a workspace admin can switch interval measurement off, and the application has no per-person opt-out. You can see your own record under **Settings > Your activity**; workspace admins can see members' records. Detailed per-event views reach back 7 days and the raw record is kept for 90 days. Whether your workspace has changed any of this is **[To be confirmed]** with your workspace administrator; read your organization's privacy notice. (Technical detail: `TELEMETRY.md`.)

#### What languages are supported?

English is the production-ready language in the source localization documentation. Other catalogs exist but are gated pending review. Mobile localization support is not established.

### Support

**Workspace administrator:** contact the administrator for your organization.
**Product support email/URL:** **[Support details to be confirmed]**.
**Emergency/incident channel:** **[To be confirmed]**.

Mobile includes **Settings > Help & Support > Contact**, which opens the device's email app. The target address is not reproduced in this manual until the responsible owner confirms it as an approved public support contact.

When reporting a problem, include the non-sensitive error text, app version if visible, platform, approximate time, affected screen, and steps to reproduce. Never send passwords, MFA/backup codes, session cookies, tokens, or customer/private message data.

---

## Appendix — consistency review (2026-11-05)

Checked against the repository (not a running application): all 39 application routes cited here and in the feature inventory exist in the route table; the password rule (10+ characters with a letter, digit and special character, common passwords refused), the TOTP-only MFA (no WebAuthn/passkeys exist) and the five mobile bottom tabs (Home, Chats, Tasks, Meetings, More) match the code; quoted labels were matched against the English catalog and the mobile screens (the web strings "Donate to BlissWork", "Request On-Prem Deployment" and "Customizable Support" are hard-coded in the web app, not in the catalog, and **Help & Support** exists on mobile only). Corrected in this review: the mobile activity entry is **Your activity**, not "My Activity"; the activity FAQ; and the session-expiry answer. **Still requires a live application check:** every screen, control, empty state and error message described here; permission-dependent visibility; feature flags; the support contact; and whether a deployed workspace has changed any default. No screenshots exist (see the screenshot checklist in the feature inventory).

