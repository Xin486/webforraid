FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends lvm2 thin-provisioning-tools util-linux kmod && rm -rf /var/lib/apt/lists/*

FROM rust:alpine AS build
RUN apk add --no-cache musl-dev
COPY --from=runtime / /runtime/
RUN tar -C /runtime -czf /runtime.tgz .
WORKDIR /src
COPY Cargo.toml index.html ./
COPY src ./src
ENV RAIDWEB_ARCHIVE=/runtime.tgz
ENV RUSTFLAGS="-C target-feature=+crt-static"
RUN cargo test --release && cargo build --release && strip target/release/raidweb && target/release/raidweb --version

FROM scratch
COPY --from=build /src/target/release/raidweb /raidweb
