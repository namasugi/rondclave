#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release --lib --target wasm32-unknown-unknown
mkdir -p cloud/build
cp "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/rondclave.wasm" cloud/build/rondclave.wasm
cp web/app.js cloud/build/app.js.txt
