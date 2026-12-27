# PRD 025: Procedural Indoor Base Mode (Building-Only Floorplan Generator, Timed Blast Doors & Launch Hangar Bays)

## 1. Motivation & Problem Statement
Previous architectural additions placed modular walk-in buildings onto open outdoor terrain. Players asked for a dedicated **building-only mode** that forces a scratch-built **procedural indoor base floorplan generator** with real interconnected rooms, multi-route loop corridors, **timed non-instant motorized Blast Doors**, **Starfighter Launch Hangar Bays** preserving full continuous space-to-ground orbital combat, and a live **tactical floorplan schematic** on the Redeployment map.

## 2. Core Design & Architectural Specification

### 2.1 First-Class `MapArchetype::IndoorBase` & CLI / Title Integration
- Add `MapArchetype::IndoorBase = 5` (`label: "INDOOR BASE"`, `cli_key: "indoor"`, `from_cli` / `from_cli_str`: `"indoor"`, `"indoor-base"`, `"base"`, `"interior"`).
- Add CLI flag `--indoor-base` as a direct shortcut setting `map_overrides.archetype = Some(MapArchetype::IndoorBase)` alongside `--archetype indoor`, documented in `Config::usage()` and `README.md`.
- Random outdoor seed rolls continue choosing from the 5 outdoor archetypes (`MapArchetype::OUTDOOR`), while `MapArchetype::ALL` includes all 6 so Title `[M] TERRAIN` cycles seamlessly into `INDOOR BASE`.
- In `IndoorBase` mode on the Title screen:
  - `[N] NEW SEED` stays in `IndoorBase` mode and live-generates a brand-new seeded procedural indoor base floorplan.
  - `[B] BIOME` live-rethemes the interior architectural palette across 5 sci-fi facility themes:
    - `RedCanyon` -> Desert Garrison (warm sandstone ceramite, bronze ribs, amber-gold lighting)
    - `CryoTundra` -> Cryo Vault (frosted titanium bulkheads, glacial steel trim, ice-cyan lighting)
    - `VolcanicAsh` -> Obsidian Stronghold (charcoal basalt plating, forge-orange lighting)
    - `VerdantHigh` -> Bio-Dome Facility (ceramic ivory bulkheads, brushed sage steel, warm daylight glow)
    - `DuskSaltFlat` -> Steel Foundry (brushed industrial steel, crimson-iron ribs, tungsten amber lighting)
  - The orbiting Title preview camera is positioned **inside the soaring Central Reactor Atrium** (`r = 10.5 m`, `y = floor + 6.4 m`) sweeping cleanly across the lit atrium ribs, glowing doorways, and live indoor firefight.

### 2.2 Indoor Base + Space-to-Ground Continuity Rules
- **Flattened Sub-Base Terrain**: `MapSpec::terrain_height(x, z)` flattens cleanly to `BASE_FLOOR_Y - 0.6` (`23.4 m`) across the entire indoor base footprint (`|x| <= 132 m`, `|z| <= 152 m`) so outdoor hills never poke through the `24.0 m` interior floor slab.
- **Building-Only Ground Theater**: outdoor hover tanks, outdoor landing pads, and outdoor bunkers/towers/boulders are disabled in `IndoorBase` mode. All 32+ ground infantry (16 Vanguard AI + 16 Dominion AI + Player, across all 6 classes including score-unlocked **Jet** and **Infiltrator**) battle inside the enclosed procedural base.
- **Full Space-to-Ground Orbital Continuity**: Capital Cruisers (`VCS RESOLUTE` and `IDS SOVEREIGN`), orbital dogfights, asteroid belt, cloud deck, orbital deploy on Redeployment map, and Starfighters remain **100% enabled**.
- **Launchable Indoor Hangar Bays (CP A & CP E)**:
  - CP A (`VANGUARD HANGAR BAY`) and CP E (`DOMINION HANGAR BAY`) are `36 m × 24 m` Launch Hangar Bays with soaring `15.0 m` ceilings and a wide **`26.0 m × 12.5 m` outward-facing Launch Bay Mouth** opening directly to the sky (`-Z` for Vanguard, `+Z` for Dominion).
  - A translucent glowing **Mag-Con Containment Shield** (`ArchBoxKind::HangarShield`) spans each Launch Bay Mouth: solid to infantry capsules (so troopers never walk out of the base) while 100% permeable to Starfighters and weapons fire so Starfighters launch straight out into atmosphere/orbit and fly back in to land & disembark.
  - Each Hangar Bay stages a parked Starfighter aligned straight down the launch centerline with unobstructed clearance (`15.7 m` horizontal wing clearance, `9.5 m` vertical ceiling clearance).
  - The exterior roof and perimeter walls of the base remain 100% solid against flying Starfighters.
- **Indoor Weather Suppression**: weather precipitation particles and surface fog haze are suppressed inside the enclosed base.

### 2.3 Scratch-Built Procedural Floorplan Generator (`src/world/floorplan.rs`)
- **Logical Cell Grid**: `15 × 19` (`GRID_W = 15`, `GRID_H = 19`) cells of `CELL_SIZE = 12.0 m` (`180 m × 228 m` enclosed megastructure), axis-aligned (`axis_yaw = 0.0`) with strict **180° rotational symmetry** around `(7, 9)` for fair Vanguard vs Dominion Conquest.
- **Room & Corridor Archetypes**:
  1. **Central Reactor Atrium (`CP C`, `3×3` = `36 × 36 m`, `13.5 m` ceiling)**: 4 cardinal approaches (`N/S/E/W`), 4 soaring illuminated reactor corner columns, overhead structural ceiling rib trusses, glowing recessed skylight light core, tactical waist-high cover alcoves, and full aerial clearance for Jet Commandos.
  2. **Vanguard & Dominion Launch Hangar Bays (`CP A` & `CP E`, `3×2` = `36 × 24 m`, `15.0 m` ceiling)**: outward Launch Bay Mouth + Mag-Con Shield, parked Starfighter on centerline, glowing launch deck strips, and **3 distinct interior exit corridors** (West Flank, Central Spine, East Bypass) preventing spawn-trapping.
  3. **Flank Wing Command Rooms (`CP B` & `CP D`, `2×2` = `24 × 24 m`, `9.5 m` ceiling)**: seed-varied mirrored flank coordinates (`bx in 1..=3, bz in 4..=7`), central cover/console structure, and `>= 2` distinct corridor approaches.
  4. **Seeded Auxiliary Chambers & Multi-Route Corridor Loops**:
     - `4–6` mirrored auxiliary side chambers (`2×2` or `2×1` / `1×2`, `8.5 m` ceiling: Armory, Server Vault, Barracks, Guard Junction) placed with seed-driven variation.
     - Multi-route L/Z-dogleg corridors (`1` cell = `12.0 m` wide, `6.8 m` ceiling) forming redundant cycles connecting all 5 CPs and auxiliary chambers (`>= 2` distinct routes between adjacent CPs).
     - Dead-end elimination pass removes or loop-connects any leaf corridor cell; BFS invariant guarantees 100% reachability from CP A to all 5 CPs and all carved cells.
     - Interior doorways (`6.4 m` wide × `5.2 m` tall) split cleanly between **Timed Motorized Blast Doors** (on security bulkheads & key CP approaches) and open reinforced archways, plus interior firing-slit overlook windows (`ArchBoxKind::WindowSlit`) between selected adjacent chambers.
- **Per-Room `BuildingInstance` Spatial Partitioning**:
  - Emits merged floor slabs, ceiling slabs, height-step transition bulkheads, solid walls, jambs/lintels, glowing faction floor guide strips (Vanguard blue, Dominion crimson, Central Atrium gold/cyan), ceiling rib trusses, interior cover barricades (keeping doorway apertures `>= 5.0 m` and CP cores clear), and `~24–30` dynamic Metal point lights across per-room `BuildingInstance`s for tight AABB broadphase and `< 1,800` total visual instances (`> 200 FPS`).

### 2.4 Timed Motorized Blast Doors (`BlastDoor`)
- `BlastDoor` entities live on `ArchitectureWorld::blast_doors` and step every fixed 60 Hz tick:
  - **States**: `Closed` (`0.0`), `Opening`, `Open` (`1.0`), `Closing`.
  - **Non-Instant Timing**: `OPEN_DURATION = 1.1 s`, `HOLD_DURATION = 3.5 s`, `CLOSE_DURATION = 1.1 s`.
  - **Trigger & Anti-Crush**: any alive trooper within `8.0 m` (or manual `[E]` within `10.0 m` when not boarding) triggers opening; any trooper within `5.8 m` while `Closing` immediately reverses to `Opening` so nobody is ever crushed or trapped.
  - **Dynamic Physics, Ballistics & LOS**: while `open_frac < 0.72`, the blast door acts as a live solid collider blocking infantry movement, blaster bolts, grenades, and line of sight. As `open_frac` progresses `0.0 -> 1.0`, twin armored leaves retract smoothly into the doorway jambs; once `open_frac >= 0.72`, central passage unlocks wide open (`>= 4.6 m -> 6.4 m`).
  - **Visual & Audio Cues**: overhead lintel & door seam status bars shift **Red (closed)** -> **Pulsing Amber (opening/closing)** -> **Cyan/Green (open)**, paired with a spatial `SoundEvent::BlastDoor` pneumatic servo/hiss synth cue on state transitions.
  - **AI Door-Waiting Behavior**: AI troopers approaching a closed/cycling `BlastDoor` trigger it open and briefly hold/cover-peek without incrementing `stuck_timer` or flipping detours until `open_frac >= 0.72`, then breach cleanly through.

### 2.5 Direct Floorplan `NavGraph` & Tactical Respawn Schematic
- **`NavGraph`**: constructed directly from carved cells and doorway midpoints (`<= 254` nodes), with 5-CP precomputed Dijkstra tables (`next_hop`, `dist_to_cp`). Doorway midpoints ensure AI aligns cleanly through doorway centers, and indoor AI skips occluded cross-wall strafing in favor of `NavGraph` doorway routing.
- **Tactical Floorplan Schematic (`src/render/hud.rs`)**: `ArchitectureWorld` exports lightweight `floorplan_rects` (rooms, corridors, hangar bays, atrium), which `draw_respawn_overlay` renders crisply onto the Tactical Map canvas alongside all 5 indoor CP rooms (A–E), live combatant dots, and the `VCS RESOLUTE [ORBIT]` deploy badge.

## 3. Acceptance Criteria & Verification Plan
1. **Determinism & Variety**: identical seed produces byte-identical floorplan; seeds `42, 7, 1337, 99, 2025` yield distinct room/corridor layouts.
2. **Connectivity & Loop Redundancy**: across 10 seeds, BFS from CP A reaches all 5 CPs and 100% of carved cells; every CP has `>= 2` distinct doorway exits; zero dead-end corridor leaves.
3. **Walkability & Clearance**: all 5 CP spawns and doorway centers clear of solid colliders; doorway width `>= 5.0 m`; ceiling height `>= 6.0 m`; terrain strictly `< BASE_FLOOR_Y` everywhere inside the base.
4. **Timed Blast Doors**: doors start closed, block movement & projectiles while `open_frac < 0.72`, take `~1.1 s` to open (never instant), pass troopers cleanly once open, reverse on approach while closing, and AI breaches through them without wall-pinning.
5. **Hangar Launch & Space Continuity**: boarding a parked Starfighter inside the Indoor Base Hangar Bay and holding `W` + `Shift` exits straight out through the Launch Bay Mouth into open sky with zero collisions; exterior roof & perimeter walls block Starfighters; flying back in lands cleanly.
6. **CLI & Title Cycling**: `--indoor-base` and `--archetype indoor` parse cleanly; Title `[M]` reaches `INDOOR BASE`; `[N]` regenerates a new indoor floorplan; `[B]` rethemes interior palette.
7. **25-Second Live Battle Stress Test**: 32+ indoor troopers fight across 3 seeds for 25 s — active doorway traversal, CP contestation, combat damage, zero prolonged wall-pinning, zero NaN, 100% containment inside the base.
8. **Performance, Size & Visuals**: `--bench-frames 120 --indoor-base` runs `> 200 FPS`; release binary `<= 680 KiB`, zero external crates, zero `flt2dec`; captured PNGs inspected for lighting, walls, ceilings, blast doors, hangar bay, and floorplan respawn schematic.
