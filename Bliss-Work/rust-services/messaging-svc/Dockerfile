# STATUS: written without a build; never built. Modelled on task-svc/Dockerfile.
FROM rust:trixie@sha256:0b0ea86881537b3f645aace7e8e39556289f8787db057317c8d4978548213b9e AS build
ARG CARGO_BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_TERM_COLOR=never
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY rust-services/ ./
COPY services/messaging-svc/migrations /migrations
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p messaging-svc \
 && install -D target/release/messaging-svc /out/messaging-svc \
 && install -D target/release/prune-event-tables /out/prune-event-tables \
 && install -D target/release/gc-attachments /out/gc-attachments \
 && install -D target/release/redrive-dead-letters /out/redrive-dead-letters \
 && install -D target/release/backfill-threads /out/backfill-threads

FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libsasl2-2 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --no-create-home --home-dir /tmp app \
 && mkdir -p /app /migrations /var/lib/blisswork/media \
 && chown -R app:app /app /migrations /var/lib/blisswork
WORKDIR /app
COPY --chown=app:app --from=build /out/messaging-svc /app/messaging-svc
COPY --chown=app:app --from=build /out/prune-event-tables /app/prune-event-tables
COPY --chown=app:app --from=build /out/gc-attachments /app/gc-attachments
COPY --chown=app:app --from=build /out/redrive-dead-letters /app/redrive-dead-letters
COPY --chown=app:app --from=build /out/backfill-threads /app/backfill-threads
COPY --chown=app:app services/messaging-svc/migrations /migrations
VOLUME ["/var/lib/blisswork/media"]
USER app
EXPOSE 8004
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD ["/app/messaging-svc", "healthcheck"]
ENTRYPOINT ["/app/messaging-svc"]
