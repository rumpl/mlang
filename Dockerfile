# syntax=docker/dockerfile:1
ARG RUNTIME=debian:bookworm-slim
FROM rust:1-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo build --release --locked --bin mlang

FROM ${RUNTIME}
COPY --from=build /build/target/release/mlang /usr/local/bin/mlang
WORKDIR /src
ENTRYPOINT ["mlang"]
