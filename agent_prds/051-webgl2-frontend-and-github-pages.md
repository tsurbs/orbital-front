# PRD 051: Pure Static WebGL2 HDR Frontend, Web Audio, Browser Multiplayer & GitHub Pages / `theourban.com` Deployment

## 1. Objective

Deliver the zero-dependency static browser client for **ORBITAL FRONT** (`web/index.html`, `web/webgl2.js`, `web/audio-worklet.js`, `web/app.js`) powered by the `334 KiB` gzipped `orbital_front_web.wasm` core built in PRD 050, plus the static bundle builder (`scripts/build_web.sh`), automated GitHub Pages deployment (`.github/workflows/pages.yml`), and tagged native/web release packaging (`.github/workflows/release.yml`).

The browser client achieves 1:1 visual, audio, input, and multiplayer parity with the native macOS Metal build while shipping **100% pure static files** with zero build toolchains (`no npm`, `no bundlers`, `no frameworks`, `no external CDN scripts`, `no SharedArrayBuffer`).

## 2. Guardrails & Static Hosting Constraints

- **Zero JS Dependencies & Zero Bundlers**: Pure ES modules / vanilla JS files copied directly into `dist-web/` alongside `orbital_front_web.wasm`.
- **Zero `SharedArrayBuffer` / COOP-COEP Requirement**: GitHub Pages does not emit `Cross-Origin-Opener-Policy` or `Cross-Origin-Embedder-Policy` headers; audio streaming uses an `AudioWorkletProcessor` fed over `MessagePort` with zero-copy transferable `Float32Array` chunks.
- **Strictly Relative Asset URLs**: Every runtime reference (`./orbital_front_web.wasm`, `./app.js`, `./webgl2.js`, `./audio-worklet.js`) is relative so the exact same `dist-web/` directory works unchanged across:
  - `https://tsurbs.github.io/orbital-front/`
  - `https://orbital.theourban.com/`
  - `https://theourban.com/orbital-front/`
  - `http://localhost:8080/`
- **Native & Server Zero-Regression**: macOS Metal CI, `wasm32` CI, server CI, `diff -u src/net/protocol.rs server/src/protocol.rs`, `0` `objc_msgSend`, and `0` `flt2dec` symbols all remain green.

## 3. WebGL2 HDR Rendering Pipeline (`web/webgl2.js`)

A faithful 1:1 GLSL ES 3.00 (`#version 300 es`) translation of `src/render/shaders.rs` and `src/render/metal.rs`, driven directly by zero-copy WASM linear-memory views (`Float32Array`, `Uint32Array`, `Uint8Array`) freshly re-acquired from `wasmMemory.buffer` before every read:

### 3.1 Procedural Textures & Meshes
- **Textures**: Invokes `of_bake_textures()`, uploads `noise_tex`, `detail_tex`, and `ground_tex` (`512x512` `RGBA8`, `REPEAT`, `LINEAR_MIPMAP_LINEAR` + `generateMipmap` + optional `EXT_texture_filter_anisotropic` up to 8x) and `font_tex` (`128x48` `R8`, `UNPACK_ALIGNMENT = 1`, `UNPACK_FLIP_Y_WEBGL = false`, `CLAMP_TO_EDGE`, `NEAREST`), then calls `of_release_textures()` to reclaim ~3 MiB of WASM heap.
- **Meshes (`0..48`)**: Uploads all 44 scene `MeshId` meshes plus 4 outdoor grass meshes (`44..48`) with interleaved 48-byte `Vertex` stride (`pos3` loc `0`, `norm3` loc `1`, `uv2` loc `2`, `col4` loc `3`) and `UNSIGNED_INT` element index buffers. Whenever `of_frame(dt)` returns `bit 0` (`map_meshes_dirty`), invokes `of_rebuild_map_meshes()` and re-uploads mesh `0` (`Terrain`) and mesh `23` (`PlanetSphere`).
- **Instancing**: Per-pass dynamic `GpuInstance` VBOs (`96` bytes / 24 floats: `mat4 model` cols 0..3 at loc `4..7`, `vec4 inst_color` at loc `8`, `vec4 material` at loc `9` with `vertexAttribDivisor(loc, 1)`).
- **Uniform Buffers (`std140`)**:
  - Binding `0` — `FrameUniforms` (`416` bytes = `104` floats directly from `of_uniforms_ptr()`, OpenGL `[-1, +1]` clip-space Z).
  - Binding `1` — `PointLights` (`32 * 32 = 1024` bytes directly from `of_lights_ptr()`, active count in `u.fx_params.w`).

### 3.2 Render Passes (Exact Metal Parity)
1. **Directional Shadow Map (`pass 0`)**: `2048x2048` `DEPTH_COMPONENT24` depth texture FBO (`TEXTURE_COMPARE_MODE = COMPARE_REF_TO_TEXTURE`, `LEQUAL`, `LINEAR`, `CLAMP_TO_EDGE`), `gl.enable(gl.POLYGON_OFFSET_FILL)`, `gl.polygonOffset(2.5, 2.0)`, `gl.clearDepth(1.0)`, `gl.depthFunc(gl.LEQUAL)`, `gl.disable(gl.CULL_FACE)`. Sampled in `fs_opaque` with 12-tap Vogel-disk PCF (`sampler2DShadow`) using bottom-up WebGL2 shadow UVs (`uvd = (sp.xyz / max(sp.w, 1e-5)) * 0.5 + 0.5`). Skipped when `sun_dir.w <= 0.01`.
2. **HDR Offscreen Scene FBO** (`RGBA16F` when `EXT_color_buffer_float` or `EXT_color_buffer_half_float` is available and FBO-complete, graceful `RGBA8` fallback otherwise + `DEPTH_COMPONENT24` depth renderbuffer; DPR capped at `2.0`):
   - **Sky Dome (`fs_sky`)**: Fullscreen triangle (`(-1,-1), (3,-1), (-1,3)`), bottom-up `v_uv`, `ndc = v_uv * 2.0 - 1.0`, atmospheric Rayleigh/horizon scattering, drifting high-altitude clouds, deep-space starfield & nebula, sun disc, weather overcast & lightning.
   - **Opaque (`pass 1`) & Grass (`pass 3`)**: `DEPTH_TEST` on (`LEQUAL`), `depthMask(true)`, `BLEND` off, `CULL_FACE` off (matching Metal `MTLCullMode::None` + `!gl_FrontFacing` normal flip). Full 16-material `fs_opaque` Cook-Torrance PBR shader (terrain 5-biome height-blended rock/sand/moss/snow/salt/lava + concrete pads, paneled armor/hull, capital cruiser hull + lit viewports, orbital planet sphere + clouds + limb, animated water, ice, lava, bark, foliage SSS, rocks, interior deck plating, and outdoor grass with wind sway, 4 interactive grass pushers, IGN dither LOD, and SSS).
   - **Transparent (`pass 4`)**: `DEPTH_TEST` on (`LEQUAL`), `depthMask(false)`, `BLEND` `SRC_ALPHA, ONE_MINUS_SRC_ALPHA`, `CULL_FACE` off (front-face filtered clouds with Mie scattering, shield domes with Fresnel + wave grid, weather particles).
   - **Additive (`pass 2`)**: `DEPTH_TEST` on (`LEQUAL`), `depthMask(false)`, `BLEND` `SRC_ALPHA, ONE` (`ZERO, ONE` alpha), `CULL_FACE` off (blaster bolts, jet plumes, command post beacons, explosions).
3. **3-Level Kawase HDR Bloom Pyramid & ACES Filmic Composite**:
   - `bloom_0` (`w/2 x h/2`) bright-pass Karis-weighted extract -> `bloom_1` (`w/4 x h/4`) downsample -> `bloom_2` (`w/8 x h/8`) downsample -> additive tent upsample `bloom_2 -> bloom_1` (`ONE, ONE`) -> additive tent upsample `bloom_1 -> bloom_0` (`ONE, ONE`).
   - Final composite onto default framebuffer: HDR + `bloom_0 * 0.34`, re-entry plasma filaments, boost speed streaks, weather fog/lightning tint, radial vignette, split-tone grading, ACES filmic curve, saturation boost, gamma `1/2.2`, damage vignette, and 1-LSB dithering.
4. **Instanced 2D GPU HUD Pass**:
   - Single `gl.drawArraysInstanced` call over `HudQuad` instances (`64` bytes / 16 floats per quad from `of_hud_quads_ptr/count`), `DEPTH_TEST` off, `BLEND` `SRC_ALPHA, ONE_MINUS_SRC_ALPHA`.
   - Maps top-left pixel coordinates `[0..w, 0..h]` to WebGL2 NDC `(px.x * 2/w - 1, 1 - px.y * 2/h)` and supports all 5 HUD modes (`0=rect`, `1=glyph` with crisp nearest-neighbor `font_tex` + drop shadow, `2=circle/arc`, `3=diamond`, `4=line`).

## 4. Web Audio Streaming (`web/audio-worklet.js`)

- Registers `OrbitalAudioProcessor` (`orbital-audio-processor`) with a pre-allocated stereo `Float32Array` ring buffer (`16384` stereo frames = `32768` floats).
- Main thread initializes/resumes `AudioContext` on the first user click/keydown gesture (autoplay compliance), configures `of_audio_set_sample_rate(Math.round(audioCtx.sampleRate))`, and transfers `1024`-frame stereo `Float32Array` buffers via `port.postMessage(chunk, [chunk.buffer])` on low-water refill signals.
- Smoothly fades to silence on underrun (no audio clicks/pops) and provides a `ScriptProcessorNode` / silent fallback plus a non-intrusive mute toggle if `AudioWorklet` is unavailable.

## 5. App Shell, Input Bridge & Browser Multiplayer (`web/index.html`, `web/app.js`)

- **WASM Loader**: Uses `WebAssembly.instantiateStreaming(fetch('./orbital_front_web.wasm'), imports)` with an `ArrayBuffer` fallback for static hosts missing `application/wasm` MIME type.
- **Exact 6 `env.js_*` Host Imports**:
  - `js_now_ms`: `performance.now()`
  - `js_http_get` / `js_http_post`: `fetch()` with timeout (`10s`), RTT measurement, synchronous body copy before `await`, and `of_alloc` -> copy -> `of_net_http_done` -> `of_free`.
  - `js_ws_connect` / `js_ws_send` / `js_ws_close`: native binary `WebSocket` (`binaryType = 'arraybuffer'`) forwarding `onopen`, `onmessage`, `onclose`, `onerror` to `of_net_ws_*`.
- **URL Invite Parameters**: Parses `?room=`, `?name=`, `?server=`, and `?autojoin=` (`auto_join = 1` when `?room=` is present unless `autojoin=0`), calling `of_set_server_url` and `of_configure_mp` immediately after `of_init`.
- **Input Parity**:
  - Full 43-key `KeyboardEvent.code -> key_idx (0..=42)` mapping (`W..X`), preventing browser defaults on `Space`, `Tab`, `Arrow*`, `F3`, and `Backspace`.
  - When `in_lobby_text_input` (`bit 2`) is active, forwards printable ASCII characters (`of_text_char`), clipboard paste, and `Backspace` (`of_backspace`), while still passing `Enter`/`Escape`.
  - Exact HiDPI drawable pixel mouse mapping `(clientX - rect.left) * (canvas.width / rect.width)`, Pointer Lock engagement on canvas click while `cursor_locked` (`bit 1`) is true, automatic `exitPointerLock()` when `cursor_locked` transitions to `0`, lock-settle spike suppression, trackpad/mouse wheel normalization (`-ev.deltaY`), `blur`/`visibilitychange` input reset (`of_clear_inputs()`), and standard W3C Gamepad API polling (`of_gamepad` with negated `axes[1]`/`axes[3]`).
- **QA Instrumentation**: Exposes `window.__orbitalFront = { getStats }` returning renderer/frame/FPS/WASM/HUD/pointer/audio status for automated browser verification.

## 6. Build Script, GitHub Pages & Release Automation

- **`scripts/build_web.sh`**: Compiles `web/wasm` for `wasm32-unknown-unknown --release`, runs `node --check` on `web/*.js` when Node is installed, populates `dist-web/` (`index.html`, `app.js`, `webgl2.js`, `audio-worklet.js`, `orbital_front_web.wasm`, `.nojekyll`), and reports exact raw and gzipped sizes for every file and the combined bundle. `dist-web/` is added to `.gitignore`.
- **`.github/workflows/pages.yml`**: Builds `dist-web/` on `push` to `main` and `workflow_dispatch`, deploying via `actions/configure-pages@v5`, `actions/upload-pages-artifact@v3`, and `actions/deploy-pages@v4`.
- **`.github/workflows/release.yml`**: On `v*` tags or `workflow_dispatch`, builds the native macOS arm64 release binary (ad-hoc signed with `codesign --force --sign -`) and the static web bundle, publishing `orbital-front-macos-arm64`, `orbital-front-macos-arm64.tar.gz`, `orbital-front-macos-arm64.zip`, `orbital-front-web-static.tar.gz`, and `SHA256SUMS.txt` to GitHub Releases.
- **`.github/workflows/ci.yml`**: Adds a lightweight JS syntax verification (`node --check web/*.js`) and static web bundle check (`./scripts/build_web.sh`).

## 7. Verification Plan

1. `./scripts/build_web.sh` succeeds cleanly and prints raw + gzipped sizes of every asset in `dist-web/`.
2. `node --check web/app.js web/webgl2.js web/audio-worklet.js` passes with zero syntax errors.
3. Local headless Playwright / browser WebGL2 smoke check verifies zero console/page/shader errors, active `of_frame` progression, non-zero rendered draw calls & HUD quads, and clean non-blank framebuffer output.
4. Full Rust & CI parity suite passes: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo clippy --manifest-path web/wasm/Cargo.toml --target wasm32-unknown-unknown -- -D warnings`, `cargo build --manifest-path web/wasm/Cargo.toml --target wasm32-unknown-unknown --release`, `cargo test --manifest-path server/Cargo.toml`, `diff -u src/net/protocol.rs server/src/protocol.rs`, `0` `objc_msgSend`, `0` `flt2dec`.
