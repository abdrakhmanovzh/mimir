FROM rust:1-bookworm AS builder

WORKDIR /src
COPY . .

RUN cargo build --release --locked -p mimir-server -p mimir-cli

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 1000 --shell /usr/sbin/nologin mimir \
    && mkdir -p /data /config \
    && chown -R mimir:mimir /data /config

COPY --from=builder /src/target/release/mimir-server /usr/local/bin/mimir-server
COPY --from=builder /src/target/release/mimir /usr/local/bin/mimir

USER mimir
WORKDIR /config
ENV HOME=/config
ENV RUST_LOG=warn,mimir_server=info

EXPOSE 7420
VOLUME ["/data", "/config"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:7420/v1/health >/dev/null || exit 1

ENTRYPOINT ["mimir-server"]
CMD ["--bind", "0.0.0.0:7420", "--data-dir", "/data"]
