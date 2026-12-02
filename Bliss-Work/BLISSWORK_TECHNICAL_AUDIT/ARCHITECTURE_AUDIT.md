# Architecture audit

## Implemented architecture map

```text
Browser -> Caddy TLS/WAF/compression -> nginx static web shell
       -> /api/auth, tasks, notifications, messaging, integrations,
          telemetry, sticky, billing -> service family
       -> /ws -> ws-gateway -> Kafka/Redis/service fan-out
       -> /graphql -> graph-gw -> REST service reads
       -> /livekit -> LiveKit host-networked SFU

Web / Electron / Expo mobile
  -> shared @taskboard/app + @taskboard/shared + @taskboard/ui
  -> auth/session APIs, REST APIs, GraphQL reads, WebSocket, LiveKit

Services -> PostgreSQL (multiple service schemas/databases), Redis, Kafka,
           object/media storage, email providers, Razorpay/AEIV, Microsoft/integrations

Jenkins -> immutable container images -> compose deployment -> Caddy/nginx
Prometheus/Grafana/Loki/Tempo <- service metrics/logs/traces
```

## Applications and modules found

- `apps/web`: Vite React browser entry; `createRoot`; browser router.
- `apps/desktop`: Electron 42 main/preload/renderer, electron-builder packaging, protocol `taskboard`, auto-updater dependency.
- `apps/mobile`: Expo 57 / React Native 0.86 with LiveKit, notifications, keychain, navigation and shared application packages.
- `packages/app`: shared React routes/features/state; `packages/ui`: design system; `packages/shared`: schemas/types/API contracts.
- `services/graph-gw`: GraphQL Yoga read-composition gateway with DataLoader and OpenTelemetry.
- Python services: auth, billing, integrations, notification, task, telemetry, sticky, doc-converter, email-worker.
- Go services: messaging, notification, region-bridge, sticky-relay, sticky, WebSocket gateway and shared packages.
- Rust services: auth, billing, messaging, task, telemetry, notification, integrations, sticky, sticky-relay, doc-converter, email-worker and WebSocket gateway, plus shared crates.

## Main architectural risks

| ID | Severity | Finding and evidence |
|---|---|---|
| ARCH-01 | High | Parallel Python/Go/Rust service families are present. Migration documents and compose files indicate gradual Rust replacement, so service selection, schema parity, and rollback must be validated per service. |
| ARCH-02 | High | Multiple edge configurations (`Caddyfile`, `.internal`, `.waf`) are maintained. The `.internal` file documents a distinct shared-proxy topology; configuration selection is deployment-sensitive and was not executed. |
| ARCH-03 | Medium | The edge routes many independent prefixes and a GraphQL gateway while WebSockets and LiveKit use separate protocols. This is powerful but creates path, auth, CORS, timeout, and observability consistency risk. |
| ARCH-04 | Medium | `apps/desktop/out` and other generated artifacts are present in the checkout. Their relationship to source builds and release artifacts needs a repository policy and CI verification. |
| ARCH-05 | Medium | The web app treats GraphQL, sticky, integrations, and billing as optional at build time (`apps/web/src/main.tsx:63-80`), allowing a bundle to build while functional surfaces remain unavailable. |

## Data flows

Authentication is cookie/JWT based with refresh-token families, JWKS/key rotation support, Redis rate limiting, and per-service authorization. Billing uses signed provider events, handover tokens, transaction-backed state and reconciliation code. Messaging uses HTTP plus WebSocket fan-out and media/attachment paths. Background execution is split among Kafka/outbox consumers, scheduled jobs, reconciliation, email, and sweeper processes.

## Validation status

Static architecture inventory is substantially complete. Service-to-service sequence correctness, actual compose topology, database connectivity, Kafka delivery, Redis behavior, and runtime failover remain unverified because the local toolchain and deployment were unavailable.
