# PRD 065 — Shared GLSL ES 3.00 Shader Single-Source Deduplication

## 1. Goal & Motivation

Prior to PRD 065, ORBITAL FRONT maintained two full, independent copies of its 11-program GLSL ES 3.00 HDR PBR shader pipeline:
1. ~1,413 lines embedded in `src/render/gles3.rs` for native Android OpenGL ES 3.0 (`aarch64-linux-android`).
2. ~1,470 lines embedded in `web/webgl2.js` for browser WebGL2 (`wasm32-unknown-unknown`).

In addition, `FS_OPAQUE` and `FS_GRASS` duplicated `sample_shadow_pcf`, `eval_pbr_light`, sky/ground ambient, IBL sky bounce, lightning, and point-light loops inside each file.

PRD 065 establishes a **single canonical Rust source** for all GLSL ES 3.00 shaders (`src/render/glsl_es3.rs`) consumed directly by both Android GLES3 and WebGL2 (via zero-copy WASM exports), eliminating shader drift, removing ~2,500 net source lines across the shader/renderer stack, and shrinking both `dist-web/` and Android native artifacts with zero visual or behavioral change.

---

## 2. Architecture

### 2.1 Single-Source Shader Module (`src/render/glsl_es3.rs`)
- Gated in `src/render/mod.rs` with `#[cfg(any(target_os = "android", target_arch = "wasm32", test))]` so macOS Metal release builds never compile or link GLSL ES 3.00 shader sources (0-byte macOS delta).
- Holds one canonical copy of all shared blocks and 16 unique shader stages (`ShaderStage` `0..16`: 5 vertex + 11 fragment stages covering all 11 programs):
  - Shared blocks: `GLSL_HEADER`, `GLSL_UNIFORMS_BLOCK`, `GLSL_COMMON_HELPERS`, `GLSL_SCENE_VARYINGS`, `FS_OPAQUE_DECLS`, `GLSL_PBR_HELPERS`.
  - Vertex bodies: `VS_SHADOW_BODY`, `VS_FULLSCREEN_BODY`, `VS_SKY_BODY`, `VS_SCENE_BODY`, `VS_HUD_BODY`.
  - Fragment bodies: `FS_SHADOW_BODY`, `FS_SKY_BODY`, `FS_OPAQUE_BODY`, `FS_GRASS_BODY`, `FS_TRANSPARENT_BODY`, `FS_ADDITIVE_BODY`, `FS_BLOOM_EXTRACT_BODY`, `FS_BLOOM_DOWN_BODY`, `FS_BLOOM_UP_BODY`, `FS_COMPOSITE_BODY`, `FS_HUD_BODY`.
- Deduplicates shared PBR lighting (`sample_shadow_pcf`, `eval_shadow`, `eval_pbr_light`, `eval_pbr_lighting`) between `FS_OPAQUE` and `FS_GRASS`, and shares `box_norm_off` and `GLSL_SCENE_VARYINGS` across scene fragment shaders.
- Uses compact formatting matching `src/render/shaders.rs` (stripped comments/indentation while preserving line breaks for shader compiler diagnostics).
- Exposes `shader_stage_parts(stage_id: usize)`, `stage_parts(stage: ShaderStage)`, and `assemble_all_stages()` (WASM/test).

### 2.2 Android GLES3 Simplification (`src/render/gles3.rs`)
- Imports `ShaderStage` and `stage_parts` directly from `crate::render::glsl_es3`, removing all embedded shader strings.
- Consolidates repeated buffer-orphaning (`orphan_and_upload`, `create_stream_ubo`), texture parameter setup (`set_tex_params`), instanced vertex attribute binding, table-driven sampler uniform binding, and Kawase bloom fullscreen draws.
- Preserves all PRD 061 performance optimizations (discard-free Early-Z `FS_OPAQUE`, dedicated `FS_GRASS`, sky dome last at `z = +1.0`, `GL_STREAM_DRAW` buffer orphaning, watertight backface culling, TBDR `glInvalidateFramebuffer`, `PERF`/`HIGH` modes, EGL context-loss recovery) and all `23/23` exported JNI symbols.

### 2.3 WebGL2 WASM Shader Export (`src/web.rs`, `web/wasm/src/lib.rs`, `web/wasm/ABI.md`, `web/webgl2.js`, `web/app.js`)
- Adds 3 flat C-ABI WASM exports:
  - `of_shader_count() -> u32` (`16`)
  - `of_shader_src_ptr(id: u32) -> *const u8`
  - `of_shader_src_len(id: u32) -> u32`
- Lazily assembles all 16 stages into one contiguous staging buffer on first query and frees it in `of_release_textures()` immediately after WebGL2 shader compilation and texture upload (zero retained heap copies).
- Removes all duplicate GLSL constants from `web/webgl2.js`; adds `WebGL2Renderer.initPrograms(exports, memory)` with declarative `PROGRAM_SPECS` and compact FBO/fullscreen/attribute helpers while maintaining zero per-frame JS allocations.
- `web/app.js` invokes `renderer.initPrograms(state.exports, state.memory)` prior to `renderer.uploadTextures(state.exports, state.memory)`.

---

## 3. Verified BEFORE → AFTER Metrics

### 3.1 Source Line Counts (`wc -l`)

| File | BEFORE | AFTER | Delta |
|---|---:|---:|---:|
| `src/render/glsl_es3.rs` (new) | 0 | 620 | +620 |
| `src/render/gles3.rs` | 3,444 | 1,769 | -1,675 |
| `src/render/mod.rs` | 134 | 136 | +2 |
| `src/web.rs` | 1,105 | 1,164 | +59 |
| `web/wasm/src/lib.rs` | 21 | 22 | +1 |
| `web/wasm/ABI.md` | 250 | 261 | +11 |
| `web/webgl2.js` | 2,394 | 879 | -1,515 |
| `web/app.js` | 1,733 | 1,734 | +1 |
| **Total (owned source files)** | **9,081** | **6,585** | **-2,496 (-27.5%)** |

### 3.2 Release Binary & Bundle Sizes

| Artifact | BEFORE Raw | AFTER Raw | Delta Raw | BEFORE Gzip | AFTER Gzip | Delta Gzip |
|---|---:|---:|---:|---:|---:|---:|
| macOS `target/release/orbital-front` | 1,131,584 B (1,105.06 KiB) | 1,131,584 B (1,105.06 KiB) | 0 B | 676,191 B | 676,191 B | 0 B |
| Web `dist-web/webgl2.js` | 95,847 B (93.60 KiB) | 33,224 B (32.45 KiB) | -62,623 B (-65.3%) | 23,408 B | 8,273 B | -15,135 B (-64.7%) |
| Web `dist-web/orbital_front_web.wasm` | 1,086,834 B (1,061.36 KiB) | 1,129,123 B (1,102.66 KiB) | +42,289 B | 418,991 B | 434,072 B | +15,081 B |
| **Web `dist-web/` TOTAL** | **1,292,764 B (1,262.46 KiB)** | **1,272,495 B (1,242.67 KiB)** | **-20,269 B (-19.79 KiB)** | **475,040 B (463.91 KiB)** | **475,002 B (463.87 KiB)** | **-38 B** |
| Android `liborbital_front_android.so` | 1,583,904 B (1,546.78 KiB) | 1,568,928 B (1,532.16 KiB) | -14,976 B | 866,297 B | 865,474 B | -823 B |
| Android Release APK | — | 1,622,808 B (1,584.77 KiB / 1.55 MiB) | < 5 MiB budget | — | — | `23/23` JNI OK |

---

## 4. Verification Summary

- `cargo fmt --check` (root, `server/`, `web/wasm/`, `android/rust/`): PASS
- `cargo clippy --all-targets -- -D warnings` (root, `server/`, `web/wasm/` `wasm32-unknown-unknown +simd128`, `android/rust/` `aarch64-linux-android`): PASS
- `cargo test`: 335 passed (root lib) + 1 passed (root bin) + 15 passed (`server/`): PASS
- `./scripts/build_web.sh` + `node --check web/*.js` + WASM shader export smoke test + Headless Chrome WebGL2 boot/shader compile verification: PASS (all 11 programs compiled & linked with zero errors)
- `./scripts/build_android_apk.sh`: PASS (`23/23` JNI symbols, JVM tests green, `1.55 MiB` APK)
- Guardrails: `0` new crates, `0` `objc_msgSend`, `0` `flt2dec`, empty `protocol.rs` diff
