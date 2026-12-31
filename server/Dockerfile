# Multi-stage build for Orbital Front pure-Rust authoritative multiplayer server.
# Pinning builder to bookworm ensures exact glibc compatibility with debian:bookworm-slim.
FROM rust:1-slim-bookworm AS builder

WORKDIR /app
COPY Cargo.toml ./
COPY src ./src

RUN cargo build --release

FROM debian:bookworm-slim

RUN useradd --system --no-create-home --uid 10001 orbital
COPY --from=builder /app/target/release/orbital-front-server /usr/local/bin/orbital-front-server

USER orbital
EXPOSE 8080
ENV PORT=8080

CMD ["/usr/local/bin/orbital-front-server"]
