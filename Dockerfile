FROM rust:1.100-alpine AS build
WORKDIR /usr/src/app

RUN apk add --no-cache musl-dev

COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked

FROM alpine:3.24.4 AS release
WORKDIR /usr/src/app

RUN apk add --no-cache ca-certificates libgcc \
	&& adduser -D -u 1000 appuser

COPY --from=build --chown=appuser:appuser /usr/src/app/target/release/fenbot ./fenbot
COPY --from=build --chown=appuser:appuser /usr/src/app/target/release/deploy ./deploy

USER appuser
EXPOSE 3000/tcp

HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD wget -q --spider http://127.0.0.1:3000/ || exit 1

ENTRYPOINT ["./fenbot"]
