# PRD 027: Unified 3-Mode Density (`OUTDOOR` / `MIXED` / `INDOOR`), Map Sizes (`SMALL` / `MEDIUM` / `LARGE`) & Diverse Layout-First Outdoor CP Placement

## 1. Motivation & Problem Statement
Previously, battle geometry was split awkwardly across two orthogonal axes: a 4-tier outdoor `BuildingDensity` (`Sparse` / `Normal` / `Dense` / `Urban`) and a separate `MapArchetype::IndoorBase` pseudo-terrain that overloaded terrain selection (`[M]`). Furthermore, all battles shared a single fixed physical scale, and outdoor maps frequently forced a Command Post directly at `(0, 0)` on odd CP counts while anchoring home bases along a predictable centerline.

This PRD unifies and upgrades map generation across three cohesive pillars:
1. **One Unified 3-Mode Density System (`Outdoor` / `Mixed` / `Indoor`)**: Eliminate the `BuildingDensity` vs. `MapArchetype::IndoorBase` split. `MapArchetype` represents the 5 true outdoor terrain shapes, while `BuildingDensity` cleanly selects between open-field combined-arms terrain (`OUTDOOR`), balanced terrain + CQC structures (`MIXED`, default), and full scratch-built procedural indoor facilities (`INDOOR`).
2. **Map Scale (`MapSize`: `Small` / `Medium` / `Large`)**: Scale BOTH outdoor/mixed battlefield spans, corridor widths, structure budgets, and default CP counts AND indoor floorplan grid dimensions (`13×15`, `15×19`, `19×23`) across all 6 indoor topologies.
3. **Truly Diverse Layout-First Outdoor CP Placement**: Generate the seeded terrain heightfield first, vary the faction battle axis freely across compass orientations, score walkable flat topological pockets (`slope <= 22°`), eliminate forced `(0, 0)` center-clumping, and apply all 4 variable starting ownership regimes (`FrontierScramble`, `ContestedFrontline`, `EntrenchedWar`, `OffsetSkirmish`) across outdoor maps.

---

## 2. Core Architectural Specification

### 2.1 Unified 3-Mode Density (`BuildingDensity`) & Clean 5-Terrain `MapArchetype`
- **`BuildingDensity` (`src/terrain_math.rs`)**:
  1. **`Outdoor` (`"OUTDOOR"`)**: Open-field combined-arms terrain battlefield — natural terrain relief, rock cover, landing pads, Hover Tanks, Starfighters, and minimal light focal cover (no dense compound clusters).
  2. **`Mixed` (`"MIXED"`, default)**: Balanced outdoor terrain + procedural CQC compound/outpost buildings, bunkers, covered passages, barricades, towers, Hover Tanks, and Starfighters — scaling compound density cleanly with `MapSize`.
  3. **`Indoor` (`"INDOOR"`)**: Full scratch-built procedural indoor base floorplan (`src/world/floorplan.rs`) with all 6 topologies, timed motorized Blast Doors, launchable Starfighter Hangar Bays, and orbital Capital Cruisers.
- **`MapArchetype` (`src/terrain_math.rs`)**:
  - Remove `MapArchetype::IndoorBase`. `MapArchetype::ALL` strictly represents the 5 true outdoor terrain shapes (`CanyonCitadel`, `CalderaBasin`, `TwinRidges`, `Archipelago`, `MountainPass`).
  - Helper `MapSpec::is_indoor(&self) -> bool` returns `self.building_density == BuildingDensity::Indoor`.
- **CLI Compatibility (`src/observability.rs`)**:
  - `--density <outdoor|mixed|indoor>` and `--building-density <outdoor|mixed|indoor>` with backwards-compatible aliases:
    - `outdoor | open | sparse | low | field` -> `BuildingDensity::Outdoor`
    - `mixed | normal | standard | default | medium | hybrid` -> `BuildingDensity::Mixed`
    - `indoor | base | interior | indoor-base | dense | urban | cqc | city` -> `BuildingDensity::Indoor`
  - `--indoor-base` and `--archetype indoor` (plus `indoor-base`, `base`, `interior`) map cleanly to `building_density = Some(BuildingDensity::Indoor)`.
  - `--map-size <small|medium|large>` and `--size <small|medium|large>` with aliases `s|small|sm|compact`, `m|med|medium|standard`, `l|lg|large|big`.

### 2.2 Title Screen Live Controls & HUD (`src/sim/mod.rs`, `src/types.rs`, `src/render/hud.rs`)
- **`[D]` MODE**: cycles `OUTDOOR` -> `MIXED` -> `INDOOR` -> `OUTDOOR` live.
- **`[S]` SIZE**: cycles `SMALL` -> `MEDIUM` -> `LARGE` -> `SMALL` live.
- **`[L]` LAYOUT**: cycles the 6 indoor floorplan topologies when in `INDOOR` mode, and enters `INDOOR` mode cleanly if pressed from `OUTDOOR`/`MIXED`.
- **`[M]` TERRAIN**: cycles the 5 outdoor terrain shapes (and exits `INDOOR` -> `MIXED` so the chosen terrain is immediately visible).
- **`[N]` SEED**, **`[B]` BIOME**, **`[W]` WEATHER**: remain live; `[N]` and `[R]` rematch preserve sticky mode (`building_density`) and `map_size`.
- Title banner renders mode, map size, topology (when indoor), and CP count in pure uppercase ASCII (`32..=95`) with zero overlap and minimal `hud.rs` footprint.

### 2.3 Map Scale (`MapSize`: `Small` / `Medium` / `Large`)
| `MapSize` | Outdoor Radius Scale | Default CP Roll | Indoor Grid (`W×H`) | Indoor Span (`m`) |
|---|---|---|---|---|
| `Small` | `0.70×` (`~250–295 m` home radius) | `3..=5` | `13 × 15` | `156 × 180` |
| `Medium` (default) | `1.00×` (`~355–415 m` home radius) | `4..=7` | `15 × 19` | `180 × 228` |
| `Large` | `1.38×` (`~490–570 m` home radius) | `6..=9` | `19 × 23` | `228 × 276` |

- Explicit `--cps <3..=9>` always overrides the default `MapSize` CP roll.
- **Outdoor / Mixed Scaling**:
  - Scales macro archetype terrain silhouettes, home base radius, candidate sampling radius, inter-CP separation, outer mountain ring (`510..780 m` Small, `680..980 m` Medium, `860..1180 m` Large), corridor widths, boulder/fortification counts, and `Mixed` compound placement caps (`Large` adds extra CQC outpost compounds along broader flank corridors).
- **Indoor Base Scaling (`src/world/floorplan.rs`, `src/world/architecture.rs`)**:
  - Parameterizes `Floorplan` over `(grid_w, grid_h)` up to `19 × 23` (`437` cells, `32` max rooms).
  - Upgrades `NavGraph` node IDs to `u16` (`MAX_NAV_NODES = 512`) so `Large` multi-wing complexes maintain 100% NavGraph routing across every room, corridor, and Blast Door.
  - Adapts all 6 indoor topologies (`RingComplex`, `TwinAtriums`, `ThreeLaneDeck`, `ResearchLabyrinth`, `DiagonalStronghold`, `ReactorHub`) cleanly across `Small`, `Medium`, and `Large`, preserving 100% BFS connectivity, timed Blast Doors, unobstructed dual Starfighter Hangar Bay launches, flattened sub-base terrain pads, and GPU instance/light budgets (`> 250 FPS`).

### 2.4 Layout-First Diverse Outdoor CP Placement (`src/terrain_math.rs`)
1. **Heightfield First**: Generate seeded `NoiseParams`, varied compass battle axis `axis_yaw` across N/S, E/W, NW/SE, NE/SW, and raw archetype terrain relief before placing any objectives.
2. **Strategic Home Base Pockets**: Evaluate perimeter pockets around opposite frontline ends, rejecting steep cliffs (`slope > 22°`) and selecting flat strategic anchors.
3. **Anti-Center-Clumping Farthest-Point Topological Sampling**:
   - Do **not** force a CP at `(0, 0)` on every outdoor map. On a majority of seeds (especially even CP counts and ring/ridge/caldera rolls), apply a central exclusion radius (`>= 105 m × scale`) so CPs form split-flank rings around central peaks/calderas or ridge-line chains with zero middle CP (placing any odd leftover CP on an equidistant off-center midline overlook so `Rotational180` fairness is preserved).
   - Score candidates by farthest-point spacing, local flatness (`slope <= 22°`), archetype elevation variety (ridge overlooks, canyon passes, plateau tops, valley basins), and margin from outer rim.
4. **Corridors, Ownership & Dynamic Entities**:
   - Link all `3..=9` CPs via Prim MST + flanking cross-loops with 8-pass ramp height relaxation (`normal.y >= 0.78`).
   - Apply all 4 `OwnershipRegime` profiles (`FrontierScramble`, `ContestedFrontline`, `EntrenchedWar`, `OffsetSkirmish`).
   - Adapt Landing Pads, Hover Tank spawns/patrol lanes, `Mixed` buildings, and Tactical Respawn map extents dynamically to arbitrary `3..=9` CPs and `MapSize`.

---

## 3. Guardrails & Verification Plan
- **Guardrails**: Zero external crates, zero `core::num::flt2dec`, pure uppercase ASCII HUD (`32..=95`), zero new Metal shaders, zero per-frame hot-loop heap allocs, stripped release binary within `<= 720 KiB` CI budget.
- **Automated Tests**:
  - Unified 3-mode density CLI parsing, backwards-compatible aliases (`--indoor-base`, `--archetype indoor`, `sparse`/`normal`/`dense`/`urban`), `--map-size`/`--size`, and Title `[D]`/`[S]`/`[L]`/`[M]` live cycling.
  - `MapSize` (`Small` / `Medium` / `Large`) scaling verification on BOTH outdoor playable span/CP spacing and indoor grid dimensions across all 6 indoor topologies (100% BFS connectivity + unobstructed dual Starfighter launches on all 18 topology × size combinations).
  - Outdoor layout-first CP diversity across 16+ seeds: varied CP counts (`3..=9`), varied blank-start counts, varied battle axes (N/S, E/W, diagonals), confirmed non-center-dominated maps (zero CP near `(0, 0)` on many seeds), and flat walkable terrain (`normal.y >= 0.99` on CPs, `>= 0.78` on corridors).
- **CI Gates**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, binary size check, and green GitHub Actions `build-and-test`.
