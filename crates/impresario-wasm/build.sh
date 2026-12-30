#!/usr/bin/env bash
# Builds the static, serverless version of the browser GUI into dist/:
# the page from crates/impresario-web/static plus the engine and the
# live-input bot as WebAssembly. Serve dist/ with any static file server
# (or Cloudflare Pages). Needs the wasm32-unknown-unknown target and a
# wasm-bindgen CLI matching the wasm-bindgen version in Cargo.lock.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$root/dist}"
cd "$root"

cargo build --release --target wasm32-unknown-unknown -p impresario-wasm
rm -rf "$out"
mkdir -p "$out/pkg"
wasm-bindgen --target web --no-typescript --out-dir "$out/pkg" \
  target/wasm32-unknown-unknown/release/impresario_wasm.wasm
if command -v wasm-opt >/dev/null; then
  wasm-opt -Oz -o "$out/pkg/impresario_wasm_bg.wasm" "$out/pkg/impresario_wasm_bg.wasm"
fi

static=crates/impresario-web/static
cp "$static/favicon.ico" "$static/favicon.svg" "$static/apple-touch-icon.png" \
  "$static/arena.svg" "$static/arena-dark.svg" "$static/josefin-sans.woff2" "$static/josefin-sans-LICENSE.txt" "$out/"
cp "$static/app.js" "$static/icons.js" "$static/style.css" crates/impresario-wasm/web/local.js crates/impresario-wasm/web/online.js \
  crates/impresario-wasm/web/odds-worker.js "$out/"
# Load the WebAssembly API before app.js boots; app.js waits on impresarioReady.
sed 's#  <script src="/icons.js"></script>#  <script>window.impresarioReady = import("./local.js").then((m) => m.start());</script>\n&#' \
  "$static/index.html" > "$out/index.html"
# Paths relative, so dist/ works from any directory.
sed -i 's#href="/#href="#; s#src="/icons.js"#src="icons.js"#; s#src="/app.js"#src="app.js"#' "$out/index.html"
echo "built $out ($(du -sh "$out" | cut -f1))"
