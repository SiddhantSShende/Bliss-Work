# BlissWork Feature Inventory

This inventory records source-visible functionality discovered in the web/desktop shared UI, mobile client, and related services. It is a code map, not proof that every feature is enabled in a deployment. No feature was inspected in a running UI during this task.

**Verification terms:** **Code verified** = routes/components/API handlers establish implementation evidence; **Partially verified** = implementation exists but role/config/runtime behavior is not settled; **Unverified** = backend/API or documentation evidence only, or UI behavior could not be established. No row is **UI verified**.

| # | Module / feature | Purpose and navigation | Roles / permissions | Controls, inputs, validation | Expected outcome / dependencies | Frontend and API references | Related workflows | Verification / screenshot |
|---:|---|---|---|---|---|---|---|---|
| 1 | Sign in and CAPTCHA | Authenticate at `/login` (mobile Login). | Signed-out user with an account. | **Email**, **Password**, **Show password**, **Sign in**; CAPTCHA may be required and is case-sensitive. | Auth service session; may continue to MFA. Depends on deployed auth service/network. | [`Login.tsx`](../packages/app/src/routes/Login.tsx), [`LoginScreen.tsx`](../apps/mobile/src/screens/auth/LoginScreen.tsx); [`auth.py`](../services/auth-svc/app/routes/auth.py), [`captcha.py`](../services/auth-svc/app/routes/captcha.py) | Sign in, troubleshoot login | Code verified; login screenshot pending. |
| 2 | Workspace onboarding | Create a workspace at `/onboarding`. | New workspace creator; policy may restrict availability. | Organization name, name, email, password; password >=10 characters, letter/number/special character; CAPTCHA may be required. | Create org/account; depends on auth service and deployment policy. | [`Onboarding.tsx`](../packages/app/src/routes/Onboarding.tsx); auth routes | Create workspace | Code verified; onboarding screenshot pending. |
| 3 | Invite acceptance | Join via `/invite`. | Invite recipient with a valid token. | Username, display name, password; invitation and password validation. | Workspace membership created; invite validity/expiry enforced by server. | [`InviteAccept.tsx`](../packages/app/src/routes/InviteAccept.tsx); [`invites.py`](../services/auth-svc/app/routes/invites.py) | Accept invitation | Code verified; invite screenshot pending. |
| 4 | Password recovery and email verification | `/forgot-password`, `/reset-password`, `/verify-email`. | Account owner. | Email, new password, confirmation action; reset link validity and password policy. | Password updated or email verified; email delivery required. | [`ForgotPassword.tsx`](../packages/app/src/routes/ForgotPassword.tsx), [`ResetPassword.tsx`](../packages/app/src/routes/ResetPassword.tsx), [`VerifyEmail.tsx`](../packages/app/src/routes/VerifyEmail.tsx); auth reset/verification routes | Recover account | Code verified; recovery screenshot pending. |
| 5 | MFA and backup codes | `/mfa-challenge`, Settings > Security. | Members subject to MFA; org admins may be required by policy. | Authenticator code or backup code; set up/disable/regenerate actions can require step-up confirmation. | Complete additional sign-in security; depends on authenticator and auth service. | [`MfaSettings.tsx`](../packages/app/src/routes/MfaSettings.tsx), [`MfaChallenge.tsx`](../packages/app/src/routes/MfaChallenge.tsx); [`mfa_totp.py`](../services/auth-svc/app/routes/mfa_totp.py), [`mfa_challenge.py`](../services/auth-svc/app/routes/mfa_challenge.py) | Sign in, secure account | Code verified; MFA setup screenshot pending. |
| 6 | Main navigation and notifications | App shell; section rail/top bar and notification panel. | Authenticated members. | Analytics, Mail, Meetings, Chats, Tasks, Channels, Members, Org, Settings; search/profile/notifications; mark read/load more/retry. | Navigate to areas and view notification feed; WebSocket/network affects live counts. | [`AppShell.tsx`](../packages/app/src/routes/AppShell.tsx), [`Rail.tsx`](../packages/app/src/routes/Rail.tsx), [`NotificationsPanel.tsx`](../packages/app/src/features/NotificationsPanel.tsx); [`httpapi.go`](../services/notification-svc/internal/httpapi/httpapi.go) | Navigate, read notifications | Code verified; dashboard/navigation screenshot pending. |
| 7 | Search | `/app/search`. | Authenticated member; scoped to accessible workspace data. | Query input; grouped results: People, Channels, Chats, Tasks; empty/no-match states. | Open a matching item; searchable domains evidenced in UI strings. | [`Search.tsx`](../packages/app/src/routes/Search.tsx), [`SearchResults.tsx`](../packages/app/src/features/SearchResults.tsx) | Find users/content | Code verified; search screenshot pending. |
| 8 | Mail folders/list | Mail (`/app/mail`). | Authenticated workspace member. | Inbox, Sent, Drafts, Deleted, Favorites; All/Unread filters, person filter, refresh, pagination. | View mailbox list; mail APIs and configured delivery required. | [`MailLayout.tsx`](../packages/app/src/routes/MailLayout.tsx), [`MailList.tsx`](../packages/app/src/routes/MailList.tsx), [`mail.go`](../services/messaging-svc/internal/api/mail.go) | Search, read mail | Code verified; mail-list screenshot pending. |
| 9 | Compose, reply, forward, drafts | `/app/mail/compose` and draft route. | Mail user; sending depends on delivery configuration. | To/Cc/Bcc, Subject, Message, Attach, Send, Close, Discard; invalid address, subject length, and attachment state checked. | Send or retain draft; external delivery depends on mail provider. | [`MailCompose.tsx`](../packages/app/src/routes/MailCompose.tsx), [`MailAddressField.tsx`](../packages/app/src/features/MailAddressField.tsx), [`MailAttachments.tsx`](../packages/app/src/features/MailAttachments.tsx); messaging mail routes | Send/reply/forward | Code verified; compose screenshot pending. |
| 10 | Mail detail and actions | Message/thread/task routes under `/app/mail`. | Mailbox recipient; own-copy actions. | Read, Reply, Reply all, Forward, Download, Restore, delete/remove, Favorites. | Read/modify current mailbox copy; retention is documented as 90 days in UI copy. | [`MailDetail.tsx`](../packages/app/src/routes/MailDetail.tsx), [`MailThread.tsx`](../packages/app/src/routes/MailThread.tsx); mail API | Read, restore, download | Code verified; detail/dialog screenshot pending. |
| 11 | Direct chats | Chats (`/app/chats`); legacy deep links handled by app. | Workspace members; conversation state can affect availability. | New chat, message composer, reply, reactions, message actions, presence, read state. | Exchange direct messages; real-time updates use messaging/WebSocket services. | [`ChatsList.tsx`](../packages/app/src/routes/ChatsList.tsx), [`DMView.tsx`](../packages/app/src/routes/DMView.tsx), [`ChatThread.tsx`](../packages/app/src/features/ChatThread.tsx); [`api.go`](../services/messaging-svc/internal/api/api.go) | Create/send/search message | Code verified; chat screenshot pending. |
| 12 | Chat attachments and media | Chat composer/message view. | Conversation participants. | Attach/paste/drop where available; preview/open/download; file and location UI components. | Upload and share content; storage, size, file type, device permission limits need confirmation. | [`Composer.tsx`](../packages/app/src/features/Composer.tsx), [`FileAttachmentBubble.tsx`](../packages/app/src/features/FileAttachmentBubble.tsx), [`AttachmentViewer.tsx`](../packages/app/src/features/AttachmentViewer.tsx); messaging attachments routes | Upload/download | Partially verified; attachment screenshot pending. |
| 13 | Channels and moderation | Channels (`/app/channels`, `/app/channels/:channelId`). | Members; channel owner/admin and org admin have management controls. | Create/open channel, messages, member list/add/remove, role/block/leave actions where permitted. | Group discussion; backend authorization and channel membership apply. | [`ChannelsList.tsx`](../packages/app/src/routes/ChannelsList.tsx), [`ChannelView.tsx`](../packages/app/src/routes/ChannelView.tsx), [`channels_moderation.go`](../services/messaging-svc/internal/api/channels_moderation.go) | Create channel, manage members | Partially verified; channel and member dialog screenshots pending. |
| 14 | Message forwarding | Chat/channel message action menu. | Conversation participant; external service needed for external handoff. | Forward to chat/channel; WhatsApp handoff in current UI code. | Internal copy or external handoff; external handoff does not prove delivery. | [`MessageActions.tsx`](../packages/app/src/features/MessageActions.tsx), [`ForwardToDialog.tsx`](../packages/app/src/features/ForwardToDialog.tsx), [`useWhatsAppForward.ts`](../packages/app/src/lib/useWhatsAppForward.ts) | Forward a message | Partially verified; dialog/handoff screenshot pending. |
| 15 | Task lists and filters | Tasks routes `/app/tasks/:view`. | Authenticated member; task visibility is assignment-scoped. | My tasks, Allocated to me, Available, Completed, Left, Ignored, Missed; search/filter/pagination. | Show tasks matching state/person/channel criteria. | [`Tasks.tsx`](../packages/app/src/routes/Tasks.tsx), [`TasksList.tsx`](../packages/app/src/routes/TasksList.tsx), [`tasks_read.py`](../services/task-svc/app/routes/tasks_read.py) | Search/filter tasks | Code verified; list/filter screenshot pending. |
| 16 | Create/assign task | **New task** dialog. | Task allocator; recipient/channel membership constraints apply. | Task Title, Description, Assign to people/channels/project; immediate/scheduled/recurring; optional deadline. Requires title and recipient; date/repeat/deadline validation. | Allocate now or schedule; depends on task service and channel directory. | [`CreateTaskDialog.tsx`](../packages/app/src/features/CreateTaskDialog.tsx); [`tasks_write.py`](../services/task-svc/app/routes/tasks_write.py), [`schedules.py`](../services/task-svc/app/routes/schedules.py) | Create task | Code verified; create/schedule form screenshots pending. |
| 17 | Task transitions | Task detail/card actions. | Assigned member/assignee; state constraints apply. | Acknowledge, Ignore, Complete, Leave. | Transition task state and notify relevant users; invalid transitions/deadlines can be rejected. | [`TasksList.tsx`](../packages/app/src/routes/TasksList.tsx), [`transitions.py`](../services/task-svc/app/routes/transitions.py) | Respond/complete task | Code verified; transition confirmation/success screenshot pending. |
| 18 | Task participants/reassignment/review | Task detail and allocator views. | Allocator/authorized task participants; complete permission matrix requires confirmation. | Add/withdraw participants, Reassign/Re-add, Write review/Edit review, rating/comments where shown. | Update assignment or review; state and membership rules apply. | [`TaskParticipants.tsx`](../packages/app/src/features/TaskParticipants.tsx), [`MyTasksBoard.tsx`](../packages/app/src/features/MyTasksBoard.tsx); [`participants.py`](../services/task-svc/app/routes/participants.py), [`reassign.py`](../services/task-svc/app/routes/reassign.py), [`reviews.py`](../services/task-svc/app/routes/reviews.py) | Reassign/review | Partially verified; participant/review screenshots pending. |
| 19 | Task schedule and deadlines | Task create dialog/list. | Task allocator. | Immediate, schedule later, recurrence; interval, weekdays/monthly rule, occurrence count/end, fixed/relative deadline. Invalid/past dates and deadline ordering rejected. | Future/recurring tasks with deadlines; schedule worker required. | [`CreateTaskDialog.tsx`](../packages/app/src/features/CreateTaskDialog.tsx), [`deadlines.py`](../services/task-svc/app/deadlines.py), [`schedules.py`](../services/task-svc/app/routes/schedules.py) | Schedule task | Code verified; schedule-validation screenshot pending. |
| 20 | Projects | Tasks project list and `/app/tasks/projects/:projectId`. | Workspace member with access to project channels; completion access needs confirmation. | Project Name, Channels; at least one channel and UI rule of >=2 members per project channel; Complete Project confirmation. | Group related tasks/channel; completion cannot be reopened per UI warning. | [`ProjectWorkspace.tsx`](../packages/app/src/routes/ProjectWorkspace.tsx), [`ProjectCreationDialog.tsx`](../packages/app/src/features/ProjectCreationDialog.tsx); [`projects_read.py`](../services/task-svc/app/routes/projects_read.py), [`projects_write.py`](../services/task-svc/app/routes/projects_write.py) | Create/complete project | Code verified; project creation/completion screenshots pending. |
| 21 | Task analytics and export | Analytics and Tasks export dialog. | Task data access based on workspace membership; full export matrix unconfirmed. | Export scope sent/received/all and optional from/to dates in API; UI exposes Export. API limit 5,000 and rate limiting. | Excel workbook; invalid scope/date returns validation error. | [`Analytics.tsx`](../packages/app/src/routes/Analytics.tsx), [`ExportTasksDialog.tsx`](../packages/app/src/features/ExportTasksDialog.tsx); [`tasks_analytics.py`](../services/task-svc/app/routes/tasks_analytics.py), [`tasks_export.py`](../services/task-svc/app/routes/tasks_export.py) | Export task report | Partially verified; report setup/result screenshots pending. |
| 22 | Meetings calendar/scheduling | Meetings (`/app/meetings`). | Authenticated user; invite/organizer permissions vary. | Calendar navigation and schedule form; title, mode, time/duration, people/channels and recurrence where available. | Schedule or open a meeting; messaging service and call provider required. | [`MeetingList.tsx`](../packages/app/src/routes/MeetingList.tsx), [`MeetingsCalendar.tsx`](../packages/app/src/routes/MeetingsCalendar.tsx), [`NewMeetingDialog.tsx`](../packages/app/src/features/NewMeetingDialog.tsx); messaging calls/meeting routes | Schedule meeting | Code verified; calendar/form screenshots pending. |
| 23 | Live calls and meeting controls | `/join`, `/call/:callId`, chat and meeting entry points. | Invited/authorized participant; organizer controls vary. | Join, mic, camera, screen share, participants, chat, notes, invite, PiP, minimize, end/end for all; recording may be unavailable. | Join/participate in call; network, media permissions, and optional provider features required. | [`CallRoom.tsx`](../packages/app/src/features/CallRoom.tsx), [`CallControls.tsx`](../packages/app/src/features/CallControls.tsx), [`JoinCallView.tsx`](../packages/app/src/routes/JoinCallView.tsx); messaging call routes | Join/end call | Partially verified; join/active-call screenshot pending. |
| 24 | Members directory and invitations | Members (`/app/members`), web invite page `/app/invite`. | Directory for members; invitations are admins-only in UI. | Search teammates; invite email/role, send, pending invite, revoke/expiry actions. | Search members or send/revoke invite; auth and email services required. | [`MembersList.tsx`](../packages/app/src/routes/MembersList.tsx), [`InvitePage.tsx`](../packages/app/src/routes/InvitePage.tsx), [`InviteList.tsx`](../packages/app/src/features/InviteList.tsx); auth invite/member routes | Invite member | Partially verified; invite/member screenshot pending. |
| 25 | Member administration, audit log, and sessions | `/app/members/:userId` detail tabs. | Organization admin for administrative actions; self-guards apply. | Overview/Activity/Analytics/Sessions/Admin/Security; role, suspend/remove/reactivate, revoke member sessions; audit-event labels are present but exact view/filters are unconfirmed. | Update membership/access; may sign member out. | [`MemberDetail.tsx`](../packages/app/src/routes/MemberDetail.tsx), [`members.py`](../services/auth-svc/app/routes/members.py) | Manage member | Partially verified; admin confirmation screenshot pending. |
| 26 | Organization and workspace switch | Org (`/app/org`) and top-bar switcher. | Workspace member; leave restricted for only/last-admin cases. | Switch organization; view organizations; Leave with confirmation/step-up where needed. | Change org context or remove own membership; auth service lifecycle controls apply. | [`Org.tsx`](../packages/app/src/routes/Org.tsx), [`OrgSwitcher.tsx`](../packages/app/src/features/OrgSwitcher.tsx); [`org_lifecycle.py`](../services/auth-svc/app/routes/org_lifecycle.py) | Switch/leave workspace | Code verified; switch/leave screenshots pending. |
| 27 | Activity record and export | Workspace activity, member activity, Settings > activity. | User may view self; org admin may view others/org-wide per repository docs. | Date filters, activity/session timeline, Export .xlsx; date range uses local timezone in UI. | Activity views/workbook; telemetry configuration/data required. | [`OrgActivity.tsx`](../packages/app/src/routes/OrgActivity.tsx), [`MyActivity.tsx`](../packages/app/src/routes/MyActivity.tsx), [`ExportActivityDialog.tsx`](../packages/app/src/features/ExportActivityDialog.tsx); [`analytics.py`](../services/telemetry-svc/app/routes/analytics.py), [`timeline.py`](../services/telemetry-svc/app/routes/timeline.py), [`docs/TELEMETRY.md`](TELEMETRY.md) | View/export activity | Partially verified; activity/export screenshots pending. |
| 28 | Profile and photo | Profile route `/app/profile`. | Authenticated member edits own profile. | Display name; email/username read-only; JPG/PNG/WebP photo; Save changes. | Update profile/avatar; unsupported image type or processing failure shown. | [`Profile.tsx`](../packages/app/src/routes/Profile.tsx); auth account/member routes | Update profile | Code verified; profile/upload screenshot pending. |
| 29 | Settings, theme, password, MFA, sessions, support | Settings routes, including activity/security/sessions/billing. | Member self-service; org MFA policy control is admin-specific. | Light/Dark mode, support email, on-prem deployment inquiry, customization request, security setup, and session controls. | Save preferences/security state; messaging/email services are required for support submissions. | [`Settings.tsx`](../packages/app/src/routes/Settings.tsx), [`SettingsSupport.tsx`](../packages/app/src/features/SettingsSupport.tsx), [`MfaSettings.tsx`](../packages/app/src/routes/MfaSettings.tsx), [`ActiveSessions.tsx`](../packages/app/src/routes/ActiveSessions.tsx) | Contact/support or secure account | Partially verified; settings/security/session screenshots pending. |
| 30 | Subscription (route `/app/settings/billing`) | `/app/settings/billing`. | Organization owners and administrators. | Entitlement snapshot (status, trial, plan, seats, dates) with Upgrade, Manage, Renew and Billing-history actions that hand the admin over to AEIV with a short-lived signed token; no plan picker, price or payment form in BlissWork (per the header of `Subscription.tsx`). | Review the entitlement and follow the AEIV handover. | [`Subscription.tsx`](../packages/app/src/routes/Subscription.tsx); [`balance.py`](../services/billing-svc/app/routes/balance.py), [`purchases.py`](../services/billing-svc/app/routes/purchases.py), [`razorpay_webhook.py`](../services/billing-svc/app/routes/razorpay_webhook.py) | Review billing | Partially verified; billing screenshot pending. |
| 31 | Platform pricing management | `/app/operator/pricing`, not linked in normal navigation. | Platform operator only. | Edit global pricing and add/activate/deactivate packages. | Change platform catalog; server rejects non-operator changes. | `OperatorPricing.tsx` (deleted from the working tree, uncommitted, by the billing-svc decommission: [BILLING_SVC_DECOMMISSIONING_REPORT.md](billing/BILLING_SVC_DECOMMISSIONING_REPORT.md)); billing pricing/package routes | Restricted administration | Partially verified; exclude from standard-user training screenshots. |
| 32 | Browser and desktop task stickies | Authenticated web overlay or Electron desktop windows. | Task assignee/task participant; pin controls depend on task. | Pin/unpin, drag, collapse/expand, inline task actions where available. | Surface a task separately from task list; desktop behavior and cap require release confirmation. | [`BrowserStickies.tsx`](../packages/app/src/features/BrowserStickies.tsx), [`StickyWidget.tsx`](../packages/app/src/features/StickyWidget.tsx), [`sticky-svc/app/routes/pins.py`](../services/sticky-svc/app/routes/pins.py) | Pin/unpin task | Partially verified; web/desktop sticky screenshots pending. |
| 33 | External integrations | Provider connection/OAuth API handlers exist; no user-facing integration settings route found in inspected app routes. | Provider/user authorization and deployment configuration apply. | API supports listing/connect/disconnect/credentials; exact end-user controls not established. | Configuration-dependent connection; do not claim available until screen/config verified. | [`integrations.py`](../services/integrations-svc/app/routes/integrations.py), [`oauth.py`](../services/integrations-svc/app/routes/oauth.py), [`app_creds.py`](../services/integrations-svc/app/routes/app_creds.py) | Integration setup | Unverified for end users; screenshot not applicable until UI confirmed. |
| 34 | Mobile client | Android/iOS app with Home, Chats, Tasks, Meetings, More stacks. | Signed-in member; individual admin controls depend on role. | Login/MFA, tasks, chat/channels, meetings/calls, Mail, members, profile/settings; native file/device permissions. | Mobile-specific screens and notifications; parity, OS floors, and runtime behavior unverified. | [`AppTabs.tsx`](../apps/mobile/src/navigation/AppTabs.tsx), [`MoreStackNavigator.tsx`](../apps/mobile/src/navigation/MoreStackNavigator.tsx), [`AssignTaskScreen.tsx`](../apps/mobile/src/screens/tasks/AssignTaskScreen.tsx) | Mobile user workflows | Code verified; device screenshots pending. |
| 35 | Document preview/conversion | Preview action for supported office attachments. | Attachment access required; optional converter service. | Preview/open/download controls when supported. | Preview may be unavailable if converter is not deployed; download fallback may exist. | [`AttachmentViewer.tsx`](../packages/app/src/features/AttachmentViewer.tsx), [`service.go`](../services/messaging-svc/internal/convert/service.go) | Preview/download file | Partially verified; preview screenshot pending. |
| 36 | Platform super-admin dashboard | `/super-admin/login` and `/super-admin/dashboard`, separate from workspace sign-in. | Platform operator; not an organization member role. | Operator login and dashboard controls; exact field/action inventory is not included in this standard-user guide and requires owner confirmation. | Platform-level administration; dashboard rechecks access. | [`AdminLogin.tsx`](../packages/app/src/routes/AdminLogin.tsx), [`AdminDashboard.tsx`](../packages/app/src/routes/AdminDashboard.tsx) | Platform operations | Partially verified; capture only with explicit approval. |
| 37 | Workspace MFA policy and deletion | Organization admin controls on Org (`/app/org`). | `org_admin` only. | **Require two-factor authentication for admins**, **Turn on/Turn off**; **Delete this workspace…**, exact workspace identifier input, **Delete workspace**, **Cancel deletion**. | MFA policy starts a grace period; deletion signs everyone out immediately and schedules permanent data deletion with a cancel window. Exact duration is deployment-dependent. | [`Org.tsx`](../packages/app/src/routes/Org.tsx), [`MfaPolicySection.tsx`](../packages/app/src/features/MfaPolicySection.tsx), [`DeleteOrgSection.tsx`](../packages/app/src/features/DeleteOrgSection.tsx); [`org_lifecycle.py`](../services/auth-svc/app/routes/org_lifecycle.py) | Enforce MFA; request/cancel deletion | Partially verified; capture only in approved test org with explicit approval. |

## Coverage notes

- The inventory separates actual user-facing routes from backend-only capabilities.
- Source and test files establish implementation evidence; tests were not run here.
- Exact screen controls, permission enforcement, file limits, analytics definitions, and deployment feature flags require the questions in [Open questions](#open-questions) to be resolved.
- There is no browser activity extension: `apps/extension` was removed on 2026-09-07 (commit `10d17352`), together with device pairing and the desktop activity agent. Windows desktop still records foreground-application and idle spans (see `TELEMETRY.md` §7).
- All screenshot references are pending; see [Screenshot checklist](#screenshot-checklist).

---

## Open questions

These items need product-owner, administrator, or live-environment confirmation before this manual can be treated as final.

### Product and document metadata

- What is the official company/legal attribution? The UI source says “AEIV Global Private Limited,” but legal attribution should be confirmed.
- What product version/build should appear on the cover? Repository package versions differ by client, and release versioning is not established as a single product version.
- Who is the manual's author/responsible team and approval owner?
- What is the official support email, help URL, and incident/escalation channel?
- The mobile **Help & Support > Contact** button opens a mail link, but the configured address appears to identify an individual rather than a shared support inbox. Confirm the approved public contact before publishing it.
- What workspace login URL should users use in each deployment?

### Requirements and access

- Which browser names and minimum versions are supported?
- What are the minimum Android/iOS versions and supported device requirements?
- What network, firewall, proxy, VPN, WebSocket, and media connectivity requirements should users follow?
- What is the supported session/idle timeout?
- Where should users obtain signed/approved desktop installers and mobile store builds?

### Features, roles, and configuration

- Confirm the complete role/permission matrix for invites, member administration, channel moderation, task reassign/review, analytics, exports, meetings, billing, and organization lifecycle actions.
- Confirm which deployments expose integrations, provider linking, OAuth credentials, billing purchases, call recording, office previews, and activity collection.
- The backend has integration/OAuth APIs, but no ordinary end-user integration settings route was found. Is this feature hidden, planned, or not supported for users?
- *Resolved 2026-11-05:* the `apps/extension` browser activity extension is obsolete — removed on 2026-09-07 (commit `10d17352`); `TELEMETRY.md` now says so. Still open for the owner: the Windows desktop starts app/idle tracking at sign-in with no per-machine consent switch (`TELEMETRY.md` §7).
- Confirm exact task export dialog scopes, date range controls, workbook columns, timezone behavior, and role restrictions.
- Confirm analytics metric definitions, default periods, and retention windows.
- Confirm file type and size limits across web, desktop, and mobile, including download/open behavior.
- Confirm whether task deletion is intentionally unavailable and document any admin-only deletion path if one exists.
- Confirm the organization deletion grace-period length, who is permitted to request/cancel it, and the policy for communicating this irreversible action to all members.
- Confirm whether desktop task-stickies still have a five-item cap and what their current platform behavior is.
- Confirm if browser themes/language controls are exposed in the released production app; current localization documentation says non-English catalogs are gated.
- Confirm feature parity across web, desktop, and mobile, especially administration, projects, reports, and notifications.
- Confirm whether task/channel/meeting controls vary by organization policy beyond the source-level UI conditions.

### Screens and runtime verification

- Local web UI was inaccessible at `http://localhost:5173` (connection refused). Is an approved test environment and synthetic account available for screenshot capture?
- No screen was UI verified. Capture and review the pending screenshots in [Screenshot checklist](#screenshot-checklist).
- Confirm the final English text/labels against the running release, including areas that can be localized or changed by feature flags.
- Confirm the behavior of empty/error states, notification click-through, calls/permissions, and export downloads with a live backend.
- Confirm whether desktop and mobile operating-system permission prompts differ from the source-level descriptions.

### Documentation scope and safety

- The user manual is [USER_MANUAL.md](USER_MANUAL.md) (it was retired in the 2026-11-04 documentation cleanup and later restored); keep this inventory and the manual consistent when either changes.
- Review the activity-record description and privacy notice with the responsible privacy/legal owner before publication.
- Confirm what deployment-specific actions may be documented for billing, member removal, workspace deletion, and security settings.
- Ensure screenshots use synthetic data and do not expose credentials, tokens, personal/member data, or private communications.

---

## Screenshot checklist

**Capture status:** No screenshots were captured. `http://localhost:5173` refused the connection, and no approved test deployment or authenticated session was available. Existing image assets were inspected: the repository contains the BlissWork logo and application/platform icons, but these are not application screenshots.

Use synthetic data and an approved test environment. Do not show passwords, MFA/backup codes, customer names, private messages, real email addresses, tokens, or session information. Mask account identifiers and use sample users such as `Example Member`.

| Suggested filename | Manual section | Screen/description | Capture status |
|---|---|---|---|
| `01-login.png` | 2, 4.1 | Web sign-in, empty fields and primary controls | Pending — capture in approved test environment |
| `02-login-validation.png` | 7 | Safe validation/error state (synthetic account; no credential shown) | Pending |
| `03-onboarding.png` | 2, 4.1 | New workspace form | Pending |
| `04-invite-accept.png` | 2, 4.1 | Valid synthetic invitation acceptance | Pending |
| `05-dashboard-analytics.png` | 3, 4.2 | Analytics overview with synthetic data | Pending |
| `06-navigation-notifications.png` | 3, 4 | Top bar, section navigation, unread badge and notification panel | Pending |
| `07-search-results.png` | 3, 4.2 | Search results with synthetic people/channels/tasks | Pending |
| `08-mail-list.png` | 4.3 | Mail folders and message list | Pending |
| `09-mail-compose.png` | 4.3, 5.6 | New Mail fields, Cc/Bcc and attachment tray | Pending |
| `10-mail-validation.png` | 4.3, 7 | Invalid recipient or safe attachment error state | Pending |
| `11-chat-conversation.png` | 4.4 | Conversation, composer and message actions | Pending |
| `12-channel-details.png` | 4.5 | Channel conversation, members and available actions | Pending |
| `13-task-list-filters.png` | 4.6 | Task categories, filter and list | Pending |
| `14-task-create.png` | 4.6, 5.1 | Task creation fields, assignees and deadline | Pending |
| `15-task-validation.png` | 4.6, 7 | Missing title/recipient or invalid schedule validation | Pending |
| `16-task-status.png` | 4.6, 5.2 | Acknowledge/Complete state and resulting status | Pending |
| `17-project-create.png` | 4.7, 5.5 | Project name and channel selection | Pending |
| `18-meeting-calendar.png` | 4.8 | Meeting calendar/list and filters | Pending |
| `19-meeting-schedule.png` | 4.8, 5.8 | Meeting form with synthetic invitees | Pending |
| `20-active-call.png` | 4.8, 5.9 | Active call controls, synthetic participants | Pending |
| `21-members-list.png` | 4.9 | Member directory and search | Pending |
| `22-member-admin-dialog.png` | 4.9, 5.11 | Role/access confirmation with synthetic member | Pending |
| `23-activity-report.png` | 4.10, 6 | Activity filters, charts and export button | Pending |
| `24-export-result.png` | 6 | Synthetic `.xlsx` export completion/download | Pending |
| `25-profile-settings.png` | 4.11 | Profile fields, theme and security entry points | Pending |
| `26-mfa-setup.png` | 4.11 | MFA enrollment (use a disposable test account; obscure QR/code) | Pending |
| `27-active-sessions.png` | 4.11 | Session list using synthetic device labels | Pending |
| `28-billing.png` | 4.12 | Billing available/unavailable state, without real payment data | Pending |
| `29-browser-sticky.png` | 4.13 | Web task sticky, move/collapse/unpin controls | Pending |
| `30-desktop-sticky.png` | 4.13 | Desktop sticky on a test OS | Pending |
| `31-mobile-home-tabs.png` | 4.15 | Mobile Home and five-tab navigation | Pending |
| `32-mobile-task-detail.png` | 4.15 | Mobile task detail and actions | Pending |
| `33-mobile-meeting.png` | 4.15 | Mobile meeting detail/call controls | Pending |
| `34-org-mfa-policy.png` | 4.9 | Organization-admin MFA policy, using a synthetic test organization | Pending — admin/test environment required |
| `35-org-deletion-confirm.png` | 4.9, 5.17 | Deletion confirmation with a synthetic organization identifier; do not submit in a real workspace | Pending — explicit test-owner approval required |
| `36-org-deletion-pending.png` | 4.9, 5.17 | Scheduled-deletion state and **Cancel deletion** action in a disposable test organization | Pending — explicit test-owner approval required |

Before publication, confirm every image was actually captured, add it to the approved documentation asset location, and update its status and relative image link. Do not mark a row complete solely because a similar icon or splash image exists.

### Screenshot register cross-reference

An earlier, shorter register (23 required files) used different names; its items are covered by the table above: login → `01-login.png`; onboarding → `03-onboarding.png`; dashboard/navigation → `05-dashboard-analytics.png`, `06-navigation-notifications.png`; chat → `11-chat-conversation.png`; channel → `12-channel-details.png`; task list/create/detail → `13`–`16`; desktop-pinned task → `30-desktop-sticky.png`; mail list/compose → `08`, `09`; meeting calendar/active call → `18`, `20`; notifications → `06`; profile/settings → `25-profile-settings.png`; MFA → `26-mfa-setup.png`; active sessions → `27-active-sessions.png`; member directory/admin detail → `21`, `22`; billing → `28-billing.png`; mobile login/navigation → `31-mobile-home-tabs.png` (**a dedicated mobile login capture is not listed above; add one**). No real screenshot is checked in and no fake UI image or mock-up may be substituted. Capture only from a development environment with synthetic accounts, conversations, tasks and organisations, and redact names, emails, IDs, tokens and private conversations. Not-yet-captured UI areas the audit also wanted: external-account list, mail detail, meeting list/join.

---

## Product overview

**Purpose.** What BlissWork is and which capabilities are source-visible. **Scope.** Web, Electron desktop, React Native mobile, backend services. For normal use an administrator provides the production URL, an invitation or login credentials, and the enabled integrations.

BlissWork is an enterprise collaboration workspace. The shared React application provides direct chats, channels, mail-style messaging, tasks, projects, meetings and calls, analytics, organisation administration, billing hand-off, activity reporting and external-mail workflows. The Electron client packages the same application and adds pinned task windows and desktop integrations. A separate Expo mobile application provides native login and collaboration functionality.

| Module | Evidence |
|---|---|
| Authentication and organisations | login, onboarding, invitations, password reset, MFA, sessions, organisations, roles |
| Messaging | direct conversations, channels, mail, attachments, reactions, forwarding, presence, notifications |
| Tasks | allocation, acknowledgement, completion, leave/ignore, projects, schedules, deadlines, reviews, reassignment, analytics, export |
| Meetings | calendar, details, join links, LiveKit/WebRTC calls, participant controls, call chat and notes |
| Activity | session and work-activity timelines, organisation/member rollups, Excel export |
| Billing | subscription entitlement view; credit-purchase webhook integration (hand-off to the external AEIV experience; no plan picker in BlissWork — row 30) |
| Integrations | Slack, Gmail, Microsoft Teams/Outlook and external-mail/provider workflows (API-level; no ordinary end-user settings route found — row 33) |
| Desktop | Electron shell, pinned tasks, sticky-chat windows, notifications, meeting/call windows, auto-update |
| Administration | member and organisation management, role changes, suspension/removal, operator pricing |

Primary workflow: sign in → select organisation → chat or channel · create/receive task (acknowledge or ignore → complete or leave) · schedule or join a meeting · read/send mail · view analytics/activity.

**Platforms.** Web: Vite/React/TypeScript. Desktop: Electron 42 — Windows NSIS/APPX, macOS DMG/ZIP, Linux AppImage/deb; macOS builds require build and notarisation on macOS (see [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md)). Mobile: Expo/React Native. Exact browser and mobile-OS support matrices are **Unknown**.

**Limitations.** No public marketing/content route architecture exists on the app origin (see [TECHNICAL_AUDIT_AND_REMEDIATION.md](TECHNICAL_AUDIT_AND_REMEDIATION.md) §8); billing, external mail, LiveKit, recording and integrations must not be assumed enabled in a deployment; screenshots and live UI behaviour remain unverified. User-facing procedures: [USER_MANUAL.md](USER_MANUAL.md).

### Feature status from the 2026-12-01 audit

The audit used its own status words; mapped to this repository's vocabulary, **"implemented and verified" = Implemented / unverified** (source, routes and API evidence found; **no feature was exercised in a running UI**, so none is UI verified).

| Feature | Audit status | Limitation |
|---|---|---|
| Login, onboarding, invite, password reset | implemented and verified | live UI not exercised |
| MFA and backup codes | implemented and verified | provider and runtime not exercised |
| Microsoft SSO; Google SSO | implemented but not verified | OAuth/OIDC source exists; tenant callback unverified |
| Organisation switching | implemented and verified | live leave/switch behaviour unverified |
| Direct chats; Mail; Tasks; Projects; Scheduled/recurring tasks; Meetings | implemented and verified | mail provider unverified; scheduled-task worker runtime unverified |
| Channels | partially implemented | moderation APIs exist; complete permissions unverified |
| Attachments | partially implemented | storage/security limits unverified |
| Task export | implemented but not verified | workbook runtime unverified |
| Live calls | partially implemented | live media unverified |
| Call recording | **Unknown** | UI/provider references exist; deployment availability unverified |
| Desktop sticky tasks | partially implemented | packaged runtime unverified |
| Desktop notifications | implemented but not verified | OS permission behaviour unverified |
| Member administration | partially implemented | cross-role negative tests unverified |
| Activity analytics/export | partially implemented | deployed data unverified |
| Billing | partially implemented | provider unverified |
| Slack/Gmail/Teams integrations; External mail | implemented but not verified | provider credentials/deployment unverified |
| Mobile client | partially implemented | builds and store distribution unverified |

### Traceability: feature → data model → tests

Frontend routes and API handlers are in the main table. Additionally (audit, source-visible, tests not run):

| Feature | Backend service | Data model | Permission | Tests |
|---|---|---|---|---|
| Login/MFA | auth-svc auth/MFA routes | user, session, MFA | signed-out account | refresh/MFA Python and Rust tests |
| Workspace creation | auth-svc org routes | org, membership, user | anonymous (policy) | onboarding Rust/Python tests |
| Invitations | auth-svc invites | invitation, membership | admin / recipient token | invite tests (partially implemented) |
| Organisation switch/leave | auth-svc org lifecycle | org, membership, session | member/admin | org lifecycle tests |
| Direct chat | messaging-svc chat APIs | conversation, message, participant | conversation member | messaging tests |
| Channel | messaging-svc channel/moderation | channel, member, message | channel owner/admin/member | moderation Go/Rust tests (partially implemented) |
| Mail | messaging-svc mail APIs | mail, message, draft, attachment | mailbox owner/recipient | mail tests |
| Task | task-svc tasks/transitions/participants | task, assignee, event | allocator/assignee | task Python/Rust/PostgreSQL tests |
| Project | task-svc project routes | project, channel, task | project/channel policy | project tests |
| Meeting/call | messaging-svc calls/livekit, ws-gateway | call, participant, event | invite/authorised participant | meeting/call tests (partially implemented) |
| Desktop pin | sticky-svc, sticky-relay, task events | pin, task, event | assignee/task state | desktop/sticky tests (partially implemented) |
| Notification | notification-svc | notification, inbox, event | recipient | notification tests |
| Activity/export | telemetry-svc | activity, session, timeline, rollup | self/admin/org policy | telemetry tests (partially implemented) |
| Billing | billing-svc / provider hand-off | package, purchase, event | owner/operator/provider signature | billing Python/Rust/PostgreSQL tests (partially implemented) |
| External integration | integrations-svc | connection, mention, provider event | workspace member/provider scope | integration tests (implemented but not verified) |
| Member admin | auth-svc members/admin | membership, session, audit | org admin/self | authz/member tests (partially implemented) |

### Documentation gaps and unverified workflows

- **Unconfirmed by the product owner:** deployed service-image selection; supported browser/mobile versions; session durations and idle behaviour; data retention and deletion policy; exact role/permission matrix; feature-enablement flags; public support and backup contacts; billing entitlements.
- **Incomplete / needs runtime confirmation:** legacy↔Rust parity; channel moderation and message-forwarding permission matrices; call-recording/provider behaviour; activity and billing runtime behaviour.
- **API documentation gaps:** a complete request/response schema catalogue must be generated from each implementation (Pydantic/FastAPI, Axum, Go handlers, shared TypeScript contracts) — do not derive payloads from route names; the WebSocket event catalogue is incomplete; frontend/backend route mismatches need a deployed contract comparison; internal-callback and provider payload docs must be secret-safe.
- **Test gaps** (execution status: [TECHNICAL_AUDIT_AND_REMEDIATION.md](TECHNICAL_AUDIT_AND_REMEDIATION.md) §4.10): cross-tenant negative suite, browser E2E, packaged-desktop security/runtime, live billing-provider scenarios, DB migration/restore/concurrency, WebSocket reconnect and media-network tests, deployed-environment Rust/legacy parity.
- **Unverified workflows:** Microsoft/Google SSO callback; password/MFA/account recovery; live task pinning and sticky actions; external-mail delivery; calls and screen sharing; subscription hand-off and reconciliation; organisation removal/purge.

---

## Technical architecture (facts not in the service-architecture document)

Service structure, request lifecycle, the GraphQL gateway and communication patterns are in [architecture/SERVICE_ARCHITECTURE.md](architecture/SERVICE_ARCHITECTURE.md); sessions/tokens in [architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md](architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md); the WebSocket gateway in [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md). Stack summary (source-visible, 2026-12-01 audit; versions re-checked against `package.json` and `docker-compose.prod.yml` on 2026-12-04):

| Area | Implementation |
|---|---|
| Frontend | React 19, TypeScript, Vite 6, React Router, TanStack Query, Tailwind/UI workspace |
| Shared code | `packages/app` (routes/features/state), `packages/shared` (schemas/types/API contracts), `packages/ui` (design system) |
| Clients | `apps/web`; `apps/desktop` (Electron 42.11.18, shared app code); `apps/mobile` (Expo/React Native) |
| Services | legacy Python/FastAPI and Go; Rust replacements (migration parity in progress — [migration/rust/MIGRATION_STATUS.md](migration/rust/MIGRATION_STATUS.md)); the catalogue also includes sticky-relay, ws-gateway, graph-gw, region-bridge, doc-converter, email-worker |
| Data / events | PostgreSQL 17, Redis 7.4 (cache, rate limiting, realtime), Kafka 3.9 plus a cross-region NATS/JetStream bridge |
| Realtime / calls | Go/Rust WebSocket gateway; LiveKit and coturn |
| Edge / deploy | Caddy, Docker Compose, Jenkins |
| Observability | Prometheus, Grafana, Loki, Tempo |

Frontend: `packages/app/src/App.tsx` owns the route declarations; signed-out routes are eager, authenticated routes are lazy-loaded with route error boundaries; web mounts a `BrowserRouter`, desktop a `HashRouter`; `SessionBootstrap`, `RequireAuth`, theme/language providers, React Query and platform configuration wrap the app; API bases and runtime configuration are declared in platform-specific entry code. Backend: each service verifies EdDSA JWT/JWKS rather than trusting user-supplied organisation headers; writing services use PostgreSQL with transactional-outbox event delivery; legacy Python/Go and Rust implementations coexist, and live service selection must be checked against Docker Compose and the migration configuration (not assumed equivalent until parity tests run). Exact live selection and cross-region topology need deployment inspection.

---

## API inventory

Categories and source evidence only — **no payload catalogue** (see the gaps above). Every row is *Implemented / unverified*: source-visible, live and contract behaviour not exercised.

| Class | Prefix / domain | Source | Authentication | Note |
|---|---|---|---|---|
| REST | auth / account / MFA / org | `services/auth-svc/app/routes`, `rust-services/auth-svc/src/routes` | JWT/session/OIDC callback | |
| REST | admin | `services/auth-svc/app/admin`, auth Rust admin routes | operator/admin authorisation | |
| REST | task read/write/transitions | `services/task-svc/app/routes`, `rust-services/task-svc/src` | member JWT, resource authorisation | integration unverified |
| REST | messaging / mail / channels | `services/messaging-svc/internal/api`, Rust messaging APIs | member JWT, conversation/channel membership | |
| REST | notifications; integrations; telemetry/activity; sticky | legacy and Rust services of the same name | member JWT (integrations: also provider signatures; telemetry: member/admin; sticky: task state) | |
| REST | billing | billing legacy/Rust services | member/operator/provider signature | provider unverified |
| GraphQL | `/graphql` | `services/graph-gw/src` | delegated authenticated read documents | optional |
| WebSocket | `/ws` | legacy/Rust ws-gateway | short-lived token, currently in the query string | log redaction unverified (SEC-01) |
| Internal | `/internal/*` | service routes / shared middleware | internal service auth | public edge must block |
| Webhook | providers | integration/billing routes | provider signature/secret | replay tests unverified |
| Health | per service (`/health`, readiness) | service routes | public/private by deployment | |

Frontend API clients must be compared with the deployed Rust/legacy route set: the migration configuration, Caddy prefix and Docker Compose image selection decide which implementation receives traffic. Edge routing and the path blocklist: [TECHNICAL_AUDIT_AND_REMEDIATION.md](TECHNICAL_AUDIT_AND_REMEDIATION.md) §8.3 (machine endpoints) and §3.3.

---

## FAQ

**What is BlissWork?** A team collaboration application for chats, channels, mail, tasks, projects, meetings, calls, activity and organisation administration.

**Is there a desktop app?** Yes — source and packaged assets indicate Electron builds for Windows, macOS and Linux; use an installer approved by your organisation.

**Why can't I see a feature?** Availability depends on role, workspace, deployment configuration, platform or enabled provider; it may exist in source but not be verified in the deployed environment.

**Can I create a task?** If your role and deployment permit it: Tasks → New task; assign users/channels and set optional scheduling/deadline fields.

**Can I attach files?** Chat, mail and task workflows support attachments; file limits, formats and storage policy are deployment-specific and must be confirmed.

**Why is a conversation missing?** It may be ignored or blocked, or you may no longer be a participant; refresh and confirm workspace/channel membership.

**Why did my session expire?** The access token is short-lived and refreshes periodically; revocation, removal or account-security changes may end it earlier. Sign in again.

**Does BlissWork support SSO?** Microsoft and Google OIDC-style login implementations exist; the enabled provider and tenant policy depend on the deployment.

**Is billing handled inside BlissWork?** BlissWork shows subscription entitlement state and hands subscription billing actions to an external signed experience; the source-visible subscription page has no plan picker.

**Are screenshots available?** No live screenshots are included; see the [Screenshot checklist](#screenshot-checklist).

**What if the app is unavailable?** Check the network/workspace URL, confirm service status with an administrator, and provide a timestamp and a sanitised request ID.

---

## Glossary

| Term | Meaning |
|---|---|
| Assignee | member or channel receiving a task |
| Captcha | human-verification challenge on account/auth forms |
| Channel | group discussion workspace with membership/moderation roles |
| EdDSA | public-key signature scheme used for Ed25519 JWTs |
| JWT / JWKS | signed JSON credential used for authentication / the public key set used to verify its signatures |
| MFA / TOTP | additional authentication factor after credentials / time-based one-time authenticator code |
| Org / organisation, OrgId | workspace/tenant containing users and resources; its canonical identifier |
| RBAC | role-based access control |
| Sticky task | Electron window pinned to the desktop for an assigned task |
| WebSocket | persistent bidirectional realtime connection |
| Caddy | public reverse proxy and route gateway |
| Kafka; NATS/JetStream | event transport bus; cross-region event transport and persistence |
| Outbox / transactional outbox | database pattern that records events atomically alongside the business change |
| Service parity | behavioural/contract compatibility between legacy and Rust implementations |
