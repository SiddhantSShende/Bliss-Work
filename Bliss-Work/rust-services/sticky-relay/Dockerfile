# syntax=docker/dockerfile:1

# sticky-relay (Rust): the delivery watchdog. Sweeps sticky-svc for pins nobody confirmed
# receiving and publishes `sticky.refresh` nudges to Kafka (`task.events.v1`). Same contract,
# same environment variables, same metrics and log lines as services/sticky-relay (Go).
#
# BUILD CONTEXT IS THE PROJECT ROOT (Bliss-Work/), like every other service image:
#
#     docker build -f rust-services/sticky-relay/Dockerfile -t bliss/sticky-relay-rust:dev .
#
# The context filter is rust-services/sticky-relay/Dockerfile.dockerignore (an allow-list).
#
# No secrets are baked in: STICKY_INTERNAL_TOKEN and any KAFKA_SASL_* come from the environment.
# Runtime isolation (read-only rootfs, dropped capabilities, cpu/memory limits, the internal
# network) is declared in compose, not here. NOTE the compose healthcheck: the Go image's
# `wget` is not in this image, use `/app/sticky-relay healthcheck` (see deploy/).

# ---- build ------------------------------------------------------------------
# Same pinned toolchain base as docker/toolchain.Dockerfile (rustc 1.100.0, Debian trixie).
FROM rust:trixie@sha256:0b0ea86881537b3f645aace7e8e39556289f8787db057317c8d4978548213b9e AS build
ARG CARGO_BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_TERM_COLOR=never
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY rust-services/ ./
# --locked: the build must use exactly the committed Cargo.lock.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p sticky-relay \
 && install -D target/release/sticky-relay /out/sticky-relay

# ---- runtime ----------------------------------------------------------------
# Debian trixie slim, pinned by digest. ca-certificates is the trust store for TLS and
# libsasl2-2 provides the dynamic Cyrus SASL implementation for SASL_PLAINTEXT/SASL_SSL.
FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libsasl2-2 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --no-create-home --home-dir /tmp app \
 && mkdir -p /app && chown app:app /app
WORKDIR /app
COPY --chown=app:app --from=build /out/sticky-relay /app/sticky-relay
USER app

# Metrics and health only: this service serves no application traffic and is not published to
# the host or the edge.
EXPOSE 8010

# Liveness only: there is nothing for a sweeper to be "ready" for.
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["/app/sticky-relay", "healthcheck"]

ENTRYPOINT ["/app/sticky-relay"]
