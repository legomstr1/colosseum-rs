#!/usr/bin/env bash
# Build command for Cloudflare Workers Builds (docs/ONLINE.md): installs the
# Rust tools the build image may lack, then builds dist/. The deploy command,
# `npx wrangler deploy` from this directory, runs worker-build itself, so it
# needs ~/.cargo/bin on its PATH.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
bin="${CARGO_HOME:-$HOME/.cargo}/bin"
export PATH="$bin:$PATH"

if ! command -v rustup >/dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
fi
rustup target add wasm32-unknown-unknown

# The CLI must match the wasm-bindgen version in Cargo.lock exactly.
version="$(grep -A1 '^name = "wasm-bindgen"$' "$root/Cargo.lock" | sed -n 's/^version = "\(.*\)"/\1/p')"
if [ "$(wasm-bindgen --version 2>/dev/null || true)" != "wasm-bindgen $version" ]; then
  name="wasm-bindgen-$version-x86_64-unknown-linux-musl"
  mkdir -p "$bin"
  curl -sSfL "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$version/$name.tar.gz" |
    tar -xz -C "$bin" --strip-components=1 "$name/wasm-bindgen"
fi
command -v worker-build >/dev/null || cargo install worker-build --version '^0.9' --locked

"$root/crates/impresario-wasm/build.sh"
