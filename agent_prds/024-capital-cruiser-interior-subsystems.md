# PRD 024: Capital Cruiser Interior Decks & Internal Subsystem Access

## 1. Overview & Goals

Classic *Star Wars: Battlefront II (2005)* space battles let players fly a starfighter into an enemy Capital Cruiser's open hangar bay, disembark on foot, fight through armored interior corridors against shipboard Marine Defenders, and sabotage internal subsystem cores directly—bypassing the cruiser's external shield dome—while friendly Engineers can repair damaged cores inside their own cruiser.

This PRD extends both orbital Capital Cruisers (**`VCS RESOLUTE`** and **`IDS SOVEREIGN`**) with two full walkable interior deck wings branching off the existing flyable Starfighter Hangar Bay, four destructible/repairable **Internal Subsystem Cores** linked 1:1 to `SubsystemKind::{ShieldGenerator, Turrets, Bridge, Engines}`, airtight unified local-space OBB colliders, shield-bypassing internal combat, friendly Engineer core repair, interior Marine Defenders, procedural interior rendering, and in-ship HUD core waypoints.

All additions strictly preserve zero external crate dependencies, zero `core::num::flt2dec` formatting symbols, pure uppercase ASCII (`32..=95`) HUD text, zero new Metal shaders/pipelines, zero per-frame hot-loop heap allocations, and a compact combined release binary budget (`< 680 KiB` CI gate after combining PRDs 022, 023, and 024 — `650.8 KiB` stripped / `370.8 KiB` gzipped).

---

## 2. Interior Deck Layout (Cruiser Local Space)

The open, flyable Starfighter Hangar Bay (`x ∈ [-43..+43], y ∈ [-15.5..+8.0], z ∈ [-15..+59]`) and the solid exterior cruiser hull for Starfighters remain 100% preserved. Two walkable interior deck wings branch seamlessly off the hangar deck at floor level **`y = -15.5 m`** with a generous **`8.0 m`** interior ceiling height (**`y = -7.5 m`**) for infantry jumping and smooth third-person spring-arm camera framing.

```
                         -Z (BOW)
              +----------------------------+
              |   FORWARD COMMAND VAULT    |
              |  x:[-18..+18] z:[-112..-80]|
              |     [ BRIDGE CORE ]        |
              +------------+  +------------+
                           |  |
       +-------------+     |  |     +-------------+
       | PORT FORE   |     |  |     | STBD FORE   |
       |  CHAMBER    +-----+  +-----+  CHAMBER    |
       |x:[-32..-10]   FORE CORRIDOR  x:[+10..+32]|
       |z:[-72..-38]   x:[-10..+10]   z:[-72..-38]|
       |[SHIELD CORE]  z:[-80..-22]  [TURRET CORE]|
       +-------------+     |  |     +-------------+
                           |  |  <- 10m x 7m Fore Doorway (z = -22)
       ====================+  +====================
       |          OPEN STARFIGHTER HANGAR         |
       |       x:[-43..+43]  z:[-22..+66]         |
       |            y:[-15.5..+8.0]               |
       ====================+  +====================
                           |  |  <- 10m x 7m Aft Doorway (z = +66)
                           |  |  AFT CORRIDOR
                           |  |  x:[-10..+10] z:[+66..+86]
                    +------+  +------+
                    |  STERN ENGINE  |
                    |  REACTOR BAY   |
                    | x:[-24..+24]   |
                    | z:[+86..+132]  |
                    | [ENGINE CORE]  |
                    +----------------+
                         +Z (STERN)
```

### 2.1 Wing & Chamber Geometry
1. **Fore Engineering & Command Wing (`z ∈ [-112..-22]`, `y ∈ [-15.5..-7.5]`)**:
   - **Fore Hangar Doorway**: `x ∈ [-5..+5], y ∈ [-15.5..-8.5]` at `z = -22` (`10 m × 7 m` open frame with lintel above `y = -8.5`).
   - **Main Fore Armored Corridor**: `x ∈ [-10..+10], z ∈ [-80..-22]` with staggered waist-high tactical cover barriers (`height = 1.25 m`).
   - **Port Fore Chamber**: `x ∈ [-32..-10], z ∈ [-72..-38]`, accessed via a `10 m × 7 m` side arch (`x = -10, z ∈ [-60..-50]`), housing the **SHIELD GENERATOR CORE** at `(-23.0, -12.0, -55.0)` (`hit_radius = 5.0 m`, linked 1:1 to `SubsystemKind::ShieldGenerator`).
   - **Starboard Fore Chamber**: `x ∈ [+10..+32], z ∈ [-72..-38]`, accessed via a `10 m × 7 m` side arch (`x = +10, z ∈ [-60..-50]`), housing the **TURRET MAINFRAME CORE** at `(+23.0, -12.0, -55.0)` (`hit_radius = 5.0 m`, linked 1:1 to `SubsystemKind::Turrets`).
   - **Forward Command Vault**: `x ∈ [-18..+18], z ∈ [-112..-80]`, accessed directly from the north end of the main corridor (`z = -80`), housing the **BRIDGE / LIFE SUPPORT CORE** at `(0.0, -12.0, -100.0)` (`hit_radius = 5.2 m`, linked 1:1 to `SubsystemKind::Bridge`) flanked by tactical cover consoles.
2. **Aft Reactor Wing (`z ∈ [+66..+132]`, `y ∈ [-15.5..-7.5]`)**:
   - **Aft Hangar Doorway**: `x ∈ [-5..+5], y ∈ [-15.5..-8.5]` at `z = +66` (`10 m × 7 m` open frame).
   - **Aft Armored Corridor**: `x ∈ [-10..+10], z ∈ [+66..+86]` with waist-high tactical cover.
   - **Stern Engine Reactor Bay**: `x ∈ [-24..+24], z ∈ [+86..+132]`, housing the twin-column **HYPERDRIVE / ENGINE CORE** at `(0.0, -12.0, +112.0)` (`hit_radius = 5.5 m`, linked 1:1 to `SubsystemKind::Engines`) with flanking reactor cover barriers.

---

## 3. Unified Hull & Interior OBB Physics (`src/world/entities.rs`, `src/physics/world_colliders.rs`, `src/physics/solver.rs`)

- **Dual-Profile Cruiser Colliders**:
  - **Starfighter Profile (`CRUISER_SOLID_BOXES`)**: Unchanged 11 solid exterior hull boxes keeping the exterior hull 100% solid, the hangar bay 100% flyable, and Starfighters physically blocked from entering the narrow infantry doorways.
  - **Infantry / Interior Camera / Interior Projectile Profile (`CRUISER_INTERIOR_*`)**: Splits the forward (`z = -22`) and aft (`z = +66`) hangar bulkheads into Port, Starboard, and overhead Lintel boxes around the `10 m × 7 m` doorways; encloses all corridors and chambers with airtight floor (`y = -15.5`), ceiling (`y = -7.5`), and perimeter wall OBBs; adds waist-high cover barrier OBBs and solid core housing OBBs around all 4 internal cores.
- **Seamless Deck Support & Ceiling Clamping**:
  - `CapitalShip::is_in_interior(world_pos)` covers the hangar bay plus both interior wings.
  - `CapitalShip::interior_deck_world_y(world_pos)` keeps troopers grounded (`on_cruiser_hangar = Some(ci)`) continuously across hangar-to-corridor transitions with zero falling into space.
  - `World::ceiling_limit_y` clamps infantry jumping/jetpacking inside cruiser wings cleanly below `y = -7.5` (and hangar roof `y = +8.0`).
  - `raycast_camera_fraction` switches to `raycast_cruiser_interior` when the camera pivot is inside a cruiser so the 3P spring-arm tracks smoothly through doorways and collides with corridor walls and ceilings.
- **Single Source of Truth**: `CapitalShip::internal_subsystem_local_pos(kind)`, `internal_subsystem_hit_radius(kind)`, and `internal_subsystem_world_pos(kind)` drive rendering, direct hits, splash damage, Engineer repair, target telemetry, and HUD waypoints.

---

## 4. Internal vs. External Subsystem Combat, Repair & Marine Defenders

- **Shield-Bypassing Internal Core Damage (`src/sim/combat.rs`)**:
  - Projectiles inside a cruiser (`is_in_interior`) bypass the external ellipsoid shield dome and hull shells, instead testing interior wall raycasts (blocking shots through bulkheads and banking thermal grenades off corridor walls!) and testing direct/splash hits against the ship's 4 internal subsystem cores.
  - Direct hits and splash detonations on enemy internal cores damage `ship.subsystems[si]` directly even while `ship.shield == CAPITAL_SHIELD_MAX`!
  - Existing multipliers apply seamlessly: Infiltrator Saboteur (`+35%` vs subsystems) and Jet EMP Micro-Rocket (`1.5×` vs shields & subsystems).
  - Awards rising hit-confirm pitch, `+25 SUBSYSTEM HIT`, `+250 SUBSYSTEM DESTROYED`, and `+500 CRUISER CRIPPLED` into `player_score`.
- **Friendly Engineer Interior Repair (`src/sim/mod.rs`)**:
  - Friendly `InfantryClass::Engineer` activating Repair Burst (`Q`/`G`) within `13.5 m` of a friendly internal subsystem core restores `+220 HP` (capped at `max_health`) on damaged cores, or revives a destroyed core to `35%` max HP, awarding `+50 CORE REPAIRED`, green-cyan repair FX, and a crisp audio cue.
- **Cruiser Marine Defenders (`src/world/mod.rs`, `src/sim/mod.rs`)**:
  - Each Capital Cruiser spawns `3` shipboard Marine Defenders (`cruiser_home = Some(ci)`, `on_cruiser_hangar = Some(ci)`) patrolling the hangar doorways, Fore Engineering corridor, and Aft Reactor bay.
  - Marines engage intruding enemy troopers with interior wall line-of-sight checks, respect Infiltrator `Optical Camo` at `dist > 8.0 m`, and respawn on their ship's deck while the cruiser's hull remains intact.

---

## 5. Procedural Interior Rendering & In-Ship HUD (`src/procgen/ships.rs`, `src/sim/mod.rs`, `src/render/hud.rs`)

- **Cruiser Hull Doorway Cutouts (`src/procgen/ships.rs`)**: Carves the `10 m × 7 m` forward and aft hangar doorway openings cleanly into `CapitalCruiserHull` and raises internal hull trench undersides above `y = -7.5` so interior corridors are visually unobstructed while preserving exact exterior hull bounds.
- **Distance-Gated Interior Instances (`dist < 320 m`)**: Emits gunmetal floor plates, paneled walls, ceiling ribs, cover barriers, glowing faction strip lights, illuminated doorway beacons, and 4 distinct pulsing internal subsystem cores (cyan Shield coils, amber Turret mainframe banks, holo-cyan Bridge tactical core, fiery orange/blue twin Engine Reactor columns) built purely from existing `MeshId::{Cube, Cylinder, Cone, ExplosionSphere}` + point lights—turning charred/smoking with flickering emergency red light when destroyed.
- **In-Ship HUD & Waypoints**:
  - When on foot inside a cruiser (`player.on_cruiser_hangar == Some(ci)`), in-world subsystem markers anchor directly to the 4 internal cores with pure uppercase ASCII tags (`SHIELD CORE`, `TURRET CORE`, `BRIDGE CORE`, `ENGINE CORE`), HP% bars, and distances (hostile red for enemy sabotage, friendly blue/teal for defense/repair).
  - Boarding the enemy cruiser triggers a one-shot `CombatAlert`: `BOARDED IDS SOVEREIGN // SABOTAGE CORES`.

---

## 6. Acceptance Criteria

1. Troopers walk seamlessly on foot from both `VCS RESOLUTE` and `IDS SOVEREIGN` Hangar Bays through the Fore doorway to Shield, Turret, and Bridge cores and through the Aft doorway to the Engine Reactor core without clipping out or falling through the deck.
2. Interior walls, doorways, ceilings, cover barriers, and core housings provide airtight infantry containment and smooth 3P spring-arm camera collision.
3. Starfighter exterior hull collision remains 100% solid and the Starfighter Hangar Bay remains wide open for flying in/out and landing.
4. Damaging an enemy internal subsystem core while external cruiser shields are at `100%` directly reduces `SubSystem.health` (bypassing external shields), honors Infiltrator `+35%` and EMP `1.5×` bonuses, destroys the subsystem at `0 HP`, and awards `+250` score and rising hit-confirm pitch.
5. Friendly Engineer Repair Burst inside `VCS RESOLUTE` restores damaged internal subsystem HP (and revives destroyed cores to `35%`) with `+50 CORE REPAIRED`.
6. Interior Marine Defenders spawn inside both cruisers, engage enemy boarders, respect Infiltrator Optical Camo (`> 8 m`), and respawn while the cruiser is alive.
7. Interior render instances emit only when near a cruiser (`< 320 m`) and stay well within GPU instance budgets.
8. Local & CI gates pass: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, zero external crates, zero `core::num::flt2dec`, stripped binary `< 680 KiB` (`696,320 B` combined budget across PRDs 022–024).
