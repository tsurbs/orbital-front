# PRD 006: Binary Size & Performance Optimization

## 1. Budgets & Targets

| Metric | Hard Gate | Stretch Target |
|---|---|---|
| Stripped release binary (`target/release/orbital-front`) | `< 500 KB` | `< 280 KB` |
| External crates in `Cargo.toml` | `0` | `0` |
| Frame time @ `1280×720` (Apple M1 Pro, Metal) | `< 16.6 ms` (`>= 60 FPS`) | `< 8.0 ms` (`>= 120 FPS`) |
| Simulation tick (`60 Hz` step) | `< 2.0 ms` | `< 0.8 ms` |
| Draw calls per frame | `< 80` | `< 45` |
| Hot-loop per-frame heap allocations | `0` steady-state | `0` steady-state |

## 2. Cargo Release Profile Strategy

Baseline `[profile.release]` in `Cargo.toml`:
```toml
[profile.release]
opt-level = "s"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = "symbols"
```

### Optimization Benchmark Matrix (Phase 4 Verification)
Before release sign-off, benchmark all three `opt-level` settings (`"z"`, `"s"`, `"3"`) using `--bench-frames 300 --telemetry-log`:
- Compare stripped binary size (`stat -f%z target/release/orbital-front`) vs. `p50`/`p95`/`p99` frame times and `sim_ms`.
- Select the profile that keeps binary size comfortably below `< 500 KB` while maximizing GPU/CPU frame headroom (prefer `"s"` unless `"3"` also stays `< 500 KB` with meaningfully lower `sim_ms`, or `"z"` is needed to stay well under budget).

## 3. Code-Level Size & Performance Discipline

### 3.1 Minimizing Binary Size
- **No `format!` bloat in hot loops**: Prefer pre-allocated `String` / stack byte buffers (`[u8; 64]`) for HUD numbers and JSONL serialization to avoid excessive monomorphized `core::fmt` formatting machinery.
- **Compact MSL shaders**: Embed concise, well-structured Metal Shading Language source without dead branches or redundant shader variants; use specialization / uniform flags where clean.
- **Avoid unnecessary generic monomorphization**: Keep container & FFI helpers concrete (`*mut c_void`, typed slices) instead of deeply nested generic wrappers.
- **Zero embedded asset blobs**: All meshes, normal maps/micro-detail, bitmap font glyphs, and audio waveforms are generated algorithmically at runtime.

### 3.2 Peak Runtime Performance
- **GPU Instancing by `MeshId`**: `SceneSnapshot` stores flat `Vec<RenderInstance>` buckets (reused across frames via `.clear()` without freeing capacity). The renderer sorts/groups instances by `MeshId` into contiguous instance buffer slices so an entire army of troopers, cloud deck, asteroids, or blaster bolts renders in 1 draw call per mesh type.
- **Triple-Buffered Dynamic Buffers**: Keep 3 rotating `MTLBuffer` rings (signaled via a semaphore or command-buffer completion counter) for per-frame uniforms, instance transforms, point lights, and 2D HUD quads so CPU frame `N+1` never waits on GPU frame `N`.
- **Spatial Awareness without Overhead**: Entity count (`~50` units + `~150` projectiles + `~400` static/cloud props) fits comfortably in contiguous cache-friendly `Vec`s (`SoA` or compact `AoS` structs) scanned linearly in microseconds.
- **Analytical Terrain Queries**: `terrain_height(x, z)` uses fast trigonometric/polynomial octave evaluation with no trig-heavy loops or heap allocations, executing in `< 40 ns` per query.

## 4. Automated Verification Gates

CI (`.github/workflows/ci.yml`) and local release checks verify:
1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test`
4. `cargo build --release` + automated binary size readout and assertion (`< 512,000` bytes).
5. `orbital-front --bench-frames 300 --telemetry-log bench.jsonl` inspecting `p95_ms`, `avg_fps`, and `draw_calls`.
