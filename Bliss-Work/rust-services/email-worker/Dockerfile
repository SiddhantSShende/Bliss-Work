# Build from the repository root:
#   docker build -f rust-services/email-worker/Dockerfile -t email-worker-rust:dev .
# SMTP: `smtp-lettre` (lettre 0.11, owner-approved Q-LETTRE 2026-11-25) is a DEFAULT feature in Cargo.toml AND is passed
# explicitly below. A build without it compiles but REFUSES TO START (`mail::build_transport`), so the flag is repeated here
# on purpose: dropping it from the default set must not silently produce an image that cannot send mail.
FROM rust:trixie@sha256:0b0ea86881537b3f645aace7e8e39556289f8787db057317c8d4978548213b9e AS build
ARG CARGO_BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_TERM_COLOR=never
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY rust-services/ ./
COPY services/email-worker/migrations /migrations
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p email-worker --features smtp-lettre \
 && install -D target/release/email-worker /out/email-worker

FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libsasl2-2 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --create-home --home-dir /home/app app \
 && mkdir -p /app /migrations && chown app:app /app /migrations
WORKDIR /app
COPY --chown=app:app --from=build /out/email-worker /app/email-worker
COPY --chown=app:app services/email-worker/migrations /migrations
USER app
# No port: a Kafka consumer. Liveness is file heartbeats (legacy `python -m app.healthcheck`).
HEALTHCHECK --interval=30s --timeout=5s --start-period=90s --retries=3 \
  CMD ["/app/email-worker", "healthcheck"]
ENTRYPOINT ["/app/email-worker"]
