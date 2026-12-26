# syntax=docker/dockerfile:1
# BTB API (Rust): the public agent API, long-lived with its data warm in memory. Built for Flux.
# Build from api-rs/:  docker build -t btb-api api-rs
# Run:                 docker run -p 8080:8080 btb-api
# Starts without any secrets. Optional env: PORT, CONVEX_URL, OLD_SITE_COPY (off ends the copy for the old site), DATABASE_URL, BTB_DATA_DIR and the bundled BTB_ENV_1..n (src/main.rs).

FROM rust:1.100-slim-bookworm AS build
WORKDIR /src

# Fast linker (lld via clang): cuts final release link from ~25s to ~2s on both amd64 and arm64.
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y --no-install-recommends clang lld

# Pins the exact release (1.100.1); skips download if the base image already matches.
COPY rust-toolchain.toml ./
RUN ch="$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)" \
 && (rustc --version | grep -q " $ch " || rustup toolchain install --profile minimal "$ch")

# Keep RUSTFLAGS identical across dependency pre-build and final build so Cargo reuses every compiled crate.
ENV RUSTFLAGS="-C linker=clang -C link-arg=-fuse-ld=lld"

# 1. Dependency layer: cached until Cargo.toml or Cargo.lock changes (~300 crates compiled once).
COPY Cargo.toml Cargo.lock* ./
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    mkdir -p src && printf 'fn main() {}\n' > src/main.rs \
 && (cargo build --release --locked || cargo build --release) \
 && rm -rf src target/release/btb-api target/release/btb-api.d target/release/build/btb-api target/release/deps/btb_api* target/release/.fingerprint/btb-api-*

# 2. Application layer: only btb-api itself compiles when src/, data/, or assets/ change.
# Any compiler warning fails the image build, so the code stays warning-free.
ENV CARGO_BUILD_WARNINGS=deny
COPY src ./src
# The protocol registry and PSX seed data, compiled into the binary.
COPY data ./data
# The BTB logo and 3D WebP assets, compiled into the binary.
COPY assets ./assets
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    touch src/main.rs \
 && (cargo build --release --locked || cargo build --release)

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 btb
COPY --from=build /src/target/release/btb-api /usr/local/bin/btb-api
USER btb
ENV PORT=8080
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=15s --start-period=60s --retries=5 CMD curl -fsS http://localhost:${PORT}/health || exit 1
CMD ["btb-api"]
