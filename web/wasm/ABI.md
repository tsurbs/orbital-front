# ORBITAL FRONT — Zero-Copy WebAssembly C-ABI Specification (`web/wasm`)

`orbital_front_web.wasm` is a standalone `wasm32-unknown-unknown` `cdylib` with **zero external WASM/JS binding crates** (`no wasm-bindgen`, `no web-sys`, `no js-sys`, `no WASI`).

All pointers returned by `of_*` functions are byte offsets into `instance.exports.memory.buffer`.
**Important**: Always re-acquire `new Float32Array(memory.buffer, ...)`, `new Uint32Array(memory.buffer, ...)`, or `new Uint8Array(memory.buffer, ...)` after any WASM call that can allocate (e.g. `of_init`, `of_bake_textures`, `of_frame`, `of_alloc`, `of_rebuild_map_meshes`), since linear memory growth detaches prior `ArrayBuffer` views.

---

## 1. Host Imports (`"env"` Module — Exactly 6 Functions)

Pass an `{ env: { ... } }` import object to `WebAssembly.instantiateStreaming(fetch(...), imports)`:

| Import Name | Signature | Semantics |
|---|---|---|
| `js_now_ms` | `() -> f64` | Returns `performance.now()` (monotonic milliseconds). |
| `js_http_get` | `(req_id: u32, url_ptr: u32, url_len: u32) -> void` | Read UTF-8 URL from `memory`, run `fetch(url, { headers: { Accept: "application/json" } })`. On completion (or network error), allocate body via `of_alloc`, copy bytes, call `of_net_http_done(req_id, status, body_ptr, body_len, rtt_ms)` (`status = 0` on fetch exception), then `of_free(body_ptr, body_len)`. |
| `js_http_post` | `(req_id: u32, url_ptr: u32, url_len: u32, body_ptr: u32, body_len: u32) -> void` | Same as `js_http_get`, using `method: "POST"`, `Content-Type: "application/json"`, and UTF-8 body copied from `(body_ptr, body_len)` **synchronously before awaiting**. |
| `js_ws_connect` | `(conn_id: u32, url_ptr: u32, url_len: u32) -> void` | Create `const ws = new WebSocket(url); ws.binaryType = "arraybuffer";` and store in a `Map(conn_id -> ws)`. Wire `onopen -> of_net_ws_open(conn_id)`, `onmessage -> of_net_ws_message(conn_id, ptr, len)` (copy `ArrayBuffer` into `of_alloc` buffer, then `of_free`), `onclose -> of_net_ws_close(conn_id, ev.code)`, `onerror -> of_net_ws_error(conn_id, ptr, len)`. |
| `js_ws_send` | `(conn_id: u32, ptr: u32, len: u32) -> void` | Copy slice `new Uint8Array(memory.buffer, ptr, len)` (or `.slice()`) and call `ws.send(bytes)` if `ws.readyState === WebSocket.OPEN`. |
| `js_ws_close` | `(conn_id: u32) -> void` | Close and remove `conn_id` from the `WebSocket` map (`ws.close(1000)`). |

---

## 2. Exported Functions (`instance.exports`)

### 2.1 Memory Allocator (8-Byte Aligned)
| Export | Signature | Notes |
|---|---|---|
| `of_alloc` | `(len: u32) -> u32` | Allocates `len` bytes aligned to `8` bytes (valid for `u8`, `u32`, `f32`, `f64`). |
| `of_free` | `(ptr: u32, len: u32) -> void` | Frees a buffer previously returned by `of_alloc(len)` with the exact same `len`. |

### 2.2 Lifecycle & Configuration
| Export | Signature | Notes |
|---|---|---|
| `of_init` | `(seed: u32, width: u32, height: u32) -> void` | Initializes simulation, headless audio synth, telemetry, grass field, and builds all 48 meshes. `width`/`height` are drawable canvas pixels (`clientWidth * dpr`, `clientHeight * dpr`). |
| `of_configure_mp` | `(room_ptr: u32, room_len: u32, name_ptr: u32, name_len: u32, auto_join: u32) -> void` | Configures multiplayer callsign (`name`) and optional `room` code from URL params (`?room=XK42&name=PILOT`). If `auto_join != 0`, immediately connects to `room` (or `"QUICK"` if `room_len == 0`). If `auto_join == 0` and `room_len > 0`, pre-fills the Lobby room code field. |
| `of_set_server_url` | `(url_ptr: u32, url_len: u32) -> void` | Optional override for multiplayer server URL (default is live Google Cloud Run `wss://orbital-front-mp-124864086606.us-east1.run.app`). |
| `of_resize` | `(width: u32, height: u32) -> void` | Updates drawable viewport size in pixels. |

### 2.3 Input Forwarding
| Export | Signature | Notes |
|---|---|---|
| `of_key` | `(key_idx: u32, down: u32) -> void` | Key state (`down = 1` press, `0` release). See Section 5 for exact `key_idx` table (`0..=42`). |
| `of_text_char` | `(byte: u8) -> void` | Pushes one ASCII character into the Lobby room code input (`A-Z`, `a-z`, `0-9`, `-`, `_`). |
| `of_backspace` | `() -> void` | Signals Backspace in Lobby text input. |
| `of_mouse_move` | `(x: f32, y: f32, dx: f32, dy: f32) -> void` | `x, y`: top-left drawable canvas pixel coordinates (`0..width`, `0..height`). `dx, dy`: relative pointer movement (`event.movementX`, `event.movementY`). Applied when cursor is locked or a mouse button is held. |
| `of_mouse_button` | `(btn: u32, down: u32) -> void` | Matches DOM `MouseEvent.button`: `0` = left, `1` = middle, `2` = right. |
| `of_controls_export` | `(out_ptr: u32, cap: u32) -> u32` | Serializes active `ControlBindings` as pure ASCII into `out_ptr` (up to `cap` bytes) and returns byte length. |
| `of_controls_import` | `(ptr: u32, len: u32) -> void` | Imports a serialized ASCII `ControlBindings` string (e.g. from `localStorage.orbital_front_controls`). |
| `of_campaign_export` | `(out_ptr: u32, cap: u32) -> u32` | Serializes active or saved Galactic Campaign state as pure ASCII `V1` payload into `out_ptr` (up to `cap` bytes, recommended `1024`) and returns byte length (`0` if no campaign exists). |
| `of_campaign_import` | `(ptr: u32, len: u32) -> u32` | Imports a serialized ASCII `V1` Galactic Campaign save string (e.g. from `localStorage.orbital_front_campaign`). Returns `1` on valid parse & load, `0` on invalid/corrupt payload. |
| `of_wheel` | `(dy: f32, precise: u32) -> void` | Vertical scroll delta (`precise = 1` for trackpad pixel deltas, `0` for stepped mouse wheel). |
| `of_gamepad` | `(connected: u32, lx: f32, ly: f32, rx: f32, ry: f32, lt: f32, rt: f32, buttons_mask: u32) -> void` | Standard Xbox/W3C gamepad poll. **`ly` and `ry` use `+1.0 = up`, `-1.0 = down`** (negate browser `gp.axes[1]` and `gp.axes[3]`). `lt`/`rt` in `[0.0, 1.0]`. See Section 6 for `buttons_mask` bits. |
| `of_touch_move` | `(active: u32, strafe: f32, forward: f32) -> void` | Smooth analog mobile virtual-joystick movement (`strafe` in `[-1, 1]` right+, `forward` in `[-1, 1]` up+, clamped to unit disk; `active = 0` zeroes movement). Combines into `ControlBindings::move_stick` across infantry, hover tank, and starfighter while enabling `using_touch` without flipping `using_gamepad`. |
| `of_touch_mode` | `(active: u32) -> void` | Explicitly sets mobile touch input mode (`1` = touch active & aim-assist eligible, clearing `using_gamepad`; `0` = clears `using_touch` on genuine desktop mouse/keyboard input). |
| `of_set_hardware_keyboard` | `(connected: u32) -> void` | Sets physical hardware keyboard presence/activity (`1` = desktop browser or real trusted physical `keydown` on mobile -> shows keyboard prompts & `KEYBOARD & MOUSE` Controls tab; `0` = mobile touch-only device with zero keyboard UI clutter). |
| `of_set_cursor_locked` | `(locked: u32) -> void` | Syncs browser Pointer Lock (or mobile touch-gameplay aim lock) state (`1` = locked, `0` = unlocked). |
| `of_clear_inputs` | `() -> void` | Clears all held keys/buttons (call on `window.blur` / `visibilitychange`). |

### 2.4 Simulation Step & Frame Flags
| Export | Signature | Notes |
|---|---|---|
| `of_frame` | `(dt_sec: f32) -> u32` | Runs fixed 60 Hz sim ticks, updates grass chunks, and packs `FrameUniforms`, point lights, per-pass draw batches, and HUD quads. Returns bitmask flags: |

**`of_frame` return bitmask:**
- `bit 0` (`1`): **`map_meshes_dirty`** — call `of_rebuild_map_meshes()` and re-upload GPU VBO/IBO for mesh `0` (`Terrain`) and mesh `23` (`PlanetSphere`).
- `bit 1` (`2`): **`cursor_locked`** — `1` when in `GamePhase::Playing` (canvas should request Pointer Lock on click; exit Pointer Lock when `0`).
- `bit 2` (`4`): **`in_lobby_text_input`** — `1` when in `GamePhase::Lobby` with room-code input focused (route printable key presses to `of_text_char` and Backspace to `of_backspace`).
- `bit 3` (`8`): **`controls_dirty`** — `1` when player modified control bindings or input tuning (call `of_controls_export` and save to `localStorage.orbital_front_controls`).
- `bit 4` (`16`): **`campaign_dirty`** — `1` when Galactic Campaign state changed (new galaxy, purchase, battle resolution, or save & title; call `of_campaign_export` and save to `localStorage.orbital_front_campaign`).

### 2.5 Procedural PBR & Font Textures
| Export | Signature | Format & Size |
|---|---|---|
| `of_bake_textures` | `() -> void` | Idempotent. Bakes all three `512x512` `RGBA8` PBR textures + `128x48` `R8` font atlas. May be called before or after `of_init`. |
| `of_release_textures` | `() -> void` | Optional: frees CPU-side texture copies (~3 MiB) and the lazily assembled GLSL ES 3.00 shader staging buffer after WebGL2 upload/compilation. |
| `of_tex_dim` | `() -> u32` | `512` (width & height of `noise`, `detail`, `ground`). |
| `of_noise_tex_ptr` | `() -> u32` | `512 * 512 * 4` bytes `RGBA8` (`[fBm, Voronoi F1, grit, Voronoi edges]`). Upload as `gl.RGBA8` + `gl.generateMipmap(gl.TEXTURE_2D)`, wrap `REPEAT`, filter `LINEAR_MIPMAP_LINEAR`. |
| `of_detail_tex_ptr` | `() -> u32` | `512 * 512 * 4` bytes `RGBA8` (`[normal.xy, cavity AO, strata/brush]`). |
| `of_ground_tex_ptr` | `() -> u32` | `512 * 512 * 4` bytes `RGBA8` (`[ground normal.xy, height, albedo breakup]`). |
| `of_font_tex_ptr` | `() -> u32` | `128 * 48` bytes `R8` (`gl.R8`, `gl.RED`, `gl.UNSIGNED_BYTE`, `gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1)`), wrap `CLAMP_TO_EDGE`, filter `NEAREST`. |
| `of_font_tex_width` | `() -> u32` | `128` |
| `of_font_tex_height` | `() -> u32` | `48` |

### 2.5b Shared GLSL ES 3.00 Shaders (`16` Stages, Single Source with Android GLES3)
| Export | Signature | Notes |
|---|---|---|
| `of_shader_count` | `() -> u32` | Returns `16` (5 vertex stages + 11 fragment stages for all 11 WebGL2 programs). |
| `of_shader_src_ptr` | `(id: u32) -> u32` | Pointer to UTF-8 assembled GLSL ES 3.00 source for stage `id` (`0..16`). Lazily builds one contiguous staging buffer freed by `of_release_textures()`. |
| `of_shader_src_len` | `(id: u32) -> u32` | UTF-8 byte length of stage `id` (`0` if out of range). Decode via `new TextDecoder().decode(new Uint8Array(memory.buffer, ptr, len))`. |

**Stage IDs (`id` argument, matching `src/render/glsl_es3.rs::ShaderStage`):**
- Vertex stages: `0 = vs_shadow`, `1 = vs_fullscreen`, `2 = vs_sky`, `3 = vs_scene`, `4 = vs_hud`
- Fragment stages: `5 = fs_shadow`, `6 = fs_sky`, `7 = fs_opaque`, `8 = fs_grass`, `9 = fs_transparent`, `10 = fs_additive`, `11 = fs_bloom_extract`, `12 = fs_bloom_down`, `13 = fs_bloom_up`, `14 = fs_composite`, `15 = fs_hud`

### 2.6 Procedural 3D Meshes (`48` Meshes Total)
Mesh IDs `0..44` correspond to `MeshId` (`0 = Terrain`, `23 = PlanetSphere`, ..., `43 = TechConsole`); IDs `44..48` are the 4 outdoor grass/ground-cover meshes (`GrassMeshKind` `0..4`).

| Export | Signature | Notes |
|---|---|---|
| `of_mesh_count` | `() -> u32` | `48` (`44` scene meshes + `4` grass meshes). |
| `of_rebuild_map_meshes` | `() -> void` | Rebuilds `Terrain` (`id = 0`) and `PlanetSphere` (`id = 23`) and clears `map_meshes_dirty`. |
| `of_mesh_verts_ptr` | `(id: u32) -> u32` | Pointer to interleaved `f32` vertex buffer. |
| `of_mesh_verts_len` | `(id: u32) -> u32` | **Number of `f32` scalars** (`vertex_count * 12`). Construct `new Float32Array(mem, ptr, len)` directly. |
| `of_mesh_indices_ptr` | `(id: u32) -> u32` | Pointer to `u32` triangle index buffer (`gl.UNSIGNED_INT`). |
| `of_mesh_indices_len` | `(id: u32) -> u32` | **Number of `u32` indices**. Construct `new Uint32Array(mem, ptr, len)` directly. |

**`Vertex` layout (`48` bytes = `12` `f32`s per vertex):**
- offset `0` (`3` floats): `position` (`vec3`)
- offset `12` (`3` floats): `normal` (`vec3`)
- offset `24` (`2` floats): `uv` (`vec2`)
- offset `32` (`4` floats): `color` (`vec4`)

### 2.7 Per-Frame Uniforms, Lights, HUD Quads & Draw Batches
| Export | Signature | Notes |
|---|---|---|
| `of_uniforms_ptr` | `() -> u32` | Pointer to `FrameUniforms` (`104` `f32`s = `416` bytes). |
| `of_uniforms_f32_len` | `() -> u32` | `104` (`new Float32Array(mem, ptr, 104)`). |
| `of_lights_ptr` | `() -> u32` | Pointer to `PointLight[]` (`8` `f32`s = `32` bytes each, max `32`). |
| `of_lights_count` | `() -> u32` | Number of active `PointLight` structs (`0..=32`). Float count = `count * 8`. |
| `of_hud_quads_ptr` | `() -> u32` | Pointer to `HudQuad[]` (`16` `f32`s = `64` bytes each). |
| `of_hud_quads_count` | `() -> u32` | Number of `HudQuad` instances. Float count = `count * 16`. |
| `of_instances_ptr` | `(pass: u32) -> u32` | Pointer to contiguous `GpuInstance[]` for `pass` (`24` `f32`s = `96` bytes each). |
| `of_instances_count` | `(pass: u32) -> u32` | Number of `GpuInstance` structs in `pass`. Float count = `count * 24`. |
| `of_batch_count` | `(pass: u32) -> u32` | Number of instanced draw batches in `pass`. |
| `of_batch_mesh_id` | `(pass: u32, idx: u32) -> u32` | Mesh ID in `0..48` for batch `idx`. |
| `of_batch_first` | `(pass: u32, idx: u32) -> u32` | **0-based instance offset** into `of_instances_ptr(pass)`. |
| `of_batch_count_inst` | `(pass: u32, idx: u32) -> u32` | Instance count for `gl.drawElementsInstanced`. |

**Pass IDs (`pass` argument):**
- `0` — **Shadow**: Depth-only directional shadow map (`2048x2048`, `gl.LEQUAL`, `gl.clearDepth(1.0)`, `gl.polygonOffset(2.5, 2.0)`). Skip if `uniforms.sun_dir.w <= 0.01`.
- `1` — **Opaque**: Main HDR PBR opaque geometry (`gl.LEQUAL`, depth write enabled, cull disabled).
- `2` — **Additive**: Additive HDR glow (`BlasterBolt`, beacons, explosions; depth test `gl.LEQUAL`, depth write `false`, blend `SRC_ALPHA, ONE` / `ZERO, ONE`).
- `3` — **Grass**: Outdoor ground-cover instances (`detail_id == 16.0`, meshes `44..48`, at most 4 draw calls; rendered with the **same Opaque PBR shader & depth state** as pass `1`!).
- `4` — **Transparent**: Back-to-front sorted alpha-blended `CloudPuff`, `ShieldDome`, and weather particles (`did == 5` / `did == 7`; depth test `gl.LEQUAL`, depth write `false`, blend `SRC_ALPHA, ONE_MINUS_SRC_ALPHA`, render **after Opaque+Grass and before Additive**!).

### 2.8 Procedural Stereo Web Audio
| Export | Signature | Notes |
|---|---|---|
| `of_audio_sample_rate` | `() -> u32` | Returns native synth rate (`44100`). |
| `of_audio_set_sample_rate` | `(rate_hz: u32) -> void` | Call once with `Math.round(audioCtx.sampleRate)` (e.g. `44100` or `48000`). Uses zero-overhead direct synthesis at `44100 Hz` and click-free stateful linear stereo resampling at any other browser rate. |
| `of_audio_render` | `(out_ptr: u32, frames: u32) -> void` | Writes `frames * 2` interleaved stereo `f32` samples (`[L0, R0, L1, R1, ...]`) bounded in `[-1.0, 1.0]` into `out_ptr` (allocated once via `of_alloc(frames * 8)`). |

### 2.9 Controller & Web Haptics Output
| Export | Signature | Notes |
|---|---|---|
| `of_haptics_take` | `() -> u32` | Returns and clears the latest throttled dual-motor haptic cue produced by `of_frame(dt_sec)` (`0` = none). Respects the shared Pause menu `[H] HAPTICS: ON/OFF` (`[LB]` on gamepad) toggle. Bit layout: `bits 0..=7 = duration_ms (u8)`, `bits 8..=15 = strongMagnitude * 255 (u8)`, `bits 16..=23 = weakMagnitude * 255 (u8)`, `bits 24..=31 = cue_id + 1 (1..=22, PRD 062)`. |

### 2.10 Network Host Callbacks
| Export | Signature | Notes |
|---|---|---|
| `of_net_http_done` | `(req_id: u32, status: u32, body_ptr: u32, body_len: u32, rtt_ms: u32) -> void` | Settles `js_http_get` / `js_http_post`. Pass `status = 0` on fetch error. |
| `of_net_ws_open` | `(conn_id: u32) -> void` | Signals `WebSocket.onopen`; Rust immediately flushes queued `ClientMsg::Join` via `js_ws_send`. |
| `of_net_ws_message` | `(conn_id: u32, ptr: u32, len: u32) -> void` | Delivers an incoming binary `WebSocket` frame. |
| `of_net_ws_close` | `(conn_id: u32, code: u32) -> void` | Signals `WebSocket.onclose`. |
| `of_net_ws_error` | `(conn_id: u32, msg_ptr: u32, msg_len: u32) -> void` | Signals `WebSocket.onerror` (optional UTF-8 message). |

---

## 3. Exact GPU Struct Memory Layouts (std140 / Tight Float Arrays)

### `FrameUniforms` (`416` bytes = `104` `f32`s, std140-compatible UBO!)
| Float Offset | Byte Offset | Type | Field |
|---:|---:|---|---|
| `0` | `0` | `mat4` (column-major) | `view_proj` (OpenGL `[-1, +1]` Z, near `0.25`, far `45000.0`) |
| `16` | `64` | `mat4` (column-major) | `shadow_vp` (OpenGL `[-1, +1]` Z) |
| `32` | `128` | `vec4` | `camera_pos` (`xyz = eye`, `w = altitude`) |
| `36` | `144` | `vec4` | `camera_fwd` (`xyz = fwd`, `w = aspect`) |
| `40` | `160` | `vec4` | `camera_right` (`xyz = right`, `w = tan_half_fov * aspect`) |
| `44` | `176` | `vec4` | `camera_up` (`xyz = up`, `w = tan_half_fov`) |
| `48` | `192` | `vec4` | `sun_dir` (`xyz = sun_dir`, `w = shadow_fade`) |
| `52` | `208` | `vec4` | `sun_color` (`rgb = sun_color`, `w = time`) |
| `56` | `224` | `vec4` | `screen_params` (`width, height, 1/width, 1/height`) |
| `60` | `240` | `vec4` | `fx_params` (`reentry_intensity, damage_flash, speed_factor, light_count`) |
| `64` | `256` | `vec4` | `biome_zenith` |
| `68` | `272` | `vec4` | `biome_horizon` |
| `72` | `288` | `vec4` | `biome_pole` |
| `76` | `304` | `vec4` | `biome_ocean` |
| `80` | `320` | `vec4` | `weather_params` (`kind, intensity, lightning_flash, wetness`) |
| `84` | `336` | `vec4` | `wind_params` (`dir_x, dir_z, speed, grass_fade_end`) |
| `88..104` | `352..416` | `vec4[4]` | `grass_pushers[4]` (`[x, y, z, radius]`) |

### `GpuInstance` / `GrassInstance` (`96` bytes = `24` `f32`s)
| Float Offset | Byte Offset | Type | Field |
|---:|---:|---|---|
| `0` | `0` | `mat4` (`4 x vec4` columns) | `model` |
| `16` | `64` | `vec4` | `color` |
| `20` | `80` | `vec4` | `material` (`[metallic, roughness, emissive, detail_id]`) |

### `PointLight` (`32` bytes = `8` `f32`s, std140 array `[32]` = `1024` bytes)
| Float Offset | Byte Offset | Type | Field |
|---:|---:|---|---|
| `0` | `0` | `vec4` | `pos_radius` (`x, y, z, radius`) |
| `4` | `16` | `vec4` | `color_intensity` (`r, g, b, intensity`) |

### `HudQuad` (`64` bytes = `16` `f32`s)
| Float Offset | Byte Offset | Type | Field |
|---:|---:|---|---|
| `0` | `0` | `vec4` | `rect` (`[x, y, w, h]` top-left px, or `[x0, y0, x1, y1]` for lines) |
| `4` | `16` | `vec4` | `uv_rect` (`[u0, v0, u1, v1]` in `128x48` font atlas) |
| `8` | `32` | `vec4` | `color` (`[r, g, b, a]` straight-alpha sRGB) |
| `12` | `48` | `vec4` | `params` (`[mode, p1, p2, p3]`: `0=rect, 1=glyph, 2=circle, 3=diamond, 4=line`) |

---

## 4. WebGL2 NDC Z & Shadow Mapping Notes

Unlike Metal (`[0, 1]` reversed-Z), `of_frame` packs `FrameUniforms` with `ndc_z_gl = true`:
1. **Main Scene Pass**:
   - `view_proj` maps `-near (-0.25)` -> `-1.0` and `-far (-45000.0)` -> `+1.0`.
   - Use standard OpenGL depth buffer (`gl.DEPTH_COMPONENT32F` or `gl.DEPTH_COMPONENT24`), `gl.clearDepth(1.0)`, `gl.depthFunc(gl.LEQUAL)`.
2. **Shadow Map Pass (`2048x2048`, `gl.DEPTH_COMPONENT32F` / `gl.DEPTH_COMPONENT24`)**:
   - `shadow_vp` maps light `-near` -> `-1.0` and `-far` -> `+1.0`.
   - Render with `gl.clearDepth(1.0)`, `gl.depthFunc(gl.LEQUAL)`, `gl.enable(gl.POLYGON_OFFSET_FILL)`, `gl.polygonOffset(2.5, 2.0)`.
   - In GLSL ES 3.00 fragment shader (`sampler2DShadow` with `TEXTURE_COMPARE_MODE = COMPARE_REF_TO_TEXTURE`, `TEXTURE_COMPARE_FUNC = LEQUAL`):
     ```glsl
     vec3 uvd = (sp.xyz / max(sp.w, 1e-5)) * 0.5 + 0.5;
     // Note: WebGL2 texture origin is bottom-left (no Y flip needed!).
     if (uvd.x < 0.01 || uvd.x > 0.99 || uvd.y < 0.01 || uvd.y > 0.99 || uvd.z <= 0.0 || uvd.z >= 1.0) return 1.0;
     float ref = clamp(uvd.z - bias, 0.0, 1.0);
     ```
3. **HUD & Font Atlas Y Orientation**:
   - `vs_hud` maps top-left pixel coordinates `[0..w, 0..h]` to clip `[-1..+1, +1..-1]` (`y_ndc = 1.0 - px.y * screen_params.w * 2.0`), identical to Metal.
   - Because `font_tex` rows are stored top-to-bottom (`y = 0` is top of glyphs) and `UNPACK_FLIP_Y_WEBGL` defaults to `false`, `uv.y = 0` samples row 0 (top of glyphs) directly in WebGL2 — identical to Metal with no Y flip needed!

---

## 5. `of_key(key_idx, down)` Index Table (`0..=42`)

| `key_idx` | Key | `key_idx` | Key | `key_idx` | Key | `key_idx` | Key |
|---:|---|---:|---|---:|---|---:|---|
| `0` | `W` | `11` | `Shift` | `22` | `ArrowRight` | `33` | `BracketRight` (`]`) |
| `1` | `A` | `12` | `Control` | `23` | `ArrowUp` | `34` | `T` |
| `2` | `S` | `13` | `Tab` | `24` | `ArrowDown` | `35` | `P` |
| `3` | `D` | `14` | `Enter` | `25` | `F` | `36` | `N` |
| `4` | `Q` | `15` | `Escape` | `26` | `I` | `37` | `B` |
| `5` | `E` | `16` | `F3` | `27` | `J` | `38` | `M` |
| `6` | `R` | `17` | `Digit1` | `28` | `K` | `39` | `Digit5` |
| `7` | `V` | `18` | `Digit2` | `29` | `L` | `40` | `Digit6` |
| `8` | `C` | `19` | `Digit3` | `30` | `Z` | `41` | `H` |
| `9` | `G` | `20` | `Digit4` | `31` | `Alt` | `42` | `X` |
| `10` | `Space` | `21` | `ArrowLeft` | `32` | `BracketLeft` (`[`) | | |

---

## 6. `of_gamepad` `buttons_mask` Bit Layout

| Bit | Mask | Xbox / Standard Gamepad Button |
|---:|---:|---|
| `0` | `1 << 0` | `A` (`gp.buttons[0]`) |
| `1` | `1 << 1` | `B` (`gp.buttons[1]`) |
| `2` | `1 << 2` | `X` (`gp.buttons[2]`) |
| `3` | `1 << 3` | `Y` (`gp.buttons[3]`) |
| `4` | `1 << 4` | `LB` (`gp.buttons[4]`) |
| `5` | `1 << 5` | `RB` (`gp.buttons[5]`) |
| `6` | `1 << 6` | `L3` (`gp.buttons[10]`) |
| `7` | `1 << 7` | `R3` (`gp.buttons[11]`) |
| `8` | `1 << 8` | `DpadUp` (`gp.buttons[12]`) |
| `9` | `1 << 9` | `DpadDown` (`gp.buttons[13]`) |
| `10` | `1 << 10` | `DpadLeft` (`gp.buttons[14]`) |
| `11` | `1 << 11` | `DpadRight` (`gp.buttons[15]`) |
| `12` | `1 << 12` | `Menu` / Start (`gp.buttons[9]`) |
| `13` | `1 << 13` | `View` / Back (`gp.buttons[8]`) |
