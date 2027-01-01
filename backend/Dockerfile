FROM rust:1.93-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY . .
RUN cargo build --release --locked --bin splee

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends bash ca-certificates curl && rm -rf /var/lib/apt/lists/* \
  && useradd --create-home --shell /bin/bash splee
COPY --from=build /app/target/release/splee /usr/local/bin/splee
COPY docker-entrypoint.sh /usr/local/bin/
USER splee
WORKDIR /home/splee
ENV PATH=/home/splee/.local/bin:$PATH BIND_ADDR=0.0.0.0:8787 RUST_LOG=info
EXPOSE 8787
ENTRYPOINT ["docker-entrypoint.sh"]
CMD ["splee"]
