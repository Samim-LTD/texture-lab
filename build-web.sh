#!/bin/sh
set -eu
cd "$(dirname "$0")"
# Omit local source and Cargo paths from panic strings in the public binary.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=texture-lab"
cargo build --target wasm32-unknown-unknown --lib --release --locked
wasm-bindgen --target web --out-name engine --no-typescript --out-dir ./web target/wasm32-unknown-unknown/release/texture_lab.wasm
