# PRD 017: Interactive Battlefront Tactical Respawn Map

## 1. Objective

Replace the static class-and-arrow respawn dialog in **ORBITAL FRONT** with a Battlefront (2005)-inspired **Interactive Holographic Tactical Respawn Map** (`GamePhase::Respawn`) featuring:
- True seeded battlefield topology (all 5 Command Posts at normalized world positions, all 6 carved corridors, live infantry/Hover Tanks/Landing Pads, and a `VCS RESOLUTE [ORBIT]` orbital hangar deployment badge).
- Full mouse/MacBook trackpad hover and click interaction alongside keyboard controls (`A`/`D`/`Left`/`Right`/`Tab`, `1..4`, `Enter`/`Space`), powered by a single shared pure-math layout module so simulation hit-testing and HUD rendering match to the sub-pixel at every window size and Retina scale.
- Direct Orbital Hangar deployment inside `VCS RESOLUTE` beside a parked Starfighter (`on_cruiser_hangar = Some(0)`).
- A smooth live 3D Respawn Preview Camera orbiting directly above the currently selected Command Post or `VCS RESOLUTE` behind the translucent holographic modal.
- Zero external dependencies, pure ASCII HUD (`32..=95`), zero `flt2dec`, and strict release binary compliance (`<= 550 KiB`).

---

## 2. Data Contracts & Shared Hit-Test Layout (`src/types.rs`)

### 2.1 Spawn Identifiers & Map Blips
- `pub const ORBITAL_SPAWN_ID: usize = 5;` — identifies `VCS RESOLUTE`'s orbital hangar deck as a deployable spawn point whenever `capital_ships[0].hull > 0.0`.
- `pub struct RespawnMapDot { pub map_pos: Vec2, pub faction: Faction, pub kind: RadarBlipKind }` — compact `Copy` blip for live troopers (`Infantry`), Hover Tanks (`HoverTank`), and Landing Pads (`Starfighter`) in normalized `[0..1] x [0..1]` tactical map space.

### 2.2 `HudState` Respawn Map Fields
Default empty and populated strictly during `GamePhase::Respawn`:
- `pub respawn_cp_map_pos: [Vec2; 5]` — normalized `[0..1]` positions of Command Posts `A..E`.
- `pub respawn_corridors: [(Vec2, Vec2); 6]` — normalized `[0..1]` endpoints of all 6 carved battlefield corridors.
- `pub respawn_dots: Vec<RespawnMapDot>` — live ground troopers, Hover Tanks, and Landing Pads.
- `pub hovered_spawn_id: Option<usize>` — currently hovered friendly spawn node (`0..=4` or `ORBITAL_SPAWN_ID`).
- `pub orbital_spawn_available: bool` — `true` while `VCS RESOLUTE` hull remains `> 0.0`.

### 2.3 Shared Pure-Math Layout (`pub mod respawn_layout`)
Single source of truth for both `src/sim/mod.rs` and `src/render/hud.rs`:
- Computes uniform logical scale `s = clamp(height_px / 720.0, 0.75, 2.5)` and logical viewport `(vw, vh) = (width_px / s, height_px / s)`.
- Anchors the `760 x 476` logical-px two-column modal centered cleanly below the top Conquest bar (`y >= 110`).
- Exposes exact logical rects (`modal`, `map_panel`, `map_canvas`, `orbital_badge`, `zone_info`, `class_cards: [UiRect; 4]`, `deploy_btn`), `map_point(norm)` projection, and `hit_test_spawn` (`22.0` logical-px radius for CPs, full rect for `orbital_badge`), `hit_test_class`, and `hit_test_deploy`.

---

## 3. Simulation & Camera Behavior (`src/sim/mod.rs`)

### 3.1 World-to-Map Projection
- Computes `extent = (max_cp_abs_coord * 1.32).max(450.0)` from `world.map.command_posts`.
- Projects `(x, z)` via `map_x = clamp(0.5 + x / (2 * extent), 0.04, 0.96)` (East `+X` = right) and `map_y = clamp(0.5 + z / (2 * extent), 0.04, 0.96)` (North `-Z` = up, matching the HUD compass).
- Guarantees all 5 Command Posts land inside `[0.10..0.90]` across all 5 seeded archetypes, rotations, and symmetry modes while keeping Landing Pads unclipped and top-right nodes clear of the orbital badge.

### 3.2 Mouse, Trackpad & Keyboard Interaction
- Cursor movement updates `hovered_spawn_id` whenever hovering a friendly Vanguard CP (`0..=4`) or `VCS RESOLUTE` (`5`, if alive).
- **Left-click friendly spawn node**: selects it; if ALREADY selected and `respawn_timer <= 0.0`, deploys immediately (quick double-click deploy). Clicking an enemy/neutral CP is safely ignored.
- **Left-click any of the 4 Class cards** (or keys `1..4`): switches `selected_class`.
- **Left-click `[DEPLOY]` button** (or `Enter` / `Space`) when `respawn_timer <= 0.0`: deploys to `selected_spawn_cp` (raw stray clicks elsewhere on screen never trigger accidental deploys; click-to-deploy applies a short LMB release guard so the click never fires a shot or cancels spawn protection).
- **`Left`/`Right`/`A`/`D`/`Tab`**: cycles cleanly across all Vanguard-owned CPs plus `ORBITAL_SPAWN_ID` when `VCS RESOLUTE` is alive.
- Live validity guard automatically shifts `selected_spawn_cp` if a selected CP falls to Dominion or the cruiser is destroyed while in Respawn.

### 3.3 Orbital Hangar Deployment & Live Preview Camera
- Deploying with `selected_spawn_cp == ORBITAL_SPAWN_ID` places the player safely on `VCS RESOLUTE`'s open hangar deck (`local (-10.5, hangar_deck_local_y, 26.0)`) beside the parked Vanguard Starfighter, facing the ship, with `on_cruiser_hangar = Some(0)` and `spawn_invuln_timer = 1.5`.
- During `GamePhase::Respawn`, `compute_active_camera` smoothly orbits at elevated tactical range above the selected ground CP (`r = 135 m, +68 m`) or `VCS RESOLUTE` (`r = 230 m, +72 m`), smoothly gliding between ground CPs and snapping cleanly across the ground-to-orbit transition.

---

## 4. Holographic Two-Column UI (`src/render/hud.rs`)

`#[inline(never)] fn draw_respawn_overlay` renders the `760 x 476` **REDEPLOYMENT** modal:
- **Header**: `REDEPLOYMENT` title + `SECTOR <CODE>-<NUM> // <ARCHETYPE>` metadata.
- **Left Column — Tactical Battlefield Map (`420 x 410`, canvas `404 x 360`)**: dark radar backdrop with 4x4 grid hairlines, subtle range ring, amber `N` north marker, 6 corridor routes, live troopers/Hover Tanks/Landing Pads, 5 CP diamonds (`A..E`) with contested amber rings, white hover ring, and pulsing cyan selection reticle + corner brackets, top-right `VCS RESOLUTE [ORBIT]` badge, and compact legend (`BLUE:SPAWN  RED:FOE  ^:PAD  CLICK NODE / A-D`).
- **Right Column — Selected Zone & Class Loadout (`294 x 410`)**: Selected Zone card (`READY` / `CONTESTED` / `ORBITAL HANGAR` status chip + full CP/Hangar name), 4 stacked clickable Class cards (`[1] TROOPER` .. `[4] ENGINEER` with role tag, `HP`/`SHD`, secondary ordnance, and durability bar), and bottom countdown/glowing **`[ENTER / CLICK] DEPLOY`** button.

---

## 5. Verification Matrix

| Area | Verification |
|---|---|
| Projection | All 5 CPs project inside `[0.10..0.90]` across all 5 seeded archetypes (`CanyonCitadel` .. `MountainPass`) |
| Interaction | Friendly CP click selects without premature deploy; double-click deploys when ready; enemy/neutral CP click ignored; class card click switches class; `[DEPLOY]` click deploys when ready; `Left`/`Right`/`Tab` cycles friendly CPs + `ORBITAL_SPAWN_ID` |
| Orbital Deploy | Deploying to `ORBITAL_SPAWN_ID` places player on `VCS RESOLUTE` hangar deck (`on_cruiser_hangar == Some(0)`) with `spawn_invuln_timer == 1.5` and preview camera orbiting cruiser |
| Visual & CI Gates | Dedicated `1280x720` Metal Respawn Tactical Map screenshot + 7-shot `--capture-dir` tour, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, stripped release binary `<= 550 KiB` |
