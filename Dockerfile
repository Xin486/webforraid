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
RUN triple="$(rustc -vV | sed -n 's/^host: //p')" && \
    cargo test --release --target "$triple" && cargo build --release --target "$triple" && \
    cp "target/$triple/release/raidweb" /raidweb && strip /raidweb && /raidweb --version

FROM scratch
COPY --from=build /raidweb /raidweb
