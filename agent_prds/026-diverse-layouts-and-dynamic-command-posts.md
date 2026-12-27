# PRD 026: Layout-First Procedural Indoor Topologies, Dynamic 3–9 Command Posts, Variable Blank Starts & Multi-Front AI

## 1. Motivation & Problem Statement
Although PRD 025 introduced a dedicated building-only Procedural Indoor Base with motorized Blast Doors and Launch Hangar Bays, every indoor match shared the same radial central-atrium silhouette, a fixed count of 5 Command Posts (`A`–`E`), fixed starting ownership (`2` Vanguard / `1` Neutral / `2` Dominion), and AI that converged heavily on the center room.

Players requested a structural level-design overhaul:
1. **Genuinely Diverse Indoor Topologies**: eliminate the "same central room every game" feel by building **6 distinct macro-topologies**, including ring complexes with **no walkable middle at all**, twin-atrium split complexes, three-lane armored concourses, irregular multi-wing labs, and diagonal corner-to-corner decks.
2. **Layout-First Strategic Command Post Placement**: generate the architectural layout (indoor) or terrain heightfield (outdoor) **first**, then place **3 to 9 Command Posts (`A`–`I`)** on the best strategic rooms or terrain flats using geodesic / spatial farthest-point sampling.
3. **Variable Starting Ownership ("more / fewer blank to start")**: roll seed-driven ownership regimes ranging from wide-open neutral scrambles (`1` Vanguard, `1` Dominion, `N - 2` neutral) to entrenched frontline clashes (`0–1` neutral).
4. **Multi-Front Anti-Center-Dogpile AI**: distribute AI squads organically across all neutral, contested, and hostile CPs so firefights erupt across multiple wings simultaneously.

---

## 2. Core Architectural Specification

### 2.1 Dynamic Command Posts (`3..=9`, `A`..`I`) & Variable Starting Ownership
- Introduce `pub const MAX_CPS: usize = 9;` and `pub const MAX_CORRIDORS: usize = 14;` in `src/terrain_math.rs`, and bump `ORBITAL_SPAWN_ID` to `MAX_CPS` (`9`) in `src/types.rs` so ground spawn IDs `0..cp_count` never collide with orbital hangar deploy.
- Remove every hardcoded 5-CP assumption (`.take(5)`, `[_; 5]`, `command_posts[2]`-assumed-center) across `terrain_math`, `world`, `architecture`, `floorplan`, `sim`, `ai`, and `render/hud`.
- **`MapSpec` extensions**:
  - `command_posts: [CommandPostSpec; MAX_CPS]` with active slice `cps(&self) -> &[CommandPostSpec]` (`3 <= cp_count <= 9`).
  - `corridors: [CorridorSpec; MAX_CORRIDORS]` with active slice `corridors(&self) -> &[CorridorSpec]`.
  - `indoor_layout: IndoorLayoutKind` and `ownership_regime: OwnershipRegime`.
  - `hero_focus_xz: Vec2` — a guaranteed walkable spacious non-hangar room center (indoor) or central battlefield focus (outdoor) so the Title preview camera and spawn facing never blindly point at `(0, 0)` (which is a solid void in `RingComplex`).
- **CLI Overrides (`src/observability.rs`)**:
  - `--cps <3..=9>` overrides `MapOverrides.cp_count`.
  - `--indoor-layout <auto|ring|twins|lanes|labyrinth|diagonal|hub>` overrides `MapOverrides.indoor_layout`.
- **Variable Starting Ownership Regimes (`OwnershipRegime`)**:
  Always guarantees `>= 1` Vanguard Home CP (`id = 0`) and `>= 1` Dominion Home CP (`id = cp_count - 1`), assigning interior CPs by relative proximity `(dist_to_van - dist_to_dom)`:
  1. **`FrontierScramble`**: `1` Vanguard, `1` Dominion, `N - 2` Neutral (e.g. 5–7 blank CPs on a 7–9 CP field).
  2. **`ContestedFrontline`**: `2` Vanguard, `2` Dominion, `N - 4` Neutral (when `N >= 5`; falls back to `1/1/N-2` on `N <= 4`).
  3. **`EntrenchedWar`**: `floor(N/2)` Vanguard, `floor(N/2)` Dominion, `N % 2` Neutral (`0` or `1` blank CP for immediate frontline clashes).
  4. **`OffsetSkirmish`**: asymmetric or forward-pocket start with `1..=2` neutral CPs and lightly varied initial territory (always `>= 1` per faction).
- **Dynamic Conquest Majority & Ticket Bleed (`src/sim/combat.rs`, `src/sim/mod.rs`)**:
  - Majority threshold scales cleanly with `N = world.command_posts.len()`: `majority = N / 2 + 1` (`2` for 3 CPs, `3` for 4–5 CPs, `4` for 6–7 CPs, `5` for 8–9 CPs).
  - Bleed rate scales proportionally: `((ours - theirs) / majority) * bridge_mul`.

### 2.2 Outdoor Layout-First CP Placement (`3..=9` CPs)
- In `MapSpec::generate` for outdoor archetypes (`CanyonCitadel`, `CalderaBasin`, `TwinRidges`, `Archipelago`, `MountainPass`):
  1. Generate seeded `NoiseParams`, `axis_yaw`, and raw archetype terrain heightfield FIRST.
  2. Roll `cp_count` in `3..=9` (unless overridden by `--cps`).
  3. Place Vanguard Home CP (`0`) and Dominion Home CP (`cp_count - 1`) near opposite frontline anchors (`home_dist ~ 350..415 m`).
  4. Place the remaining `cp_count - 2` CPs via **Farthest-Point Terrain-Suitability Sampling** over a dense candidate grid across the theater: each candidate is scored by minimum distance to already-placed CPs, natural terrain flatness (low gradient / safe clearance from steep cliffs), and archetype elevation diversity (ridge/valley/basin features), enforcing `>= 185 m` inter-CP separation (scaled cleanly for `3..=9` CPs) and optional 180° rotational symmetry pairing when `SymmetryMode::Rotational180` is active.
  5. Build a connected spanning + cross-loop corridor graph (`<= MAX_CORRIDORS`) linking every CP cleanly, flatten CP plateaus & 6 landing pads, and apply the rolled `OwnershipRegime`.

### 2.3 Six Distinct Indoor Macro-Topologies (`src/world/floorplan.rs`) — Layout FIRST, CPs SECOND
Refactor `Floorplan::generate(seed, layout_override, cp_count_override)` into a strict two-stage pipeline on the `15 × 19` (`180 m × 228 m`) grid:

#### Stage 1: Architectural Macro-Topology Generation (Zero Hardcoded CPs)
1. **`RingComplex` ("RING COMPLEX")**: Sealed hollow central reactor void (`5×7` solid core at center — **zero walkable cells at `(7, 9)`!**), wide outer & inner looping concourse rings, 4 corner vaults, parallel flank halls, and opposite N/S Launch Hangar Bays.
2. **`TwinAtriums` ("TWIN ATRIUMS")**: Two soaring high-ceilinged `3×3` atriums (West & East wings) separated by a reinforced central bulkhead spine pierced by 3 parallel blast-door bridge corridors, splitting combat into dual atrium fronts.
3. **`ThreeLaneDeck` ("THREE-LANE DECK")**: Classic *Tantive IV* three parallel armored concourses (Port, Central, Starboard) segmented by transverse blast-door bulkheads, alternating storage bays, medbays, guardrooms, and firing-slit overlook windows.
4. **`ResearchLabyrinth` ("RESEARCH LAB")**: Seeded multi-wing irregular complex with 10–14 varied chambers (cargo bays, L-shaped labs, server vaults, security airlocks, winding cross-halls) with **no central choke point**.
5. **`DiagonalStronghold` ("DIAGONAL DECK")**: Opposite-corner Launch Hangar Bays (NW & SE — launching cleanly outward through their exterior faces!) linked by diagonal terraced wings, offset corner bunkers, and stepped cross-halls.
6. **`ReactorHub` ("REACTOR HUB")**: Classic central-atrium radial hub, retained as 1 of 6 distinct topologies.

**Shared Structural Invariants Across All 6 Topologies**:
- Two maximally separated **Launch Hangar Bays** (`>= 14 m` tall, wide outward-facing `ArchBoxKind::HangarShield` mouth to exterior sky, parked Starfighter oriented cleanly straight out the mouth with zero obstacles in its launch corridor).
- Timed motorized dual-leaf **Blast Doors** (`1.1 s` open / `3.5 s` hold / `1.1 s` close) on security bulkheads and key room entrances.
- Dead-end pruning + 100% BFS graph connectivity across all carved rooms & corridors.
- Clean GPU instance budget (`<= 2200` total scene instances, `> 200 FPS` on Metal).

#### Stage 2: Layout-First Geodesic Command Post Placement (`place_command_posts_on_layout`)
1. Compute shortest-path cell-to-cell distances on the carved walkable floorplan graph.
2. Roll `cp_count` in `3..=9` weighted by spacious room count (or honor `--cps`).
3. Anchor Vanguard Home CP (`0`, `"VANGUARD HANGAR"`) in the Vanguard Hangar Bay and Dominion Home CP (`cp_count - 1`, `"DOMINION HANGAR"`) in the Dominion Hangar Bay.
4. Select the remaining `cp_count - 2` CPs from spacious candidate rooms (`area >= 2` cells, `>= 2` exits; never narrow 1-cell corridors!) using **Graph-Geodesic Farthest-Point Sampling** maximizing minimum shortest-path `NavGraph` distance to already-placed CPs plus wing/quadrant diversity bonus.
5. Assign each CP a contextual room-derived name (`VANGUARD HANGAR`, `NORTH VAULT`, `WEST ATRIUM`, `EAST ATRIUM`, `PORT CONCOURSE`, `COOLANT LAB`, `SECURITY HUB`, `STARBOARD BAY`, `DOMINION HANGAR`, etc.).
6. Apply the seed-rolled `OwnershipRegime` (`FrontierScramble` / `ContestedFrontline` / `EntrenchedWar` / `OffsetSkirmish`).
7. Pick `hero_focus_xz` from the largest non-hangar room (guaranteed walkable, roomy ceiling) for the Title preview camera.

### 2.4 Multi-Front Anti-Center-Dogpile AI (`src/ai/mod.rs`)
- Replace center-biased `i == 2` priority with a **multi-front squad-dispersal objective evaluator**:
  - Count allied AI troopers already targeting each CP (`assigned_load[MAX_CPS]`).
  - Give each AI trooper a stable deterministic squad affinity (`(trooper_id + wave_epoch) % num_active_fronts`) over active fronts (neutral, contested, and enemy CPs).
  - Score each CP by: base need (neutral/enemy/contested urgency) + squad-lane affinity bonus − overcrowding penalty proportional to allied load on that CP − geodesic/Euclidean travel distance.
  - Initial unit deployment (`World::populate_initial_units`) distributes AI across owned CPs and multiple distinct initial objective targets rather than dogpiling a single central CP.
- `NavGraph` (`src/world/architecture.rs`) scales `next_hop` and `dist_to_cp` to `[_; MAX_CPS]` (`9` CPs) so indoor & outdoor AI route cleanly to any CP `0..cp_count`.

### 2.5 HUD, Title Screen & Tactical Respawn Scaling (`src/render/hud.rs`, `src/types.rs`, `src/sim/mod.rs`)
- Expand `CP_LABELS` to `["A", "B", "C", "D", "E", "F", "G", "H", "I"]`.
- **Top Conquest Bar**: widen center CP strip cleanly and dynamically scale diamond spacing & radius across `3..=9` CPs with zero overlap against Vanguard/Dominion score counters.
- **Title Screen**: display the rolled indoor layout name and dynamic CP count in pure uppercase ASCII (e.g., `INDOOR BASE // RING COMPLEX // 7 CPS` or `MOUNTAIN PASS // 6 CPS`), plus `[L]` on Title when in `IndoorBase` mode to cycle indoor topologies live.
- **Tactical Respawn Map & Radar**: render and hit-test all `3..=9` CPs (`A`..`I`), draw all active corridor links (`<= MAX_CORRIDORS`) or indoor floorplan schematic, and support direct `A`..`I` hotkeys (adding `Key::H` to `Key` & macOS keymap) alongside `Left`/`Right`/`Tab` cycling and mouse click selection.

### 2.6 Guardrails & Binary Size Budget
- Zero external crates (`Cargo.toml` `[dependencies]` empty).
- Zero `core::num::flt2dec` symbols (`nm` verified).
- Pure uppercase ASCII HUD text (`32..=95`).
- Zero new Metal shaders/pipelines; zero per-frame hot-loop heap allocations.
- Binary size: keep topology generators and CP placement compact & table-driven. Because baseline release binary is `667 KiB` (`682,976` bytes), if Mach-O 16 KiB page alignment crosses `680 KiB`, bump `.github/workflows/ci.yml` cap cleanly to `720 KiB` (`737,280` bytes).

---

## 3. Acceptance Criteria & Verification Plan
1. **Six Distinct Indoor Topologies**: explicit tests for all 6 `IndoorLayoutKind` variants verifying distinct layout signatures, `RingComplex` having NO walkable floor cell at grid center `(7, 9)`, 100% BFS connectivity, `>= 2` exits per CP, and unobstructed Starfighter launch straight out of BOTH Hangar Bays on EVERY topology (including `DiagonalStronghold` NW/SE corner hangars).
2. **Dynamic `3..=9` CPs & Variable Blank Starts**: test `--cps 3`, `5`, `7`, `9` and multi-seed sweeps across Indoor and Outdoor maps — assert varied CP counts across `3..=9`, varied initial neutral counts (both low-blank and high-blank starts), valid `NavGraph` distances for all `N` CPs, and clean HUD/Respawn quad emission for `3`, `6`, and `9` CPs with zero overlap or panic.
3. **Multi-Front AI Dispersion Stress Test**: 25-second live 32-trooper battles on `RingComplex` (7 CPs) and `TwinAtriums` (6 CPs) — assert AI troopers actively spread across and contest multiple distinct CPs simultaneously with zero prolonged wall-pinning and zero NaN.
4. **Performance & Visual Verification**: Metal GPU `--bench-frames 120` on `RingComplex` (`--cps 7`) and `TwinAtriums` (`--cps 8`) running `> 200 FPS`, plus visual inspection of captured PNGs (Redeployment Floorplan schematic + interior combat) across 3 distinct indoor topologies.
5. **CI & Guardrails**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, 0 external crates, 0 `flt2dec`, binary size within CI budget, PR green on `build-and-test`.
