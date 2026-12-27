# PRD 015: Unmistakable Friend-or-Foe IFF, Obvious Health Readability, and Jetpack Polish

## 1. Objective & Root Causes

Eliminate three high-impact ground and aerial combat UX issues in **ORBITAL FRONT**:

1. **Friend-or-Foe (IFF) Ambiguity**: `compute_infantry_target_info` previously ignored friendly units and no in-world overhead IFF markers existed, forcing players in chaotic ground firefights to squint at silhouette colors to tell Vanguard allies from Dominion hostiles.
2. **Low-Glance Health Visibility**: Center-reticle gauges previously displayed only Shield (infantry) or Shield + Boost (starfighter), hiding raw HP when shields broke, while the bottom-right HP readout shared the same small `1.0x` font weight as secondary bars.
3. **Jetpack Exhaust Clipping & Stiff Pose**: `emit_trooper_instances` previously emitted a `6 m`-long centered `MeshId::BlasterBolt` right at the backpack nozzle (`-1.32 m..+1.32 m`), driving a plasma spear upward through the trooper's backpack, shoulders, and helmet, while pairing flight with a rigid `(0.40, -0.24)` scissor leg pose.

---

## 2. Unmistakable Friend-or-Foe IFF

### 2.1 Data Contract (`src/types.rs`)
```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IffMarker {
    pub screen_pos: Vec2,
    pub faction: Faction,
    pub health_frac: f32,
    pub distance_m: f32,
    pub is_vehicle: bool,
    pub is_aimed: bool,
}
```
- Added `pub iff_markers: Vec<IffMarker>` on `HudState` (default empty).

### 2.2 Ally & Hostile Aim Detection + World IFF Projection (`src/sim/mod.rs`)
- **`compute_infantry_target_info`**: Scans both hostile and friendly troopers, hover tanks, and low-altitude starfighters within the aim cone, applying a slight hostile tie-break bias (`+0.04`) when overlapping tightly so aiming directly at a teammate reliably identifies `VANGUARD TROOPER` / `VANGUARD HOVER TANK` while overlapping targets prioritize threats.
- **`populate_iff_markers`**: Populates up to 12 closest units in the forward view cone during `GamePhase::Playing`, protecting the currently aimed unit from eviction:
  - **Enemies**: Emitted when `dist <= 85 m` (infantry) / `<= 320 m` (tanks & starfighters) or with `world.has_line_of_sight`, projected cleanly above head (`+2.15 m` trooper, `+3.4 m` tank, `+6.0 m` fighter).
  - **Friendly Allies**: Emitted when `dist <= 95 m` (infantry) / `<= 280 m` (tanks & active fighters).

### 2.3 Crisp HUD IFF Presentation (`src/render/hud.rs`)
- **Dynamic Color-Shifting Crosshair & Reticle**:
  - **Hostile (`Dominion`)**: Snaps center crosshair to bright hostile red (`#FF3838`, `[1.0, 0.22, 0.22, 0.98]`) and displays **`HOSTILE // <NAME>`** (infantry) / **`[FOE] <NAME>`** (starfighter lock card) with bright red border and HP/shield bars.
  - **Friendly (`Vanguard`)**: Shifts center crosshair to crisp allied blue-green (`#3DF5AD`, `[0.24, 0.96, 0.68, 0.96]`) with a subtle friendly diamond ring around the center dot and displays **`ALLY // <NAME>`** with cyan-green border and HP bar.
- **In-World Overhead IFF Chevrons**:
  - **Enemy**: Crisp red downward chevron (`r ~ 5.5–6.5 px`) with dark contrast backing + compact red mini HP bar (`24 × 3 px` infantry / `32 × 3.5 px` vehicle) whenever damaged (`health_frac < 0.98`), close (`<= 75 m`), or aimed.
  - **Friendly**: Subtle blue-cyan upward chevron (`^`, `alpha ~ 0.72`) above head (no HP bar unless `< 0.75`), automatically skipped when colliding with an active Command Post marker or center target strip.

---

## 3. Obvious, Glanceable Health Readability

### 3.1 Center-Reticle Dual Vitality Arcs (`src/render/hud.rs`)
- **Left of Reticle (Both Infantry & Starfighter)**:
  - **Bold Curved HP Arc** (`r = 60 px` infantry / `69 px` starfighter, `~6 px` thick) always rendered clearly and dynamically color-shifted: **Emerald Green (`> 60%`) -> Bright Amber (`30%–60%`) -> Pulsing Crimson (`< 30%`)**.
  - **Outer Cyan Shield Arc** wrapping right outside the HP arc (`r = 67.5 px` infantry / `76 px` starfighter).
  - **Starfighter Boost**: Cleanly tucked inside at `r = 60 px` so Hull HP and Shield remain unmistakable even after shields drop to zero.
- **Critical & Low-Health Feedback (`src/sim/mod.rs`, `src/render/hud.rs`)**:
  - `hp_frac < 0.35`: Crisp pulsing **`HP <val>`** numeric label with dark backing beside the left vitality arc.
  - `hp_frac < 0.25`: High-priority `CombatAlert` **`CRITICAL HEALTH`** (`AlertSeverity::Critical`).
  - `hp_frac < 0.28` during `Playing`: Subtle pulsing low-health crimson heartbeat edge vignette via `damage_flash` floor (`0.22 * pulse`).

### 3.2 Upgraded Bottom-Right Vitality Cluster (`src/render/hud.rs`)
- Prominent **`2.0x` large numeric HP headline** colored by vitality state (emerald / amber / pulsing crimson) paired with a thicker (`14 px`) high-contrast segmented HP bar and left vitality accent strip, with the cyan **SHD** segmented bar cleanly separated directly above it.

---

## 4. Jetpack Exhaust Cones & Heroic Flight Pose (`src/sim/mod.rs`)

- **Inverted Tapered `MeshId::Cone` Plumes**:
  - `MeshId::Cone` has wide base (`r = 0.5`) at local `y = -0.5` and sharp apex at `y = +0.5`.
  - Oriented along the down-aft nozzle exhaust vector (`(±0.09, -0.92, +0.39)` in torso-local space) so the wide hot base (`radius ~ 0.09 m`) sits cleanly beneath each backpack nozzle (`local (side * scale_w, 0.08, 0.34)`) and the cone center is offset strictly downward-backward by `0.5 * plume_len` (`plume_len ~ 0.63–0.83 m`).
  - Paired with bright cyan-white **`ExplosionSphere`** nozzle core glows (`scale = 0.08`) at each thruster rim (`y = 0.125, z = 0.33`), guaranteeing zero torso, backpack, or helmet clipping.
- **Heroic Jet-Trooper Pose**:
  - Velocity-proportional forward pitch lean (`-0.10` rad vertical hover to `-0.28` rad forward thrust) and smooth aerial strafe banking (`±0.18` rad).
  - Natural swept-back oscillating trailing legs `(-0.22 + 0.06 * sin(9t), -0.34 - 0.06 * sin(9t))` with cohesive hip lean/bank.

---

## 5. Verification Matrix

| Target | Assertion |
|---|---|
| `compute_infantry_target_info` | Returns friendly `VANGUARD` ally info when aiming at teammate and hostile `DOMINION` info when aiming at enemy |
| `populate_iff_markers` | Emits visible nearby enemies and allies (`<= 12`), projected above head with valid screen coords and `health_frac` |
| Jetpack geometry regression | Exhaust cones sit strictly below `torso_pos.y` and outside torso/backpack/helmet bounding box in hover & forward thrust |
| Vitality & IFF HUD tests | Verifies emerald/amber/crimson HP arc colors, `< 35%` `HP` label, `< 25%` `CRITICAL HEALTH` alert, `< 28%` `damage_flash` floor, hostile red vs ally teal crosshair colors |
| Visual QA (`high`) | All 7 capture tour PNGs + `/tmp/jetpack_midflight.png` + `/tmp/iff_ally_lowhp.png` inspected at `high` resolution |
| CI Guardrails | Zero external crates, zero `flt2dec`, pure ASCII HUD (`32..=95`), `fmt`/`clippy -D warnings`/`test` green, stripped release binary `<= 540 KiB` (`< 550 KiB`) |
