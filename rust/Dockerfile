# syntax=docker/dockerfile:1
# Build from the rust/ directory:  docker build -t qr-ce -f Dockerfile .

FROM rust:1.97-slim-bookworm AS build
WORKDIR /src
# sqlite is bundled (libsqlite3-sys "bundled"), which needs a C compiler.
RUN apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config \
    && rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --release -p qr-ce

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 qr \
    && useradd --system --uid 10001 --gid 10001 --home-dir /app --shell /usr/sbin/nologin qr \
    && mkdir -p /app /data && chown 10001:10001 /data
WORKDIR /app
COPY --from=build /src/target/release/qr-ce /usr/local/bin/qr-ce
COPY qr-ce/assets /app/assets

ENV BIND_ADDR=0.0.0.0:8080 \
    DATA_DIR=/data \
    DATABASE_URL=sqlite:///data/qrcode.db \
    ASSET_DIR=/app/assets

USER qr
VOLUME /data
EXPOSE 8080
ENTRYPOINT ["qr-ce"]
