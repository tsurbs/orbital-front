# PRD 041: Live Capital Ship Dynamics

## 1. Summary & Player Problem
Following exterior auto-turret defenses (PRD 037) and walkable cruiser interiors with sabotageable subsystem cores (PRD 024), both orbital flagships (`VCS RESOLUTE` and `IDS SOVEREIGN`) still shared identical stat blocks, lacked true asymmetric *Battlefront II*-style flagship identities, stopped short of dramatic subsystem-driven visual/tactical failure states, never scrambled hangar interceptors to defend themselves, and only triggered cruiser cripple shock when all four subsystems fell rather than when hull HP reached `0.0`.

**PRD 041** turns orbital space into a living flagship battleground via a dedicated **`src/sim/cruiser_ops.rs`** module:
1. Asymmetric `VCS RESOLUTE` (Shield Bastion) vs `IDS SOVEREIGN` (Broadside Dreadnought) flagship profiles.
2. Live cross-space heavy turbolaser broadside duels using real dodgeable projectiles.
3. Dynamic subsystem failure states for `ShieldGenerator`, `Engines`, `Bridge`, and `Turrets`.
4. Hangar defense interceptor scrambles launching out of the open Starboard (`+X`) hangar bay.
5. One-shot `-45` ticket shock, `+500` contributor score, and multi-stage chain breakup explosions on cruiser cripple.

---

## 2. Hard Guardrails
- **Zero new Cargo dependencies**: curated crates only.
- **Zero raw `objc_msgSend`** and **zero `core::num::flt2dec`** symbols.
- **Pure uppercase ASCII HUD** (`32..=95`).
- **Zero new Metal shaders** and **zero new `MeshId` variants** — engine plumes, dimming shutters, surge flashes, and red alert lighting reuse existing procedural primitives.
- **Zero per-frame hot-loop heap allocations** in `cruiser_ops.rs`.
- **Stripped release binary strictly `<= 860 KiB`**.

---

## 3. Asymmetric Flagship Profiles
Both cruisers retain exactly **10 exterior auto-turrets** mounted on verified outer-hull hardpoints with zero hangar corridor obstruction, and 4 walkable internal subsystem cores:

| Attribute | `VCS RESOLUTE` (Vanguard Shield Bastion) | `IDS SOVEREIGN` (Dominion Broadside Dreadnought) |
|---|---|---|
| `max_shield` | `1100.0` | `650.0` |
| `shield_regen_rate` | `52.0 / s` (while `ShieldGen` alive) | `28.0 / s` (while `ShieldGen` alive) |
| `max_hull` | `1850.0` | `2450.0` |
| Turret loadout (10) | `6` Point-Defense + `4` Heavy Turbolaser | `7` Heavy Turbolaser + `3` Point-Defense |
| Broadside cadence | `4.8 s` (`2` Heavy Turbolasers) | `3.8 s` (`3` Heavy Turbolasers) |
| `ShieldGenerator` HP | `840.0` | `700.0` |
| `Bridge` HP | `760.0` | `900.0` |
| `Engines` HP | `720.0` | `860.0` |
| `Turrets` HP | `650.0` | `650.0` |

- `VCS RESOLUTE` turret assignment: Heavy `[0, 1, 2, 3]`, Point-Defense `[4, 5, 6, 7, 8, 9]`.
- `IDS SOVEREIGN` turret assignment: Heavy `[0, 1, 2, 3, 4, 5, 6]`, Point-Defense `[7, 8, 9]`.

---

## 4. Live Cross-Space Broadside Duels
- Active while both cruisers are alive (`hull > 0.0`) and within `BROADSIDES_RANGE` (`1600.0 m`).
- Each ship periodically fires multi-bolt **Heavy Turbolaser** salvos from alternating outer-hull flank batteries toward the opposing cruiser (`3` bolts every `3.8 s` for Dominion; `2` bolts every `4.8 s` for Vanguard).
- Losing `SubsystemKind::Turrets` slows broadside cadence by `4.0x` and trims volley size to `1` degraded shot (preserving PRD 024/037 synergy).
- Bolts are real `ProjectileKind::Turbolaser` projectiles (`520.0 m/s`, `22.0` damage, `12.0 m` splash, `3.2 s` TTL): players can weave through active salvos in flight, impacts trigger vivid faction shield ripple flashes (or chip real hull HP once `ShieldGenerator` collapses), and firing ceases permanently once either ship is crippled.
- Attenuated spatial heavy-turbolaser rumble (`SoundEvent::HeavyFire`, `pitch_mul = 0.52`) plays when the listener is near orbital space (`y > 1600 m`) or inside a cruiser.

---

## 5. Dynamic Subsystem Failure States
1. **`ShieldGenerator` Destroyed**:
   - Outer translucent shield dome immediately collapses with a surge explosion flash (`shield_flash = 0.65`, multi-sphere faction burst).
   - `shield` zeroes and stays `0.0` permanently unless repaired inside by a friendly Engineer while the cruiser is not crippled.
   - Emits `CombatAlert`: `VCS RESOLUTE SHIELDS COLLAPSED` / `IDS SOVEREIGN SHIELDS COLLAPSED`.
2. **`Engines` Destroyed**:
   - Aft main ion engine plumes visibly dim/flicker off via dark shutter caps over the 5 main engine bells plus periodic sparking stern smoke/fireballs.
   - Cruiser rolls smoothly around its longitudinal local `Z` axis toward a damaged **`0.105 rad` (`~6.0 deg`) list tilt** (`rotation = (base_rotation * Quat::from_rotation_z(list_angle)).normalize()`).
   - `hangar_deck_world_y`, `interior_deck_world_y`, and `interior_ceiling_world_y` project onto the exact rotated plane normal so walking, grounding, ceiling clearance, and bulkhead collisions inside a tilted cruiser remain completely airtight.
   - Engineer repair levels `list_angle` back toward `0.0` (unless crippled).
3. **`Bridge` Destroyed**:
   - Exterior auto-turrets and broadside salvos suffer **`+40%` fire-control spread** (`1.40x`).
   - Interior corridor strips, doorway beacons, cover trim, and point lights switch into dramatic **flickering red emergency alert lighting**.
   - Emits `CombatAlert`: `VCS RESOLUTE BRIDGE DESTROYED // FCS DEGRADED` / `IDS SOVEREIGN BRIDGE DESTROYED // FCS DEGRADED`.
4. **`Turrets` Destroyed**:
   - All 10 exterior auto-turrets power down cleanly (preserving PRD 037 behavior and `TURRETS OFFLINE` alert).

---

## 6. Hangar Defense Interceptor Scrambles & `-45` Ticket Shock

### 6.1 Hangar Scramble Waves
- When a living cruiser's `scramble_cooldown <= 0.0` (starts at `4.0 s` grace, resets to `28.0 s` after scramble) AND either:
  - an enemy airborne `Starfighter` approaches within **`520.0 m`**, OR
  - an enemy trooper boards its interior (`on_cruiser_hangar == Some(ci)`),
- If active living AI defenders of that cruiser's faction are below cap (`SCRAMBLE_ACTIVE_CAP = 8`), launch up to **`2` AI defense fighters** straight OUT of the wide-open Starboard (`+X`) hangar bay mouth (`local_pos = (36.0, -4.0, 14.0/30.0)`, `exit_dir = ship.rotation.right()`, `speed = 165.0 m/s`), reusing dead AI slots first to keep entity memory bounded.
- When triggered by the player (player fighter `< 520 m` or player boarded inside enemy cruiser), emit `CombatAlert`: `ENEMY INTERCEPTORS SCRAMBLED`.

### 6.2 `-45` Ticket Shock on Cruiser Cripple
- Handled authoritatively once when `ship.hull <= 0.0 && !ship.destroyed_notified` (whether reached via hull bombardment or destroying all 4 subsystems):
  - Deducts **`45` tickets** from the crippled cruiser's faction (clamped `>= 0`, tipping straight to Victory/Defeat if `< 45` remain).
  - Awards **`+500` player score** (`CRUISER CRIPPLED`) if `ship.player_contributed` is true.
  - Emits `CombatAlert`: `IDS SOVEREIGN CRIPPLED // -45 TICKETS` / `VCS RESOLUTE CRIPPLED // -45 TICKETS` and matching kill-feed entry.
  - Starts a **`6.5 s` multi-stage chain explosion sequence** (`hull_breakup_timer`) marching across bow, midship, dorsal bridge, and stern with warning explosion audio cues.
  - All turrets, broadsides, and hangar scrambles cease permanently, and Engineer repair never clears `destroyed_notified` on a crippled hulk.

---

## 7. Verification Criteria
1. Asymmetric `VCS RESOLUTE` (`1100 SHD / 52/s / 1850 HULL / 840 ShieldGen / 4 Heavy + 6 PD`) vs `IDS SOVEREIGN` (`650 SHD / 28/s / 2450 HULL / 900 Bridge / 860 Engines / 7 Heavy + 3 PD`).
2. Cross-space broadside duel spawns real projectiles between cruisers, triggers shield flashes or hull damage when shields collapse, degrades cadence when `Turrets` fall, and ceases permanently when either ship is crippled.
3. `Engines` destruction dims plumes, emits stern fireballs, smoothly tilts `list_angle` toward `0.105 rad`, and keeps walking inside the tilted damaged cruiser deck completely airtight.
4. `Bridge` destruction applies `+40%` spread multiplier to exterior turrets and broadsides, shifts interior light color to flickering emergency red, and fires the `BRIDGE DESTROYED // FCS DEGRADED` alert.
5. Hangar scramble launches `2` defending AI fighters straight out the open `+X` hangar bay when an enemy breaches `< 520 m` or boards inside.
6. Crippling `IDS SOVEREIGN` (`hull -> 0`) triggers exactly once, deducts `45` Dominion tickets, runs breakup chain explosions, awards `+500` contributor score, and halts turrets/broadsides/scrambles permanently.
7. High-res `1920x1080` Metal captures inspected visually: `cruiser_broadside_duel.png` and `cruiser_bridge_red_alert.png`.
