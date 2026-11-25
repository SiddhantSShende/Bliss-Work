# syntax=docker/dockerfile:1

# Global (pre-FROM) so it can select the final stage's base; see the `final` section.
ARG RUNTIME_BASE=libreoffice

# Office Document Sandbox (Rust). Converts untrusted DOC/DOCX/XLS/XLSX/PPT/PPTX bytes
# into a preview artifact (PDF, or a JSON of sheet cell text) with LibreOffice
# headless. It is the ONLY place in BlissWork that opens an Office file. Same
# contract, same sandbox, same LibreOffice as services/doc-converter (Python).
#
# BUILD CONTEXT IS THE PROJECT ROOT (Bliss-Work/), like every other service image.
# It needs the Rust workspace and the shared, pre-seeded LibreOffice profile
# (services/doc-converter/profile-template - one copy, not two):
#
#     docker build -f rust-services/doc-converter/Dockerfile -t bliss/doc-converter-rust:dev .
#
# The context filter is rust-services/doc-converter/Dockerfile.dockerignore (an
# allow-list), not the root .dockerignore, which excludes **/bin, docs/ and *.md.
#
# Runtime isolation (internal-only network, read-only rootfs, tmpfs /tmp, no
# env_file, no secrets, dropped capabilities, cpu/memory/pids limits) is declared in
# the compose file, not here. NOTE the compose healthcheck: the Python image's
# `python -c ...` does not exist here - use `/app/doc-converter healthcheck`.

# ---- build ------------------------------------------------------------------
# Same pinned toolchain base as docker/toolchain.Dockerfile (rustc 1.100.0, Debian trixie).
FROM rust:trixie@sha256:0b0ea86881537b3f645aace7e8e39556289f8787db057317c8d4978548213b9e AS build
ENV CARGO_BUILD_JOBS=6 CARGO_TERM_COLOR=never
WORKDIR /src
COPY rust-services/ ./
# --locked: the build must use exactly the committed Cargo.lock.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p doc-converter \
 && install -D target/release/doc-converter /out/doc-converter

# ---- LibreOffice runtime ------------------------------------------------------
# Debian trixie slim, pinned by digest. --no-install-recommends keeps the JRE (and
# with it every Java-based feature) out of the image. Fonts are the metric-compatible
# set so layout matches Word. Package versions float within trixie's security
# updates; see the migration report for the LibreOffice version comparison.
FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2 AS libreoffice
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      libreoffice-writer-nogui libreoffice-calc-nogui libreoffice-impress-nogui \
      fonts-liberation fonts-dejavu-core fonts-crosextra-carlito fonts-crosextra-caladea \
 && rm -rf /var/lib/apt/lists/*
RUN useradd --system --uid 10001 --user-group --no-create-home --home-dir /tmp appuser
WORKDIR /app

# ---- final ------------------------------------------------------------------
# RUNTIME_BASE exists for ONE purpose: the parity experiment. Building with
# --build-arg RUNTIME_BASE=<the legacy image> puts the Rust binary on the EXACT
# LibreOffice build the Python service runs, so a PDF difference can only come from
# the port, never from package drift. Production images use the default.
FROM ${RUNTIME_BASE} AS runtime

# Pre-seeded LibreOffice profile (macros, Java and link updates disabled). It is
# copied into a fresh per-job profile; the image copy is read-only at runtime.
COPY services/doc-converter/profile-template /opt/profile-template
COPY --from=build /out/doc-converter /app/doc-converter

USER appuser
EXPOSE 9000
HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
  CMD ["/app/doc-converter", "healthcheck"]

CMD ["/app/doc-converter"]
