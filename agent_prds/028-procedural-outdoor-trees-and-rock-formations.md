# PRD 028: Procedural Outdoor Natural Obstacles (Perlin/fBm Noise + Topology-Driven Biome Trees & Rock Formations)

## 1. Motivation & Problem Statement
Outdoor planetary theaters (`RedCanyon`, `CryoTundra`, `VolcanicAsh`, `VerdantHigh`, `DuskSaltFlat`) currently combine sculpted terrain, fortifications, and walk-in buildings, but lack rich natural environmental cover: clustered tree groves, biome-authentic flora, and multi-rock geological outcrops. Uniform random scattering produces unnatural noise, breaks sightlines arbitrarily, and risks blocking Command Posts, Landing Pad runways, building doorways, or Hover Tank lanes.

This PRD introduces a deterministic, zero-dependency **Procedural Outdoor Natural Obstacles** subsystem (`src/world/foliage.rs`) driven by **2D gradient Perlin / 3-octave fBm noise** and **exact terrain topology** (elevation, surface normal slope, and local curvature), fully integrated into solid infantry/vehicle/starfighter physics, ballistics, line-of-sight, third-person spring-arm cameras, and AI obstacle avoidance.

---

## 2. Core Architectural Specification

### 2.1 Deterministic 2D Gradient Perlin Noise & 3-Octave fBm (`src/world/foliage.rs`)
- Implement pure zero-dependency seeded 2D gradient Perlin noise (`perlin2d(x, z, seed) -> f32` in `[-1.0, 1.0]`) using a splitmix-style lattice hash into 16 unit gradient vectors and C2-continuous quintic fade (`6t^5 - 15t^4 + 10t^3`).
- Implement 3-octave rotated fractal Brownian motion (`fbm2d(x, z, seed, 3)`) with lacunarity `2.04`, gain `0.50`, and per-octave domain rotation `(0.8, -0.6; 0.6, 0.8)` to eliminate grid-axis artifacts.
- Drive two independent seeded fields:
  1. **Grove / Flora Field (`tree_fbm`)**: macro wavelength `~190 m` producing natural forested groves, sheltered valley stands, and open battle clearings.
  2. **Geological Ridge / Outcrop Field (`rock_fbm`)**: ridge-sharpened noise (`1.0 - |perlin2d|`) combined across 3 octaves (`~150 m` wavelength) producing clustered rock ridges, talus shoulders, and valley cover outcrops.

### 2.2 Topology-Aware Placement Rules
Placement bounds scale dynamically from the active `MapSpec`'s Command Post and Landing Pad bounding box plus a `160 m` perimeter margin (clamped inside `[-1050 m, +1050 m]`), automatically adapting to Small, Medium, and Large theaters.

For every candidate `(x, z)` evaluated on a deterministic jittered grid:
- Sample exact `h = map.terrain_height(x, z)`, `n = map.terrain_normal(x, z)`, and local curvature `curv = h - 0.25 * (h(+d,0) + h(-d,0) + h(0,+d) + h(0,-d))` (`d = 8 m`).
- **Trees / Biome Flora**:
  - Require `tree_fbm(x, z) > biome_threshold`, gentle-to-moderate walkable slope `n.y >= 0.84`, and sheltered mid-to-low elevation away from sheer outer mountain peaks (`h <= max_cp_h + 34 m` and `h >= min_cp_h - 18 m`; Cryo Tundra additionally favors sheltered valley floors with `curv <= 2.0`).
  - Enforce minimum trunk-to-trunk Poisson spacing (`11.5..15.0 m` by biome) so trunks never overlap and infantry/vehicles can weave smoothly through groves.
- **Rock Formations / Outcrops**:
  - Require slope/curvature geological transitions (`0.62 <= n.y <= 0.94` along foothills, canyon shoulders, and ridges, weighted by `(1 - n.y)`, `|curv|`, and `rock_fbm`, plus high-noise tactical valley cover clusters on gentle flanks where needed).
  - Enforce minimum inter-formation spacing (`>= 18.0 m`) and tree clearance (`>= 8.0 m`).

### 2.3 Biome-Authentic Visual Designs (Existing Procedural Meshes Only)
Zero new Metal shaders, pipelines, or `MeshId` variants. Every visual is pre-baked into `World::natural_visuals: Vec<RenderInstance>` (zero per-frame heap allocations, submitted via `snap.opaque.extend_from_slice`), strictly capped at **`MAX_NATURAL_VISUALS = 336`** (`~160–336` total visuals across outdoor maps) to sustain `> 250–400 FPS` on Metal:

| Biome | Trees / Flora (`3–4` instances each) | Multi-Rock Formations (`3–4` instances each) |
|---|---|---|
| **Verdant Highlands** | Multi-tiered evergreen pines (`Cylinder` bark trunk + 3 stacked tapered `Cone` foliage tiers in rich varied greens) & broad-canopy trees (`Cylinder` trunk + 3-lobe clustered `Asteroid` dappled green crown) | Mossy limestone primary angled crag + 2–3 nested flanking boulders/ledges (`Asteroid`, rough PBR) |
| **Cryo Tundra** | Frost-dusted alpine snow-pines (dark bark `Cylinder` trunk + pale icy-pine & bright snow-capped `Cone` tiers) | Glacier blue-slate primary crag + 2–3 nested frost-sheen flanking boulders |
| **Red Canyon** | Gnarled desert ironwood/scrub trees (`Cylinder` leaning trunk + forked branch + flat olive-sage `Asteroid` canopy) & tall fluted red-sandstone spires (`Cylinder` + tapered `Cone` pinnacle) | Terracotta sandstone primary tilted crag + 2–3 nested stratified flanking ledges |
| **Dusk Salt Flats** | Gnarled alkali ironwood scrub & crimson-sandstone monolith spires along dry basin edges | Crimson-alkali primary crag + 2–3 nested flanking outcrops |
| **Volcanic Ash** | Twisted charred deadwood (`Cylinder` trunk + crooked dead limbs) & glowing-veined obsidian basalt columns (stepped glossy dark `Cylinder` columns + emissive magma-vein `Cube` fissure) | Dark obsidian-basalt primary crag + 2–3 nested jagged flanking boulders |

All trunks and rock bases embed `-1.2 m` below `terrain_height(x, z)` so no obstacle floats on sloped foothills.

### 2.4 Strict Clearance & Mode Invariants
- **Indoor Mode Skip**: zero natural obstacles or visuals are generated whenever `map.is_indoor()` (`BuildingDensity::Indoor`) or `arch.is_indoor_base`.
- **Command Post Capture Rings**: strictly `dist >= 26.0 m + footprint_radius` from every Command Post.
- **Starfighter Landing Pads & Takeoff Lanes**: strictly `dist >= 32.0 m + footprint_radius` from every Landing Pad center, plus a `55 m` long × `36 m` wide forward takeoff runway corridor along each pad's launch yaw.
- **Hover Tank Spawns & Primary Corridors**: clear of all `map.tank_lanes` patrol segments (`>= 12.0 m + footprint_radius`), primary corridor centerlines (`>= 15.0 m + footprint_radius`), and home-base parked tank shoulder zones.
- **ArchitectureWorld Buildings**: strictly `arch.overlaps_footprint(x, z, 6.0 + footprint_radius) == false` (preserving full building OBB footprints + `6 m` doorway buffers).
- **Static Structures**: strictly outside every `StructureProp` AABB padded by `4.5 m + footprint_radius`.
- **Spawn Pads**: `World::overlaps_any_structure` and `physics::resolve_static_capsule` include `world.natural_obstacles`, guaranteeing safe initial spawns, CP respawns, parked tank spawns, and vehicle disembarks.

### 2.5 Solid Physics, Ballistics, Camera & AI Avoidance Integration
- Store `pub natural_obstacles: Vec<NaturalObstacle>` and `pub natural_visuals: Vec<RenderInstance>` on `World`.
- **Tree Collider**:
  - Solid vertical trunk cylinder (`radius ~ 0.65–1.10 m`, `height ~ 7.0–13.0 m`) blocking infantry, Hover Tanks, Starfighters, blaster bolts, grenades, LOS, and 3P camera spring-arms with silky circular contour sliding.
  - Overhead foliage canopy sphere collider (`canopy_center`, `canopy_radius`): **soft/non-blocking for troopers, Hover Tanks, and 3P cameras**, while **solid for low-flying Starfighters** (collision & swept-sphere CCD deflection).
- **Rock Formation Collider**:
  - Up to 4 exact oriented bounding boxes (`Obb`, matching the primary angled crag and each flanking boulder/ledge, radii `~2.4–5.5 m`), wrapped in a coarse bounding sphere (`bound_center`, `bound_radius`) for `O(1)` broadphase rejection.
- **Unified Wiring**:
  - `src/physics/world_colliders.rs`: `natural_obstacle_capsule_contact`, `natural_obstacle_sphere_contact`, `raycast_natural_obstacle`, `probe_natural_obstacle_padded`.
  - `src/physics/solver.rs`: wired into `find_infantry_contact` (`move_and_slide_infantry`), `find_tank_contact` (`move_and_slide_tank`), `find_starfighter_contact` & `swept_starfighter_guard` (`move_and_slide_starfighter`), `raycast_camera_fraction`, `resolve_static_capsule`, and `probe_ground_obstacle` (AI steering feelers).
  - `src/world/mod.rs`: wired into `overlaps_any_structure`, `has_line_of_sight`, and `raycast_solid_hit` (automatically providing real blaster cover and rock grenade-banking in `src/sim/combat.rs`).
  - `src/ai/mod.rs`: low-altitude AI Starfighter strafe pull-up accounts for tall natural spires/trees.
  - `src/sim/mod.rs`: zero-alloc `snap.opaque.extend_from_slice(&self.world.natural_visuals)` during snapshot construction.

### 2.6 Perlin / Ridged-fBm Terrain Heightfield Diversity & Water / Lava Level Selection (`src/terrain_math.rs`, `src/procgen/terrain.rs`)
- **Shared Perlin Primitives (`src/terrain_math.rs`)**:
  - `perlin2d`, `fbm2d`, and `ridged_fbm2d` live cleanly in `src/terrain_math.rs` and are shared directly by both outdoor terrain generation and `src/world/foliage.rs`.
- **Perlin / Ridged-fBm Outdoor Landforms**:
  - Replace periodic trigonometric relief with seeded 3-octave gradient Perlin fBm (`fbm2d`), domain-warped ridged multifractal crests (`ridged_fbm2d`), domain-warped meandering river channels, caldera lakes/moats, and Perlin continental multi-island uplift (`Archipelago`).
- **Liquid Regime Selection (`LiquidKind` + `liquid_level: Option<f32>`)**:
  - `LiquidKind::{None, Water, IceWater, Lava}` rolled deterministically from seed + biome + archetype (`VolcanicAsh` -> `Lava`, `CryoTundra` -> `IceWater`, `VerdantHigh` -> `Water`, `Archipelago`/`CalderaBasin` always liquid, arid canyon/dusk seeds mix oasis rivers and dry desert; strictly `None` in `IndoorBase`).
  - All outdoor Command Posts (`>= liquid_level + 3.8 m`), Landing Pads, walk-in buildings, static fortifications, and Trees remain strictly on **dry land**, while `RockFormation`s may rise along riverbanks, shorelines, and lava rims.
  - Water/Ice corridors dip smoothly into **shallow fordable sandbars/crossings** (`liquid_level - 0.55 m`), while Lava corridors remain **dry volcanic basalt landbridges** (`>= liquid_level + 2.0 m`).
- **Shoreline Tinting & Visual Liquid Plane (Zero New Shaders)**:
  - `src/procgen/terrain.rs` tints terrain vertices near `liquid_level` with wet sand, shallow aqua riverbed, frost-rimmed glacier ice, or charred glowing lava-bank crust (strictly preserving `alpha = 1.0`).
  - `src/sim/mod.rs` emits a shimmering specular `Water` / `IceWater` plane or pulsing emissive `Lava` plane (with warm molten point light) at `y = liquid_level`.
- **Water & Lava Gameplay Mechanics**:
  - **Water / IceWater**: wading slows infantry slightly (`0.78×` horizontal speed) with a buoyant wading floor (`liquid_level - 1.15 m`, head strictly above water, grounded so players can jump/jet-boost out cleanly).
  - **Lava**: stepping on foot into molten lava (`pos.y < liquid_level + 0.35 m`) deals sizzling hazard damage (`28 HP/s`) and emits a critical `LAVA HAZARD` HUD alert; AI infantry proactively detect and steer around lava in `probe_ground_obstacle`.
  - **Amphibious Hover Tanks & Jetpacks**: Hover Tanks glide smoothly right over `liquid_level` (`hover_support_y = ground_y.max(liquid_level)`) across rivers, ocean channels, and lava lakes; Jet Commandos soar safely over lava.

---

## 3. Guardrails & Acceptance Criteria
- **Guardrails**: zero external crates, zero `core::num::flt2dec`, pure uppercase ASCII HUD (`32..=95`), zero new Metal shaders/pipelines, zero per-frame hot-loop heap allocations, stripped release binary strictly `<= 760 KiB` (`778,240` bytes; combined across PR #34 + PR #35 + PRD 028).
- **Tests**:
  1. Seeded determinism, Perlin spatial clustering correlation, biome visual/density variety, and slope/elevation topology rules across all 5 biomes.
  2. Multi-seed clearance invariants across CPs (`>= 26 m`), Landing Pads (`>= 32 m`), buildings (`+6 m`), structures, and zero obstacles in `IndoorBase`.
  3. Solid physics & tactical cover: infantry/Hover Tank/Starfighter collision blocking against trunks & rock formations (with soft canopy for infantry and solid canopy for Starfighters), blaster bolt & LOS occlusion, grenade banking off rock formations, 3P camera pullback, and AI trooper/Hover Tank obstacle steering without pinning.
  4. Metal GPU verification: `--bench-frames 120` on `VerdantHigh` & `RedCanyon` (`> 250 FPS`) plus visual inspection of captured high-res PNGs showing natural tree groves and multi-rock formations.
