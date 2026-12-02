# Technical Architecture

**Purpose:** Document the repository's current application architecture.

**Scope:** Frontend, backend, data stores, event infrastructure, desktop and deployment boundaries.

## Technology summary

| Area | Current implementation |
|---|---|
| Frontend | React 19, TypeScript, Vite 6, React Router, TanStack Query, Tailwind/UI workspace |
| Shared app | `packages/app`, `packages/shared`, `packages/ui` |
| Web | `apps/web` |
| Desktop | Electron 42.11.18 in `apps/desktop`, with shared application code |
| Mobile | Expo/React Native in `apps/mobile` |
| Legacy services | Python/FastAPI, Go |
| Replacement services | Rust; migration parity is in progress |
| Database | PostgreSQL 17 |
| Cache/rate limiting | Redis 7.4 |
| Events | Kafka plus cross-region NATS/JetStream bridge |
| Realtime | Go/Rust WebSocket gateway, LiveKit/coturn for calls |
| Edge proxy | Caddy; Docker Compose/Caddy deployment |
| Observability | Prometheus, Grafana, Loki and Tempo |

## Overall architecture

```mermaid
flowchart TB
    W[Browser] --> C[Caddy]
    D[Electron] --> C
    M[Mobile] --> C
    C --> AUTH[auth-svc]
    C --> TASK[task-svc]
    C --> MSG[messaging-svc]
    C --> NOTIF[notification-svc]
    C --> INT[integrations-svc]
    C --> TEL[telemetry-svc]
    C --> BILL[billing-svc]
    C --> STICKY[sticky-svc]
    C --> WS[ws-gateway]
    C --> GRAPH[GraphQL gateway]
    AUTH --> PG[(PostgreSQL)]
    TASK --> PG
    MSG --> PG
    NOTIF --> PG
    INT --> PG
    TEL --> PG
    BILL --> PG
    STICKY --> PG
    TASK --> K[Kafka]
    MSG --> K
    AUTH --> K
    K --> NOTIF
    K --> STICKY
    K --> TEL
    MSG --> R[(Redis)]
    WS --> R
```

## Frontend architecture

- `packages/app/src/App.tsx` owns route declarations.
- Signed-out routes are eager; authenticated routes use lazy loading and route error boundaries.
- Web mounts with `BrowserRouter`; desktop uses `HashRouter`.
- `SessionBootstrap`, `RequireAuth`, theme/language providers, React Query and platform configuration wrap the application.
- API bases and runtime configuration are declared in platform-specific entry code.

## Backend architecture

Each service verifies EdDSA JWT/JWKS instead of trusting user-provided organization headers. Writing services use PostgreSQL and transactional outbox/event delivery patterns. Legacy Python/Go implementations coexist with Rust replacements; deployment routing must be checked against Docker Compose and migration configuration.

## Data-flow boundary

```mermaid
sequenceDiagram
    participant UI
    participant Edge
    participant Service
    participant DB
    participant Bus
    UI->>Edge: HTTP request or WebSocket
    Edge->>Service: Authenticated route
    Service->>Service: Validate JWT, role and org
    Service->>DB: Transactional read/write
    Service->>Bus: Outbox event
    Bus-->>Service: Consumers/processors
    Service-->>UI: Response
```

## Diagram limitations

Exact live service selection and cross-region topology require deployment inspection. Python/Go and Rust service replacement sets must not be assumed equivalent until parity tests run.

## Related documents

[Backend](04-BACKEND-AND-MICROSERVICES.md), [database](05-DATABASE-AND-DATA-FLOW.md), [deployment](11-DEPLOYMENT-AND-INFRASTRUCTURE.md).

