# PRD 023: Configurable Building Density Mode (`Sparse` / `Normal` / `Dense` / `Urban`)

## 1. Vision & Goal

Give **ORBITAL FRONT** players direct control over ground battlefield urban density—from wide-open combined-arms vehicle basins to tight Mos Eisley / Theed urban CQC street districts—configurable via both the `--building-density <mode>` CLI flag and live **`[D]`** cycling on the Title screen.

All four density tiers share the exact same single-level local-frame OBB `ArchitectureWorld` collider system, `src/physics/` swept CCD collision solver, interior lighting prioritization, and precomputed `NavGraph` doorway routing so infantry, AI squads, Hover Tanks, and Starfighters work seamlessly across every mode.

---

## 2. Density Tiers (`BuildingDensity`)

| Tier | Default | CLI Aliases (`--building-density`) | HUD Label | Target Buildings | Tactical Character |
|---|---|---|---|---|---|
| `Sparse` | No | `sparse`, `low` | `SPARSE` | `4–7` (`~0.35×` Normal) | Open combined-arms armor & starfighter battlefield; lightweight CP 2 focal bastions + single home-base bunkers, unobstructed corridors |
| `Normal` | **Yes** | `normal`, `standard`, `default`, `medium` | `NORMAL` | `15–22` (`1.0×` baseline) | Balanced Battlefront layout preserving existing PRD 018 architecture with zero default regression |
| `Dense` | No | `dense`, `high`, `heavy`, `cqc` | `DENSE` | `34–48` (`~2.0×–2.5×` Normal) | Extra flanking CQC compounds, covered colonnade arcades, multi-room gatehouses, and corridor corner buildings weaving between CPs |
| `Urban` | No | `urban`, `city`, `max`, `extreme` | `URBAN` | `56–80` (`~3.0×–4.0×` Normal) | Full Mos Eisley / urban CQC district: tight city-block alleys, interconnected courtyard compounds, covered arcades, rooftop jetpack perch plazas, and clustered flanking streets across the playable battlefield |

---

## 3. Core Types, CLI & Title Screen UX

### 3.1 Core Data Contracts (`src/terrain_math.rs`, `src/types.rs`)
- `BuildingDensity` (`#[repr(u8)]`, `#[default] Normal`):
  - `BuildingDensity::ALL: [Self; 4]`
  - `BuildingDensity::next(self) -> Self` (`Sparse -> Normal -> Dense -> Urban -> Sparse`)
  - `BuildingDensity::label(self) -> &'static str` (pure uppercase ASCII `32..=95`: `"SPARSE"`, `"NORMAL"`, `"DENSE"`, `"URBAN"`)
  - `BuildingDensity::cli_key(self) -> &'static str` (`"sparse"`, `"normal"`, `"dense"`, `"urban"`)
  - `BuildingDensity::from_cli_str(s: &str) -> Option<Self>` (case-insensitive table matching all tier aliases)
- `MapOverrides`: adds `pub building_density: Option<BuildingDensity>`.
- `MapSpec`: adds `pub building_density: BuildingDensity` (populated from `overrides.building_density.unwrap_or_default()`).
- `HudState`: adds `pub density_label: &'static str` (default `"NORMAL"`).

### 3.2 CLI Flag (`src/observability.rs`, `src/main.rs`, `README.md`)
- `--building-density <mode>` parses via `BuildingDensity::from_cli_str` into `Config::map_overrides.building_density`.
- Documented in `Config::usage()` (`--help`) and `README.md`.

### 3.3 Live Title Screen `[D]` Hot-Swap & HUD (`src/sim/mod.rs`, `src/render/hud.rs`)
- During `GamePhase::Title`, pressing `Key::D` cycles `building_density = self.world.map.building_density.next()` and triggers `rebuild_map(self.world.seed, ovr, GamePhase::Title)`, cleanly rebuilding `world.terrain`, `world.arch`, `world.structures`, units, and GPU meshes (`map_generation_rev` bump).
- Rolling a new seed (`[N]`) or restarting (`[R]`) preserves the chosen `building_density` override.
- Title screen banner displays `hud.density_label` alongside Sector, Biome, Archetype, Weather, and Seed, and the prompt bar shows:
  `[N] NEW SEED   [B] BIOME   [M] TERRAIN   [W] WEATHER   [D] DENSITY`
  in pure uppercase ASCII (`32..=95`) with zero truncation (`StrBuf` expanded to `128` bytes) and zero overlap.

---

## 4. Urban Procedural Generation Rules (`src/world/architecture.rs`, `src/world/mod.rs`)

### 4.1 Compact Urban CQC Modules (Local-Frame OBB + `NavGraph` + Rooftop Perches)
Four low-instance-count single-level modules complement the existing Bunker, Covered Passage, Alley Compound, Corner Bastion, Breach Gate, and Reactor Canopy:

1. **Courtyard House (`12m × 10m`, ceiling `4.2m`, ~18 visuals, 3 nav nodes)**: Walk-through sandstone/duracrete urban dwelling with opposing `3.6m` doorways, side firing embrasure (`WindowSlit`), interior angled cover bulkhead, raised parapet rooftop perch (jetpack friendly), and interior light.
2. **Urban Covered Arcade (`18m × 7.2m`, ceiling `4.4m`, ~19 visuals, 4 nav nodes)**: Colonnaded street gallery with wide `3.4m` street-side bays between structural piers, solid rear wall with central breach doorway, overhead air-strike shelter roof with rooftop vent parapets, and interior light.
3. **Multi-Room Gatehouse Compound (`16m × 12m`, ceiling `4.5m`, ~22 visuals, 4 nav nodes)**: Twin interconnected rooms split by an interior doorway bulkhead, 3 exterior blast doorways, overlooking firing embrasure, and roof parapet.
4. **Urban City-Block Cluster (`16m × 14m`, ceiling `4.4m`, ~21 visuals, 4 nav nodes)**: Paired left/right walk-in street buildings framing a `4.4m` central pedestrian alley spanned by a shadowed overhead sky-lintel bridge beam.

All new modules embed foundations `-2.8m` below floor level so buildings sit cleanly on gentle slopes with zero floating corners.

### 4.2 Layered Tier Placement
- **`Sparse`**: Minimal CP 2 focal bastions (`2–3` structures) + 1 walk-in bunker per home base (CP 0 / CP 4); no flank-CP or corridor buildings.
- **`Normal`**: Exact PRD 018 placement preserved verbatim.
- **`Dense`**: `Normal` base + secondary main-corridor CQC shoulders (`t ∈ {0.26, 0.40, 0.60, 0.74}`), flank-corridor outpost clusters (`t ∈ {0.30, 0.50, 0.70}`), outer CP perimeter garrisons, and CP 2 outer-ring approach anchors.
- **`Urban`**: `Dense` base + second-row parallel city-block back-streets along main & flank corridors, 4 interconnected mid-field urban district quarters (grid-aligned blocks with `6–10m` cross-alleys & jetpack rooftop plazas), and outer CP urban neighborhoods.

### 4.3 Strict Spatial Invariants & Clearance Guarantees
Every added building is validated against `site_valid` / `site_valid_urban`:
- **Starfighter Landing Pads**: Full takeoff/landing approach clear (`dist >= pad.radius + r_bound + 6.0m` baseline; `+ 9.0m` for Dense/Urban extra structures).
- **Command Post Capture Cores**: Inner capture plinth (`r >= 11.5m`) strictly solid-wall-free; CP centers keep `dist >= 14.5 + r_bound * 0.55` baseline (`>= 20.0 + r_bound` for Dense/Urban additions, `>= 34.0 + r_bound` around CP 2).
- **Hover-Tank Avenues & Patrol Loops**: Preserves `>= 22m` central main-corridor thoroughfare (`d >= 12.0 + hx.min(hz)`) AND full clearance (`d >= 8.5 + r_bound`) along every segment of `map.tank_lanes`.
- **Non-Overlapping Footprints & Passable Street Gaps**: Exact rotated-AABB footprint check (`overlaps_rect`) with minimum `3.2m` street/alley separation between every pair of Dense/Urban buildings—zero overlapping walls and zero unnavigable narrow crevices.
- **Initial Spawn Safety**: Player, all 28 AI troopers, and all 4 Hover Tanks (`parked_tank_spawn` + AI lane starts) spawn completely clear of architectural walls and structures.
- **NavGraph Guarantee**: `MAX_NAV_NODES` increased to `254` (keeping compact `u8` indices / `u8::MAX` sentinel). All 5 CP nodes and all 14 corridor road waypoints are registered before building portals so CP-to-CP routing is 100% connected across all seeds and all 4 density tiers.

---

## 5. Performance, Instance Budget & Quality Gates

| Gate | Target |
|---|---|
| External crates | `0` (`0` `flt2dec` symbols) |
| Architecture visual cap | Bounded (`<= 1,850` arch cubes; total scene opaque instances well inside Metal's `4,096` initial ring buffer) |
| Max buildings cap (`Urban`) | `<= 84` buildings (`box_start` safely within `u16`) |
| Metal GPU Performance | `>= 180–250+ FPS` @ `1280×720` even in `Urban` mode |
| Stripped Release Binary Size | `< 640 KiB` (`655,360 B`) |
| Automated Verification | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` |
