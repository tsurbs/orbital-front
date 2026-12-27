# PRD 020: Robust Unified Physics & Collision Engine

## 1. Problem Statement & Root-Cause Audit

Players and AI entities currently clip into hillsides, tunnel through thin interior walls, pass through parked and flying ships/vehicles, clip through Capital Cruiser hulls and hangar bulkheads, and push third-person cameras underground. A full audit of the codebase (`8e8a0b3`) identified six root causes:

1. **Terrain Clipping & Missing Steep-Slope Blocking**:
   - Infantry (`src/sim/mod.rs`, `src/ai/mod.rs`) and Hover Tanks (`src/sim/tank.rs`, `src/ai/mod.rs`) integrate horizontal motion unconditionally and snap `y` to single-point `ground_support_y(x, z)` with zero walkable-slope threshold (`normal.y`), zero contour sliding, and zero step-height cap.
   - Single-point center terrain queries bury the `10m x 6.5m` Hover Tank prow/skirts and infantry leading shoulders into rising slopes.
   - **Rendered Terrain Mesh vs Analytical Heightfield Mismatch**: `MeshId::Terrain` (`src/procgen/terrain.rs`) tessellates `[-1300..+1300]` into a `160x160` grid (`16.25m` cell step, `(v10, v01)` diagonal). On concave hill bases and steep transitions, linear triangle chords sit `1–3+ m` **above** analytical `MapSpec::terrain_height(x, z)`, causing entities and cameras snapped to the analytical height to walk *underneath* rendered terrain triangles.
   - Starfighters (`src/sim/flight.rs`) sample `ground_y` *before* position integration and only clamp `y >= ground_y + 2.4`, letting `13m x 11m` hulls slice horizontally into steep mountains at `145–380 m/s`.

2. **Wall / Architecture / Structure Tunneling & Missing 3D Roofs**:
   - Zero Continuous Collision Detection (CCD) or velocity-adaptive substepping: infantry dodge rolls (`24.5 m/s`, `1.22m` at `dt = 0.05s`) and boosted Hover Tanks (`42 m/s`, `2.1m`/step) tunnel straight through `0.8–0.9m` `ArchBox` interior walls and `1.25m` barricades.
   - Starfighters (player & AI) and AI Hover Tanks never test `ArchitectureWorld` or `StructureProp` at all.
   - `ArchitectureWorld::resolve_collision` runs only 1 pass over building boxes with no normal velocity projection or corner-crease handling, causing 90° corner wedging and wall-sticking.
   - `FloorDeck` roof slabs are skipped for infantry and for vehicles when `min.y >= 5.6m`; rotated Bunkers/Barricades use conservative world-axis AABBs rather than exact oriented OBBs; Landing Pads have no solid vertical sides.

3. **Zero Dynamic Vehicle & Ship Colliders**:
   - Parked and active Starfighters and Hover Tanks have no solid hull colliders. Infantry walk straight through parked fighters and tanks; Hover Tanks drive through parked fighters and other tanks; Starfighters fly through other starfighters and tanks.

4. **Capital Cruisers, Hollow Hangar Bay & Orbital Asteroids**:
   - Player Starfighters have zero collision against `CapitalShip` hulls (`420m x 170m x 90m`); AI fighters only apply soft steer repulsion (`d < 245m`).
   - Hangar decks (`hangar_deck_world_y`) have no solid forward/aft bulkheads, ceiling roof, corner buttresses, or infantry containment field—allowing troopers to walk off into space or through bulkheads and fighters to fly up through the hangar ceiling.
   - Orbital asteroids (`32` rocks, `r = 15..44m`) are purely visual.

5. **Unsafe Vehicle Disembark**:
   - `disembark_starfighter` places the player blindly at `pos + right * 6.5` with zero collision, slope, or hangar-bound checks; `disembark_hover_tank` only probes ±right without checking slopes, dynamic vehicles, or interior wall entrapment.

6. **Third-Person Camera Clipping**:
   - `raycast_camera_fraction` ignores terrain heightfield/mesh, Capital Cruisers, Asteroids, and low structures (`< 1.8m`).
   - Starfighter 3P camera never invokes `raycast_camera_fraction` and skips post-damp terrain clamping; Hover Tank `cam_mode == 2` skips `raycast_camera_fraction` after damping; Infantry skips camera raycasting inside cruiser hangars.

---

## 2. Unified Zero-Dependency Physics Engine (`src/physics/`)

We introduce a dedicated, zero-dependency `src/physics/` module shared identically across player infantry, AI infantry, player/AI Hover Tanks, player/AI Starfighters, disembark placement, and third-person spring-arm cameras.

### 2.1 Exact Primitives (`src/physics/primitives.rs`)
- **`Obb`** (`center`, `half`, `rot`, `inv_rot`):
  - Exact **Sphere vs OBB** and **Upright Capsule vs OBB** contact solvers returning `Contact { normal, depth, point }`.
  - Capsule-vs-OBB uses segment-to-box closest point for exterior contacts and 6-axis Separating Axis Theorem (SAT) minimum-penetration fallback for deep/thin-slab contacts—guaranteeing a capsule hitting a thin roof slab from below is always pushed `-Y` (never popped onto the roof).
  - Exact **Ray vs OBB**, **Ray vs Sphere**, and conservative Minkowski **Swept-Sphere vs OBB / Sphere** tests for high-speed CCD and camera sweeps.

### 2.2 Exact Rendered-Mesh Terrain Collider (`src/physics/terrain.rs`)
- **`TerrainCollider`** shares exact grid constants with `src/procgen/terrain.rs` (`INNER_HALF = 1300.0`, `INNER_CELLS = 160`, `STEP = 16.25m`, `(v10, v01)` diagonal split).
- Pre-bakes the `161 x 161` vertex elevation grid once at `World::from_map` (`103 KiB` RAM, `< 1.5 ms`).
- **O(1) Barycentric Triangle Height & Exact Face Normal** (`< 5 ns`/query) inside `[-1300..+1300]`, with analytical fallback outside—making physical terrain **100% millimeter-identical to rendered hills**.
- **Multi-Point Footprint Sampling**:
  - Infantry: center + 4-point perimeter ring (`r = 0.60m`).
  - Hover Tank: center + 4 oriented chassis corners (`±3.0m x ±4.6m` rotated by hull `yaw`) yielding fitted hover plane `(y, pitch, roll)` and maximum corner elevation so prow/skirts never clip rising hills.
- **Steep-Slope Blocking & Contour Sliding**:
  - Walkable slope limits: **`46°`** (`normal.y >= 0.695`) for infantry, **`38°`** (`normal.y >= 0.788`) for Hover Tanks.
  - Steep hill faces act as solid uphill-blocking planes pushing downhill and projecting velocity along the hill contour; step-up height (`0.62m` infantry / `0.95m` tank) is checked against ceiling clearance.
- **Exact Terrain Segment Raycast**: adaptive step (`<= 1.25m`) + binary refinement (`< 0.02m`) with clearance offset for camera and starfighter CCD.

### 2.3 Complete World & Dynamic Entity Colliders (`src/physics/world_colliders.rs`)
- **Architecture (`ArchitectureWorld`)**: full 3D OBBs for `SolidWall`, `WindowSlit` (solid to bodies/vehicles/fighters; open to blaster bolts/LOS), and `FloorDeck` (walkable ground floors + solid 3D ceiling/roof slabs). Doorways (`3.6–4.4m`) remain smoothly passable on foot while blocking wide `6.5m` Hover Tanks and `11m` Starfighters; monumental Breach Gates (`22m x 6.4m`) remain cleanly drivable for Hover Tanks.
- **Static Structures (`StructureProp`) & Landing Pads**: exact rotated OBBs for Bunkers (`15.2 x 5.6 x 11.2m`), Command Towers (`8.0 x 26.0 x 8.0m`), Barricades (`scale`), and Boulders; Landing Pads provide smooth sloped ramp-up to the flat `+0.80m` deck top plus solid deck/sides for Starfighters.
- **Starfighters (Parked & Active)**: 2-OBB composite hull collider (sleek fuselage OBB + wing OBB) matching visual geometry so troopers slide cleanly around fuselage & wings and `[E]` boarding works outside the hull.
- **Hover Tanks (Parked & Active)**: oriented hull OBB (`6.3m x 2.2m x 9.5m`) allowing troopers to slide around or jump atop the deck while `[E]` boarding works cleanly outside; 3-sphere longitudinal chassis collider for tank-vs-world and symmetric momentum-conserving tank-vs-tank separation.
- **Capital Cruisers (`CapitalShip`) + Hollow Hangar Bay**: 9 composite local-space OBBs (2-stage tapered bow, stern hull, dorsal citadel, bridge tower, hangar ceiling roof `y = +8..+26`, hangar deck floor `y = -28..-15.5`, and 4 corner arch buttresses) leaving the `x ∈ [-43..+43], y ∈ [-15.5..+8.0], z ∈ [-15..+59]` Port/Starboard hangar bay **100% open and flyable** for Starfighters! Infantry inside the hangar receive additional Port/Starboard mag-con containment walls (`x = ±42m`) so troopers never walk off into space.
- **Orbital Asteroids**: solid spheres (`r * 0.92`) deflecting Starfighters and camera rays.

### 2.4 CCD & Iterative Multi-Pass `move_and_slide` (`src/physics/solver.rs`)
- **Velocity-Adaptive Substepping**: substeps whenever `|delta| > 0.35 * radius` (infantry up to 12 substeps, Hover Tanks up to 10 substeps, Starfighters up to 16 substeps + swept-sphere guard up to `380 m/s`), mathematically preventing tunneling through thin `0.8m` walls, barricades, ships, or terrain.
- **4-Pass Gauss-Seidel Contact Projection**: resolves penetrations, projects out normal velocity, and detects multi-plane creases (90° interior corners) to slide cleanly along the crease without jitter or corner-wedging.
- **Gentle Speed-Scaled Starfighter Impact Damage**: impacts with normal speed `<= 35 m/s` deal **0 damage** (effortless hangar landings & gentle scrapes); faster impacts scale smoothly (`(v_n - 35) * 0.45`, capped at `95` with `0.35s` scrape cooldown) so bumps never instakill.
- **Safe Non-Penetrating Disembark Search**: radial ring search around Hover Tanks and Starfighters rejecting wall/structure/vehicle overlaps, steep cliffs, and out-of-hangar positions.
- **Unified Spring-Arm Camera Raycast**: sweeps against `TerrainCollider` (+clearance), `ArchitectureWorld`, `StructureProp` OBBs, `CapitalShip` composite hull OBBs, and `AsteroidProp` spheres across Infantry, Hover Tank, and Starfighter 3P cameras (both instant and post-spring-damp, including inside Cruiser hangars).

---

## 3. Acceptance Criteria & Constraints

1. **Zero Clipping / Tunneling**: Verified by automated stress tests covering:
   - Infantry walking/sprinting/dodge-rolling (`24.5 m/s`) into steep hills, thin `ArchBox` walls, 90° corners, doorways, parked Starfighters, parked/moving Hover Tanks, and Cruiser hangar bulkheads/containment fields.
   - Hover Tank driving (`42 m/s` boosted) into hills, thin buildings, boulders, another Hover Tank, and a parked Starfighter (hull stays above terrain; zero tunneling; symmetric separation).
   - Starfighter flying (`380 m/s` boosted) into hills, buildings/towers, asteroids, another Starfighter, and Capital Cruiser outer hull (deflected, never clips through), PLUS flying cleanly INTO the open Capital Cruiser Hangar Bay and landing on its deck.
   - Safe non-penetrating disembark beside walls/cliffs/hangar bulkheads.
   - 3P camera raycast over hills, walls, and cruiser hulls (always `>= clearance` above terrain and outside solid geometry).
   - Zero NaN/Inf across sustained multi-tick physics stress tests.
2. **Zero Regressions**: All 120 existing tests pass (`cargo test`), plus new exhaustive physics suite.
3. **Hygiene & Performance**:
   - Zero external crates (`Cargo.toml` `[dependencies]` empty).
   - Zero `core::num::flt2dec` symbols.
   - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`.
   - Metal performance remains `> 300 FPS`; stripped release binary stays lean within a `640 KiB` (`655,360 B`) CI gate (covering the single 16 KiB Apple Silicon arm64 Mach-O page boundary across Rust 1.95/1.101 toolchains: `586 KiB` local / `602 KiB` CI).
