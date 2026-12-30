# ── Build stage ───────────────────────────────────────────────────────────
FROM golang:1.26-alpine@sha256:4d2cf55d41880773be5cf6ad35fbdd53d3555d44e476a7892594482eac973bbe AS build
WORKDIR /src

# ── BUILD CONTEXT IS THE REPOSITORY ROOT, not services/notification-svc ─────
# go.mod points its github.com/task-board/shared-kafkaauth and
# github.com/task-board/shared-jwtauth requirements at the sibling modules
# services/shared/kafkaauth (the Kafka SASL/TLS config also used by
# messaging-svc and ws-gateway) and services/shared/jwtauth via
# `replace ... => ../shared/X` directives, so the build needs both
# directories too:
#
#     docker build -f services/notification-svc/Dockerfile .
#
# .dockerignore at the repo root keeps that context to roughly source size.

# Cache dependencies: manifests first, so this layer is reused until a
# dependency actually changes.
COPY services/notification-svc/go.mod services/notification-svc/go.sum services/notification-svc/
COPY services/shared/kafkaauth/go.mod services/shared/kafkaauth/
COPY services/shared/workermetrics/go.mod services/shared/workermetrics/
COPY services/shared/authzver/go.mod services/shared/authzver/
COPY services/shared/jwtauth/go.mod services/shared/jwtauth/
WORKDIR /src/services/notification-svc
RUN go mod download

# Build.
WORKDIR /src
COPY services/notification-svc services/notification-svc
COPY services/shared/kafkaauth services/shared/kafkaauth
COPY services/shared/workermetrics services/shared/workermetrics
COPY services/shared/authzver services/shared/authzver
COPY services/shared/jwtauth services/shared/jwtauth
WORKDIR /src/services/notification-svc

RUN CGO_ENABLED=0 GOOS=linux go build -trimpath -ldflags="-s -w" \
    -o /out/notification-svc ./cmd/server
# Event-table retention, run as a cron/one-shot. notification.events.v1 is the
# highest-fan-out topic in the product — one outbox row per notification per
# recipient — so this table grew fastest and had no bound at all.
RUN CGO_ENABLED=0 GOOS=linux go build -trimpath -ldflags="-s -w" \
    -o /out/prune-event-tables ./cmd/prune-event-tables

# ── Runtime stage ─────────────────────────────────────────────────────────
FROM alpine:3.20@sha256:d9e853e87e55526f6b2917df91a2115c36dd7c696a35be12163d44e6e2a4b6bc
RUN apk add --no-cache wget ca-certificates

# Unprivileged runtime user/group.
# /app is created and owned by `app` here. The binaries are copied WITHOUT --chown, so they
# stay root-owned, mode 0755 (executable, not writable by the runtime user — the process never
# writes under /app). That also avoids a trailing `RUN chown -R /app`, which would store a
# second full copy of every binary in its own layer (82 MB of dead weight in messaging-svc).
RUN adduser -D -u 10001 app && mkdir -p /app && chown app:app /app

WORKDIR /app
COPY --from=build /out/notification-svc /app/notification-svc
COPY --from=build /out/prune-event-tables /app/prune-event-tables

USER app

EXPOSE 8003

# Readiness probe — wget is already installed in the runtime layer.
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD wget -q -O /dev/null http://localhost:8003/readyz || exit 1

ENTRYPOINT ["/app/notification-svc"]
