# PRD 016: Boardable & Drivable Hover Tanks

## 1. Objective

Deliver seamless Battlefront-style ground armor gameplay in **ORBITAL FRONT** so the player can board friendly parked Hover Tanks, hijack empty enemy Hover Tanks (preserving the Dominion hull chassis), assume command of nearby allied AI Hover Tanks, drive with smooth terrain-hugging repulsor physics, aim an independent trackpad/mouse plasma turret with dual weapons, capture Command Posts from inside armor, and disembark at any time—while keeping zero external crate dependencies and staying well below the `550 KiB` release binary budget.

---

## 2. World Staging & Entity Contracts

### 2.1 Four-Tank Ground Staging (`World::populate_initial_units`)
Every seeded battlefield stages **4 Hover Tanks** (`2` per faction):
- **2 Patrolling AI Hover Tanks** (`PilotKind::Ai`, `home_cp: None`): 1 Vanguard and 1 Dominion patrolling seeded central thoroughfare `tank_lanes`.
- **2 Parked Home-Base Hover Tanks** (`PilotKind::Parked`, `home_cp: Some(0)` / `Some(4)`): 1 Vanguard tank staged cleanly on the `CP0 -> CP2` corridor shoulder and 1 Dominion tank staged symmetrically on the `CP4 -> CP2` corridor shoulder, verified clear of all fortifications, landing pads, and CP plinths.

### 2.2 Entity State (`src/world/entities.rs`)
- `HoverTank` tracks `pilot: PilotKind`, `chassis_faction: Faction`, `home_cp: Option<usize>`, `turret_yaw`, `turret_pitch`, `slope_pitch`, `slope_roll`, `coax_cooldown`, `weapon_heat`, `overheated`, `boost`, `boosting`, `recoil_timer`, and `muzzle_flash_timer`, constructed via `HoverTank::new_parked` and `HoverTank::new_ai`.
- `Trooper` adds `pub in_tank_id: Option<u32>`, strictly mutually exclusive with `in_ship_id`.

---

## 3. Boarding, Hijacking, Disembark & Respawn Lifecycle

### 3.1 Boarding & Closest-Vehicle Arbitration (`World::find_tank_boarding_candidate`)
Evaluated on foot (`player.alive && !player.in_vehicle()`):

| Priority | Eligibility | Prompt | Behavior on `[E]` |
|---|---|---|---|
| **1 — Parked Tank (`<= 14 m`)** | Nearest alive `PilotKind::Parked` Hover Tank within `14 m` | Friendly/Neutral: `"[E] BOARD HOVER TANK"`<br>Enemy: `"[E] HIJACK ENEMY HOVER TANK"` | Enters tank. Enemy hijack flips `tank.faction = player.faction` while preserving `tank.chassis_faction`, awards **`+75 TANK HIJACKED`** score popup, and logs a kill-feed entry. |
| **2 — Allied AI Tank (`<= 18 m`)** | Nearest alive `PilotKind::Ai` tank with `tank.faction == player.faction` within `18 m` | `"[E] TAKE COMMAND OF HOVER TANK"` | Seamless live takeover (`tank.pilot = PilotKind::Player`). |

- **Hard Safety Invariant**: Strictly **NEVER** board an occupied (`PilotKind::Ai`) enemy Hover Tank.
- **Closest-Vehicle Arbitration**: When both a boardable Starfighter and a boardable Hover Tank are in range, the physically closer vehicle wins (remote pad/hangar starfighter transfers defer to any nearby boardable Hover Tank).

### 3.2 Disembark & Respawn
- Pressing `E` while driving places the player safely beside the tank (`right_flat * 5.4 m`, fallback left side if blocked, resolved through `resolve_structure_collision` + `ground_support_y`) and sets `tank.pilot = PilotKind::Parked`, preserving `faction` and `chassis_faction`.
- **Destruction while player inside**: transitions player cleanly into `GamePhase::Respawn` and releases the tank to its respawn pool.
- **Former-AI Tank (`home_cp.is_none()`)**: upon destruction returns to `PilotKind::Ai` with original `chassis_faction` and respawns on its AI patrol lane.
- **Home-Parked Tank (`home_cp.is_some()`)**: upon destruction respawns cleanly parked at its home CP shoulder restoring original `faction` and `chassis_faction`.

---

## 4. Repulsor Physics, Weapons, Combined Arms & HUD

### 4.1 Hover-Drive & Independent Turret (`src/sim/tank.rs`)
- **Movement**: `W`/`S` forward/reverse glide (max `28 m/s`, `Shift` repulsor boost up to `42 m/s` draining/recharging `tank.boost`), `A`/`D` lateral hover-strafe (`19 m/s`), hull yaw gently tracking movement/aim, terrain-hugging hover height (`ground_support_y + 1.45 m`), damped terrain slope pitch/roll tilt + hover bob, and `resolve_structure_collision(pos, 3.8, 3.2)` sliding.
- **Turret & Camera**: Mouse / MacBook Trackpad / Arrow keys / `I J K L` steer `turret_yaw` and `turret_pitch` (`-0.22..+0.48 rad`) with live `[`/`]` sensitivity scaling and gentle trackpad aim-assist. Smooth 3rd-person over-turret chase camera (`V` toggles 1st-person gunner sight) with boost FOV pull and cannon recoil kick.

### 4.2 Trackpad-Friendly Dual Weapons
- **Primary (`F` / LMB)**: Heavy Plasma Cannon (`95 dmg`, `7.5 m` splash, `1.15 s` reload, `285 m/s`, `1.5x` anti-armor multiplier vs Hover Tanks, recoil kick, glowing muzzle flash, `SoundEvent::HeavyFire`).
- **Secondary (`Q` / `G` / RMB)**: Twin Rapid Anti-Infantry Coaxial Blasters (`18 dmg x 2` bolts every `0.15 s`, `270 m/s`, shared `weapon_heat` / overheat cooldown, `SoundEvent::BlasterFire`).

### 4.3 Combined-Arms & Visuals / HUD
- **Command Post Capture**: A player driving a Hover Tank inside `r <= 28 m` captures and contests Command Posts (`step_conquest` & `compute_active_capture`).
- **Engineer Perk**: `InfantryClass::Engineer` passively auto-repairs **`+12 HP/s`** hull while driving a Hover Tank.
- **Damage Feedback & AI**: Hits/splash on a player-driven tank trigger `on_player_damaged` (damage flash, directional arc, shield cue). `AiController::tick_hover_tanks` strictly pilots `PilotKind::Ai` tanks only; opposing AI infantry and tanks engage player-driven tanks normally.
- **Visuals & HUD**: Hull and articulated turret render with `chassis_faction` armor tint, live `turret_yaw`/`turret_pitch`, recoiling cannon barrel, muzzle flash flare, and faction-colored repulsor glow. `HudState::in_tank` enables the `"HOVER TANK"` status card (`2.0x` HP headline, Shield bar, Coax `WPN` heat, `BST` boost, `[F/LMB] CANNON RDY`/cooldown, `[F] CANNON  [Q] COAX  [E] EXIT`) and armor bracket reticle with HOSTILE RED / ALLY TEAL IFF snapping and right-reticle Coax heat + Cannon reload arcs.

---

## 5. Verification Matrix

| Area | Verification |
|---|---|
| Boarding & Hijack | Parked friendly board (`<= 14 m`), empty enemy hijack (preserves `chassis_faction`, `+75 TANK HIJACKED` popup & feed), allied AI command (`<= 18 m`), occupied enemy AI strict rejection, closest-vehicle arbitration vs starfighters |
| Drive & Weapons | WASD + Shift boost hover physics, structure collision sliding, Heavy Plasma Cannon (`1.5x` anti-armor) + Twin Coax heat/overheat |
| Combined Arms | CP capture/contest inside tank, Engineer `+12 HP/s` auto-repair, damage feedback & death -> Respawn, disembark & former-AI/home-parked respawn lifecycle |
| Visual & CI Gates | Dedicated 1280x720 Metal Hover Tank driving PNG + 7-shot capture tour, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, stripped release binary `<= 545 KiB` |
