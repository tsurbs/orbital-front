# PRD 022: AI Obstacle Avoidance & Wall Navigation

## 1. Problem Statement & Root-Cause Audit

Playtesting reported that AI units repeatedly run into and pin themselves against structure walls. A full audit of `src/ai/mod.rs`, `src/world/architecture.rs`, `src/world/mod.rs`, `src/world/entities.rs`, and `src/physics/` (`solver.rs`, `world_colliders.rs`) on `origin/main` (`9f41563`) diagnosed five distinct root causes across AI infantry, AI Hover Tanks, and AI Starfighters:

### 1.1 Infantry Whiskers Are Blind to Structures, Steep Hills, Vehicles, and Capsule Width
- In `src/ai/mod.rs` (`tick_infantry`), the local whisker probe **only** calls `world.arch.raycast(feel_o, fwd_d, 3.4, true)`.
- It completely ignores:
  1. **All `StructureProp` colliders** (`MeshId::Bunker`, `MeshId::Tower`, `MeshId::Cube` barricades, `MeshId::Asteroid` boulders).
  2. **Steep unwalkable terrain (`normal.y < INFANTRY_MAX_SLOPE_COS`, `> 46°`)**, which `move_and_slide_infantry` now blocks uphill and slides downhill.
  3. **Parked and active vehicles** (`HoverTank` and `Starfighter` OBBs).
  4. **Infantry capsule radius (`r = 0.65 m`)**: the single zero-width centerline ray clears doorway jambs and corners by centimeters while the trooper's shoulder hits the wall.
  5. **Short lookahead (`3.0 m`) & narrow fan (`±49°`)**: at `12–13.8 m/s`, `3.0 m` is `< 0.25 s` of warning, and against any `16–30 m` bunker or building wall both `±49°` rays hit the same wall face, causing the steering vector (`fwd * 0.65 ± right * 0.76`) to keep pressing into the wall normal.

### 1.2 Zero Persistent Detour Commitment, Ignored Wall-Contact Feedback & Combat Strafe Grinding
- `Trooper` has no detour memory (`detour_side`, `detour_timer`) and no progress/stuck window (`stuck_timer`, `stuck_anchor`). Every tick recomputes `desired_move` directly into the obstacle, oscillating or pushing straight into the wall normal indefinitely.
- `move_and_slide_infantry` sets `mv.hit_wall = true` (and previously hardcoded `impact_normal: Vec3::Y` instead of exposing the wall normal), yet `src/ai/mod.rs` discards `mv.hit_wall` entirely.
- The only stall check (`next_pos.distance_sq(pos) < ...`) executes **only when `!has_los`**. During `AdvanceToObjective`, `CapturePost`, and `has_los == true` combat (strafing or backing up into a wall, barricade, or waist-high `WindowSlit` firing embrasure), wall-pinning is never detected or corrected.

### 1.3 `NavGraph` Doorway Clipping & Out-of-Plaza Patrol Offsets
- `world.arch.next_waypoint` is only invoked when `cp_dist_xz > 18.0`, skipping doorway routing for troopers inside or right beside CP 2 corner bastions (`~14–28 m` from CP).
- `ArchitectureWorld::next_waypoint` checks node visibility with a zero-width ray (`clear_to`), allowing oblique lines that graze doorframe jambs (`< 0.65 m` clearance) to skip the doorway threshold node and walk diagonally into the doorframe.
- Initial `patrol_offset` values span `[-18..+18]` on both axes (up to `25.4 m` radius), placing `cp_goal` inside perimeter barricades (`r = 19.5–20.0 m`) or behind bastion walls instead of inside the guaranteed-clear `15 m` CP plaza.

### 1.4 AI Hover Tanks Have Zero Obstacle Avoidance or Unstick Recovery
- `tick_hover_tanks` steers straight from `pos` to `goal` (`vel = move_dir * 16.5`) with zero raycasts or hull-width feelers against `ArchitectureWorld`, `StructureProp`s, steep hills (`> 38°`, `TANK_MAX_SLOPE_COS`), parked Starfighters, or other Hover Tanks.
- `mv.hit_wall` is ignored, there is no tangential detour steering, no reverse-and-turn unstick recovery, and `patrol_phase` advances unconditionally even when wedged on a wall corner.

### 1.5 AI Starfighter Low-Altitude & Orbital Obstacle Lookahead
- `tick_ai_starfighters` only checks terrain height at current `(pos.x, pos.z)` rather than projecting `75–155 m` ahead along `cur_fwd` (with tall tower/building margin), and lacks forward avoidance against orbital `AsteroidProp` spheres.

---

## 2. Architecture & Technical Design

All additions remain strictly **zero-dependency**, **zero-allocation per tick**, and **compact** (`< 640 KiB` stripped release binary, `< 1 ms` sim tick).

### 2.1 Unified Zero-Allocation Obstacle Probe (`src/physics/solver.rs`)
1. Expose the true horizontal wall normal on `MoveResult.impact_normal` in `move_and_slide_infantry` whenever `hit_wall == true` (both steep-slope contour slides and solid OBB contacts).
2. Add `probe_ground_obstacle(world, origin, dir_xz, max_t, inflate_r, min_slope_cos, ignore_tank) -> Option<(f32, Vec3)>`:
   - Uses tight horizontal ray-AABB broadphase rejection (`rx_min..rx_max`, `rz_min..rz_max`).
   - Tests **Minkowski XZ-inflated** (`inflate_r`) local boxes in `ArchitectureWorld` (`SolidWall` + `WindowSlit` for infantry; plus low roofs `< 5.6 m` for Hover Tanks while allowing `6.4 m` Breach Gates), skipping ground `FloorDeck`s.
   - Tests **Minkowski XZ-inflated** exact OBBs for all blocking `StructureProp`s (`Bunker`, `Tower`, `Barricade`, `Boulder`).
   - Tests dynamic `HoverTank` OBBs (skipping `ignore_tank`) and low/parked `Starfighter` 2-OBB hulls.
   - Samples `TerrainCollider` along the ray (plus lateral hull-width flanks when `inflate_r > 1.5`) to detect uphill steep cliffs (`normal.y < min_slope_cos`).
   - Grazing guard: when starting inside the inflation margin (`t <= 1e-4`), ignores planes where `dir.dot(normal) >= -0.15` so units sliding cleanly parallel to walls or through doorways never self-block.

### 2.2 Doorway-Safe `NavGraph` Routing (`src/world/architecture.rs` & `src/world/mod.rs`)
- Add `ArchitectureWorld::raycast_padded` (Minkowski XZ inflation `0.48 m`) and use it inside `ArchitectureWorld::next_waypoint` so oblique rays grazing doorframe jambs route cleanly through the doorway center threshold node first.
- Invoke `next_waypoint` whenever `cp_dist_xz > 10.0` or `world.arch.is_indoors(pos)`.
- Constrain AI trooper `patrol_offset` to `[-10.0..+10.0]` (`<= 14.1 m` radius) so objective anchors always lie inside the guaranteed obstacle-free `15 m` CP plaza.

### 2.3 Per-Agent Navigation State (`src/world/entities.rs`)
- **`Trooper`**: `detour_side: i8`, `detour_timer: f32`, `stuck_timer: f32`, `stuck_anchor: Vec3` (reset on spawn/respawn).
- **`HoverTank`**: `detour_side: i8`, `detour_timer: f32`, `reverse_timer: f32`, `stuck_timer: f32`, `stuck_anchor: Vec3` (reset on spawn/respawn).

### 2.4 AI Trooper Multi-Whisker Steering, Combat Strafe Guard & Stuck Recovery (`src/ai/mod.rs`)
- **Combat Strafe / Retreat Protection (`in_combat && has_los`)**: probes desired strafe/retreat vector (`4.2 m`, `r = 0.58 m`); if blocked within `3.2 m`, tests opposite `strafe_sign` and flips immediately when clearer, or slides along the wall tangent / holds cover behind firing embrasures rather than grinding into walls or window sills.
- **Proactive Multi-Whisker Lookahead & Tangent Sliding (`6.2–7.5 m`, `r = 0.58 m`)**:
  - Fast path: single forward probe when clear and not detouring.
  - On obstruction: evaluates symmetric `±32°`, `±62°`, `±95°` feelers + both wall tangents, picks the shorter/clearer side, commits `detour_side` & `detour_timer` (`1.5 s`, refreshed while the obstacle still blocks the goal and the tangent remains clear), and steers smoothly along the wall tangent with subtle outward clearance (`+0.22 * n` when `< 1.4 m` from wall) so the trooper never presses into wall normals.
  - Dead-end / corner handling: if the committed detour direction is blocked within `< 2.0 m`, scans wide escape rays (`±60°`, `±100°`, `±140°`) and commits to the clearest open corridor.
- **Wall-Contact & Stuck Recovery**:
  - Reacts immediately to `mv.hit_wall` or low progress (`actual < 0.35 * expected`) using `mv.impact_normal`.
  - Tracks net horizontal displacement from `stuck_anchor`; if progress `< 1.1 m` over `0.65 s` while trying to move, flips `detour_side` / `strafe_sign` and picks the widest open escape ray across an 8-spoke sweep so no trooper can ever remain pinned in a corner or U-trap.

### 2.5 AI Hover Tank Wide-Hull Avoidance & Reverse-and-Turn Unstick (`src/ai/mod.rs`)
- **Wide-Hull Lookahead (`18–22 m`, `inflate_r = 3.35 m`, `TANK_MAX_SLOPE_COS`)**: checks buildings, bunkers, towers, barricades, boulders, steep hills across hull width, and other vehicles.
- **Persistent Tangential Detour Steering**: evaluates `±28°`, `±55°`, `±85°` rays, commits `detour_side`, smoothly aligns `yaw`, and modulates speed when turning tightly around close obstacles.
- **Reverse-and-Turn Unstick Recovery**: on head-on wall contact with low progress or stall (`< 1.8 m` over `0.85 s`), engages `reverse_timer = 0.85 s`, backing off (checking rear clearance) while turning briskly toward the clearer side before resuming forward detour.
- **Adaptive Patrol Phase**: slows `patrol_phase` advancement while detouring far from the lane or reversing so waypoints never drag the tank across solid buildings.

### 2.6 AI Starfighter Lookahead Audit (`src/ai/mod.rs`)
- Projects forward terrain height at `0 m`, `75 m`, and `155 m` along `cur_fwd` (via `TerrainCollider`) plus height clearance over nearby `Tower`s and buildings for smooth early pull-ups.
- Adds forward orbital `AsteroidProp` sphere avoidance (`d < rock.radius + 75 m`) alongside Capital Cruiser hull repulsion.

---

## 3. Verification & Acceptance Criteria

1. **Targeted Obstacle Avoidance Tests**:
   - AI trooper placed directly behind a `Bunker`, `Barricade`, `Tower`, `Boulder`, and rotated interior `BuildingInstance` with a target on the opposite side navigates cleanly around (or through doorway) and reaches near the target without pinning.
   - AI trooper in combat strafing beside a solid wall or window sill flips strafe / slides cleanly instead of grinding into the wall.
   - AI Hover Tank facing a Building, Bunker, or Boulder directly between it and its lane waypoint steers smoothly around it with sustained forward progress (and reverses-and-turns cleanly if started wedged head-on).
2. **Multi-Seed Live Match Stress Test**:
   - Simulate `25 s` of full combined-arms matches across multiple seeds (`42`, `1337`, `9001`), verifying zero prolonged wall-pinning across all active AI troopers and AI Hover Tanks.
3. **Hygiene, Performance & Size**:
   - Zero external crates, zero `core::num::flt2dec`, zero per-tick heap allocations in AI avoidance.
   - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` (`< 640 KiB`), sim tick `< 1 ms`.
