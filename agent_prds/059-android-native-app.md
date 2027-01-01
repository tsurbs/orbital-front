# PRD 059 — Native Android App, Multi-Touch HUD, Controller/Haptics, Live Cross-Play & Release APK

## 1. Overview & Goals

Track 1 ([PRD 058](058-android-native-core.md), PR #66) delivered the pure-Rust `aarch64-linux-android` engine core (`liborbital_front_android.so`) with raw OpenGL ES 3.0 5-pass HDR PBR rendering, low-latency `AAudio` stereo synthesis, and the exact JNI contract documented in `android/JNI_ABI.md`.

Track 2 (this PRD) delivers the complete, lean, **zero-bloat native Android APK** (`com.theourban.orbitalfront`, `minSdk = 26`, `targetSdk = 35`) that packages `liborbital_front_android.so` into a 60 FPS landscape fullscreen native Android app with:

- **Zero AndroidX / Compose / Material / OkHttp bloat**: built directly on Android framework APIs (`android.app.Activity`, `GLSurfaceView`, `Canvas` `View`, `Vibrator`/`VibratorManager`) and pure JDK networking (`HttpURLConnection`/`HttpsURLConnection`, `SSLSocketFactory`/RFC 6455 binary WebSockets).
- **Strict APK Size Budget**: `< 3 MiB` stripped, R8-minified, signed release `arm64-v8a` APK (hard CI ceiling `< 5 MiB`).
- **Ergonomic Dual-Thumb Multi-Touch Controls**: custom Canvas overlay mirroring the proven `web/touch.js` layout — direct surface-pixel menu tapping outside gameplay, floating left virtual joystick with sprint threshold, right touch-drag look, drag-while-firing `FIRE` button, tap-toggle `ZOOM`, combat action arc (`JUMP`, `ORD`, `DASH`, `BOARD`, `LOCK`), top-left utility pills (`PAUSE`, `MAP`, `WEAP`, `PERF/HIGH`), and automatic hide when a physical gamepad takes over.
- **Hardware Gamepad & Dual-Motor Haptics**: Xbox / PlayStation / USB / Bluetooth controller input mapped 1:1 to `nativeGamepad`, plus `nativeTakeHaptic()` driving controller `VibratorManager` (API 31+) or device `Vibrator` (`VibrationEffect.createOneShot`, API 26+).
- **Live Multiplayer Cross-Play**: pure-JDK async HTTP(S) and RFC 6455 binary WebSocket client in `HttpWsBridge` connecting directly to `wss://orbital-front-mp-124864086606.us-east1.run.app`, with Android soft-keyboard routing for room code entry.
- **Automated CI, Release APK & Emulator Visual QA**: `./scripts/build_android_apk.sh`, GitHub Actions CI (`test` + `assembleRelease` + artifact upload + size check), GitHub Release APK + SHA256 publishing on `v*` tags, and live arm64 Android emulator visual verification.

## 2. Track 1 Audit Hardening (Rust Core)

Before wiring the Kotlin shell, apply three targeted robustness fixes to the Track 1 Rust core:

1. **`src/render/gles3.rs`**: Add `precision highp sampler2D;` to `GLSL_HEADER` so ARM Mali / PowerVR mobile GPUs do not quantize `RGBA16F` HDR samplers to `lowp`.
2. **`src/android.rs` JNI Exception Hygiene**: Check and clear pending JNI exceptions between every `GetStaticMethodID` lookup in `jni_bridge::init_from_vm`, and verify `j_url` / pending exceptions before calling `jni_new_string_utf(env, body)` in `jni_bridge::call_http_post`.
3. **`src/android.rs` Thread-Safe Performance Mode**: Latch `nativeSetPerfMode(perf)` into `pending_perf_mode: Option<bool>` on `AndroidEngine` and apply it safely on the GL thread inside `nativeFrame` (and `nativeSurfaceCreated`), eliminating any risk of off-thread GL calls.

## 3. Architecture & Component Design

### 3.1 Gradle Project & Packaging (`android/`)
- **Gradle Wrapper**: Gradle `8.11.1` + AGP `8.7.3` + Kotlin `2.0.21` (Java 17 compatible locally and on `ubuntu-latest` CI).
- **Zero Runtime Dependencies**: Only Kotlin stdlib (minified away aggressively by R8) + `junit:junit:4.13.2` for `testImplementation`. No AndroidX, Compose, Material, or OkHttp.
- **ABI & Packaging**: `applicationId = "com.theourban.orbitalfront"`, `minSdk = 26`, `targetSdk = 35`, `compileSdk = 35`, `ndk { abiFilters += listOf("arm64-v8a") }`.
- **R8 & ProGuard (`proguard-rules.pro`)**: `isMinifyEnabled = true`, `isShrinkResources = true` for `release`, with explicit `-keep` rules for `com.theourban.orbitalfront.HttpWsBridge` and `com.theourban.orbitalfront.NativeBridge` (and their static/native methods) so `JNI_OnLoad` `FindClass` and `GetStaticMethodID` always succeed.
- **Signing**: Supports release keystore via `ANDROID_KEYSTORE_PATH` / `ANDROID_KEYSTORE_PASSWORD` / `ANDROID_KEY_ALIAS` / `ANDROID_KEY_PASSWORD` env vars, with an automatic deterministic debug-signing fallback so `assembleRelease` always produces a directly installable signed APK in CI and local builds.
- **Manifest & Icon**: `INTERNET` + `VIBRATE` permissions, `glEsVersion="0x00030000" required="true"`, optional `android.hardware.gamepad`, `sensorLandscape`, `singleTask`, fullscreen cutout-aware black theme (`shortEdges`), and adaptive vector Orbital Front reticle launcher icon.

### 3.2 Kotlin Shell (`com.theourban.orbitalfront`)
1. **`NativeBridge.kt`**: Exact 21 `@JvmStatic external fun` declarations + `System.loadLibrary("orbital_front_android")` matching `android/JNI_ABI.md` 1:1.
2. **`HttpWsBridge.kt`**: Exact 5 `@JvmStatic` methods (`httpGet`, `httpPost`, `wsConnect`, `wsSend`, `wsClose`):
   - Non-blocking `ExecutorService` dispatch (`Executors.newCachedThreadPool` daemon threads).
   - HTTP(S) via `HttpURLConnection` / `HttpsURLConnection` (`8000 ms` connect/read timeout, `Accept: application/json`, `Content-Type: application/json; charset=utf-8`, measured `rttMs`, safe error body fallback).
   - Pure-JDK RFC 6455 binary WebSocket client over `SSLSocketFactory` (`wss://`) / `Socket` (`ws://`):
     - `Sec-WebSocket-Key` handshake + `Sec-WebSocket-Accept` SHA-1 verification.
     - Client-to-server masking (RFC 6455 §5.3), 7-bit / 16-bit (`126`) / 64-bit (`127`) payload length encoding & decoding.
     - Continuation frame fragmentation reassembly, automatic `Ping -> Pong` replies, `Close` status code extraction, thread-safe send lock, and clean socket teardown.
3. **`MainActivity.kt`**:
   - `GLSurfaceView` configured with EGL ES 3.0, RGBA8888 + 24-bit depth, `preserveEGLContextOnPause = true`.
   - Sticky immersive fullscreen (`WindowInsetsController` API 30+, `SYSTEM_UI_FLAG_*` fallback API 26–29) + `FLAG_KEEP_SCREEN_ON`.
   - Lifecycle: `nativeInit` once (`filesDir.absolutePath`), `nativeSurfaceCreated`, `nativeSurfaceChanged`, `nativeFrame(dt)` updating touch HUD visibility (`FLAG_IN_GAMEPLAY`), `PERF/HIGH` indicator (`FLAG_PERF_MODE`), soft keyboard (`FLAG_IN_LOBBY_TEXT_INPUT`), and polling `nativeTakeHaptic() -> HapticsBridge`.
   - Hidden focusable `EditText` / `InputConnection` + `dispatchKeyEvent` routing printable ASCII (`nativeTextChar`), Backspace (`nativeBackspace`), Enter, and Android Back (`Escape`).
4. **`TouchOverlayView.kt`**:
   - Zero per-frame allocations in `onDraw` (pre-allocated `Paint`, `RectF`, `Path`, button descriptors).
   - **Menu Mode (`!inGameplay`)**: maps single-finger touches directly to surface pixel coordinates (`nativeMouseMove` + `nativeMouseButton(0, down/up)`), plus a compact top-right `PERF/HIGH` pill.
   - **Gameplay Mode (`inGameplay`)**: floating left-45% virtual analog joystick (`nativeTouchMove` + auto-sprint `Shift` keyIdx `11` above `88%` forward deflection), right-55% drag look (`nativeMouseMove`), translucent action arc (`FIRE` with drag-while-firing, `ZOOM` toggle, `JUMP`, `ORD`, `DASH`, `BOARD`, `LOCK`), top-left utility pills (`PAUSE`, `MAP`, `WEAP`, `PERF/HIGH`).
   - Auto-hides touch controls when hardware gamepad input arrives; reappears immediately on touch.
5. **`GamepadHandler.kt`**: Full `SOURCE_GAMEPAD` / `SOURCE_JOYSTICK` handling (`AXIS_X`, `-AXIS_Y`, `AXIS_Z`/`AXIS_RX`, `-AXIS_RZ`/`AXIS_RY`, triggers, hat D-pad, `KEYCODE_BUTTON_*`) mapped 1:1 to `nativeGamepad` (`JNI_ABI.md` §6).
6. **`HapticsBridge.kt`**: Unpacks `nativeTakeHaptic()` (`durationMs`, `strong`, `weak`, `cueTag`) and drives connected gamepad `VibratorManager` (API 31+) or device `Vibrator` (`VibrationEffect.createOneShot`, API 26+) safely when hardware vibrator is absent.

## 4. Build, CI & Release Pipeline

- **`scripts/build_android_apk.sh`**: Runs `./scripts/build_android_so.sh`, executes `cd android && ./gradlew test assembleRelease`, copies the signed release APK to `dist-android/orbital-front-android-arm64.apk`, and prints exact byte & MiB sizes.
- **`.github/workflows/ci.yml`**: Extends the `ubuntu-latest` Android job to build `liborbital_front_android.so`, run `./gradlew test assembleRelease`, enforce APK size `< 5 MiB`, and upload the signed APK artifact.
- **`.github/workflows/release.yml`**: Adds an `android-apk` job on `ubuntu-latest` that builds `orbital-front-android-arm64.apk` + `orbital-front-android-arm64.apk.sha256`, uploads workflow artifacts, and publishes them to GitHub Releases on `v*` tags.

## 5. Verification Gates

1. **Kotlin Unit Tests**: `./gradlew test` passes RFC 6455 codec, framing, fragmentation, control-frame, handshake accept-key, and URL parsing tests.
2. **Release APK Build & Size**: `./scripts/build_android_apk.sh` succeeds cleanly and outputs `dist-android/orbital-front-android-arm64.apk` (`< 3 MiB` target, `< 5 MiB` hard cap).
3. **Real arm64 Android Emulator Visual QA**:
   - Install & launch `com.theourban.orbitalfront/.MainActivity` on a booted arm64 phone AVD.
   - Verify `adb logcat` has **zero** GL shader compile/link errors, **zero** JNI `NoSuchMethodError`/`ClassNotFoundException`, and **zero** native crashes.
   - Visually inspect captured landscape screenshots of: Title screen, 3D Gameplay + Multi-Touch HUD, Live Online Lobby (`orbital-front-mp` Cloud Run room list), and Active Combat / Pause menu.
4. **Zero-Regression Guardrails**: All existing macOS/WASM/server Rust tests, Clippy (`-D warnings`), `cargo fmt --check`, empty `protocol.rs` diff, `0` `objc_msgSend`, `0` `flt2dec`, macOS release binary `< 1152 KiB`, and green CI on PR #67.
