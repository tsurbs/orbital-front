# PRD 001: Architecture & Observability

## 1. Vision & Constraints

**ORBITAL FRONT** is a single-player, continuous space-to-ground sci-fi combined-arms combat game inspired by *Star Wars Battlefront (2005)*, targeting Apple Silicon macOS with Metal GPU acceleration.

### Hard Constraints
- **Zero External Crate Dependencies**: `Cargo.toml` MUST contain an empty `[dependencies]` table. All math, RNG, PNG encoding, JSONL serialization, procedural geometry, simulation, AI, audio synthesis, and macOS Metal/AppKit/QuartzCore/CoreGraphics/AudioToolbox FFI bindings are implemented directly in pure Rust `std` (edition `2024`).
- **Binary Size Budget**: Stripped release binary `< 500 KB` (`target/release/orbital-front`).
- **Performance Budget**:
  - Fixed simulation tick: `60 Hz` (`dt = 1/60 s`, clamped accumulator `<= 0.1 s` to prevent spiral of death).
  - Frame rate on Apple M1 Pro (1280×720 / 1920×1080): `>= 60 FPS` sustained (`< 8.0 ms` GPU frame time, target `120 FPS` on ProMotion displays).
  - Zero per-frame heap allocations in the hot simulation/render loop after initial buffer warm-up.

## 2. Module Boundaries & Ownership

Strict directory partitioning enables parallel development without merge conflicts:

| Module / Path | Responsibility | Data Contract |
|---|---|---|
| `src/math.rs` | `Vec2`, `Vec3`, `Vec4`, `Mat4`, `Quat`, `Aabb`, `Transform`, `Rng`, reversed-Z perspective, `look_at_rh`, interpolation helpers | Shared value types (`#[repr(C)]` where GPU-bound) |
| `src/terrain_math.rs` | Pure analytical terrain heightfield `terrain_height(x, z)`, `terrain_normal(x, z)`, Command Post & Landing Pad coordinates | Shared by `procgen` (mesh) and `world`/`sim` (physics) |
| `src/types.rs` | `MeshId`, `Vertex`, `MeshData`, `RenderInstance`, `PointLight`, `HudState`, `SceneSnapshot`, `InputState`, `SoundEvent`, `EngineAudioState`, `CaptureShot` | Strict boundary contract across all subsystems |
| `src/observability.rs` | CLI `Config` parser, structured JSONL `Telemetry` logger, rolling frame-time histogram (`p50`/`p95`/`p99`/`fps`/`draw_calls`/`instances`), combat & transition event records | Used by `main`, `sim`, `render` |
| `src/procgen/` | Procedural mesh generation (`build_all_meshes`) for terrain, units, fighters, cruisers, buildings, VFX primitives | Outputs `Vec<(MeshId, MeshData)>` |
| `src/audio/` | Pure-Rust CoreAudio (`AudioToolbox` AudioQueue) procedural sci-fi synthesizer | Consumes `&[SoundEvent]` & `EngineAudioState` |
| `src/world/` | Static & dynamic world state: Command Posts, Capital Cruisers + subsystems, hangars, landing pads, ambient sky/cloud layout | Populates simulation entities |
| `src/sim/` | Fixed-timestep 60 Hz gameplay loop, infantry/starfighter physics, weapons, projectiles, Conquest rules, `SceneSnapshot` builder, deterministic `CaptureShot` generator | Produces `SceneSnapshot` + `Vec<SoundEvent>` |
| `src/ai/` | AI infantry squad state machine, starfighter dogfight/strafing/orbital pilot AI, capital ship turbolaser targeting | Reads world state, drives AI entities |
| `src/platform/` | Native macOS `AppKit`/`QuartzCore` FFI window, `CAMetalLayer`, keyboard/mouse input capture, pointer lock, live window capture helpers | Produces `InputState`, owns window & `CAMetalLayer` |
| `src/render/` | Native Metal FFI renderer: reversed-Z HDR PBR, shadow maps, atmosphere, cloud deck, bloom, ACES tonemapping, instanced HUD/font, offscreen texture readback + pure-Rust PNG encoder | Consumes `&SceneSnapshot`, outputs swapchain frame or PNG |
| `src/main.rs` | Entrypoint wiring CLI `Config` -> interactive loop, `--capture-dir` tour, or `--bench-frames` benchmark | Orchestrates subsystems |

## 3. CLI Interface

All flags are parsed manually in `src/observability.rs` (`Config::from_args`):

| Flag | Default | Purpose |
|---|---|---|
| `--capture-dir <path>` | `None` | Render deterministic verification shots (`CaptureShot` tour) offscreen to `<path>/<name>.png` and exit `0`. |
| `--bench-frames <n>` | `None` | Run `<n>` headless/offscreen simulation + render frames, emit summary stats (and JSONL if `--telemetry-log` set), and exit `0`. |
| `--telemetry-log <path>` | `None` | Write newline-delimited JSON (JSONL) telemetry events (`frame`, `event`, `summary`) to `<path>`. |
| `--seed <u64>` | `42` | Deterministic PRNG seed for terrain micro-variation, battle layout, and AI initial spawns. |
| `--width <u32>` | `1280` | Viewport / offscreen render width in pixels. |
| `--height <u32>` | `720` | Viewport / offscreen render height in pixels. |
| `--help` / `-h` | — | Print usage summary and exit `0`. |

## 4. Structured Observability & Telemetry

### JSONL Schema (`--telemetry-log`)
Every line is a self-contained JSON object (hand-serialized with proper escaping, zero dependencies):
- **Frame record** (emitted periodically or every frame in bench mode):
  ```json
  {"kind":"frame","seq":120,"t":2.000,"frame_ms":4.21,"sim_ms":0.85,"render_ms":3.12,"fps":237.5,"draw_calls":42,"instances":1284,"altitude_m":1420.5,"regime":"troposphere"}
  ```
- **Gameplay / transition event**:
  ```json
  {"kind":"event","t":18.400,"category":"transition","name":"regime_change","detail":"troposphere->mesosphere"}
  ```
  Tracked categories: `combat` (kills, subsystem destroyed), `objective` (CP captured, cruiser shield down), `transition` (board/exit ship, altitude regime crossing, re-entry start/end), `system` (init, metal device, capture saved).
- **Run summary** (emitted on shutdown or `--bench-frames` completion):
  ```json
  {"kind":"summary","frames":300,"p50_ms":4.10,"p95_ms":5.40,"p99_ms":6.20,"avg_fps":235.1,"max_instances":1420,"avg_draw_calls":44.2}
  ```

### Rolling Frame-Time Histogram
- Fixed ring buffer of the last `240` frame durations (`frame_ms`, `sim_ms`, `render_ms`, `draw_calls`, `instances`).
- Computes `p50`, `p95`, `p99`, `avg_fps`, and `min_fps` on demand without heap allocation (copies into a stack `[f32; 240]` scratch array for partial sort/selection).
- Exposed to HUD as `TelemetrySnapshot` for the live `F3` overlay.

## 5. Verification Gates
- `cargo fmt --check` passes with zero diffs.
- `cargo clippy --all-targets -- -D warnings` passes cleanly.
- `cargo test` verifies math invariants, terrain heightfield determinism, CLI parsing, histogram percentiles, JSONL formatting, and Metal device discovery (`MTLCreateSystemDefaultDevice`).
- `cargo build --release` builds cleanly on macOS arm64 within the `< 500 KB` budget.
