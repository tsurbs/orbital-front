# PRD 050: Zero-Dependency WASM / Web Client Core, Shared Texture/Frame Packer & C-ABI FFI

## 1. Objective

Bring the entire 90k-LOC pure-Rust **ORBITAL FRONT** simulation, procedural 3D mesh generator, Cook-Torrance PBR procedural texture baker, 2D GPU-instanced tactical HUD, procedural stereo audio synthesizer, and Google Cloud Run multiplayer client (`NetClient`) to **`wasm32-unknown-unknown`** with **zero new external crates** (no `wasm-bindgen`, no `web-sys`, no `js-sys`, no `npm`, no bundler) so the game can be deployed as pure static files on GitHub Pages / `theourban.com` with a WebGL2 + Web Audio + browser `WebSocket`/`fetch()` frontend.

## 2. Guardrails & Budgets

- **Zero New External Crates**:
  - Root `Cargo.toml`: move `pico-args` under `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` so `wasm32` links **only** `bytemuck`, `fastrand`, and `glam`.
  - `web/wasm/Cargo.toml`: `crate-type = ["cdylib"]` depending **only** on `orbital-front = { path = "../.." }`.
  - CI curated direct-dependency check stays 100% green.
- **Native macOS Zero-Regression Guarantee**:
  - `src/main.rs` retains `#![cfg_attr(not(test), no_main)]` and links `orbital_front` via `lto = "fat"`, `codegen-units = 1`, `opt-level = "z"`, `panic = "abort"`, `strip = true`.
  - `cargo test` (`284+` tests), `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`.
  - `diff -u src/net/protocol.rs server/src/protocol.rs` remains empty (byte-identical wire protocol).
  - `0` raw `objc_msgSend` calls in `src/`.
  - `0` exported `core::num::flt2dec` symbols in the macOS stripped release binary.
  - macOS stripped release binary `< 1088 KiB` (`1,114,112` bytes), targeting ~0 B growth.
- **Clean WASM Artifact**:
  - `cargo build --manifest-path web/wasm/Cargo.toml --target wasm32-unknown-unknown --release` and `cargo clippy --manifest-path web/wasm/Cargo.toml --target wasm32-unknown-unknown -- -D warnings` pass with zero warnings.
  - Verified `.wasm` import table contains **only** the 6 `env.js_*` host imports (no WASI, no bindgen shims).

## 3. Shared Library & Module Architecture

### 3.1 `src/lib.rs` + Thin `src/main.rs`
Split the crate root cleanly:
- `src/lib.rs` exposes the full engine (`ai`, `audio`, `math`, `net`, `observability`, `physics`, `platform`, `procgen`, `render`, `sim`, `terrain_math`, `types`, `world`) plus `#[cfg(target_arch = "wasm32")] pub mod web;`.
- Platform-specific modules stay cleanly gated:
  - `render::metal` (`#[cfg(target_os = "macos")]`)
  - `render::lookdev` (`#[cfg(all(test, target_os = "macos"))]`)
  - `render::png` & `render::shaders` (`#[cfg(not(target_arch = "wasm32"))]`)
  - `net::ws_macos` (`#[cfg(target_os = "macos")]`)
  - `net::ws_plain` (`#[cfg(not(target_arch = "wasm32"))]`)
  - `net::ws_wasm` (`#[cfg(target_arch = "wasm32")]`)
- `src/main.rs` becomes a thin native desktop binary importing `orbital_front::*`, retaining its custom C `main` entrypoint (`#![cfg_attr(not(test), no_main)]`) for minimal macOS binary footprint.

### 3.2 Shared `512x512` Procedural PBR Texture Baker (`src/render/textures.rs`)
Extract the pure-Rust procedural PBR texture synthesis out of `src/render/metal.rs` into `src/render/textures.rs` so **both Metal and WebGL2 bake byte-for-byte identical 512x512 `RGBA8Unorm` textures**:
- `TEX_DIM = 512` (`512 * 512 * 4 = 1,048,576` bytes per texture):
  - `noise_tex`: `[R = fBm, G = Voronoi F1, B = high-freq grit, A = Voronoi edge cracks]`
  - `detail_tex`: `[RG = tangent micro-normal, B = multi-radius cavity AO, A = anisotropic strata/brush]`
  - `ground_tex`: `[RG = height-derived ground normal, B = ground height (pebbles/clumps/cracks), A = albedo breakup]`
- Uses `std::thread::scope` parallel row strips on `#[cfg(not(target_arch = "wasm32"))]` and a deterministic direct loop on `#[cfg(target_arch = "wasm32")]`.
- Also provides `downsample_rgba8_mip` (including normal-renormalized box filtering) for Metal mip chain generation.

### 3.3 Shared GPU Frame Packing & NDC Z Projection (`src/render/frame_pack.rs`)
Extract all platform-independent GPU structs, camera/shadow projection builders, and zero-allocation instance/HUD/grass batchers out of `src/render/metal.rs` into `src/render/frame_pack.rs`:
- `GpuInstance` (`96` bytes = `24` `f32`s): `model: [[f32; 4]; 4]`, `color: [f32; 4]`, `material: [f32; 4]`.
- `FrameUniforms` (`416` bytes = `104` `f32`s): exact 17-field layout matching `shaders.rs` (`view_proj`, `shadow_vp`, camera basis, sun, screen, FX, biome, weather, wind, 4 grass pushers).
- `DrawBatch { mesh_idx: usize, start: usize, count: usize }`.
- `build_frame_uniforms(snapshot, width, height, ndc_z_gl)` & `build_shadow_matrix(eye, fwd, alt, sun_dir, ndc_z_gl)`:
  - `ndc_z_gl = false` (**Metal**): Reversed-Z infinite perspective `[0, 1]` (`near = 0.25 -> 1.0`, `inf -> 0.0`, `GreaterEqual`, clear `0.0`) and `[0, 1]` orthographic shadow matrix (`near -> 0.0`, `far -> 1.0`, `LessEqual`, clear `1.0`).
  - `ndc_z_gl = true` (**WebGL2 / OpenGL ES 3.0**): Standard right-handed OpenGL `[-1, +1]` perspective (`near = 0.25 -> -1.0`, `far = 45_000.0 -> +1.0`, `gl.LEQUAL`, `gl.clearDepth(1.0)`) and `[-1, +1]` orthographic shadow matrix (`near -> -1.0`, `far -> +1.0`, `gl.LEQUAL`, `gl.clearDepth(1.0)`). Shadow sampling in GLSL ES 3.00 uses standard `vec3 uvd = (sp.xyz / max(sp.w, 1e-5)) * 0.5 + 0.5;`.
- `FramePacker` partitions `SceneSnapshot` into contiguous per-pass instance slices (`shadow`, `opaque`, back-to-front sorted `transparent`, `additive`), packs `HudQuad`s via `build_hud_quads`, collects frustum/distance-culled `GrassDrawSlice`s, and (on WASM) coalesces visible grass into contiguous `GrassInstance` batches (at most 4 draw calls for grass mesh IDs `44..48`).

### 3.4 Platform-Clean Shared Modules
- `src/observability.rs`: `Telemetry`, `TelemetrySnapshot`, `FrameMetrics`, `FrameHistogram`, and JSON helpers remain available on `wasm32`; `Config` CLI parsing (`pico-args`, `std::env::args`) and file-backed JSONL writing (`std::fs::File`) are gated under `#[cfg(not(target_arch = "wasm32"))]`.
- `src/sim/multiplayer.rs`: guards `std::env::var("USER")` with `#[cfg(not(target_arch = "wasm32"))]`.
- `src/audio/mod.rs`: exposes `AudioEngine::render_stereo_pcm(&mut self, out: &mut [f32])` and `AudioEngine::sample_rate() -> f32` (`44100.0`). On `wasm32`, `src/web.rs` supports direct zero-overhead `44100 Hz` output plus an inline zero-allocation linear stereo resampler when the browser `AudioContext` runs at `48000 Hz` (or any other host sample rate).

## 4. Browser Network Bridge (`src/net/ws_wasm.rs` + `src/net/transport.rs`)

`NetClient` preserves its exact public API (`fetch_health`, `fetch_rooms`, `create_room`, `connect`, `send`, `disconnect`, `poll_lobby_events`, `poll_events`, `state`, `ping_ms`, `is_connected`) across native and browser targets.

- **Monotonic Clock**: `transport.rs` replaces direct `std::time::Instant` calls with a lightweight `ClockInstant` wrapper backed by `std::time::Instant` on native and imported `js_now_ms()` (`performance.now()`) on `wasm32`, eliminating runtime panics from `std::time::Instant::now()` on `wasm32-unknown-unknown`.
- **Shared JSON & Binary Protocol**: Reuses the exact `parse_health_json`, `parse_rooms_json`, `parse_room_created_json`, `format_room_create_json`, and `ClientMsg`/`ServerMsg` binary codec.
- **Imported JS Host Functions (`env` module)**:
  - `js_now_ms() -> f64`
  - `js_http_get(req_id: u32, url_ptr: *const u8, url_len: usize)`
  - `js_http_post(req_id: u32, url_ptr: *const u8, url_len: usize, body_ptr: *const u8, body_len: usize)`
  - `js_ws_connect(conn_id: u32, url_ptr: *const u8, url_len: usize)`
  - `js_ws_send(conn_id: u32, ptr: *const u8, len: usize)`
  - `js_ws_close(conn_id: u32)`
- **Exported WASM Callbacks**:
  - `of_net_http_done(req_id: u32, status: u32, body_ptr: *const u8, body_len: usize, rtt_ms: u32)`
  - `of_net_ws_open(conn_id: u32)` (immediately flushes queued `ClientMsg::Join` binary frame and emits `RawWsEvent::Connected`)
  - `of_net_ws_message(conn_id: u32, ptr: *const u8, len: usize)`
  - `of_net_ws_close(conn_id: u32, code: u32)`
  - `of_net_ws_error(conn_id: u32, msg_ptr: *const u8, msg_len: usize)`

## 5. Zero-Copy Linear-Memory WASM C-ABI (`src/web.rs` + `web/wasm/`)

All frame data is read directly out of WASM linear memory via typed array views (`Float32Array`, `Uint32Array`, `Uint8Array`) with zero serialization overhead:

- **Allocator**: `of_alloc(len) -> *mut u8`, `of_free(ptr, len)`
- **Lifecycle & Config**: `of_init(seed, width, height)`, `of_configure_mp(room_ptr, room_len, name_ptr, name_len, auto_join)`, `of_set_server_url(url_ptr, url_len)`, `of_resize(width, height)`
- **Input**: `of_key(key_idx, down)`, `of_text_char(byte)`, `of_backspace()`, `of_mouse_move(x, y, dx, dy)`, `of_mouse_button(btn, down)`, `of_wheel(dy, precise)`, `of_gamepad(connected, lx, ly, rx, ry, lt, rt, buttons_mask)`, `of_set_cursor_locked(locked)`, `of_clear_inputs()`
- **Frame Step**: `of_frame(dt_sec) -> u32` returning bitmask flags:
  - `bit 0 (1)`: `map_meshes_dirty` (JS calls `of_rebuild_map_meshes()` and re-uploads mesh `0` `Terrain` and mesh `23` `PlanetSphere`)
  - `bit 1 (2)`: `cursor_locked` (`GamePhase::Playing`)
  - `bit 2 (4)`: `in_lobby_text_input` (`GamePhase::Lobby && code_focused`)
- **Textures**: `of_bake_textures()`, `of_tex_dim() -> 512`, `of_noise_tex_ptr()`, `of_detail_tex_ptr()`, `of_ground_tex_ptr()`, `of_font_tex_ptr()`, `of_font_tex_width() -> 128`, `of_font_tex_height() -> 48`
- **Meshes (`0..44` scene `MeshId` + `44..48` grass meshes = `48` total)**: `of_mesh_count() -> 48`, `of_rebuild_map_meshes()`, `of_mesh_verts_ptr(id)`, `of_mesh_verts_len(id)` (`f32` count, stride `12` floats = `48` bytes), `of_mesh_indices_ptr(id)`, `of_mesh_indices_len(id)` (`u32` count)
- **Frame Buffers**: `of_uniforms_ptr()`, `of_uniforms_f32_len() -> 104`, `of_lights_ptr()`, `of_lights_count()`, `of_hud_quads_ptr()`, `of_hud_quads_count()`
- **Draw Batches (`pass`: `0=shadow`, `1=opaque`, `2=additive`, `3=grass`, `4=transparent`)**: `of_instances_ptr(pass)`, `of_instances_count(pass)` (`24` floats = `96` bytes per `GpuInstance`), `of_batch_count(pass)`, `of_batch_mesh_id(pass, idx)`, `of_batch_first(pass, idx)`, `of_batch_count_inst(pass, idx)`
- **Audio**: `of_audio_sample_rate() -> 44100`, `of_audio_set_sample_rate(rate_hz)`, `of_audio_render(out_ptr, frames)`

Exact byte offsets, strides, key enum indices, and JS integration examples are maintained in `web/wasm/ABI.md`.

## 6. Static Deployment Plan (GitHub Pages / `theourban.com`)

- **Track 1 (this PR)**: Rust engine `wasm32-unknown-unknown` core, shared `textures.rs` & `frame_pack.rs`, `ws_wasm.rs`, `web/wasm` cdylib crate, `web/wasm/ABI.md`, and CI WASM build/clippy/size check.
- **Track 2 (`web-frontend-eng`)**: Pure static frontend (`web/index.html`, `web/webgl2.js`, `web/app.js`, `web/audio-worklet.js` / `ScriptProcessorNode` fallback) loading `orbital_front_web.wasm` directly with `WebAssembly.instantiateStreaming`, GLSL ES 3.00 shaders porting `src/render/shaders.rs`, pointer lock + URL params (`?room=XK42&name=PILOT`), and GitHub Pages workflow publishing to `theourban.com`.

## 7. Verification Strategy

1. **Native Regression Suite**: `cargo fmt --check`, `cargo test` (existing `284+` tests plus new `textures` & `frame_pack` parity tests), `cargo clippy --all-targets -- -D warnings`, `cargo test --manifest-path server/Cargo.toml`, `diff -u src/net/protocol.rs server/src/protocol.rs` empty, macOS release binary `< 1088 KiB` with `0` `flt2dec` and `0` `objc_msgSend`.
2. **WASM Build & Binary Audit**: `cargo fmt --manifest-path web/wasm/Cargo.toml --check`, `cargo clippy --manifest-path web/wasm/Cargo.toml --target wasm32-unknown-unknown -- -D warnings`, `cargo build --manifest-path web/wasm/Cargo.toml --target wasm32-unknown-unknown --release`, inspect `.wasm` raw/gzipped sizes and parse the WebAssembly binary Import/Export sections to verify exact host imports (`js_*`) and complete `of_*` FFI exports.
3. **CI Gate**: `.github/workflows/ci.yml` compiles and clippy-checks `web/wasm` for `wasm32-unknown-unknown` on every PR and reports `.wasm` raw and gzipped sizes.
