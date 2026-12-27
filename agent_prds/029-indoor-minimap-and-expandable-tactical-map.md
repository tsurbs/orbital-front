# PRD 029: Live Indoor Floorplan Minimap & Expandable Full-Map Tactical Overlay (`[M]` / `[Tab]`)

## 1. Motivation & Problem Statement
The bottom-left tactical radar previously plotted only unit and Command Post blips on an empty circular reticle, leaving players in **Indoor Base** layouts (3–9 CPs, multi-route loop corridors, timed motorized Blast Doors, and dual Launch Hangar Bays), **Capital Cruiser interiors**, and dense **Outdoor/Mixed** compounds without live spatial architecture on their minimap. Furthermore, players had no way to inspect the full battlefield layout during live `GamePhase::Playing` combat without dying to reach the Redeployment screen.

PRD 029 upgrades the live corner minimap with rotated, circle-clipped architectural geometry and live Blast Door state indicators, and introduces an instant `[M]` / `[Tab]` expandable full-field **Tactical Map Overlay** that runs seamlessly over live gameplay with zero per-frame heap allocations and zero new Metal shaders.

## 2. Core Design & Architectural Specification

### 2.1 Live Indoor Floorplan, Cruiser Interiors & Outdoor Footprints in the Corner Minimap
- **Indoor Base Floorplan Rendering (`src/render/hud.rs`, `src/sim/mod.rs`, `src/types.rs`)**:
  - Whenever `hud.floorplan_rects` is non-empty (Indoor Base ground play), `draw_radar_and_pad_cue` transforms every procedural room and corridor around `hud.radar_player_pos` rotated by `hud.camera_yaw_rad` — matching unit and CP blips 1:1 in heading-up orientation.
  - Every room interior fill strip and perimeter wall segment is **analytically clipped** to an inset circle strictly inside the `72.0` logical-px radar ring (`clip_r = 68.0`), guaranteeing zero pixel or capsule-cap bleed outside the minimap bezel across all yaw angles.
  - Indoor minimap range auto-tunes to **`110.0 m`** (`~95–120 m` sweet spot) so surrounding rooms, flanking corridors, blast doors, and nearby CPs read cleanly at a glance.
- **Live Timed Blast Doors (`BlastDoorHud`)**:
  - `HudState::blast_doors` carries live world-space coordinates, doorway orientation (`axis_x`), half-width, `open_frac`, and state (`0` = Closed, `1` = Opening/Closing, `2` = Open).
  - Rendered on both the rotating corner minimap (analytically clipped inside the radar ring) and the expanded full map as crisp doorway bars color-coded by live state: **Red** (closed), **Amber** (cycling open/closing), **Cyan** (open).
- **Command Posts (`A`..`I`) & Cloaked Infiltrator Stealth**:
  - All `3..=9` active Command Posts render over their rooms (or rim-clamped if outside radar range) with faction-colored diamonds, `A`..`I` labels, and pulsing amber/gold contested rings.
  - Friendly/enemy troopers render normally while strictly omitting cloaked enemy Infiltrators.
- **Capital Cruiser Interiors & Outdoor / Mixed Footprints (`MinimapBox`)**:
  - Walking aboard a Capital Cruiser (`on_cruiser_hangar.is_some()`) emits the cruiser's walkable Hangar Bay and Fore/Aft Subsystem Wing rooms into `hud.minimap_boxes` (radar range `140.0 m`), rotated from cruiser local space into player heading space and clipped strictly inside the radar circle.
  - Outdoor/Mixed ground play emits nearby rotated `ArchitectureWorld` building footprints (`kind = 5`) and Landing Pads (`kind = 6`, subtle cyan chevrons) into `hud.minimap_boxes`, clipped strictly inside the radar circle.
- **Corner Minimap Toggle Hint**:
  - Displays a crisp `[M] MAP` (or `[M] HIDE` when expanded) chip right beside the range pill below the radar bezel, clear of the Starfighter Pad cue.

### 2.2 Expandable Full-Field Tactical Map Overlay (`[M]` / `[Tab]`)
- **State & Controls (`src/sim/mod.rs`, `src/types.rs`)**:
  - Add `pub map_expanded: bool` to `Simulation` and `HudState` (default `false`; reset to `false` on Title, Pause, Respawn, Victory/Defeat, `rebuild_map`, and `reset_match`).
  - During `GamePhase::Playing`, edge-triggered **`[M]`** or **`[Tab]`** toggles `map_expanded` (never intercepting `[M]` on Title or `[Tab]` on Respawn).
  - Pressing **`[Esc]`** while `map_expanded == true` collapses the map first without pausing; pressing `[Esc]` again pauses normally. **`[P]`** pauses immediately (collapsing `map_expanded`).
  - Gameplay remains **100% live** while the expanded map is open (movement, aiming, firing, flight, hover tanks, blast doors, AI, and Conquest continue uninterrupted).
- **Holographic Full-Map Rendering (`src/render/hud.rs`)**:
  - Renders a sleek centered translucent panel (`456 x 432` logical px — `60%` of 720p height, anchored at `y = 110.0` cleanly below the top Conquest/Cruiser bar and well above bottom HUD cards).
  - **Header**: `TACTICAL MAP // <MAP NAME> // [M/TAB] CLOSE` (pure uppercase ASCII `32..=95`).
  - **Shared Tactical Map Renderer (`draw_tactical_map_contents`)**: reused between `draw_respawn_overlay` and `draw_expanded_map` with zero duplicated floorplan/CP/dot rendering code.
  - **Indoor Base**: draws the entire auto-fitted north-up floorplan, every live **Blast Door** (Red/Amber/Cyan), both glowing **Launch Hangar Bay mouths**, all `3..=9` CPs (`A`..`I`) with contested rings, all visible friendly/enemy troopers (omitting cloaked enemy Infiltrators), parked/flying Starfighters, and a bright **Player Directional Chevron + translucent cyan FOV view cone** (`HUD_MODE_CIRCLE` pie arc + cone edges).
  - **Outdoor / Mixed**: draws full battlefield bounds, all building footprints (`hud.map_buildings`), Landing Pads (`^`), all `3..=9` CPs (`A`..`I`) with corridor links & contested rings, visible troops, Hover Tanks, Starfighters, and the Player Chevron + FOV view cone.
  - **Footer Legend**: `BLUE:ALLY  RED:FOE  DOOR:R/A/C  [M/TAB] COLLAPSE` (concise pure uppercase ASCII, zero overflow).
- **Zero Per-Frame Heap Allocations**:
  - All `HudState` collections (`floorplan_rects`, `blast_doors`, `minimap_boxes`, `map_buildings`, `respawn_floorplan`, `respawn_dots`, `radar_blips`) are cleared and refilled in place on the reused `SceneSnapshot`.

## 3. Acceptance Criteria & Verification Plan
1. **Controls & Lifecycle**: `[M]` and `[Tab]` edge-toggle `map_expanded` strictly in `GamePhase::Playing`; `[Esc]` collapses `map_expanded` cleanly before pausing; `[P]` pauses immediately; death/respawn/rematch/title resets `map_expanded = false`; live physics & combat advance while expanded.
2. **Data Population**: `HudState` populates `floorplan_rects` and live `blast_doors` (`Closed` / `Opening` / `Closing` / `Open` + `open_frac`) in Indoor Base, cruiser interior boxes aboard Capital Cruisers, and building footprints + pads outdoors; cloaked enemy Infiltrators are omitted from both minimap and expanded map.
3. **Strict Circle Clipping**: Across arbitrary yaw rotations (`0..TAU`), every floorplan, building, and blast-door quad emitted inside the corner minimap stays strictly within the `72.0`-px radar circle radius (zero bleed!).
4. **Expanded Map Bounds & Scaling**: Expanded overlay renders cleanly in `IndoorBase` (`RingComplex` 7-CP & `ResearchLabyrinth` 9-CP) and `Outdoor`/`Mixed` across `1280x720` and `1920x1080` without overlapping top bars or overflowing panel bounds.
5. **Quality, Size & Visuals**: Zero external crates, zero `flt2dec`, pure uppercase ASCII HUD, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, release binary `<= 720 KiB`, and high-res Metal PNG visual inspection of (1) Indoor corner minimap, (2) Indoor expanded Tactical Map, and (3) Outdoor/Mixed expanded Tactical Map.
