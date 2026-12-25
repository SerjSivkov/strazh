# syntax=docker/dockerfile:1

# Production image for Strazh.
#
# Build (amd64 recommended):
#   docker build -f docker/Dockerfile -t strazh/strazh:dev .
#
# The binary uses runtime-linking for OpenVINO and ONNX Runtime, so the
# runtime stage only needs their shared libraries (installed from PyPI wheels)
# plus ffmpeg for capture.

ARG RUST_VERSION=1.96

FROM rust:${RUST_VERSION}-bookworm AS build

ARG STRAZH_FEATURES=openvino,ort-dynamic
ARG CARGO_BUILD_JOBS=2
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY ui ./ui

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --bin strazh --features "${STRAZH_FEATURES}" \
    && cp target/release/strazh /usr/local/bin/strazh

FROM python:3.11-slim-bookworm AS runtime-libs

ARG OPENVINO_VERSION=2025.4.1
ARG ONNXRUNTIME_VERSION=1.24.4

RUN pip install --no-cache-dir \
    "openvino==${OPENVINO_VERSION}" \
    "onnxruntime==${ONNXRUNTIME_VERSION}"

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ffmpeg \
        ca-certificates \
        curl \
        tini \
    && rm -rf /var/lib/apt/lists/*

COPY --from=runtime-libs \
    /usr/local/lib/python3.11/site-packages/openvino/libs/ /opt/openvino/libs/
COPY --from=runtime-libs \
    /usr/local/lib/python3.11/site-packages/onnxruntime/capi/ /opt/onnxruntime/

# runtime-linking looks for unversioned sonames; wheels ship versioned files.
RUN set -eux; \
    cd /opt/openvino/libs; \
    for f in libopenvino_c.so.*; do [ -e "$f" ] && ln -sf "$f" libopenvino_c.so; done; \
    for f in libopenvino.so.*; do [ -e "$f" ] && ln -sf "$f" libopenvino.so; done; \
    for f in libopenvino_ir_frontend.so.*; do [ -e "$f" ] && ln -sf "$f" libopenvino_ir_frontend.so; done; \
    cd /opt/onnxruntime; \
    for f in libonnxruntime.so.*; do [ -e "$f" ] && ln -sf "$f" libonnxruntime.so; done; \
    true

ENV LD_LIBRARY_PATH=/opt/openvino/libs:/opt/onnxruntime

COPY --from=build /usr/local/bin/strazh /usr/local/bin/strazh
COPY docker/entrypoint.sh /usr/local/bin/strazh-entrypoint
# M21.1: drop root privileges. Runtime data lives in /config, /media/frigate
# and /tmp/cache; chown at build time so bind mounts can be owned by 1000:1000.
RUN groupadd --gid 1000 strazh \
    && useradd --uid 1000 --gid 1000 --create-home --home-dir /home/strazh strazh \
    && chmod +x /usr/local/bin/strazh-entrypoint \
    && mkdir -p /config /media/frigate /tmp/cache /home/strazh \
    && chown -R strazh:strazh /config /media/frigate /tmp/cache /home/strazh

USER strazh

VOLUME ["/config", "/media/frigate"]
EXPOSE 5000

HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD curl -fsS http://127.0.0.1:5000/api/version >/dev/null || exit 1

ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/strazh-entrypoint"]
