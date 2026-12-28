# PRD 040: Asymmetric Hover Tanks & Starfighter Classes

## 1. Summary & Player Problem
Until now, Vanguard and Dominion armored and aerospace vehicles were mechanically symmetric reskins: every Hover Tank shared identical `480 HP / 180 SHD` armor, mobility, and plasma cannon stats, and every Starfighter flew with identical `220 HP / 120 SHD` vitality, top speed, turn rate, wing lasers, and single Concussion Missile. Hijacking an enemy vehicle only changed its mesh silhouette rather than rewarding players with distinct combat capabilities.

**PRD 040** introduces true *Battlefront*-style combined-arms vehicle asymmetry via a clean, data-driven **`src/sim/vehicle_specs.rs`** module:
1. **Asymmetric Hover Tanks** keyed on `chassis_faction`: Vanguard **`M-4 VALKYRIE`** (shielded interceptor tank) vs Dominion **`D-9 IRONCLAD`** (heavy siege tank), each with distinct vitals, mobility, cannon ballistics, coax suppression, HUD chassis callouts, and procedural 3D visual attachments.
2. **Three Starfighter Classes** (`FighterClass::{Interceptor, Striker, Bomber}`) layered beneath **Faction Flight Doctrine Modifiers** (Vanguard superior shields & regen vs Dominion superior speed, turn rate & laser cadence).
3. **Twin Proton Torpedo Salvo** (`ProjectileKind::ProtonTorpedo`) for the heavy `Bomber`, dealing **`2.0x` anti-armor damage** against Capital Cruiser Subsystems, Exterior Auto-Turrets, and Hover Tanks, with calibrated slower homing (`0.95 rad/s`).
4. **Smart Pad, Hangar & AI Squadron Spawning**, class-aware `[E]` boarding prompts, and `[X]` lock target telemetry.

---

## 2. Hard Guardrails
- **Curated crates only** — zero new Cargo dependencies.
- **Zero raw `objc_msgSend`** and **zero `core::num::flt2dec`** symbols.
- **Pure uppercase ASCII HUD** (`32..=95`).
- **Zero new Metal shaders** and **zero new `MeshId` variants** — all faction tank and fighter class silhouettes are composed procedurally from existing `MeshId::{Cube, Cylinder, Cone, BlasterBolt, ExplosionSphere}` primitives.
- **Zero per-frame hot-loop heap allocations** — all specs live in `const` lookup tables in `src/sim/vehicle_specs.rs`.
- **Release binary strictly `<= 860 KiB`** (`880640` bytes CI budget).

---

## 3. Asymmetric Hover Tanks (`FactionTankSpec`)

Keyed permanently on `tank.chassis_faction` so hijacked vehicles preserve their real physical hull identity, stats, ordnance, and visual silhouette.

| Stat | Vanguard `M-4 VALKYRIE` | Dominion `D-9 IRONCLAD` |
|---|---|---|
| Role | Shielded Interceptor Tank | Heavy Siege Tank |
| `max_health` | `400.0` | `620.0` |
| `max_shield` | `260.0` | `110.0` |
| `shield_regen_rate` | `28.0 /s` | `14.0 /s` |
| `shield_regen_delay` | `3.2 s` | `4.2 s` |
| `speed_mul` | `1.15x` | `0.85x` |
| `turn_rate_mul` | `1.14x` | `0.88x` |
| `turret_slew_mul` | `1.18x` | `0.90x` |
| Primary Cannon | Precision Cannon (`85 dmg`, `6.0 m` splash, `1.00 s` CD, `325 m/s`) | Heavy Siege Cannon (`122 dmg`, `9.2 m` splash, `1.28 s` CD, `260 m/s`) |
| Coaxial Blasters | `17 dmg`, `0.145 s` CD | Punchy suppression (`22 dmg`, `0.13 s` CD, heavier bolt scale) |

### Procedural Visual Identity (`emit_tank_class_attachments`)
- **`M-4 VALKYRIE`**:
  - Sleeker hull proportion (`[0.95, 0.94, 1.05]`).
  - Twin swept cyan-trimmed forward repulsor fins.
  - Elongated precision rail-style barrel shroud with cyan emissive rail slit.
  - Twin side hover stabilizer nacelles with cyan ventral trim.
  - Glowing cyan 8-segment shield projector halo ring above the turret deck.
- **`D-9 IRONCLAD`**:
  - Wider hulking armored hull proportion (`[1.12, 1.08, 0.98]`).
  - Wide beveled dark-crimson armored glacis cheek plates.
  - Chunky twin siege barrel sleeves with reinforced collar rings.
  - Dorsal reactive armor bricks across turret roof and rear engine deck.
  - Glowing ember-red heat vent strips along flanks and stern deck.

---

## 4. Starfighter Classes (`FighterClass`) & Faction Flight Doctrine

### 4.1 Class Base Envelopes (`FighterClassSpec`)

| Stat | `Interceptor` | `Striker` (Baseline) | `Bomber` |
|---|---|---|---|
| Tactical Bias | Agile Dogfighter (Dominion bias) | Balanced Multi-Role (Vanguard bias) | Heavy Anti-Cruiser / Anti-Tank |
| `max_health` | `175.0` | `220.0` | `310.0` |
| `max_shield` (base) | `75.0` | `120.0` | `165.0` |
| `speed_mul` | `1.15x` | `1.00x` | `0.84x` |
| `turn_mul` | `1.18x` | `1.00x` | `0.78x` |
| `boost_drain_mul` | `0.82x` | `1.00x` | `1.15x` |
| Primary Lasers | Rapid twin (`0.088 s` CD, `16 dmg/bolt`, `780 m/s`) | Balanced wingtip (`0.13 s` CD, `34 dmg/bolt`, `640 m/s`) | Heavy cannons (`0.22 s` CD, `28 dmg/bolt`, `580 m/s`) |
| Secondary (`[Q]`/`RMB`) | `1x` Concussion Missile (`120 dmg`, `14 m` splash, `2.1 s` CD) | `1x` Concussion Missile (`180 dmg`, `16 m` splash, `3.0 s` CD) | **`2x` Proton Torpedo Salvo** (`190 dmg` base ea, `14 m` splash, `4.2 s` CD, `245 m/s`) |
| Anti-Armor Multiplier | `1.35x` (missile) | `1.35x` (missile) | **`2.0x` vs Cruiser Subsystems, Exterior Auto-Turrets & Hover Tanks** |
| Homing Turn Rate | `1.45 rad/s` | `1.45 rad/s` | `0.95 rad/s` (slower calibrated tracking) |
| Chassis Scale `(W, H, L)` | `(0.90, 0.92, 1.06)` | `(1.00, 1.00, 1.00)` | `(1.18, 1.10, 1.04)` |

### 4.2 Faction Flight Doctrine Modifiers (`FactionFlightMod`, keyed on `chassis_faction`)
Applied multiplicatively atop `FighterClassSpec`:
- **Vanguard**: `shield_mul = 1.20`, `shield_regen_rate = 28.0 /s`, `speed_mul = 1.00`, `turn_mul = 1.00`, `laser_cd_mul = 1.00`.
- **Dominion**: `shield_mul = 0.82`, `shield_regen_rate = 17.0 /s`, `speed_mul = 1.09`, `turn_mul = 1.10`, `laser_cd_mul = 0.91`.
- **Neutral** (fallback): `shield_mul = 1.00`, `shield_regen_rate = 22.0 /s`, `speed_mul = 1.00`, `turn_mul = 1.00`, `laser_cd_mul = 1.00`.

### 4.3 Chassis Callouts & Boarding Prompts
- Vanguard: `A-WING INTERCEPTOR`, `V-WING STRIKER`, `ARC BOMBER`
- Dominion: `D-TIE INTERCEPTOR`, `D-TIE STRIKER`, `D-TIE BOMBER`
- Boarding prompts preserve clean action prefixes:
  - `[E] BOARD INTERCEPTOR` / `[E] BOARD STRIKER` / `[E] BOARD BOMBER`
  - `[E] HIJACK ENEMY INTERCEPTOR` / `[E] HIJACK ENEMY STRIKER` / `[E] HIJACK ENEMY BOMBER`
  - `[E] TAKE COMMAND OF INTERCEPTOR` / `STRIKER` / `BOMBER`
  - `[E] TRANSFER TO INTERCEPTOR` / `STRIKER` / `BOMBER`

### 4.4 Visual Silhouette Distinction (`emit_fighter_class_attachments`)
- **`Interceptor`**: sleeker razor width (`0.90x`) + twin forward wingtip accelerator spikes with glowing plasma needles.
- **`Striker`**: standard iconic fighter mesh (`1.00x`).
- **`Bomber`**: wide heavy chassis (`1.18x`) + twin underwing armored torpedo ordnance pods with glowing amber-cyan warhead tips.

---

## 5. Smart Pad, Hangar & AI Spawning
- **Ground Landing Pads**: per-faction deterministic distribution — primary pad spawns `Striker`; flanking pads spawn `Bomber` (Vanguard 2nd) / `Interceptor` (Dominion 2nd) and the remaining class on the 3rd pad so every class is accessible on both sides.
- **Indoor Base Launch Hangar Bays**: first bay per faction spawns `Striker`, alternating subsequent bays between `Bomber` (Vanguard) and `Interceptor` (Dominion).
- **Capital Cruiser Hangars**: Vanguard `VCS RESOLUTE` stages a `Bomber` for anti-cruiser sorties; Dominion `IDS SOVEREIGN` stages an `Interceptor` for rapid defense scrambles.
- **AI Starfighter Squadrons** (6 per faction):
  - `OrbitalDogfight` -> `Interceptor`
  - `CruiserAssault` -> `Bomber` (fires `ProtonTorpedo` salvos against enemy cruisers!)
  - `GroundStrafe` -> mix of `Bomber` & `Striker` escort.
- AI fighters keep their spawned `FighterClass` hull consistent while alive so aircraft silhouettes never morph mid-flight.

---

## 6. HUD Integration
- **Bottom-right Vehicle HUD Card**: displays chassis name (`M-4 VALKYRIE` / `D-9 IRONCLAD` or `V-WING STRIKER` / `D-TIE INTERCEPTOR` / `ARC BOMBER`, etc.) via `hud.weapon_name`, and active ordnance label (`PRECISION CANNON` / `SIEGE CANNON` / `PROTON TORPEDO` / `CONCUSSION MISSILE`) via `hud.secondary_name`.
- **Target Telemetry Card (`[X]` lock & infantry aim)**: reports exact chassis callout keyed on `chassis_faction` so even hijacked enemy vehicles report their true hull designation.

---

## 7. Acceptance Criteria & Verification
1. Unit tests verify exact `M-4 VALKYRIE` vs `D-9 IRONCLAD` vitals, speed/turn/slew asymmetry, and cannon damage/splash/speed/cooldown deltas.
2. Unit tests verify `Interceptor` vs `Striker` vs `Bomber` flight envelopes combined with Vanguard shield vs Dominion speed/turn/laser faction modifiers.
3. Unit tests verify `Bomber` Twin Proton Torpedo Salvo launches 2 `ProtonTorpedo` projectiles and applies **`2.0x` damage** against Capital Cruiser Subsystems, Exterior Auto-Turrets, and Hover Tanks (both direct and splash).
4. Unit tests verify distinct procedural attachments emit cleanly with zero NaN and valid positive scale for both tank chassis and `Bomber` / `Interceptor` fighters.
5. `1920x1080` Metal PNG visual verification of:
   - `tanks_faction_compare.png` (side-by-side Vanguard `M-4 VALKYRIE` vs Dominion `D-9 IRONCLAD`)
   - `bomber_proton_torpedo.png` (heavy `Bomber` launching glowing Twin Proton Torpedoes alongside `Interceptor` fighters)
6. CI checks pass: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` (`<= 860 KiB`, `0` `flt2dec`), `0` `objc_msgSend`, pure uppercase ASCII HUD (`32..=95`).
