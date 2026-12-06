# Phase 0/1 image: strazh-bench + FFmpeg.
#
# The production image will link libav* directly and will not need the ffmpeg
# CLI, but the benchmark intentionally uses the same rawvideo pipe as Frigate
# so the comparison is fair.

FROM rust:1.96-bookworm AS build

WORKDIR /src
COPY Cargo.toml rust-toolchain.toml ./
COPY crates ./crates
RUN cargo build --release --bin strazh-bench

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=build /src/target/release/strazh-bench /usr/local/bin/strazh-bench

ENTRYPOINT ["strazh-bench"]
CMD ["--help"]
