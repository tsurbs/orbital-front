#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

DIST_DIR="$ROOT_DIR/dist-web"
WASM_OUT="$ROOT_DIR/web/wasm/target/wasm32-unknown-unknown/release/orbital_front_web.wasm"

JS_FILES=(
  web/app.js
  web/webgl2.js
  web/touch.js
  web/audio-worklet.js
  web/sw.js
)

STATIC_ASSETS=(
  index.html
  app.js
  webgl2.js
  touch.js
  audio-worklet.js
  sw.js
  manifest.webmanifest
  icon.svg
  icon-192.png
  icon-512.png
  apple-touch-icon.png
)

if command -v node >/dev/null 2>&1; then
  echo "==> Checking JS syntax (node --check) and manifest JSON..."
  for f in "${JS_FILES[@]}"; do
    node --check "$f"
  done
  node -e "const fs = require('fs'); JSON.parse(fs.readFileSync('web/manifest.webmanifest', 'utf8'));"
fi

echo "==> Building orbital_front_web.wasm (wasm32-unknown-unknown --release, +simd128)..."
case " ${RUSTFLAGS:-} " in
  *"+simd128"*) WASM_RUSTFLAGS="${RUSTFLAGS}" ;;
  *) WASM_RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }-C target-feature=+simd128" ;;
esac
RUSTFLAGS="$WASM_RUSTFLAGS" \
  cargo build --manifest-path web/wasm/Cargo.toml --target wasm32-unknown-unknown --release

if [ ! -f "$WASM_OUT" ]; then
  echo "error: expected WASM artifact at $WASM_OUT" >&2
  exit 1
fi

echo "==> Assembling pure static bundle in dist-web/..."
rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

for f in "${STATIC_ASSETS[@]}"; do
  cp "web/$f" "$DIST_DIR/$f"
done
cp "$WASM_OUT" "$DIST_DIR/orbital_front_web.wasm"
: > "$DIST_DIR/.nojekyll"

# Sanity check: verify all static asset URLs are relative and no external script CDN or SharedArrayBuffer exists.
if grep -Eq '<script[^>]+src="https?://' "$DIST_DIR/index.html"; then
  echo "error: external script URL detected in dist-web/index.html" >&2
  exit 1
fi
if grep -Eq 'SharedArrayBuffer' "$DIST_DIR/app.js" "$DIST_DIR/webgl2.js" "$DIST_DIR/touch.js" "$DIST_DIR/audio-worklet.js" "$DIST_DIR/sw.js"; then
  echo "error: SharedArrayBuffer reference detected in static JS bundle" >&2
  exit 1
fi

echo ""
printf "%-28s %12s %10s %12s %10s\n" "FILE" "RAW (B)" "RAW (KiB)" "GZIP (B)" "GZIP (KiB)"
printf "%-28s %12s %10s %12s %10s\n" "----------------------------" "------------" "----------" "------------" "----------"

TOTAL_RAW=0
TOTAL_GZ=0

for f in "${STATIC_ASSETS[@]}" orbital_front_web.wasm; do
  path="$DIST_DIR/$f"
  raw=$(wc -c < "$path" | tr -d ' ')
  gz=$(gzip -c -9 "$path" | wc -c | tr -d ' ')
  TOTAL_RAW=$((TOTAL_RAW + raw))
  TOTAL_GZ=$((TOTAL_GZ + gz))
  raw_kib=$(awk -v b="$raw" 'BEGIN { printf "%.2f", b / 1024.0 }')
  gz_kib=$(awk -v b="$gz" 'BEGIN { printf "%.2f", b / 1024.0 }')
  printf "%-28s %12d %10s %12d %10s\n" "$f" "$raw" "$raw_kib" "$gz" "$gz_kib"
done

printf "%-28s %12s %10s %12s %10s\n" "----------------------------" "------------" "----------" "------------" "----------"
total_raw_kib=$(awk -v b="$TOTAL_RAW" 'BEGIN { printf "%.2f", b / 1024.0 }')
total_gz_kib=$(awk -v b="$TOTAL_GZ" 'BEGIN { printf "%.2f", b / 1024.0 }')
printf "%-28s %12d %10s %12d %10s\n" "TOTAL" "$TOTAL_RAW" "$total_raw_kib" "$TOTAL_GZ" "$total_gz_kib"
echo ""
echo "==> Static web bundle ready: $DIST_DIR"
