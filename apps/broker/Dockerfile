# syntax=docker/dockerfile:1.7

ARG RUST_VERSION=1.100

FROM rust:${RUST_VERSION}-bookworm AS rust-builder

WORKDIR /src

COPY . .

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    cargo build --release -p nictus-broker

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 nictus \
    && useradd --system --uid 10001 --gid nictus --no-create-home nictus \
    && mkdir --parents /app/console

WORKDIR /app

COPY --from=rust-builder /src/target/release/broker /usr/local/bin/broker
COPY LICENSE /app/LICENSE

USER 10001:10001

EXPOSE 80
STOPSIGNAL SIGINT

ENTRYPOINT ["broker"]
CMD ["--bind", "0.0.0.0:80", "--console-dir", "/app/console"]
