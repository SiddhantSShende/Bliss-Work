# STATUS: written without a compiler or a build; never built or run. billing-svc is not a workspace member yet.
# Build from the repository root (the Rust workspace and the legacy migrations are both needed):
#   docker build -f rust-services/billing-svc/Dockerfile -t billing-svc-rust:dev .
FROM rust:trixie@sha256:0b0ea86881537b3f645aace7e8e39556289f8787db057317c8d4978548213b9e AS build
ARG CARGO_BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_TERM_COLOR=never
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY rust-services/ ./
COPY services/billing-svc/migrations /migrations
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p billing-svc \
 && install -D target/release/billing-svc /out/billing-svc

FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libsasl2-2 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --no-create-home --home-dir /tmp app \
 && mkdir -p /app /migrations && chown app:app /app /migrations
WORKDIR /app
COPY --chown=app:app --from=build /out/billing-svc /app/billing-svc
COPY --chown=app:app services/billing-svc/migrations /migrations
USER app
EXPOSE 8010
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD ["/app/billing-svc", "healthcheck"]
ENTRYPOINT ["/app/billing-svc"]
