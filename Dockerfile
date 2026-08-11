# Build stage
FROM rust:1-slim-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY .sqlx ./.sqlx

# Build against the committed offline query cache instead of a live database.
ENV SQLX_OFFLINE=true
RUN cargo build --release -p schwab-mcp

# Runtime stage
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -u 1000 -m schwab

COPY --from=builder /app/target/release/schwab-mcp /usr/local/bin/schwab-mcp

USER schwab
EXPOSE 8788
CMD ["/usr/local/bin/schwab-mcp"]
