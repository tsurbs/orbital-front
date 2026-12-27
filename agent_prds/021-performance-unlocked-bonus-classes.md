# PRD 021: Performance-Unlocked Bonus Classes (`Jet` `[5]` & `Infiltrator` `[6]`)

## 1. Overview & Goals

Classic Battlefront rewards battlefield momentum with elite specialist classes that unlock mid-match once a player proves their impact through kills, objective captures, vehicle takedowns, hijacks, and orbital strikes.

This PRD introduces two performance-unlocked infantry classes—**`Jet` (`[5]`, `400 PTS`)** and **`Infiltrator` (`[6]`, `750 PTS`)**—alongside a unified match-score economy, symmetric mid-match AI escalation, zero-shader optical camo rendering, and an upgraded `2×3` six-class Redeployment screen and tactical HUD.

All additions strictly preserve zero external crate dependencies, zero `core::num::flt2dec` formatting symbols, pure uppercase ASCII (`32..=95`) HUD text, zero per-frame hot-loop heap allocations, and the `640 KiB` CI release binary budget.

---

## 2. Unlock Economy & Match Score Progression

### 2.1 Centralized Player Score (`player_score: u32`)
- `Simulation` tracks `player_score: u32`, `unlocked_jet: bool`, and `unlocked_infiltrator: bool`. All three reset cleanly to `0` / `false` on `reset_match` and `rebuild_map`.
- Points accumulate centrally whenever a player `ScorePopup` is emitted:
  - Elimination: `+100`
  - Headshot elimination: `+125`
  - Vehicle hijack (Starfighter / Hover Tank): `+75`
  - Command Post capture: `+150`
  - Starfighter destroyed: `+150`
  - Hover Tank destroyed: `+175`
  - Capital Cruiser subsystem hit: `+25` (throttled identically to popup emission)
  - Capital Cruiser subsystem destroyed: `+250`
  - Capital Cruiser crippled: `+500`

### 2.2 Threshold Transitions & Gating
- Unlock thresholds (`InfantryClass::unlock_threshold`):
  - Base classes (`Trooper`, `Heavy`, `Marksman`, `Engineer`): `0 PTS` (always unlocked).
  - `InfantryClass::Jet` (`[5]`): **`400 PTS`**.
  - `InfantryClass::Infiltrator` (`[6]`): **`750 PTS`**.
- Crossing `400` or `750` fires a one-shot `CombatAlert` (`JET UNLOCKED [5]` / `INFILTRATOR UNLOCKED [6]`) paired with a crisp pitched UI chime (`SoundEvent::CaptureComplete`).
- Class selection gating (`is_class_unlocked`):
  - Direct hotkeys `Num1`–`Num6` (`map_macos_keycode`: ANSI `23 => Key::Num5`, `22 => Key::Num6`): pressing `[5]` or `[6]` while locked rejects the switch and triggers a brief `CombatAlert` (`JET LOCKED // 400 PTS` or `INFILTRATOR LOCKED // 750 PTS`).
  - Two-finger trackpad scroll-cycling at friendly CPs/hangars skips locked bonus classes.
  - Clicking locked bonus cards in `GamePhase::Respawn` is safely ignored.

---

## 3. Bonus Class Kits, Physics & Rendering

### 3.1 `InfantryClass::Jet` (`[5]`, `400 PTS`)
- **Vitals & Mobility**: `115 HP / 55 SHD`, `12.8 m/s` base ground speed.
- **Enhanced Flight Envelope**:
  - `~2.5–3×` sustained air time (`0.30/s` fuel burn vs `0.85/s` base).
  - Higher thrust acceleration (`42.0 m/s²` vs `34.0 m/s²`) and climb cap (`16.0 m/s` vs `12.5 m/s`).
  - Stronger horizontal air control (`10.5` vs `4.8` blend rate) and faster landing recharge (`0.95/s` vs `0.55/s`).
- **Mid-Air Jet-Dash (`C`)**:
  - While airborne (`!grounded`), pressing `C` triggers a horizontal burst dash (`0.30 s`) along movement input (or facing forward if idle), consuming `0.22` jet fuel and `0.25` stamina.
  - Integrated strictly through `src/physics::move_and_slide_infantry` (CCD substepping prevents wall, building, and terrain clipping).
- **Primary — Pulse Carbine**: `25` dmg, `0.115 s` CD, `300 m/s` velocity, low heat (`0.055`), tight mid-air accuracy, `1.4×` headshot multiplier.
- **Secondary (`Q`/`G`, max `4`) — EMP Micro-Rocket (`ProjectileKind::EmpRocket`)**:
  - Fast direct-fire rocket (`235 m/s`), `125` dmg, `8.5 m` splash, `4.0 s` CD.
  - `1.5×` bonus damage against shields (infantry shields & Capital Cruiser shields) and vehicles (Hover Tanks & Starfighters).
- **Visuals**: Distinct sky-cyan / crimson-amber flight armor tint, twin dorsal thruster pack pods, and bolder/wider inverted `MeshId::Cone` exhaust plumes during flight & dash.

### 3.2 `InfantryClass::Infiltrator` (`[6]`, `750 PTS`)
- **Vitals & Mobility**: `95 HP / 45 SHD`, `13.8 m/s` base ground speed (fastest infantry class).
- **Primary — Suppressed Burst Carbine / SMG (`ProjectileKind::SuppressedBolt`)**: `21` dmg, `0.082 s` CD, `290 m/s`, low heat (`0.036`), `1.5×` headshot multiplier.
- **Secondary (`Q`/`G`, max `4`) — Optical Camo (`CLOAK`)**:
  - Activates `6.0 s` stealth (`cloak_timer = 6.0`, `8.0 s` cooldown).
  - Enemy AI troopers, Hover Tanks, and Starfighters ignore cloaked units beyond `8.0 m` (`dist > 8.0`); enemy IFF markers, target readouts, aim-assist, respawn map dots, and radar omit cloaked enemies beyond `8.0 m`.
  - Firing primary weapon, taking damage (`take_damage`), switching class (`apply_class`), or boarding a vehicle immediately ends cloak (`cloak_timer = 0.0`).
  - **Ambush Bonus**: breaking cloak by firing grants a **`1.35×` ambush damage multiplier** on that opening shot.
  - **Zero-Shader Rendering**: while `cloak_timer > 0.0`, the trooper's body, head, limbs, and rifle emit into the existing `additive` pass with a shimmering holographic low-alpha tint (`alpha ~ 0.14–0.22`) and `cast_shadow = false` (zero new Metal pipelines or shaders).
- **Saboteur Passive**:
  - `1.5×` extended `[E]` hijack range on parked enemy Starfighters (`33.0 m` vs `22.0 m`) and parked enemy Hover Tanks (`21.0 m` vs `14.0 m`).
  - `+35%` (`1.35×`) weapon damage vs Hover Tanks and Capital Cruiser Subsystems.
- **Visuals**: Leaner horizontal silhouette (`0.93×`), compact suppressed carbine, and dark stealth-accented armor palette.

---

## 4. AI Integration & Symmetric Escalation (`src/ai/mod.rs`)

- **Cloak Evasion**: AI infantry, Hover Tanks, and Starfighter ground sweeps filter out cloaked enemy troopers at `dist > 8.0 m` while revealing them at close quarters (`<= 8.0 m`).
- **Class Combat Profiles**: Exhaustive `Jet` and `Infiltrator` arms for engagement range, ideal combat spacing, spread, burst cadence, and projectile specs.
- **Symmetric Mid-Match Escalation**:
  - Initial battlefield rosters spawn exclusively with the 4 base classes.
  - Once a faction drops below `115` tickets OR the player unlocks a bonus class (`unlocked_jet || unlocked_infiltrator`), up to `2` AI troopers per faction may respawn as `Jet` or `Infiltrator`.

---

## 5. HUD & Redeployment Upgrades (`src/render/hud.rs`, `src/types.rs`)

- **Shared `2×3` Redeployment Grid (`respawn_layout::RespawnLayout`)**:
  - Upgrades `class_cards` from 4 vertical rows to a `2×3` 6-card grid (`[1]`–`[6]`) inside the existing modal bounds with exact Retina pixel-to-logical hit-testing shared by `sim` and `hud`.
  - Locked bonus cards render dimmed with `LOCKED 400 PTS` / `LOCKED 750 PTS` and an unlock progress bar; unlocked bonus cards highlight with an elite gold/cyan border and badge.
- **Playing HUD**:
  - Compact **Score / Next Unlock** strip above the bottom-right status cluster (`PTS 320 // JET 400` → `PTS 520 // INF 750` → `PTS 800 // ELITE READY`).
  - CP class-switch footer upgraded to all 6 slots (`[1]TRP` .. `[6]INF`) showing unlocked elite slots clearly.
  - Active `CLOAK` duration bar (reticle indicator + right flank arc + ordnance status bar) while Infiltrator stealth is active.
  - Readable `JET` fuel bar/arc while flying or playing `Jet`.

---

## 6. Acceptance Criteria

1. `map_macos_keycode(23) == Some(Key::Num5)` and `map_macos_keycode(22) == Some(Key::Num6)`.
2. Centralized score accumulation tracks kills, headshots, hijacks, captures, vehicles, and subsystems; `399 -> 400` and `749 -> 750` fire one-shot alerts & audio cues; locked `[5]`/`[6]` and scroll-cycling reject locked classes; rematch resets score and unlocks.
3. `Jet` delivers `>= 2.5×` sustained flight time, physics-safe mid-air `C` jet-dash, and `1.5×` EMP Micro-Rocket shield/vehicle bonus.
4. `Infiltrator` optical camo evades AI at `> 8 m` and reveals at `<= 8 m`, breaks on fire/damage/boarding, applies `1.35×` ambush damage on cloak-breaking shot, grants `1.5×` hijack range and `+35%` tank/subsystem damage, and renders in `additive` with `cast_shadow = false` while cloaked.
5. `2×3` Redeployment HUD and Playing HUD score/cloak/jet indicators render cleanly across `1280×720` and `1920×1080` with exact hit-testing and zero glyph overflow.
6. Local & CI verification green: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, zero external crates, zero `core::num::flt2dec`, and stripped release binary cleanly under `640 KiB`.
