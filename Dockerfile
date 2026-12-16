FROM rust:1.100-alpine AS build
WORKDIR /usr/src/app

RUN apk add --no-cache gcc musl-dev

# Compile dependencies against a stub crate first, so changes to the actual
# source can reuse this layer from the CI layer cache.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src/bin \
	&& printf 'fn main() {}\n' > src/main.rs \
	&& : > src/lib.rs \
	&& printf 'fn main() {}\n' > src/bin/deploy.rs \
	&& cargo build --release --locked

COPY src ./src

# Replace the stubs and force Cargo to rebuild the application crates.
RUN touch src/main.rs src/lib.rs src/bin/deploy.rs \
	&& cargo build --release --locked

FROM alpine:3.24.4 AS release
WORKDIR /usr/src/app

RUN apk add --no-cache ca-certificates libgcc \
	&& adduser -D -u 1000 appuser \
	&& mkdir -p /data \
	&& chown appuser:appuser /data

COPY --from=build --chown=appuser:appuser /usr/src/app/target/release/fenbot ./fenbot
COPY --from=build --chown=appuser:appuser /usr/src/app/target/release/deploy ./deploy

# Persistent volume for the SQLite database holding /fen run state.
ENV DATABASE_PATH=/data/fenbot.db
VOLUME ["/data"]

USER appuser
# The default is 3000, but deployments (e.g. Coolify) commonly override PORT.
EXPOSE 3000/tcp

HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD wget -q --spider "http://127.0.0.1:${PORT:-3000}/" || exit 1

ENTRYPOINT ["./fenbot"]
