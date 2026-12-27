# PRD 031: AI Pit/Cliff Risk Awareness & Complicated-Terrain Escape

## 1. Problem Statement & Root-Cause Audit

PRD 022 introduced unified obstacle feelers (`probe_ground_obstacle`), multi-whisker tangential detour steering, and reverse-and-turn Hover Tank recovery. However, an audit of `src/physics/solver.rs` and `src/ai/mod.rs` revealed three major terrain-navigation blind spots on rough procedural maps (`VolcanicAsh` Calderas, `MountainPass` ravines, steep craters, and lava basins):

### 1.1 Downhill Cliff-Lip & Pit-Rim Blindness
- In `src/physics/solver.rs` (`probe_ground_obstacle`, Step 5), steep terrain detection only checks **uphill** faces where `dir.dot(sn_xz) < -0.05` and `sn.y < min_slope_cos`.
- When an AI approaches a steep **downhill drop-off / pit lip**, the terrain normal points *into* the pit (`dir.dot(sn_xz) > 0`), so the probe reports a completely clear corridor.
- Once the trooper steps over the lip onto unwalkable ground (`normal.y < INFANTRY_MAX_SLOPE_COS`), `move_and_slide_infantry` accelerates it downhill (`14 m/s^2`), sliding it straight into the bottom of the steep pit, crater, or lava pool.
- Combat strafing and backpedaling (`has_los == true`) use a short `4.0 m` feeler with a `2.8 m` trigger threshold and no proactive lava/pit rim margin, allowing combat-strafing troopers to walk sideways or backward straight over cliff rims and into molten lava.

### 1.2 Narrow Escape Fan Cannot Find Gentle Ascent Ramps or Switchbacks
- When an AI trooper or Hover Tank IS knocked or spawned inside a steep-walled pit, crater, canyon ravine, or awkward rock/terrain corner:
  - `steer_around_obstacles` only checks `±32°..±95°` around `goal_dir` (and an 8-ray horizontal clearance fan that rejects steep terrain without evaluating slope gentleness or elevation gain).
  - If the only walkable exit ramp or diagonal switchback lies behind or perpendicular to `goal_dir` (e.g., `120°–180°` away from the target CP), the unit repeatedly rams perpendicular into the `50°` pit wall facing its goal.
  - Hover Tanks in steep hollows (`> 38°` walls) reverse briefly without scanning all 12 compass directions for the gentlest exit ramp, then drive straight back into the unwalkable wall.

### 1.3 No Physics-Legal Vertical Escape for Steep-Walled Pits
- Every infantry `Trooper` already carries real `jet_fuel` and `jet_active` (with cyan thruster plume rendering in `src/sim/mod.rs`), yet AI troopers never engage their jetpack when genuinely trapped inside a `> 42°` enclosed crater bowl or molten lava pit with no walkable exit ramp.

---

## 2. Architecture & Technical Design

All additions strictly obey project guardrails: **zero external crates**, **zero `core::num::flt2dec`**, **zero per-frame hot-loop heap allocations**, **pure uppercase ASCII HUD**, `sim_ms < 1.0 ms`, and stripped release binary `<= 760 KiB`. Changes stay concentrated in `src/physics/solver.rs`, `src/physics/mod.rs`, `src/ai/mod.rs`, `src/ai/tests.rs`, `src/world/entities.rs`, and a `#[cfg(test)]` heightfield helper in `src/physics/terrain.rs`.

### 2.1 Pit & Cliff-Drop Risk Awareness (`src/physics/solver.rs`, `src/ai/mod.rs`)
Add `INFANTRY_DROP_SLOPE_COS` (`cos(38°) = 0.7880108`), `TANK_DROP_SLOPE_COS` (`cos(32°) = 0.8480481`), and `probe_terrain_drop_hazard` (exported from `src/physics/mod.rs` and integrated cleanly into `probe_ground_obstacle` in a single terrain-sampling pass):

1. **Steep Downhill Drop-Off / Cliff Lip**:
   - Samples terrain height and exact triangle normal along forward, fan, and combat-strafe feelers (`4–9 m` infantry, `12–20 m` Hover Tank) including lateral capsule/hull flanks.
   - Flags slide-in risk when:
     - **Sharp Steep Drop**: `sample_y < origin_ground_y - drop_thresh` (`2.8 m` infantry over `4–6.5 m`; `4.0 m` Hover Tank over `10–14 m`) paired with steep downhill normal (`sn.y < cos(38°)` infantry / `< cos(32°)` tank and `dir · sn_xz > 0.05`), **OR**
     - **Unclimbable Steep-Walled Depression**: descending (`sample_y < origin_ground_y - 2.0 m` infantry / `- 3.2 m` tank) into a basin where a short continuation probe (`+4.5 m` infantry / `+8.5 m` tank) encounters an unclimbable steep wall (`beyond_sn.y < min_slope_cos`) or steep plunge.
   - Returns an **outward rim normal** (`-sn_xz` normalized, pointing back away from the pit lip) so existing `wall_tangent` and `steer_around_obstacles` skirt smoothly around the rim and push slightly away from the drop-off.
2. **Lava & Deep Crater Rim Margin (`4–6 m`)**:
   - On `LiquidKind::Lava` maps, infantry probes treat approaching within vertical/slope margin of molten lava (`sy < lava_y + 0.85` OR `sy < lava_y + 2.4 && sn.y < cos(34°)`) as a hazard edge across both waypoint navigation (`6.8 m` lookahead) and combat strafing/backpedaling (`5.8 m` rim feeler, triggering whenever `hit_t < 5.5 m`).
3. **Zero False Positives on Walkable Terrain**:
   - Normal gentle downhill ramps (`< 38°` infantry / `< 32°` tank), artificial decks (`LandingPad`, `FloorDeck`), and shallow walkable `Water` / `IceWater` crossings (`sy < liquid_level + 0.25`) are NEVER blocked.

### 2.2 Per-Agent Pit-Escape State (`src/world/entities.rs`)
Add lightweight navigation fields (initialized in `new`/`new_parked` and reset on respawn):
- **`Trooper`**: `escape_dir: Vec3`, `escape_timer: f32`, `jet_hop_timer: f32` (reusing existing `jet_fuel` and `jet_active`).
- **`HoverTank`**: `escape_dir: Vec3`, `escape_timer: f32`.

### 2.3 12-Direction Gentle-Slope Ascent & Switchback Scanner (`find_pit_escape_dir` in `src/ai/mod.rs`)
Triggered when an AI trooper or Hover Tank detects it is trapped in low/steep terrain (uphill slope block while on sloped ground `normal.y < cos(28°)` / deep liquid, or `stuck_timer > 0.55 s` infantry / `> 0.70 s` tank on sloped terrain or lava):
- Evaluates `12` compass directions (`0..360°` every `30°`) over short (`8 m`) and medium (`16 m`, plus `20 m` for Hover Tanks) probes using zero heap allocations.
- Scores each candidate ray by:
  1. **Lowest peak slope along the ray** (`min(sn.y)` and uphill-projected `uphill_min_ny`) — naturally discovers both gentle exit ramps and **diagonal switchback paths** across steep ravine faces instead of ramming perpendicular into `50°` pit walls.
  2. **Positive elevation gain** toward the rim (`gain_8`, `gain_16`), penalizing rays that descend deeper into the basin.
  3. **Solid obstacle clearance** (architecture, structures, trees/rocks, vehicles via `probe_ground_obstacle(..., min_slope_cos = 0.0, ...)`).
  4. **Lava avoidance** (heavy penalty for entering lava; strong bonus for the fastest climb out if already in lava).
  5. **Soft goal alignment tie-breaker** toward the objective CP.
- Returns a `PitEscapePlan { dir, peak_slope_cos, uphill_min_ny, has_walkable_ramp }` and commits `escape_dir` + `escape_timer` until the unit gains elevation and clears the basin rim.

### 2.4 Physics-Legal Infantry Jet-Hop Pit Escape (`src/ai/mod.rs`)
- Every infantry trooper has real `jet_fuel` (`1.0` full tank, recharging on ground at `0.55/s` standard or `0.95/s` Jet Specialist — identical to player physics in `src/sim/mod.rs`).
- When an AI trooper is genuinely trapped inside a steep-walled pit or crater (`stuck_timer > 0.85 s` AND surrounded by steep walls `> 42°` / `!plan.has_walkable_ramp`, OR standing in molten lava for `> 0.25 s`):
  - Triggers a **physics-legal Jet-Hop climb burst** (`jet_hop_timer = 1.15 s`) toward `plan.dir`:
    - Applies initial jump impulse (`10.5 m/s` standard / `11.8 m/s` Jet) when launching from terrain, then continuous upward jet thrust (`+34.0 m/s^2` capped at `12.5 m/s` standard; `+42.0 m/s^2` capped at `16.0 m/s` Jet) under full `-24.0 m/s^2` gravity.
    - Consumes real `jet_fuel` (`0.85/s` standard / `0.30/s` Jet) and sets `jet_active = true` so twin cyan jetpack plumes render visually during the climb.
    - Blends horizontal pull smoothly toward `escape_dir` once lifting off so the trooper clears the steep lip cleanly through `move_and_slide_infantry` CCD (zero teleporting, zero physics cheating).
    - Recharges `jet_fuel` cleanly on walkable ground (and slowly when resting on a steep V-basin floor) so even multi-stage climbs out of deep craters succeed reliably.

### 2.5 Hover Tank Ravine / Bowl Escape (`src/ai/mod.rs`)
- When an AI Hover Tank encounters a steep terrain hollow (`slope > 38°` blocking forward progress or `stuck_timer > 0.70 s` on/beside steep terrain):
  - Runs `find_pit_escape_dir` across all `12` compass directions (`inflate_r = 3.35`, `TANK_MAX_SLOPE_COS`).
  - Commits `escape_dir` + `escape_timer` (`3.2 s`), pausing `patrol_phase` drift while escaping.
  - If facing sharply away from `escape_dir` (`|yaw_diff| > 1.15 rad`) while obstructed ahead, executes a smooth **reverse-and-pivot** (`reverse_timer = 0.65 s`) backing slightly off the steep wall while rotating smoothly toward `escape_dir`, then climbs steadily up the gentlest exit slope until cresting the ravine rim.

---

## 3. Verification & Acceptance Criteria

Automated tests in `src/ai/tests.rs` verify:
1. **Pit Rim Risk Awareness (Infantry & Hover Tank)**: Steep-walled terrain pit directly between AI trooper (and separately AI Hover Tank) and its CP -> AI detects steep drop-off and skirts safely around the rim without sliding in; gentle walkable downhill ramps remain completely unblocked.
2. **Combat Strafe Rim Guard**: AI trooper combat-strafing right beside a steep pit lip and beside a molten lava rim -> flips/reverses or halts strafing cleanly instead of sliding in.
3. **Active Pit Escape — Infantry (Switchback + Jet-Hop)**: AI trooper dropped at the bottom of a steep-walled `50°+` crater bowl -> physically climbs up and out of the pit (`jet_active` plumes, real `jet_fuel` consumption, `pos.y` reaches rim height, zero teleport, zero NaN) and resumes advancing toward its CP; and when a gentler switchback/exit ramp exists, chooses the ramp cleanly.
4. **Active Pit Escape — Hover Tank**: AI Hover Tank dropped inside a steep-walled ravine (`> 42°` on 3 sides) with one gentler exit ramp (`~20°`) -> scans, pivots, and drives cleanly out of the ravine.
5. **Multi-Biome Rough Terrain Stress Test**: `25 s` live 32-trooper battles on `VolcanicAsh` Caldera (`Lava` + steep craters) and `MountainPass` -> zero prolonged wall/pit trapping, zero non-finite positions, and average `sim_ms < 1.0 ms`.
6. **Build & CI Hygiene**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, 0 external crates, 0 `core::num::flt2dec`, stripped release binary `<= 760 KiB`.
