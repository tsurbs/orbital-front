# PRD 043: Compact Map Scale, Cover Corners & Enterable Outpost Compounds

## Status
Implemented & Verified — branched from `origin/main` (`8893929`) in `.worktrees/compact-maps` (`feat/compact-maps-corners-and-outposts`).

## Final BEFORE vs AFTER Measurements

| Metric | BEFORE (`origin/main` `8893929`) | AFTER (`feat/compact-maps-corners-and-outposts`) |
|---|---|---|
| **Release binary (stripped)** | `865,408 B` (`845.1 KiB`) | **`881,920 B` (`861.2 KiB`)** (`+16.1 KiB`, within `960 KiB` wave gate) |
| **Release binary (gzipped)** | `507,979 B` (`496.1 KiB`) | **`523,661 B` (`511.4 KiB`)** |
| **Exported `flt2dec` / `objc_msgSend`** | `0` / `0` | **`0` / `0`** |
| **Unit & integration tests** | `239 passed; 0 failed; 1 ignored` | **`245 passed; 0 failed; 1 ignored`** (6 new PRD 043 tests) |
| **Small CP span / CP count** | `~497–581 m` / `3–5` CPs | **`~188–232 m`** / **`3–4` CPs** |
| **Medium (default) CP span / CP count** | `~710–830 m` / `4–7` CPs | **`~284–352 m`** / **`4–6` CPs** |
| **Large CP span / CP count** | `~980–1145 m` / `6–9` CPs | **`~424–512 m`** / **`5–8` CPs** |
| **Route sightline (Medium Mixed, 1.6 m eye)** | median `101.9 m`, mean `113.9 m`, `>=100m`: `51.5%` | **median `51.1 m` (`-49.9%`)**, mean `72.2 m`, `>=100m`: `28.5%` |
| **Route sightline (Medium Outdoor, 1.6 m eye)** | median `121.8 m`, mean `120.6 m`, `>=100m`: `55.8%` | **median `65.7 m` (`-46.1%`)**, mean `84.6 m`, `>=100m`: `35.8%` |
| **Metal `1280x720` `--bench-frames 120` Mixed Highland** | `516.5 FPS` (`p50=1.662 ms`, `p95=3.312 ms`, `inst=1590`) | **`463.2 FPS`** (`p50=1.907 ms`, `p95=3.740 ms`, `p99=4.154 ms`, `inst=1855`, `dc=52.4`) |
| **Metal `1280x720` `--bench-frames 120` Outdoor Canyon** | `542.9 FPS` (`p50=1.537 ms`, `p95=3.329 ms`, `inst=1467`) | **`464.4 FPS`** (`p50=1.883 ms`, `p95=3.507 ms`, `p99=5.020 ms`, `inst=1701`, `dc=55.0`) |

- **BEFORE & AFTER `1920x1080` captures** saved in session brain folder (`before/` and `after/` across `{mixed,outdoor}_{highland,canyon}_{01_overview,02_ground}.png`).

## Problems Identified in BEFORE `1920x1080` Captures & Metrics
1. **Oversized empty outdoor theaters**: Medium maps stretch `~710–830 m` home-to-home with adjacent CPs `280–350 m` apart (`286 m` / `298 m` visible on HUD in `02_ground`). Vast featureless meadow/canyon plains separate sparse CP plateaus, and the surrounding mountain rim sits too far out (`680–980 m`) to frame ground combat.
2. **Wide-open sightlines and sparse corners**: Over half of all eye-height rays along CP-to-CP corridors remain unbroken past `100 m` (`101.9 m` Mixed / `121.8 m` Outdoor median). Between CPs there are only isolated single barricade blocks, leaving open ground without readable tactical lanes, peek corners, or infantry pockets.
3. **Weak outdoor interiors**: Even in `Mixed` mode, CPs are massive flat concrete plazas ringed by disconnected one-room huts rather than interconnected multi-room compounds with corridors, blast doors, window slits, interior cover, and indoor capture fights. `Outdoor` mode lacks enterable flank ruins/bunker complexes altogether, and outdoor/mixed maps do not render compound room floorplans on the corner minimap or `[M]/[Tab]` tactical map.
4. **No unified placement clearance API**: Sibling terrain dressing (`ground-cover-eng` and `dressing-eng`) needs a single authoritative clearance query covering compounds, doorways, cover pieces, CP rings, landing pads + takeoff corridors, tank lanes, and spawns.

## Design & Technical Plan

### 1. Compact Map Scale (`src/terrain_math.rs`, `src/world/mod.rs`)
Rescale outdoor/mixed `MapSize` parameters so `Medium` is the new compact baseline while keeping `Indoor` floorplan grids (`indoor_dims`), cloud deck, and orbital cruiser altitudes (`ORBIT_START_Y`, `CRUISER_ALTITUDE_Y`) untouched:
- **Small** (`outdoor_scale = 0.66`): `180–240 m` CP span (`home_dist ~ 94–116 m`), `3–4` CPs.
- **Medium (default)** (`outdoor_scale = 1.00`): `280–360 m` CP span (`home_dist ~ 144–176 m`), `4–6` CPs.
- **Large** (`outdoor_scale = 1.48`): `420–520 m` CP span (`home_dist ~ 212–256 m`), `5–8` CPs.
- Pull macro archetype silhouettes, meandering rivers, outer mountain ring (`270–430 m * scale`), CP plateau radii (`22–28 m`), corridor widths, hover-tank patrol loops, landing pads (`16–18 m` radius, tucked `38–54 m` beside home/flank CPs), ground-strafe fighter orbits, title camera framing, and spawn safety rings in proportionally.
- Keep `factions.rs` roster counts (`14/18/22` ground AI per side) unless playtesting/sims show crowding (comparable to existing Indoor Base density `16/20/24` on `180x228 m` grids).

### 2. Dense Tactical Cover & Sightline Breaks (`src/world/cover.rs`, `src/world/mod.rs`)
Add a dedicated cover generator using real colliding `StructureProp` OBBs (automatically respected by `physics::resolve_static_capsule`, `probe_ground_obstacle`, `has_line_of_sight`, `raycast_solid_hit`, and AI steering):
- **Cover kit**: L-corner low walls, sandbag lines, twin-parapet trench cuts/revetments, earthen berms, stepped ruined wall stubs, rock outcrop clusters, and stacked cargo containers.
- **Lane integrity**: Keep CP capture cores/doorways, landing pads + takeoff corridors, hover-tank lanes, main corridor centerlines (`>= 18 m` drivable lane), and spawns clear. Place staggered corner cover along corridor shoulders, flank bends, and midfield pockets.
- **Sightline metric**: Expose `World::sightline_distance` and `cover::route_sightline_stats`; assert median unbroken eye-height sightline drops sharply below BEFORE (`< 58 m` Mixed vs `101.9 m`; `< 72 m` Outdoor vs `121.8 m`) with 100% connected `NavGraph` routes.

### 3. Enterable Multi-Room Outpost Compounds (`src/world/outpost.rs`, `src/world/architecture.rs`, `src/sim/mod.rs`, `src/render/hud.rs`)
Reuse the floorplan cell/portal/blast-door/light/minimap architecture in a compact axis-aligned outpost form (`8.0 m` cells, `3x3` to `5x4` grid = `24x24 m` to `40x32 m`, ceiling `4.6 m`):
- **Mixed mode**: Every CP (`0..cp_count`) receives a seeded multi-room enterable compound (`3x3`–`5x4` cells) straddling/containing the CP capture zone (`2x2` skylit Command Hall over the CP plinth so the beacon stays visible from orbit/ground while fights move indoors), with multiple rooms, connecting corridor, `2+` wide exterior doorways (`3.8 m`), waist-high firing window slits (`WindowSlit`), interior waist/pillar cover, `>= 1` timed motorized `BlastDoor`, warm/faction interior `PointLight`s, and walkable exterior rooftop ramps (`~23 deg` slope) on focal compounds.
- **Outdoor mode**: `1–3` enterable flank ruin/bunker complexes (`3x3`–`4x3` cells: mixed roofed armored chambers + battle-damaged roofless ruin rooms, corridors, `2+` doorways, window slits, cover, timed blast door, lights) placed on strategic flanks rather than every CP.
- **Indoor mode**: Unchanged.
- **AI & NavGraph**: Register every interior room, corridor, doorway threshold, and exterior apron node in `NavGraph` (treating troopers inside any `floorplan_rects` cell as eligible for indoor-node anchoring with padded raycast wall safety) so AI enters, fights indoors, triggers blast doors, and never pins.
- **Minimap & `[M]/[Tab]` Map**: Emit compound room/corridor `FloorplanRect`s and `BlastDoor`s to both the corner minimap and expanded tactical map alongside outdoor corridors, standalone buildings, and landing pads.

### 4. Sibling Clearance API (`src/world/mod.rs`)
Expose a unified placement clearance query for `ground-cover-eng` and `dressing-eng`:
- `World::is_placement_clear(&self, pos: Vec3, radius: f32) -> bool`
- `World::placement_clearance_flags(&self, pos: Vec3, radius: f32) -> u8` (bitmask constants `CLEAR_OK`, `BLOCK_ARCH`, `BLOCK_DOORWAY`, `BLOCK_COVER`, `BLOCK_CP_RING`, `BLOCK_LANDING_PAD`, `BLOCK_TANK_LANE`, `BLOCK_SPAWN`, `BLOCK_LIQUID`)
- `pub fn is_world_placement_clear(map: &MapSpec, arch: &ArchitectureWorld, structures: &[StructureProp], pos: Vec3, radius: f32) -> bool`
- `pub fn world_placement_clearance_flags(map: &MapSpec, arch: &ArchitectureWorld, structures: &[StructureProp], pos: Vec3, radius: f32) -> u8`
Covers outpost compounds, architectural footprints & exterior doorway/blast-door buffers, cover pieces, CP plinth/capture rings, landing pads + takeoff corridors, hover-tank lanes, corridor centerlines, spawn zones, NavGraph doorway nodes, and liquid beds.

### 5. CI Budget & Existing Tests Updated
- **CI binary size gate** (`.github/workflows/ci.yml`): Raised from `860 KiB` (`880640` bytes) to `960 KiB` (`983040` bytes) to accommodate this wave's three parallel PRs (`compact-maps-eng`, `ground-cover-eng`, `dressing-eng`).
- **Existing tests updated** (strictly for rescaled map spans/CP counts, compound floorplans in Mixed, and compact-map ground engagement timing in isolated orbital/lock tests):
  - `src/terrain_math.rs`:
    - `fuzz_100_seeds_satisfy_plateaus_symmetry_walkability_and_horizon`: updated home distance band (`140..180 m`), Medium CP range (`4..=6`), and compact inter-CP separation (`>= 66 m`).
    - `outdoor_layout_first_diversity_axes_non_center_and_map_size_scaling`: updated Large CP range (`5..=8`), compact `center_excl_r` check, and `MapSize` span expectations (`Small < Medium < Large`).
    - `tightened_pacing_and_zero_pad_overlaps_across_all_archetypes_and_symmetries`: updated compact home distance (`140..180 m`) and pad-to-owner distance (`< 75 m`).
    - `building_density_and_map_size_cli_parsing_cycling_and_ascii_labels`: updated `MapSize::outdoor_scale()` assertion (`0.66 / 1.00 / 1.48`) and `default_cp_range()` (`3..=4 / 4..=6 / 5..=8`).
  - `src/world/architecture.rs`:
    - `all_five_archetypes_and_100_seeds_satisfy_architecture_invariants`: updated `min_b` from `6/8` to `5/6` since each multi-room outpost compound consolidates an entire CP complex into one `BuildingInstance` (CP plinth `11.5 m` clearance unchanged!).
  - `src/sim/mod.rs`:
    - `respawn_map_mouse_hover_click_select_double_click_class_and_cycle_work`: updated click target index to use `map.cp_count` dynamically instead of assuming `>= 5` CPs on seed 42 (which now rolls 4 CPs in Medium `4..=6`).
    - `minimap_and_expanded_map_populate_floorplan_doors_cruiser_buildings_and_omit_cloaked_enemies`: updated Mixed assertion to verify compound `floorplan_rects` + `respawn_floorplan` are populated (previously asserted `is_empty()`).
    - `prd032_gradual_lock_progression_decay_auto_drop_and_calibrated_homing`: selects an unobstructed azimuth around CP2 with matching aim pitch so compound walls/cover don't occlude the parked test tank.
    - `prd037_hovering_starfighter_takes_heavy_damage_from_exterior_turrets`, `prd037_turret_mainframe_sabotage_powers_down_and_engineer_repair_restores`, `prd041_asymmetric_flagship_profiles_and_shield_regen`, `prd041_cripple_triggers_45_ticket_shock_once_breakup_and_halts_ops`: paused ground troopers during orbital-only turret/flagship timing checks so faster compact-map ground kills don't alter orbital ticket-shock deltas.

## Acceptance Criteria — All Verified
- 6 new PRD 043 unit/integration tests pass (`245 passed; 0 failed; 1 ignored` in both debug and `--release`):
  1. `terrain_math::tests::compact_map_spans_and_cp_counts_match_prd043`
  2. `world::outpost::tests::outpost_grid_rotation_four_times_is_identity_and_preserves_connectivity`
  3. `world::outpost::tests::mixed_and_outdoor_compounds_satisfy_bfs_connectivity_blast_doors_and_lights`
  4. `world::cover::tests::route_sightlines_drop_sharply_below_before_baseline_with_connected_nav`
  5. `world::clearance_tests::placement_clearance_api_covers_compounds_doorways_cover_pads_lanes_and_liquids`
  6. `sim::tests::prd043_ai_enters_compounds_reaches_cps_and_walks_rooftop_ramp_with_zero_pinning`
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` all pass with zero warnings, zero `objc_msgSend`, zero `flt2dec`, pure uppercase ASCII HUD, and zero new Cargo dependencies.
- High-resolution inspection of AFTER `1920x1080` captures confirms tighter readable scale, bold staggered corner cover with clean lanes, enterable multi-room CP compounds & outdoor flank ruins, and live compound floorplans on the minimap.
