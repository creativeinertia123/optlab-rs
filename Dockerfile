# Multi-stage build: compile in the Rust toolchain image, ship a glibc
# runtime with zero native dependencies (rustls TLS, no ODBC, no OpenSSL).
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release

FROM debian:bookworm-slim
RUN useradd -r -u 10001 -m optlab
COPY --from=build /src/target/release/optlab /usr/local/bin/optlab
USER optlab
ENV PORT=8000
EXPOSE 8000
CMD ["optlab"]
