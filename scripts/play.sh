#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT_DIR/target/release/orbital-front"

cd "$ROOT_DIR"
cargo build --release --quiet

exec "$BIN" "$@"
