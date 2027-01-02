#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

detect_ndk() {
  if [ -n "${ANDROID_NDK_HOME:-}" ] && [ -d "${ANDROID_NDK_HOME}" ]; then
    echo "$ANDROID_NDK_HOME"
    return 0
  fi
  if [ -n "${ANDROID_NDK_ROOT:-}" ] && [ -d "${ANDROID_NDK_ROOT}" ]; then
    echo "$ANDROID_NDK_ROOT"
    return 0
  fi
  local candidates=(
    "${ANDROID_HOME:-}/ndk"
    "${ANDROID_SDK_ROOT:-}/ndk"
    "$HOME/Library/Android/sdk/ndk"
    "$HOME/Android/Sdk/ndk"
    "/usr/local/lib/android/sdk/ndk"
  )
  for base in "${candidates[@]}"; do
    if [ -n "$base" ] && [ -d "$base" ]; then
      local newest
      newest="$(ls -1d "$base"/* 2>/dev/null | sort -V | tail -n 1 || true)"
      if [ -n "$newest" ] && [ -d "$newest" ]; then
        echo "$newest"
        return 0
      fi
    fi
  done
  return 1
}

NDK_DIR="$(detect_ndk || true)"
if [ -z "$NDK_DIR" ]; then
  echo "error: Android NDK not found. Set ANDROID_NDK_HOME or install NDK via sdkmanager." >&2
  exit 1
fi

CLANG="$(find "$NDK_DIR/toolchains/llvm/prebuilt" -maxdepth 3 -type f -name 'aarch64-linux-android26-clang' 2>/dev/null | head -n 1 || true)"
if [ -z "$CLANG" ]; then
  echo "error: aarch64-linux-android26-clang not found under $NDK_DIR" >&2
  exit 1
fi

TOOLCHAIN_BIN="$(dirname "$CLANG")"
LLVM_NM="$TOOLCHAIN_BIN/llvm-nm"

echo "==> Using Android NDK: $NDK_DIR"
echo "==> Linker: $CLANG"

export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CLANG"
export CC_aarch64_linux_android="$CLANG"

echo "==> Building orbital-front-android (aarch64-linux-android --release)..."
cargo build \
  --manifest-path android/rust/Cargo.toml \
  --target aarch64-linux-android \
  --release

SO_SRC="$ROOT_DIR/android/rust/target/aarch64-linux-android/release/liborbital_front_android.so"
SO_DST_DIR="$ROOT_DIR/android/app/src/main/jniLibs/arm64-v8a"
SO_DST="$SO_DST_DIR/liborbital_front_android.so"

if [ ! -f "$SO_SRC" ]; then
  echo "error: expected built shared library at $SO_SRC" >&2
  exit 1
fi

mkdir -p "$SO_DST_DIR"
cp "$SO_SRC" "$SO_DST"

EXPECTED_SYMBOLS=(
  JNI_OnLoad
  Java_com_theourban_orbitalfront_NativeBridge_nativeInit
  Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceCreated
  Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceChanged
  Java_com_theourban_orbitalfront_NativeBridge_nativeFrame
  Java_com_theourban_orbitalfront_NativeBridge_nativeOnPause
  Java_com_theourban_orbitalfront_NativeBridge_nativeOnResume
  Java_com_theourban_orbitalfront_NativeBridge_nativeDestroy
  Java_com_theourban_orbitalfront_NativeBridge_nativeKey
  Java_com_theourban_orbitalfront_NativeBridge_nativeTextChar
  Java_com_theourban_orbitalfront_NativeBridge_nativeBackspace
  Java_com_theourban_orbitalfront_NativeBridge_nativeTouchMove
  Java_com_theourban_orbitalfront_NativeBridge_nativeMouseMove
  Java_com_theourban_orbitalfront_NativeBridge_nativeMouseButton
  Java_com_theourban_orbitalfront_NativeBridge_nativeGamepad
  Java_com_theourban_orbitalfront_NativeBridge_nativeSetHardwareKeyboard
  Java_com_theourban_orbitalfront_NativeBridge_nativeSetPerfMode
  Java_com_theourban_orbitalfront_NativeBridge_nativeTakeHaptic
  Java_com_theourban_orbitalfront_NativeBridge_nativeNetHttpDone
  Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsOpen
  Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsMessage
  Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsClose
  Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsError
)

echo "==> Verifying exported JNI symbols..."
if [ -x "$LLVM_NM" ]; then
  NM_CMD="$LLVM_NM"
elif command -v nm >/dev/null 2>&1; then
  NM_CMD="nm"
else
  echo "error: neither llvm-nm nor nm found to verify JNI symbols" >&2
  exit 1
fi

DYNSYMS="$("$NM_CMD" -D --defined-only "$SO_DST")"
MISSING=0
for sym in "${EXPECTED_SYMBOLS[@]}"; do
  if ! grep -Eq "[[:space:]]${sym}$" <<< "$DYNSYMS"; then
    echo "error: missing exported JNI symbol: $sym" >&2
    MISSING=$((MISSING + 1))
  fi
done
if [ "$MISSING" -ne 0 ]; then
  echo "error: $MISSING expected JNI symbol(s) missing from $SO_DST" >&2
  exit 1
fi

RAW_BYTES="$(wc -c < "$SO_DST" | tr -d ' ')"
GZ_BYTES="$(gzip -c -9 "$SO_DST" | wc -c | tr -d ' ')"
RAW_KIB="$(awk -v b="$RAW_BYTES" 'BEGIN { printf "%.2f", b / 1024.0 }')"
GZ_KIB="$(awk -v b="$GZ_BYTES" 'BEGIN { printf "%.2f", b / 1024.0 }')"

echo ""
echo "==> Android arm64-v8a cdylib ready: $SO_DST"
echo "    Raw size:        $RAW_BYTES bytes ($RAW_KIB KiB)"
echo "    Gzipped size:    $GZ_BYTES bytes ($GZ_KIB KiB)"
echo "    JNI symbols OK:  ${#EXPECTED_SYMBOLS[@]} / ${#EXPECTED_SYMBOLS[@]}"
