# PRD 058 — True Native Android Rust Engine (`aarch64-linux-android`), Raw OpenGL ES 3.0 Renderer, Low-Latency `AAudio` Synth & JNI Bridge

## 1. Overview & Motivation

**ORBITAL FRONT** already runs natively on macOS (`Metal` + `CoreAudio` + `NSURLSession`) and in desktop/mobile browsers (`wasm32-unknown-unknown` + `WebGL2` + `AudioWorklet` + `fetch`/`WebSocket`). To deliver a flagship, zero-browser-overhead native Android experience—matching the full 5-pass HDR PBR visual pipeline, low-latency procedural audio synthesis, haptic cues, and live cross-play with macOS and `play.theourban.com`—this PRD defines **Track 1 (PR #66)**: the pure-Rust native Android `aarch64-linux-android` `cdylib` core (`liborbital_front_android.so`).

All platform integrations use **zero new external Rust crates**, binding directly to Android NDK API 26+ system libraries (`libGLESv3.so`, `libaaudio.so`, `liblog.so`) and the standard JNI C-ABI (`jni.h`)—mirroring our zero-dependency WASM C-ABI architecture (`src/web.rs`).

## 2. Guardrails & Constraints

- **Zero new external Rust crates** across root `Cargo.toml`, `android/rust/Cargo.toml`, `web/wasm/Cargo.toml`, and `server/Cargo.toml`.
- **Zero regression on macOS, Web/WASM, and Server**:
  - `cargo test` (`304+` root unit tests + `15` server unit tests) passes cleanly.
  - `cargo clippy --all-targets -- -D warnings` passes on macOS host, `server`, `wasm32-unknown-unknown`, and `aarch64-linux-android`.
  - `cargo fmt --check` passes across all Cargo manifests.
  - `diff -u src/net/protocol.rs server/src/protocol.rs` remains empty (byte-identical wire protocol).
  - `0` raw `objc_msgSend` calls in `src/`.
  - `0` `flt2dec` symbols in the macOS release binary, which remains `< 1152 KiB` (`1,179,648` bytes). Android-specific GLES3 shader strings and backends are gated with `#[cfg(target_os = "android")]` (or `#[cfg(any(target_os = "android", test))]` for host unit tests) so they add **0 bytes** to macOS and WASM release binaries.

## 3. Architecture

### 3.1 `aarch64-linux-android` `cdylib` Crate (`android/rust/`)
- `android/rust/Cargo.toml`: `name = "orbital-front-android"`, `crate-type = ["cdylib"]`, sole dependency `orbital-front = { path = "../.." }`, size-optimized release profile (`opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`, `debug = false`, `overflow-checks = false`).
- `android/rust/src/lib.rs`: thin re-export wrapper exposing `JNI_OnLoad` and all `Java_com_theourban_orbitalfront_NativeBridge_*` C-ABI symbols from `orbital_front::android`.
- Output artifact: `android/app/src/main/jniLibs/arm64-v8a/liborbital_front_android.so` (gitignored, built via `./scripts/build_android_so.sh`).

### 3.2 Raw OpenGL ES 3.0 Renderer (`src/render/gles3.rs`)
Faithful 1:1 Rust port of the proven WebGL2 GLSL ES 3.00 pipeline (`web/webgl2.js`) using raw `#[link(name = "GLESv3")]` FFI declarations:
- **Procedural PBR & Font Textures**:
  - `512x512` mipmapped `RGBA8` `noise_tex`, `detail_tex`, and `ground_tex` from `src/render/textures.rs::bake_procedural_textures()`, with optional `GL_EXT_texture_filter_anisotropic` (clamped to `8.0x`). CPU buffers are dropped immediately after GPU upload to minimize RAM footprint.
  - `128x48` `R8` (`GL_UNPACK_ALIGNMENT = 1`, `GL_NEAREST`, `GL_CLAMP_TO_EDGE`) `font_tex` from `src/render/font.rs::build_font_atlas()`.
- **48 Procedural Meshes & Live Map Hot-Swap**:
  - Uploads all `44` `MeshId` scene meshes (`0..44`) + `4` outdoor grass meshes (`44..48`) into per-mesh VAOs (`Vertex` stride `48 B`: `pos3, norm3, uv2, col4`; instanced slots `4..=9` for `GpuInstance` stride `96 B`).
  - Automatically rebuilds and hot-swaps `Terrain` (`0`) and `PlanetSphere` (`23`) whenever `sim.map_generation_rev` advances (e.g., biome/seed switch or online room join).
- **Uniform Buffers (`std140`)**:
  - `FrameUniforms` UBO (binding `0`, `416 B` = `104` `f32`s) built via `frame_pack::build_frame_uniforms(..., ndc_z_gl = true)` for OpenGL `[-1, +1]` clip-space Z.
  - `PointLights` UBO (binding `1`, `32 * 32 B = 1024 B`).
- **All 5 Render Passes**:
  1. **Directional Shadow Map**: `2048x2048` (`HIGH`) or `1024x1024` (`PERF`) `GL_DEPTH_COMPONENT24` depth texture with `GL_COMPARE_REF_TO_TEXTURE` / `GL_LEQUAL` and `glPolygonOffset(2.5, 2.0)`, sampled with 12-tap Vogel disk (`HIGH`) or 4-tap PCF (`PERF`). Skipped automatically above atmosphere (`sun_dir.w <= 0.01`).
  2. **Main HDR Offscreen Scene FBO**: Probed `GL_RGBA16F` when `GL_EXT_color_buffer_float` or `GL_EXT_color_buffer_half_float` is supported and FBO-complete, with automatic graceful fallback to `GL_RGBA8` + `GL_DEPTH_COMPONENT24` renderbuffer:
     - **Sky Dome** fullscreen triangle (`FS_SKY`: atmosphere, clouds, space starfield, nebula, weather & lightning).
     - **Opaque PBR** (`16` procedural materials + Cook-Torrance BRDF + point lights + aerial fog) and **Swaying Grass** (`pass 3`, `did == 16`, cull off, wind & 4 grass pushers).
     - **Back-to-Front Transparent** (`pass 4`: clouds `did == 5`, shield domes, weather particles `did == 7`).
     - **Additive HDR Glow** (`pass 2`: blaster bolts, thruster plumes, beacons, explosions).
  3. **3-Level Kawase HDR Bloom Pyramid** (`1/2 -> 1/4 -> 1/8 -> 1/4 -> 1/2`), automatically bypassed in `PERF` mode (saving 5 fullscreen passes per frame).
  4. **ACES Filmic Composite** into default framebuffer (`0`): bloom merge, re-entry plasma, speed lines, weather vignette, tone mapping, damage flash, and ordered dithering.
  5. **Single-Draw Instanced GPU HUD**: uploads `HudQuad` instances (`64 B` stride) and issues one `glDrawArraysInstanced(GL_TRIANGLES, 0, 6, hud_count)` with the `128x48` `R8` font atlas.
- **Mobile Performance Mode**:
  - Defaults to `perf_mode = true` on Android (`1024x1024` 4-tap PCF shadows, bloom bypassed, `0.55x` grass fade distance).
  - Live `set_perf_mode(bool)` dynamically switches shadow map resolution (`1024 <-> 2048`), bloom execution, and `u_perf_mode` uniforms without recreating the EGL context.
- **EGL Context-Loss Recovery**:
  - `on_surface_created()` resets all cached GL object handles without issuing invalid `glDelete*` calls against the destroyed prior EGL context, then cleanly recompiles all 10 shader programs, recreates UBOs/VAOs/VBOs/FBOs, re-uploads all 4 textures, and re-uploads all 48 meshes.
  - `on_surface_changed(w, h)` recreates only size-dependent HDR & bloom targets when viewport dimensions change.

### 3.3 Low-Latency `AAudio` Audio Backend (`src/audio/android_audio.rs`)
- Links raw `#[link(name = "aaudio")]` (NDK API 26+ symbols only).
- Configures an `AAUDIO_DIRECTION_OUTPUT`, stereo (`channelCount = 2`), `AAUDIO_FORMAT_PCM_FLOAT`, `AAUDIO_SHARING_MODE_SHARED`, `AAUDIO_PERFORMANCE_MODE_LOW_LATENCY` stream with a real-time data callback.
- Queries actual hardware sample rate via `AAudioStream_getSampleRate` and pulls stereo `f32` PCM from `SynthState::render_block()`. When hardware sample rate differs from `44100 Hz` (e.g., `48000 Hz` on most Android phones), converts audio with a zero-allocation, click-free stateful linear stereo resampler using fixed-size stack/preallocated scratch buffers on the audio callback thread.
- Non-blocking `try_lock()` fallback smoothly decays the last stereo sample by `0.96` per frame if the simulation thread momentarily holds the synth mutex—never stalling the real-time audio thread and never clicking.
- Lifecycle methods: `pause()` immediately stops/flushes/closes the `AAudio` stream to release Android audio hardware on app background; `resume()` reopens and starts the stream cleanly (automatically adapting to Bluetooth/headphone route changes); `close()` tears down cleanly on destroy.

### 3.4 Zero-Bloat Android Multiplayer Bridge (`src/net/ws_android.rs` + `src/net/transport.rs`)
- Mirrors `src/net/ws_wasm.rs` cleanly under `#[cfg(target_os = "android")]`, keeping `DEFAULT_SERVER_URL = "wss://orbital-front-mp-124864086606.us-east1.run.app"` for live cross-play with macOS and `play.theourban.com`.
- Uses the `JavaVM*` and global `jclass` ref to `com/theourban/orbitalfront/HttpWsBridge` cached in `JNI_OnLoad`, along with cached `jmethodID`s for 5 Kotlin `@JvmStatic` methods:
  - `httpGet(reqId: Int, url: String)`
  - `httpPost(reqId: Int, url: String, body: String)`
  - `wsConnect(connId: Int, url: String)`
  - `wsSend(connId: Int, data: ByteArray)`
  - `wsClose(connId: Int)`
- Safely obtains `JNIEnv*` from any thread via `GetEnv` / `AttachCurrentThread`, detaching only if newly attached, freeing all temporary local refs (`DeleteLocalRef`), and clearing/logging any Java exceptions (`ExceptionCheck` / `ExceptionClear`).
- Receives async completions via 5 `NativeBridge` JNI callbacks (`nativeNetHttpDone`, `nativeNetWsOpen`, `nativeNetWsMessage`, `nativeNetWsClose`, `nativeNetWsError`) feeding directly into `NetClient`'s lock-free `EventQueue`s and zero-dep JSON/binary protocol parsers.

### 3.5 JNI Entrypoint & ABI Contract (`src/android.rs` + `android/JNI_ABI.md`)
- Raw NDK JNI C-ABI structs (`JNINativeInterface` / `JNIInvokeInterface` verified directly against NDK `jni.h`) and Android `__android_log_write` logging (`#[link(name = "log")]`).
- Exposes `JNI_OnLoad` and all `com.theourban.orbitalfront.NativeBridge` native methods for lifecycle, rendering, input (touch joystick, touch-look/mouse, keyboard, gamepad, lobby text), performance toggle, haptics, `controls.cfg` persistence in `<configDir>/controls.cfg`, and network callbacks.
- Every class name, method name, Kotlin signature, JNI descriptor, return bitmask, key index table, gamepad bit layout, and haptic packed `u32` format is documented in `android/JNI_ABI.md` for Track 2 (`android-app-eng`).

## 4. Verification Plan

1. **Android NDK Cross-Build**: `./scripts/build_android_so.sh` locates NDK clang (`aarch64-linux-android26-clang`), builds `android/rust` (`--target aarch64-linux-android --release`), copies stripped `liborbital_front_android.so` to `android/app/src/main/jniLibs/arm64-v8a/`, reports raw & gzipped sizes, and verifies `JNI_OnLoad` plus all `Java_com_theourban_orbitalfront_NativeBridge_*` exported symbols via `nm -D` / `llvm-nm`.
2. **Android Rust Clippy & Format**: `cargo fmt --manifest-path android/rust/Cargo.toml --check` and `cargo clippy --manifest-path android/rust/Cargo.toml --target aarch64-linux-android -- -D warnings`.
3. **Host Unit Tests**: GLSL ES 3.00 shader & layout invariant tests (UBO size `416 B`, instance stride `96 B`, HUD quad stride `64 B`, all 10 shader stages non-empty with `#version 300 es`, all `u_perf_mode` / `FrameUniforms` / `PointLights` declarations present), plus click-free stereo resampler tests covering `44100 Hz`, `48000 Hz`, and `96000 Hz`.
4. **Zero-Regression Suite**:
   - `cargo test` (root + server)
   - `cargo clippy --all-targets -- -D warnings` (root + server + `web/wasm` `wasm32-unknown-unknown`)
   - `cargo fmt --check` (root + server + `web/wasm` + `android/rust`)
   - `diff -u src/net/protocol.rs server/src/protocol.rs` empty
   - `0` `objc_msgSend`, `0` `flt2dec`, macOS release binary `< 1152 KiB`
   - GitHub Actions CI green on both `build-and-test` (macOS) and new `android-rust` (`ubuntu-latest`) jobs.
