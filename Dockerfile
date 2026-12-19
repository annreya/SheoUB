# syntax=docker/dockerfile:1

FROM rust:1-slim-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake pkg-config ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY . .
RUN cargo build --release --bin sheo

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin sheo \
    && mkdir -p /data && chown sheo:sheo /data

COPY --from=builder /src/target/release/sheo /usr/local/bin/sheo

USER sheo
ENV SHEO_DATA_DIR=/data
VOLUME ["/data"]

ENTRYPOINT ["sheo"]
CMD ["run"]
