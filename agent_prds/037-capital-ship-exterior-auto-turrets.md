# PRD 037: Capital Ship Exterior Auto-Turret Defense Network

## 1. Summary & Player Problem
In orbital combat, both Capital Cruisers (`VCS RESOLUTE` and `IDS SOVEREIGN`) represent massive flagship strongholds with exterior destructible subsystems and walkable interior cores (PRD 024). Previously, cruiser anti-fighter defense relied on a single disembodied flak emitter, making it far too easy for a single Starfighter to hover near an enemy cruiser hull and casually melt subsystems or shields without evasive flying, turret suppression, or a classic boarding raid.

**PRD 037** equips both `VCS RESOLUTE` and `IDS SOVEREIGN` with a **10-turret hull-mounted exterior auto-turret defense network** — 6 Heavy Turbolaser Flak Batteries and 4 Rapid Point-Defense Twin-Laser Turrets — with live 3D tracking barrels, outward-hemisphere firing arcs, skill-rewarding evasion accuracy scaling, individual turret destructibility, `[X]` manual target lock & missile homing, and tight synergy with the cruiser's `SubsystemKind::Turrets` / internal `TURRET CORE` mainframe.

---

## 2. Hard Guardrails
- **Zero new Cargo dependencies**: uses only curated crates (`glam`, `fastrand`, `bytemuck`, `objc2-*`).
- **Zero raw `objc_msgSend`** and **zero `core::num::flt2dec` symbols**.
- **Pure uppercase ASCII HUD** (`32..=95`).
- **Zero new Metal shaders** and **zero new mesh IDs** — all 3D turret geometry is composed procedurally from `MeshId::Cube`, `MeshId::Cylinder`, and `MeshId::ExplosionSphere`.
- **Zero per-frame hot-loop heap allocations** — `turrets: [ExteriorTurret; 10]` is fixed-size inline on `CapitalShip`.
- **Stripped release binary strictly `<= 860 KiB`** CI gate.

---

## 3. Exterior Auto-Turret Data Model & Hull Placement

### 3.1 Data Structures (`src/world/entities.rs`, `src/world/mod.rs`)
- `ExteriorTurretKind`:
  - `HeavyTurbolaser`: `max_health = 240.0`, range `980.0 m`, damage `28.0`, splash `7.0 m`, velocity `440.0 m/s`, salvo cadence `1.15 s`.
  - `PointDefense`: `max_health = 180.0`, range `560.0 m`, rapid 3-round bursts (`0.18 s` intra-burst, `1.05 s` burst pause), damage `14.0/bolt`, velocity `560.0 m/s`.
- `ExteriorTurret`:
  - `kind: ExteriorTurretKind`
  - `local_pos: Vec3` (cruiser-local hull anchor point)
  - `local_normal: Vec3` (unit outward hull surface normal)
  - `aim_dir: Vec3` (live world-space barrel orientation)
  - `health: f32`, `max_health: f32`, `destroyed: bool`
  - `cooldown: f32`, `burst_left: u8`
  - `muzzle_flash: f32`, `hit_flash: f32`, `smoke_timer: f32`
- `CapitalShip` helpers:
  - `turret_world_pos(idx: usize) -> Vec3`
  - `turret_world_normal(idx: usize) -> Vec3`
  - `turrets_powered(&self) -> bool` (`self.hull > 0.0 && self.turrets_alive()`)
  - `living_turret_count(&self) -> usize`

### 3.2 Exact Outer Hull Emplacements (10 per Cruiser)
Every emplacement sits flush on visible outer armor of `MeshId::CapitalCruiserHull` (`src/procgen/ships.rs`) and `CRUISER_SOLID_BOXES` (`src/physics/world_colliders.rs`), with **zero obstruction** of the open Port/Starboard Hangar launch corridor (`x ∈ [-43..+43], y ∈ [-15.5..+8.0], z ∈ [-15..+59]`):

| # | Emplacement | Kind | Cruiser-Local Position | Outward Normal | Coverage |
|---|---|---|---|---|---|
| 0 | Dorsal Fore Battery | Heavy Turbolaser | `(0.0, 20.0, -132.0)` | `(0, 1, 0)` | Forward bow & dorsal spine |
| 1 | Dorsal Mid-Aft Battery | Heavy Turbolaser | `(0.0, 42.2, 74.0)` | `(0, 1, 0)` | Dorsal superstructure & midship |
| 2 | Port Broadside Flank Battery | Heavy Turbolaser | `(-74.0, 25.0, 134.0)` | `(-0.78, 0.62, 0)` norm | Port broadside & aft-dorsal |
| 3 | Starboard Broadside Flank Battery | Heavy Turbolaser | `(74.0, 25.0, 134.0)` | `(0.78, 0.62, 0)` norm | Starboard broadside & aft-dorsal |
| 4 | Ventral Fore Belly Battery | Heavy Turbolaser | `(0.0, -21.5, -86.0)` | `(0, -1, 0)` | Lower bow & ventral approaches |
| 5 | Ventral Aft Belly Battery | Heavy Turbolaser | `(0.0, -28.0, 122.0)` | `(0, -1, 0)` | Lower stern & ventral belly |
| 6 | Shield Generator Guard Turret | Point-Defense | `(-24.0, 33.1, 44.0)` | `(0, 1, 0)` | Shield Gen dome & port-dorsal |
| 7 | Bridge Tower Defense Turret | Point-Defense | `(25.0, 58.3, 128.0)` | `(0, 1, 0)` | Command bridge & upper dome |
| 8 | Engine Bank Guard Turret | Point-Defense | `(-34.0, 24.2, 184.0)` | `(-0.22, 0.72, 0.66)` norm | Stern ion engine bank |
| 9 | Hangar Approach Flank Turret | Point-Defense | `(46.0, 24.25, -2.0)` | `(0.55, 0.835, 0)` norm | Starboard hangar approach (16.25 m above ceiling) |

---

## 4. Combat AI, Evasion Scaling & Cruiser Survivability

### 4.1 Per-Tick Exterior Auto-Turret AI (`step_cruiser_exterior_turrets`)
- Active strictly while `cruiser.turrets_powered()` is `true`:
  - Destroying `SubsystemKind::Turrets` (via exterior strike OR internal `TURRET CORE` sabotage) immediately powers down all 10 exterior turrets (`0` shots fired) and emits a one-shot `CombatAlert`: `IDS SOVEREIGN TURRETS OFFLINE` / `VCS RESOLUTE TURRETS OFFLINE`.
  - Friendly Engineer repair on the internal `TURRET CORE` restores `SubsystemKind::Turrets` and brings all surviving (non-destroyed) exterior turrets immediately back online.
- **Target Acquisition & Hemisphere Discipline**:
  - Scans living, non-parked enemy `Starfighter`s (both player and AI) within weapon range (`980 m` Heavy / `560 m` Point-Defense).
  - Requires `dot(to_target_dir, world_normal) > 0.08` (outward hemisphere — turrets never shoot through their own cruiser hull).
  - Requires `!cruiser.is_in_hangar(target_pos)` so fighters tucked inside the hangar bay are sheltered from exterior deck guns.
  - Selects highest-threat valid target (closest range weighted for active attackers).
- **Predictive Velocity-Lead & Barrel Slewing**:
  - Computes predictive lead point `target_pos + target_vel * clamp(dist / bolt_speed, 0.0, 2.2)`.
  - Clamps desired aim direction to the outward hemisphere (`dot >= 0.08`) and smoothly slews `turret.aim_dir` (`2.4 rad/s` Heavy, `4.4 rad/s` Point-Defense).
- **Skill-Rewarding Evasion Scaling**:
  - **Hovering / Straight-Line Camping** (`speed < 120 m/s` or low lateral angular velocity `< 0.14 rad/s`, not barrel-rolling): tight dispersion (`~0.014 rad` Heavy, `~0.016 rad` Point-Defense) that rapidly punishes stationary hovering or straight-in subsystem camping.
  - **High-Speed Evasive / Boosting / Barrel-Rolling** (`dodge_roll_timer > 0.0`, `boosting`, or high lateral angular rate): realistic tracking lag and widened dispersion (`0.055–0.085 rad`) so skillful barrel rolls (`[Space]`) and high-speed lateral strafing genuinely dodge salvos.
- **Audio & Visual Fire Cues**:
  - Heavy Turbolaser: large glowing faction bolt (`scale = [3.2, 3.2, 9.0]`), `muzzle_flash = 0.18 s`, deep punchy spatial `SoundEvent::HeavyFire` (`pitch_mul = 0.68`).
  - Point-Defense: crisp alternating twin offset barrels (`±0.85 m`), 3-round rapid burst (`0.18 s` interval, `1.05 s` pause), `muzzle_flash = 0.11 s`, spatial `SoundEvent::BlasterFire` (`pitch_mul = 1.18`).

### 4.2 Cruiser Durability Polish
- While `ShieldGenerator` is alive, shield regeneration after delay is reinforced (`38.0/s`) alongside overlapping 10-turret exterior suppression. Assaulting a Capital Ship with all turrets online is now genuinely formidable, creating three distinct tactical counterplays:
  1. **Turret Stripping**: manually lock (`[X]`) and destroy exterior batteries along a flank before bombing subsystems.
  2. **High-Speed Evasive Bombing Runs**: boost and barrel-roll through flak lanes to dodge salvos.
  3. **Classic Boarding Sabotage**: slip into the hangar bay on foot and destroy the internal `TURRET CORE` / `SHIELD CORE` to shut down the entire exterior defense grid at once.

---

## 5. Individual Turret Destruction & Manual `[X]` Targeting
- Exterior turrets protrude above hull armor and are **directly damageable** by enemy Starfighter lasers, missiles, and splash explosions (`hit_radius = 5.5 m`), even while cruiser shields are up, allowing strafing runs to strip turrets prior to shield collapse.
- Hits apply rising hit-confirm pitch feedback and `hit_flash`; destruction permanently sets `turret.destroyed = true`, spawns a dramatic fireball + explosion audio, and awards **`+75 AUTO-TURRET DESTROYED`** score popup + kill feed notice.
- **`LockTarget::CruiserTurret(usize, usize)`**:
  - Included in Starfighter `[X]` manual target lock designation & cycling (when within cone & range and turret is alive).
  - Displays crimson lock diamond + **`HOSTILE // AUTO-TURRET`** telemetry card with live turret HP bar, range, and closing speed.
  - Full lock enables calibrated missile homing directly onto the locked turret.

---

## 6. Live 3D Turret Rendering (`src/sim/mod.rs`)
- Distance-gated (`cam_dist < 1800 m`) procedural renderer `emit_cruiser_turret_instances`:
  - Armored octagonal-style base pedestal (`MeshId::Cylinder`) anchored flush to `turret_world_pos` along `world_normal`.
  - Rotating armored turret housing (`MeshId::Cube`) + twin gun barrels (`MeshId::Cylinder`) oriented along live `turret.aim_dir`.
  - Glowing faction-colored barrel tips & bright additive muzzle flash flare (`MeshId::ExplosionSphere`) when `turret.muzzle_flash > 0.0`.
  - Darkened, slightly drooping barrels when powered offline (`!cruiser.turrets_powered()`).
  - Charred low-profile wreckage + periodic burning ember puffs when individually destroyed.

---

## 7. Verification Criteria
1. **Placement & Hangar Clearance**: Both Capital Cruisers spawn 10 valid exterior turrets (6 Heavy + 4 Point-Defense) anchored on outer armor with zero intrusion into the open Hangar Bay corridor.
2. **Lethality**: Hovering a Starfighter `250 m` off `IDS SOVEREIGN`'s dorsal hull for `4.0 s` triggers active turret tracking, sustained turbolaser/point-defense salvos, and heavy real Starfighter damage.
3. **Evasion**: A fast, evasive barrel-rolling Starfighter experiences measurably wider turret dispersion and takes significantly less damage than a hovering Starfighter.
4. **Individual Destruction & `[X]` Lock**: `[X]` locks `LockTarget::CruiserTurret`, HUD renders `HOSTILE // AUTO-TURRET`, destroying the turret awards `+75`, sets `destroyed = true`, and permanently stops it from firing.
5. **Turret Mainframe Synergy**: Destroying `SubsystemKind::Turrets` (exterior OR internal `TURRET CORE` sabotage) fires the `TURRETS OFFLINE` `CombatAlert` and stops all 10 exterior turrets (`0` shots); friendly Engineer repair on `TURRET CORE` restores surviving turrets to active defense.
6. **Visual QA & Performance**: High-res 1920x1080 Metal PNGs showing an attacking Starfighter running the exterior turbolaser gauntlet over `IDS SOVEREIGN` and `[X]` locking an `AUTO-TURRET`; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` (`<= 860 KiB`, `0` `objc_msgSend`, `0` `flt2dec`), and Metal GPU FPS bench (`> 250 FPS`).
