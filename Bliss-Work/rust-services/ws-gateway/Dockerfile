FROM rust:trixie@sha256:0b0ea86881537b3f645aace7e8e39556289f8787db057317c8d4978548213b9e AS build
ARG CARGO_BUILD_JOBS=3
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_TERM_COLOR=never
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY rust-services/ ./
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p ws-gateway --bin ws-gateway --bin delivery-svc --bin outbox-redrive \
 && install -D target/release/ws-gateway /out/ws-gateway \
 && install -D target/release/outbox-redrive /out/outbox-redrive \
 && install -D target/release/delivery-svc /out/delivery-svc

FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libsasl2-2 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --no-create-home --home-dir /tmp app
WORKDIR /app
COPY --chown=app:app --from=build /out/ws-gateway /app/ws-gateway
COPY --chown=app:app --from=build /out/outbox-redrive /app/outbox-redrive
COPY --chown=app:app --from=build /out/delivery-svc /app/delivery-svc
USER app
ENTRYPOINT ["/app/ws-gateway"]
