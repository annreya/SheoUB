# syntax=docker/dockerfile:1

FROM rust:1-slim-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake pkg-config ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY . .
RUN cargo build --release --bin hetor

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin hetor \
    && mkdir -p /data && chown hetor:hetor /data

COPY --from=builder /src/target/release/hetor /usr/local/bin/hetor

USER hetor
ENV HETOR_DATA_DIR=/data
VOLUME ["/data"]

ENTRYPOINT ["hetor"]
CMD ["run"]
