# Feature Traceability Matrix

**Purpose:** Link major features to frontend, backend, database, authorization, tests and docs.

| Feature | Frontend route/component | Backend endpoint/service | Database model | Permission | Tests | Docs/status |
|---|---|---|---|---|---|---|
| Login/MFA | `/login`, `/mfa-challenge`, Login/MfaChallenge | auth-svc auth/MFA routes | user/session/MFA | signed-out account | refresh/MFA Python/Rust tests | [Auth](../07-AUTHENTICATION-AND-AUTHORIZATION.md); IMPLEMENTED AND VERIFIED |
| Workspace creation | `/onboarding`, Onboarding | auth-svc org routes | org/membership/user | anonymous policy | onboarding Rust/Python tests | [Features](../03-FEATURES-AND-MODULES.md); IMPLEMENTED AND VERIFIED |
| Invitations | `/invite`, `/app/invite`, InviteAccept/InvitePage | auth-svc invites | invitation/membership | admin/recipient token | invite tests | [Admin](../15-ADMINISTRATOR-GUIDE.md); PARTIALLY IMPLEMENTED |
| Organization switch/leave | `/app/org`, Org/OrgSwitcher | auth-svc org lifecycle | org/membership/session | member/admin | org lifecycle tests | [Features](../03-FEATURES-AND-MODULES.md); IMPLEMENTED AND VERIFIED |
| Direct chat | `/app/chats`, Chats/DMView | messaging-svc chat APIs | conversation/message/participant | conversation member | messaging tests | [User manual](../14-USER-MANUAL.md); IMPLEMENTED AND VERIFIED |
| Channel | `/app/channels/:id`, ChannelView | messaging-svc channel/moderation | channel/member/message | channel owner/admin/member | moderation Go/Rust tests | [Features](../03-FEATURES-AND-MODULES.md); PARTIALLY IMPLEMENTED |
| Mail | `/app/mail/*`, MailLayout/Compose/Detail | messaging-svc mail APIs | mail/message/draft/attachment | mailbox owner/recipient | mail tests | [User manual](../14-USER-MANUAL.md); IMPLEMENTED AND VERIFIED |
| Task | `/app/tasks/:view`, Tasks/CreateTaskDialog | task-svc tasks/transitions/participants | task/assignee/event | allocator/assignee | task Python/Rust/PostgreSQL tests | [Database](../05-DATABASE-AND-DATA-FLOW.md); IMPLEMENTED AND VERIFIED |
| Project | `/app/tasks/projects/:id`, ProjectWorkspace | task-svc project routes | project/channel/task | project/channel policy | project tests | [Features](../03-FEATURES-AND-MODULES.md); IMPLEMENTED AND VERIFIED |
| Meeting/call | `/app/meetings/*`, `/call/:id`, Meeting/CallRoom | messaging-svc calls/livekit/ws-gateway | call/participant/event | invite/authorized participant | meeting/call tests | [Desktop](../08-DESKTOP-APPLICATION.md); PARTIALLY IMPLEMENTED |
| Desktop pin | Electron sticky windows | sticky-svc/sticky-relay/task events | pin/task/event | assignee/task state | desktop/sticky tests | [Desktop](../08-DESKTOP-APPLICATION.md); PARTIALLY IMPLEMENTED |
| Notification | top-bar NotificationsPanel | notification-svc | notification/inbox/event | recipient | notification tests | [API](../06-API-REFERENCE.md); IMPLEMENTED AND VERIFIED |
| Activity/export | `/app/analytics`, activity routes | telemetry-svc | activity/session/timeline/rollup | self/admin/org policy | telemetry tests | [Database](../05-DATABASE-AND-DATA-FLOW.md); PARTIALLY IMPLEMENTED |
| Billing/donation | `/app/settings/billing`, Subscription | billing-svc/provider handover | package/purchase/donation/event | owner/operator/provider signature | billing Python/Rust/PostgreSQL tests | [Integrations](../10-INTEGRATIONS.md); PARTIALLY IMPLEMENTED |
| External integration | Settings/Hub/integration UI | integrations-svc | connection/mention/provider event | workspace member/provider scope | integration tests | [Integrations](../10-INTEGRATIONS.md); IMPLEMENTED BUT NOT VERIFIED |
| Member admin | `/app/members/:id`, MemberDetail | auth-svc members/admin | membership/session/audit | org admin/self | authz/member tests | [Admin](../15-ADMINISTRATOR-GUIDE.md); PARTIALLY IMPLEMENTED |

Status names follow the requested matrix and are intentionally conservative.

