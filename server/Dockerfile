# Firekeeper server image.
# Build from the repository root (the server is part of a Cargo workspace):
#   docker build -f server/Dockerfile -t firekeeper-server .

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p firekeeper-server

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --user-group --home-dir /data --no-create-home firekeeper \
    && mkdir /data && chown firekeeper:firekeeper /data
COPY --from=build /src/target/release/firekeeper-server /usr/local/bin/firekeeper-server
USER firekeeper
ENV FIREKEEPER_BIND=0.0.0.0:8710 \
    FIREKEEPER_DATA_DIR=/data
VOLUME /data
EXPOSE 8710
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
    CMD ["firekeeper-server", "--healthcheck"]
ENTRYPOINT ["firekeeper-server"]
