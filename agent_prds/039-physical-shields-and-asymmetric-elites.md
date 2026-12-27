# PRD 039: Directional Forearm Riot Shields, Deployable Team Dome Shields & Asymmetric Faction Elite Classes

## Status
In Progress (`feat/physical-shields-and-elite-classes`)

## Goals
1. Introduce **two physically simulated, counterplay-rich shield mechanics** without adding any new Metal shaders or pipelines:
   - **Directional Forearm Riot / Ballistic Shield** carried by `Heavy`, Cruiser Marine Defenders, and the new Vanguard `AEGIS WARDEN` elite class.
   - **Deployable Team Dome Shield** bubble deployed on `[Q]`/`[G]`/`[RB]` by `AEGIS WARDEN` (player and AI).
2. Expand the class roster with **asymmetric faction-swapped elite slots**:
   - Slot **`[5]` (`400 PTS`)**: `InfantryClass::Jet` — Vanguard **`JET COMMANDO`** vs Dominion **`SIEGE JET`**.
   - Slot **`[6]` (`750 PTS`)**: Vanguard **`AEGIS WARDEN`** (`InfantryClass::Aegis`) vs Dominion **`SHADOW INFILTRATOR`** (`InfantryClass::Infiltrator`), while keeping `InfantryClass::Infiltrator` completely intact for backward compatibility with PRD 021 & PRD 033 tests.
3. Keep shared-file merge surface minimal by encapsulating shield mechanics, angular hit checks, dome interception, faction slot mapping, and zero-shader visual emitters in `src/sim/shields.rs`.

## Mechanics

### 1. Directional Forearm Riot / Ballistic Shield
| Carrier | Max Integrity | Regen Delay | Regen Rate |
|---|---:|---:|---:|
| `Heavy` (both factions) | `180 HP` | `3.5 s` (+EMP stall) | `34 HP/s` |
| Cruiser Marine Defender | `160 HP` | `3.5 s` (+EMP stall) | `34 HP/s` |
| `Aegis` (`AEGIS WARDEN`) | `240 HP` | `3.5 s` (+EMP stall) | `34 HP/s` |

- **Active state**: Automatically raised while alive, on foot (`!in_vehicle()`), NOT sprinting, NOT mid-dodge-roll (`dodge_timer <= 0.0`), and `riot_shield_hp > 0.0`.
- **Block cone**: Horizontal angle between incoming projectile origin (`-velocity`) and trooper `aim_dir`:
  - Hip stance: **`±58°`**.
  - ADS doorway breach stance (`Z` / `Alt` / `RMB` / `LT`): **`±72°`**.
- **Feedback on block**: `0` HP/SHD damage to trooper, riot shield spark burst, brief shield flash, directional threat arc without red HP damage flash, and pitch-varied `SoundEvent::ShieldHit` ricochet.

### 2. Deployable Team Dome Shield (`DomeShield`)
- Stored in `world.dome_shields: Vec<DomeShield>`.
- Stats: radius **`5.2 m`**, health **`380.0 HP`**, TTL **`11.0 s`**, max **`1` active dome per unit** (re-deploying replaces the previous dome owned by the same `owner_id`).
- **Smart interception**:
  - Enemy projectiles crossing from **outside** (`dist_prev >= radius`) into the dome (`dist_next < radius` or swept chord hit) strike the bubble shell directly, flashing the shell and triggering `SoundEvent::ShieldHit`.
  - **Friendly projectiles** fired from inside pass cleanly **out** (and through).
  - **Infantry** of both factions can walk freely **through** the dome shell, encouraging aggressive CQC pushes inside enemy bubbles.
  - Enemy projectiles originating already **inside** the bubble fight normally inside CQC.
- **Destruction / expiry**: Shatters at `0 HP` with a collapse surge explosion and awards **`+60 DOME SHATTERED`** when broken by the player; expires cleanly after `11.0 s`.

### 3. Counterplay Matrix
| Threat | vs Riot Shield | vs Dome Shield |
|---|---|---|
| Standard blaster / SMG / shotgun / direct bolt inside cone | Absorbed (`1.0x` drain) | Blocked outside->inside (`1.0x` drain) |
| Flanking / rear fire (`> 58°` hip / `> 72°` ADS) | **Bypasses completely** | Blocked if outside->inside; push inside to bypass |
| Area splash (Thermal Frag, Plasma Mortar splash, Rockets) | **Bypasses riot shield** | Detonates outside shell if caught on entry |
| EMP / Ion (`EmpRocket`, `ION DISRUPTOR SMG`, `emp_stall_sec > 0`) | **`1.6x` integrity drain** + EMP regen stall | **`1.6x` health drain** |
| Charged Rail Rifle (`FLAG_CHARGED`) | **Pierces straight through** | Intercepted by dome shell |
| Sprint / Dodge roll | Lowers shield cleanly | N/A |

### 4. Asymmetric Faction Elite Classes
- Slots `[1]..[4]` remain identical for both factions (`Trooper`, `Heavy`, `Marksman`, `Engineer`).
- Slot **`[5]` (`400 PTS`)**: `InfantryClass::Jet`
  - Vanguard: **`JET COMMANDO`** — balanced precision jet dash (`16.0 + 16.0 * sin`) and standard EMP Micro-Rocket splash (`1.0x`).
  - Dominion: **`SIEGE JET`** — faster lateral dash burst (`19.5 + 20.5 * sin`) and heavier EMP Micro-Rocket splash (`1.25x`).
- Slot **`[6]` (`750 PTS`)**:
  - Vanguard: **`AEGIS WARDEN`** (`InfantryClass::Aegis`, `135 HP / 90 SHD`, `11.4 m/s`, `240 HP` Riot Shield, `[Q]`/`[G]`/`[RB]` **`DOME SHIELD`**).
    - Primary A (`WEAPON_SPECS[12]`): **`AEGIS CARBINE`** (accurate burst-free automatic rifle, `shield_mul: 1.15`).
    - Primary B (`WEAPON_SPECS[13]`): **`BREACHER SHOT`** (7-pellet CQC scattergun, `armor_mul: 1.15`).
  - Dominion: **`SHADOW INFILTRATOR`** (`InfantryClass::Infiltrator`, `95 HP / 45 SHD`, `13.8 m/s`, `[Q]`/`[G]`/`[RB]` **`OPTICAL CAMO`**).
- `class_for_slot(faction, slot)` drives hotkeys `[1]..[6]`, Respawn `2x3` cards, scroll-cycling, CP switching, and AI bonus-class escalation.
- `InfantryClass::slot_index()` maps both `Infiltrator` and `Aegis` to index `5`, keeping `class_mastery: [u32; 6]` and `class_weapon_variants: [WeaponVariant; 6]` compact and compatible.

### 5. AI Shield Usage
- AI `Heavy`, Marine Defenders, and `Aegis` troopers automatically regenerate riot shields after `3.5 s`.
- Escalated AI bonus squads field `Jet` & `Aegis` for Vanguard, and `Jet` & `Infiltrator` for Dominion.
- AI `Aegis` troopers deploy a `DomeShield` automatically when grounded and off cooldown under any of:
  1. Contesting a Command Post (`cp.contested && dist < 24 m`),
  2. Guarding a Cruiser interior (`cruiser_home.is_some()`), or
  3. Damaged under fire (`health < 0.85 * max_health`).

### 6. Zero-Shader 3D Visuals & Pure ASCII HUD
- **Riot Shield**: Existing `MeshId::Cube` frames/plates in `opaque` + `additive` passes anchored to `aim_rot` (Vanguard: sleek armored frame + translucent glowing cyan energy plate flashing white-cyan; Dominion: rugged dark-charcoal armored plate + corner spikes + crimson edge bars flashing amber-red). Expands/centers slightly while ADS; hides cleanly when broken, sprinting, or rolling.
- **Dome Shield**: Existing `MeshId::ExplosionSphere` (`additive`, edge alpha `0.16..0.24`, faction tint flaring amber-red on hit/low HP) plus `MeshId::Cylinder` floor emitter pedestal and glowing emitter node.
- **HUD**: Pure uppercase ASCII (`32..=95`) `R-SHD` integrity bar when carrying a riot shield and `DOME` active gauge bar while the player's dome shield is active, plus faction-aware elite card/footer labels.

## Acceptance Criteria
- [ ] Riot shield blocks frontal `±58°` (hip) and `±72°` (ADS) direct hits with `0` HP/SHD damage; flanks (`> 72°`) and splash bypass; EMP/Ion deals `1.6x` drain; Charged Rail (`FLAG_CHARGED`) pierces straight through; sprint/roll lowers shield; breaks at `0 HP` and regenerates after `3.5 s`.
- [ ] Dome shield intercepts enemy outside->inside shots (with EMP `1.6x` drain), lets friendly shots pass out, lets infantry walk through freely, shatters at `0 HP` (`+60 DOME SHATTERED`), replaces prior dome owned by same unit, and expires after `11.0 s`.
- [ ] `class_for_slot(Vanguard, 5) == Aegis`, `class_for_slot(Dominion, 5) == Infiltrator`, `JET COMMANDO` vs `SIEGE JET` labels/tuning work, and existing `Infiltrator` tests pass untouched.
- [ ] AI `Aegis` deploys a dome shield on a contested CP.
- [ ] `1920x1080` Metal screenshots captured & inspected: `riot_shield_breach.png` and `dome_shield_cp.png`.
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` all pass with `0` `objc_msgSend`, `0` `flt2dec`, pure uppercase ASCII `32..=95`, and CI `build-and-test` GREEN.
