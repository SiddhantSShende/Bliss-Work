# BlissWork Feature Inventory

**Purpose:** Record the source-visible feature set and verification status.

| Feature | Status | Evidence / limitation |
|---|---|---|
| Login, onboarding, invite, password reset | IMPLEMENTED AND VERIFIED | Source route, API and validation found; live UI not exercised |
| MFA and backup codes | IMPLEMENTED AND VERIFIED | Source/UI/API evidence; provider and runtime not exercised |
| Microsoft SSO | IMPLEMENTED BUT NOT VERIFIED | OAuth/OIDC source exists; tenant callback unverified |
| Google SSO | IMPLEMENTED BUT NOT VERIFIED | OAuth/OIDC source exists; tenant callback unverified |
| Organization switching | IMPLEMENTED AND VERIFIED | Route/store/API evidence; live leave/switch behavior unverified |
| Direct chats | IMPLEMENTED AND VERIFIED | UI/API/WebSocket source evidence |
| Channels | PARTIALLY IMPLEMENTED | UI and moderation APIs exist; complete permissions unverified |
| Mail | IMPLEMENTED AND VERIFIED | UI and messaging mail APIs exist; mail provider unverified |
| Attachments | PARTIALLY IMPLEMENTED | UI/API code exists; storage/security limits unverified |
| Tasks | IMPLEMENTED AND VERIFIED | Full state workflow source exists |
| Projects | IMPLEMENTED AND VERIFIED | UI and project API source exists |
| Scheduled/recurring tasks | IMPLEMENTED AND VERIFIED | UI/backend code exists; worker runtime unverified |
| Task export | IMPLEMENTED BUT NOT VERIFIED | API/UI/export code exists; workbook runtime unverified |
| Meetings | IMPLEMENTED AND VERIFIED | UI/API source exists |
| Live calls | PARTIALLY IMPLEMENTED | UI/call provider code exists; live media unverified |
| Call recording | UNKNOWN | UI/provider references exist; deployment availability unverified |
| Desktop sticky tasks | PARTIALLY IMPLEMENTED | Electron/sticky source exists; packaged runtime unverified |
| Desktop notifications | IMPLEMENTED BUT NOT VERIFIED | Source exists; OS permission behavior unverified |
| Member administration | PARTIALLY IMPLEMENTED | UI/API evidence; cross-role negative tests unverified |
| Activity analytics/export | PARTIALLY IMPLEMENTED | UI/API/export source; deployed data unverified |
| Billing/donations | PARTIALLY IMPLEMENTED | UI/API/webhooks/reconciliation source; provider unverified |
| Slack/Gmail/Teams integrations | IMPLEMENTED BUT NOT VERIFIED | OAuth/API source; provider credentials unverified |
| External mail | IMPLEMENTED BUT NOT VERIFIED | UI/API source; provider deployment unverified |
| Mobile client | PARTIALLY IMPLEMENTED | Native source exists; builds and store distribution unverified |

No feature is marked UI verified because no running UI was inspected.

