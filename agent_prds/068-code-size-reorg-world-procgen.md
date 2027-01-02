# PRD 068 — Stage 3 Track D: Deduplicate & Shrink `src/world/`, `src/procgen/`, and `src/terrain_math.rs`

- **Status**: Implemented & Verified
- **Branch**: `refactor/dedup-world-procgen` (branched from `origin/main` `780fac8`)
- **Exclusive Ownership**: `src/world/*`, `src/procgen/*`, `src/terrain_math.rs`, `agent_prds/068-code-size-reorg-world-procgen.md`

---

## 1. Objective

Audit, deduplicate, and shrink `src/world/`, `src/procgen/`, and `src/terrain_math.rs` to measurably reduce **both source LOC (`wc -l`) and compiled release binary size** across macOS, WASM (`+simd128`), and Android (`arm64-v8a` `.so` & `.apk`) while preserving **100% deterministic world generation, exact RNG call order, watertight CCW mesh winding, and all physics/AI navigation invariants**.

---

## 2. Deduplication Patterns & Removed Dead Code

### 2.1 Shared Geometry, Palette & Box Emitter (`src/world/geom.rs`, 453 LOC)
Consolidated duplicated placement, clearance, palette, and box-emission utilities from `architecture.rs`, `outpost.rs`, `floorplan.rs`, `cover.rs`, `foliage.rs`, `dressing.rs`, and `world/mod.rs`:
- **Unified `BoxEmitter<'a>`** (with `shadow_mask: u8` and `emit_cm_table(...)`): replaced three duplicated box-emitting builders (`BuildingBuilder` in `architecture.rs`, `OutpostEmitter` in `outpost.rs`, and `ChunkEmitter` in `floorplan.rs`).
- **Unified `ArchPalette` & `arch_palette(...)`**: replaced duplicated biome/faction/ruin color match blocks (`biome_palette` in `architecture.rs` and `outpost_palette` in `outpost.rs`) with a compact 5-biome const table.
- **Unified Spatial & Clearance Helpers**: `dist_point_to_segment_2d`, `point_near_tank_lanes`, `pad_runway_blocked`, `nav_edges_blocked`, `aabb_xz_contains`, `seg_overlaps_aabb`, `rot_xz`, `terrain_laplacian`, `footprint_height_range`, `shade_rgb`, and `push_vis_cull`.

### 2.2 Table-Driven Procgen Mesh Builders & `pal_id` Color Encoding (`src/procgen/`)
- **`src/procgen/builder.rs`**: Added a 2-byte `u16` `pal_id` color/alpha encoding (replacing 16-byte inline `[f32; 4]` colors in static const tables), compact spec structs (`BoxSpec`, `RotBoxSpec`, `CylSpec`, `PrismYSpec`, `TaperedBoxSpec`), cap/smooth flag constants (`CAP0`, `CAP1`, `SMOOTH`, `CAPS`, `CAPS_SMOOTH`), `#[inline(never)]` batch emitters (`add_boxes`, `add_rot_boxes`, `add_cylinders`, `add_prisms_y`, `add_tapered_boxes`, `add_bevel_loft`, `mark`), and deduplicated `cap0`/`cap1` end-cap loops in `add_cylinder_between`.
- **`src/procgen/dressing_props.rs`, `characters.rs`, `structures.rs`, `ships.rs`, `props.rs`**: Converted verbose imperative mesh construction sequences (trooper body/head/limb/rifle, command post base/beacon, bunker, tower, landing pad, Vanguard/Dominion fighters, capital cruiser hull/subsystems, hover tank, blaster bolt, and dressing props) into compact static `const` tables + shared `add_root_buttresses` and `add_organic_lobes` helpers.
- Directly shrunk compiled `.text` and `.rodata` across all three targets while preserving 100% watertight CCW winding (`audit_closed_solid_meshes_watertight_ccw_winding`) and deterministic mesh contract hashes.

### 2.3 Dead Code Removal & Data-Driven World Builders (`src/world/`)
- **Removed Dead / Unreachable Spawners in `src/world/architecture.rs`**:
  - Deleted `spawn_reactor_canopy` (unused dead helper previously suppressed with `let _ = (...)`).
  - Deleted unreachable `spawn_urban_arcade`, `spawn_gatehouse_compound`, `spawn_urban_block_cluster`, and `try_spawn_urban_module` (zero callers in production or tests).
- **Table-Driven Building Templates (`src/world/architecture.rs`)**: Converted all 6 active building spawners (`spawn_walk_in_bunker`, `spawn_covered_passage`, `spawn_alley_compound`, `spawn_corner_bastion`, `spawn_breach_gate`, `spawn_courtyard_house`) to compact `const BuildingTemplate` `i16`-centimeter tables dispatched through one shared `spawn_template(...)` helper, and unified `raycast` / `raycast_padded` into `raycast_inner`.
- **Table-Driven Outpost Layouts (`src/world/outpost.rs`)**: Converted all 4 outpost grid templates (`template_compact_3x3`, `template_tactical_4x3`, `template_ucourt_citadel_5x4`, `template_flank_ruin`) to declarative `OutpostGrid::from_spec(...)` tables, deduplicated room-bounds scans via `OutpostGrid::room_bounds`, and delegated emitter/palette/clearance checks to `geom::*`.
- **Unified Raycast & Clearance (`src/world/mod.rs`, `src/world/cover.rs`)**: Extracted `World::raycast_obstacles` unifying the 3 duplicated ray-vs-structure/natural/dressing loops (`has_line_of_sight`, `raycast_solid_hit`, `cover::sightline_distance`). Replaced `cover_colors` match and `emit_cover_piece` with compact const tables and slice emitters.
- **Compacted Foliage & Dressing (`src/world/foliage.rs`, `src/world/dressing.rs`)**:
  - Replaced `biome_config` and 20-arm `push_bush` match with compact const tables (`u16` cull distances + `u8` mat index), extracted `emit_snag_variant`, and factored `build_tree_obstacle` visual emission through a local `emit` closure (preserving exact RNG call order).
  - Replaced biome tint matches in `dressing.rs` with const arrays, unified outdoor/indoor solid prop emission via `DressingWorld::push_solid_prop` / `push_artifact`, and compacted the 16-slot indoor wall array into a 4-iteration loop.
- **Extracted Large Inline Test Modules**: Moved the 1,040-line `foliage` test suite into `src/world/foliage_tests.rs` and the 480-line `dressing` test suite into `src/world/dressing_tests.rs` via `#[cfg(test)] #[path = "..."] mod tests;` with 100% of test cases and assertions preserved.
- **Terrain Math Cleanup (`src/terrain_math.rs`)**: Added `seg_closest_t_dist` and `relax_cp_pair` helpers and unified symmetric Vanguard/Dominion tank lane construction via `make_tank_lane`.

---

## 3. BEFORE → AFTER Source Line Counts (`wc -l`)

| File | BEFORE | AFTER | Delta |
|---|---:|---:|---:|
| `src/world/architecture.rs` | 2,989 | 2,341 | -648 |
| `src/world/cover.rs` | 793 | 611 | -182 |
| `src/world/dressing.rs` | 2,383 | 1,762 | -621 |
| `src/world/dressing_tests.rs` | 0 | 480 | +480 |
| `src/world/entities.rs` | 1,545 | 1,545 | 0 |
| `src/world/factions.rs` | 469 | 469 | 0 |
| `src/world/floorplan.rs` | 2,826 | 2,711 | -115 |
| `src/world/foliage.rs` | 3,284 | 1,897 | -1,387 |
| `src/world/foliage_tests.rs` | 0 | 1,040 | +1,040 |
| `src/world/geom.rs` | 0 | 453 | +453 |
| `src/world/mod.rs` | 2,330 | 2,232 | -98 |
| `src/world/outpost.rs` | 1,957 | 1,777 | -180 |
| `src/world/weather.rs` | 467 | 467 | 0 |
| **`src/world/` Subtotal** | **19,043** | **17,785** | **-1,258 (-6.6%)** |
| `src/procgen/builder.rs` | 853 | 1,032 | +179 |
| `src/procgen/characters.rs` | 495 | 415 | -80 |
| `src/procgen/dressing_props.rs` | 1,341 | 1,082 | -259 |
| `src/procgen/grass.rs` | 351 | 351 | 0 |
| `src/procgen/mod.rs` | 471 | 471 | 0 |
| `src/procgen/props.rs` | 368 | 359 | -9 |
| `src/procgen/ships.rs` | 1,013 | 742 | -271 |
| `src/procgen/structures.rs` | 662 | 384 | -278 |
| `src/procgen/terrain.rs` | 203 | 203 | 0 |
| **`src/procgen/` Subtotal** | **5,757** | **5,039** | **-718 (-12.5%)** |
| `src/terrain_math.rs` | 2,851 | 2,834 | -17 (-0.6%) |
| **Grand Total** | **27,651** | **25,658** | **-1,993 (-7.2%)** |

---

## 4. BEFORE → AFTER Release Binary Sizes

Baseline measured at clean `origin/main` (`780fac8`).

| Artifact | BEFORE Raw | AFTER Raw | Delta Raw | BEFORE Gzip | AFTER Gzip | Delta Gzip |
|---|---:|---:|---:|---:|---:|---:|
| **macOS `target/release/orbital-front`** | 1,131,584 B (1,105.06 KiB) | **1,115,072 B** (1,088.94 KiB) | **-16,512 B (-16.13 KiB / -1.46%)** | 676,189 B | **660,635 B** | **-15,554 B (-15.19 KiB / -2.30%)** |
| **WASM `orbital_front_web.wasm` (`+simd128`)** | 1,086,770 B (1,061.30 KiB) | **1,042,920 B** (1,018.48 KiB) | **-43,850 B (-42.82 KiB / -4.04%)** | 420,222 B | **411,665 B** | **-8,557 B (-8.36 KiB / -2.04%)** |
| **Android `liborbital_front_android.so` (`arm64-v8a`)** | 1,583,840 B (1,546.72 KiB) | **1,516,840 B** (1,481.29 KiB) | **-67,000 B (-65.43 KiB / -4.23%)** | 866,397 B | **835,014 B** | **-31,383 B (-30.65 KiB / -3.62%)** |
| **Android Release APK (`arm64-v8a`)** | 1,637,720 B (1,599.34 KiB / 1.56 MiB) | **1,570,720 B** (1,533.91 KiB / 1.50 MiB) | **-67,000 B (-65.43 KiB / -4.09%)** | — | — | — |

---

## 5. Verification & Guardrails

- **Formatting**: `cargo fmt --check` clean across root, `server/`, `web/wasm/`, and `android/rust/`.
- **Clippy**: `cargo clippy --all-targets -- -D warnings` clean across root, `server/`, `web/wasm/` (`+simd128`, `wasm32-unknown-unknown`), and `android/rust/` (`aarch64-linux-android`).
- **Tests**: Full `cargo test --lib --bins` (**334 lib + 1 bin passed**, 0 failed, 11 ignored — including `audit_closed_solid_meshes_watertight_ccw_winding`, `build_all_meshes_is_deterministic_and_reports_counts`, `key_battlefront_mesh_dimensions_origins_and_accents_match_contracts`, and all world/foliage/dressing/architecture/outpost/floorplan/terrain_math/physics/AI tests) + `cargo test --manifest-path server/Cargo.toml` (**15 passed**, 0 failed).
- **Guardrails**:
  - `0` new crates (`Cargo.toml` and `Cargo.lock` untouched).
  - `0` raw `objc_msgSend` occurrences in `src/`.
  - `0` exported `flt2dec` symbols in `target/release/orbital-front`.
  - Empty `diff -u src/net/protocol.rs server/src/protocol.rs`.
  - macOS release binary `1,088.94 KiB` (strictly `< 1,152 KiB` and `-16.13 KiB` below `1,105.06 KiB` baseline).
  - Android Release APK `1.50 MiB` (strictly `< 5 MiB`).
  - Exclusive file ownership verified: zero edits outside `src/world/`, `src/procgen/`, `src/terrain_math.rs`, and `agent_prds/068-code-size-reorg-world-procgen.md`.
