# syntax=docker/dockerfile:1
#
# The pinned Rust build/test toolchain for rust-services. Nothing is installed on
# the host: every cargo invocation (local dev via tools/dev/cargo.sh, and CI) runs
# inside this image.
#
#   docker build -f rust-services/docker/toolchain.Dockerfile -t bliss-rust-toolchain:1.100.0 rust-services/docker
#
# The base is pinned by digest (rust:trixie resolving to rustc 1.100.0,
# 2026-11-09, Debian 13.7). The runtime images are Debian trixie too, so the glibc
# a binary is linked against here is the glibc it meets there.
FROM rust:trixie@sha256:0b0ea86881537b3f645aace7e8e39556289f8787db057317c8d4978548213b9e

ENV DEBIAN_FRONTEND=noninteractive

# cmake / libssl / libsasl2 / libzstd: librdkafka (rdkafka-sys) with SASL_SSL, the
# transport the existing services/shared/kafkaauth packages configure.
# clang + mold are not installed: the default linker is enough and keeps the image
# smaller and the builds reproducible.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev \
      ca-certificates curl git \
 && rm -rf /var/lib/apt/lists/* \
 && rustup component add rustfmt clippy

# Dependency policy / advisory tooling. --locked so the tool's own dependency tree
# is the one its authors tested. Capped parallelism: this build can share a host
# with running services.
ENV CARGO_BUILD_JOBS=6
RUN cargo install --locked cargo-deny cargo-audit \
 && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

# Cargo's home is a bind-mounted cache at run time (see tools/dev/cargo.sh); the
# toolchain itself stays in /usr/local/{cargo,rustup}. The container runs as the
# caller's uid, which has no passwd entry, so HOME must be a writable path.
ENV HOME=/tmp CARGO_HOME=/cargo RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH
WORKDIR /work

# Default to non-root for anyone who runs this image directly (without
# tools/dev/cargo.sh's `--user $(id -u):$(id -g)`). `docker run --user` always
# overrides a Dockerfile USER, so this changes nothing for the documented
# wrapper-script path and only raises the default for ad-hoc invocations.
USER 1000:1000
