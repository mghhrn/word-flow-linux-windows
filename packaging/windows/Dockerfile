# Everything that builds the Windows installer, without any Microsoft software: the MinGW-w64 toolchain and NSIS.
FROM rust:1.93.1-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends gcc-mingw-w64-x86-64 nsis python3 curl ca-certificates git \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add x86_64-pc-windows-gnu \
 && rustup component add clippy rustfmt
ENV CARGO_BUILD_TARGET=x86_64-pc-windows-gnu
