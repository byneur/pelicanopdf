#!/bin/sh
# Compila el motor a public/pelicano.wasm. Pide Rust con el destino wasm32-wasip1.
set -e
cd "$(dirname "$0")"
RUSTFLAGS="-C target-feature=+simd128 -C link-arg=-zstack-size=67108864" \
  cargo build --release --locked --target wasm32-wasip1
cp "${CARGO_TARGET_DIR:-target}/wasm32-wasip1/release/pelicano_web.wasm" ../public/pelicano.wasm
