#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

BUILD_DEBUG=0
for arg in "$@"; do
  case "$arg" in
    --debug) BUILD_DEBUG=1 ;;
    *)
      echo "usage: $0 [--debug]" >&2
      exit 2
      ;;
  esac
done

echo "==> Step 1/3: Building native arm64-v8a Rust cdylib..."
./scripts/build_android_so.sh

echo ""
echo "==> Step 2/3: Running Kotlin unit tests & assembling release APK..."
GRADLE_TASKS=(test assembleRelease)
if [ "$BUILD_DEBUG" -eq 1 ]; then
  GRADLE_TASKS+=(assembleDebug)
fi

(
  cd "$ROOT_DIR/android"
  ./gradlew --no-daemon "${GRADLE_TASKS[@]}"
)

APK_SRC="$ROOT_DIR/android/app/build/outputs/apk/release/app-release.apk"
if [ ! -f "$APK_SRC" ]; then
  echo "error: expected signed release APK at $APK_SRC" >&2
  exit 1
fi

DIST_DIR="$ROOT_DIR/dist-android"
APK_DST="$DIST_DIR/orbital-front-android-arm64.apk"
mkdir -p "$DIST_DIR"
cp "$APK_SRC" "$APK_DST"

if [ "$BUILD_DEBUG" -eq 1 ]; then
  DEBUG_SRC="$ROOT_DIR/android/app/build/outputs/apk/debug/app-debug.apk"
  if [ -f "$DEBUG_SRC" ]; then
    cp "$DEBUG_SRC" "$DIST_DIR/orbital-front-android-arm64-debug.apk"
  fi
fi

APK_BYTES="$(wc -c < "$APK_DST" | tr -d ' ')"
APK_KIB="$(awk -v b="$APK_BYTES" 'BEGIN { printf "%.2f", b / 1024.0 }')"
APK_MIB="$(awk -v b="$APK_BYTES" 'BEGIN { printf "%.2f", b / (1024.0 * 1024.0) }')"
MAX_APK_BYTES=$((5 * 1024 * 1024))

echo ""
echo "==> Step 3/3: Release APK ready: $APK_DST"
echo "    Size: $APK_BYTES bytes ($APK_KIB KiB / $APK_MIB MiB)"

if [ "$APK_BYTES" -gt "$MAX_APK_BYTES" ]; then
  echo "error: Android release APK exceeded 5 MiB budget ($APK_BYTES bytes)" >&2
  exit 1
fi
