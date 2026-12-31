# PRD 043: Compact Map Scale, Cover Corners & Enterable Outpost Compounds

## Status
In Progress — branched from `origin/main` (`8893929`) in `.worktrees/compact-maps` (`feat/compact-maps-corners-and-outposts`).

## Baseline Measurements (`origin/main` / `8893929`)
- **Binary size**: `865408` bytes (`845.1 KiB`; gzipped: `507979` bytes / `496.1 KiB`; CI budget `880640` bytes / `860 KiB`).
- **Metal `1280x720` (`--bench-frames 120`)**:
  - `Medium Mixed highland` (seed 42): `p50=1.662 ms`, `p95=3.312 ms`, `p99=4.675 ms`, `avg_fps=516.5`, `max_instances=1590`, `avg_draw_calls=52.9`
  - `Medium Outdoor canyon` (seed 42): `p50=1.537 ms`, `p95=3.329 ms`, `p99=6.602 ms`, `avg_fps=542.9`, `max_instances=1467`, `avg_draw_calls=50.0`
- **Outdoor/Mixed CP spans (Home-to-Home `~2 * home_dist`)**:
  - `Small`: `~497–581 m` (`3–5` CPs)
  - `Medium` (default): `~710–830 m` (`4–7` CPs)
  - `Large`: `~980–1145 m` (`6–9` CPs)
- **Eye-height (`1.6 m`) route sightline baseline** (6 seeds `[1, 7, 42, 77, 256, 999]` x 2 biomes `[VerdantHigh, RedCanyon]`, Medium, 16 azimuths x 21 stations per corridor, capped at `200 m`):
  - `Mixed`: median-of-medians **`101.9 m`**, mean **`113.9 m`**, rays `>= 100 m`: **`51.5%`**
  - `Outdoor`: median-of-medians **`121.8 m`**, mean **`120.6 m`**, rays `>= 100 m`: **`55.8%`**
- **BEFORE `1920x1080` captures** saved in session brain folder (`before/{mixed,outdoor}_{highland,canyon}_{01_overview,02_ground}.png`).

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
- `World::placement_clearance_flags(&self, pos: Vec3, radius: f32) -> u8`
- `pub fn is_world_placement_clear(map: &MapSpec, arch: &ArchitectureWorld, structures: &[StructureProp], pos: Vec3, radius: f32) -> bool`
Covers outpost compounds, architectural footprints & exterior doorway/blast-door buffers, cover pieces, CP plinth/capture rings, landing pads + takeoff corridors, hover-tank lanes, corridor centerlines, spawn zones, NavGraph doorway nodes, and liquid beds.

### 5. CI Budget & Existing Test Updates
- **CI binary size gate** (`.github/workflows/ci.yml`): Raise from `860 KiB` (`880640` bytes) to `960 KiB` (`983040` bytes) to accommodate this wave's three parallel PRs (`compact-maps-eng`, `ground-cover-eng`, `dressing-eng`).
- **Existing tests to update** (strictly limited to tests asserting old map spans, old CP ranges, or old `floorplan_rects.is_empty()` in Mixed mode):
  - `src/terrain_math.rs`: `fuzz_100_seeds_satisfy_plateaus_symmetry_walkability_and_horizon` (home distance `140..180 m`, inter-CP sep, Medium CP range `4..=6`), `outdoor_layout_first_diversity_axes_non_center_and_map_size_scaling` (Large max CPs `8`, center exclusion threshold scaled), `tightened_pacing_and_zero_pad_overlaps_across_all_archetypes_and_symmetries` (home dist `140..180 m`, pad-to-owner `< 75 m`).
  - `src/world/architecture.rs`: CP plinth clearance checks (`7.8 m` plinth core instead of `11.5 m` when CP sits inside an enterable compound).
  - `src/sim/mod.rs`: `minimap_and_expanded_map_populate_floorplan_doors_cruiser_buildings_and_omit_cloaked_enemies` (assert Mixed populates `floorplan_rects` + `respawn_floorplan` for outpost compounds).

## Acceptance Criteria
- New unit/integration tests pass:
  1. Map CP spans & CP counts across `Small` (`180–240 m`, `3–4`), `Medium` (`280–360 m`, `4–6`), `Large` (`420–520 m`, `5–8`).
  2. Compound BFS connectivity from exterior through doorways to 100% of rooms across Mixed & Outdoor.
  3. Eye-height sightline metric drops well below BEFORE (`Mixed < 58 m`, `Outdoor < 72 m`) with 100% route connectivity.
  4. 25 s live combat simulation verifying AI enters & reaches CPs inside compounds with zero prolonged wall pinning and zero wall spawns.
  5. `World::is_placement_clear` clearance invariants across compounds, doorways, cover, CP rings, pads/runways, tank lanes, and spawns.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` (0 `objc_msgSend`, 0 `flt2dec`, pure uppercase ASCII HUD, within `960 KiB` gate).
- Metal `--bench-frames 120` on `Medium Mixed highland` and `Medium Outdoor canyon` shows no major regression vs BEFORE.
- High-resolution visual inspection of AFTER `1920x1080` captures at matching angles confirms tighter scale, rich corners, enterable compounds, and clean readability.
