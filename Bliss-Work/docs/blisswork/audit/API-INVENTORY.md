# BlissWork API Inventory

**Purpose:** Record the API categories and route evidence without inventing payload contracts.

| Method/class | Prefix/domain | Source | Authentication | Verification |
|---|---|---|---|---|
| REST | auth/account/MFA/org | `services/auth-svc/app/routes`, `rust-services/auth-svc/src/routes` | JWT/session/OIDC callback | Source-visible, live unverified |
| REST | admin | `services/auth-svc/app/admin`, auth Rust admin routes | Operator/admin authorization | Source-visible, live unverified |
| REST | task/read/write/transitions | `services/task-svc/app/routes`, `rust-services/task-svc/src` | Member JWT, resource authorization | Source-visible, integration unverified |
| REST | messaging/mail/channels | `services/messaging-svc/internal/api`, Rust messaging APIs | Member JWT, conversation/channel membership | Source-visible, live unverified |
| REST | notifications | notification legacy/Rust services | Member JWT | Source-visible, live unverified |
| REST | integrations | integrations legacy/Rust services | Member JWT/provider signatures | Source-visible, live unverified |
| REST | telemetry/activity | telemetry legacy/Rust services | Member/admin authorization | Source-visible, live unverified |
| REST | billing | billing legacy/Rust services | Member/operator/provider signature | Source-visible, provider unverified |
| REST | sticky | sticky legacy/Rust services | Member JWT/task state | Source-visible, live unverified |
| REST | GraphQL | `services/graph-gw/src` | Delegated authenticated read documents | Optional; live unverified |
| WebSocket | `/ws` | legacy/Rust ws-gateway | Query-string short-lived token | Source-visible; log/redaction unverified |
| Internal | `/internal/*` | service routes/shared middleware | Internal service auth | Public edge must block |
| Webhook | providers | integration/billing routes | Provider signature/secret | Source-visible; replay tests unverified |
| Health | per service | service `/health`, readiness/routes | Public/private by deployment | Source-visible |

## Frontend mismatch risk

Frontend API clients must be compared with the deployed Rust/legacy route set. The repository's migration configuration, Caddy prefix and Docker Compose image selection determine which implementation receives traffic.

## Payload policy

Do not generate a payload catalog from route names alone. Request/response schemas must come from Pydantic/FastAPI, Axum/Rust, Go handlers or shared TypeScript contracts and remain deployment-specific.

