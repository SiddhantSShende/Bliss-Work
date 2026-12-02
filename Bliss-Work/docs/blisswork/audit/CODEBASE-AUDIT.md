# BlissWork Codebase Audit

**Audit date:** 2026-12-01  
**Branch:** `Prod-Sid`  
**HEAD:** `59570c3c`

## Repository structure

Inspected frontend, shared packages, desktop/mobile applications, legacy Python/Go services, Rust replacements, migrations, infrastructure, CI and existing documentation. The repository is not a small monolith; it contains multiple clients and service families.

## Architecture discovered

- React 19/Vite 6 shared web application
- TypeScript Electron 42 desktop client
- Expo/React Native mobile client
- Python/FastAPI, Go and Rust service implementations
- PostgreSQL 17, Redis 7.4, Kafka 3.9, NATS JetStream
- Caddy edge, Docker Compose, Jenkins, Prometheus/Grafana/Loki/Tempo

## Service count

The source-visible catalog contains auth, task, messaging, notification, integration, telemetry, billing, sticky, sticky-relay, ws-gateway, graph-gw, region-bridge, doc-converter and email-worker components. Legacy/Rust implementations overlap for several core services.

## Languages

TypeScript/JavaScript, Python, Go, Rust, SQL and shell/Make/YAML configuration.

## Database

PostgreSQL with service migrations and a PostgreSQL-specific test inventory. Redis is used for realtime/cache/rate-limit concerns.

## Desktop

Electron main/preload/renderer architecture, ASAR packaging, IPC modules, sticky task/chat windows, call/meeting windows and release packaging.

## Quality status

Static source coverage is substantial, but local `tsc`, `vitest`, `jest` and `cargo` executables were unavailable. Live UI, database, provider and deployed edge validation remain not verified.

## Existing evidence

The repository already contains detailed frontend, backend, database, security, desktop and testing audit reports under [BLISSWORK_TECHNICAL_AUDIT](../../../BLISSWORK_TECHNICAL_AUDIT/).

