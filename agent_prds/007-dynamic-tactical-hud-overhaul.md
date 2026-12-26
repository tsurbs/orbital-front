# PRD 007: Dynamic Tactical HUD Overhaul

## 1. Vision & Design Philosophy

Elevate **ORBITAL FRONT** from a static prototype HUD (PRD 005) to a sleek, cohesive, genuinely dynamic AAA sci-fi tactical HUD combining **Star Wars Battlefront II** infantry clarity with **Star Wars: Squadrons** starfighter avionics:

- **Uncluttered Center Sightline**: Keep the middle 35% of the screen clean and breathable. Avionics, curved radial gauges, and contextual warnings frame the combat focus rather than obscuring targets.
- **Progressive Contextual Disclosure**: Alerts (`PULL UP`, `SHIELD LOW`, `WEAPON OVERHEAT`, `ATMOSPHERIC RE-ENTRY`, `ORBIT ACHIEVED`, `HANGAR APPROACH - [E] LAND`, `TICKET BLEED`), capture rings, target telemetry cards, and score popups appear smoothly only when relevant and decay automatically.
- **Unified Space-to-Ground Spatial Literacy**: Players immediately read horizontal heading (360° Compass Tape), vertical space-to-ground layer (5-band Altitude Ribbon), friendly/enemy momentum (ticket-bleed arrows & active capture counts), and off-screen threats/objectives (edge chevrons + animated radar).
- **High-Contrast Readability**: Every vector and bitmap-font element remains razor-sharp across sunlit desert canyon terrain, bright white cloud decks, fiery re-entry plasma, and pitch-black orbital starfields via dark glass backings (`rgba(4, 10, 20, 0.72)`), crisp borders, and drop-shadowed ASCII 5x7 glyphs (`32..=95`, uppercase).

---

## 2. Coordinate, Angle & Typography Conventions

All simulation data passed in `HudState` follows strict, unambiguous conventions:

| Quantity | Convention | Notes |
|---|---|---|
| Normalized screen coords (`Vec2`, `screen_pos`) | `[0.0, 1.0]` top-left origin (`x` right, `y` down) | `None` if behind camera (`clip.w <= 0`) |
| `camera_yaw_rad` | Clockwise compass azimuth from North (`-Z`): `0` = `N`, `+PI/2` = `E`, `±PI` = `S`, `-PI/2` = `W` | `atan2(fwd.x, -fwd.z)`. Turning right increases `camera_yaw_rad` and scrolls the compass tape left. |
| `camera_pitch_rad` | Elevation in radians (`[-PI/2, +PI/2]`): `+` = nose/look UP, `-` = nose/look DOWN | Driven by `ship.pitch` in starfighter mode (true aircraft attitude) and camera elevation on foot. |
| `ship_roll_rad` | Starfighter bank angle in radians (`0.0` on foot) | Right-handed `-Z`-forward roll (`+` = left bank / right wing up). In top-left screen coords (`+X` right, `+Y` down), the artificial horizon tangent vector is `(cos(roll), sin(roll))`. |
| `DamageIndicator.rel_angle_rad` | Clockwise from player front/top: `0` = ahead/top, `+PI/2` = right, `±PI` = behind/bottom, `-PI/2` = left | Recomputed dynamically each frame from stored world attacker direction so indicators rotate accurately as the player turns toward fire! |
| `OffscreenMarker.angle_rad` & `nearest_pad_angle_rad` | Same clockwise-from-top convention: unit screen direction is `(sin(a), -cos(a))` | In-front off-screen targets project via exact screen ray; behind-camera targets map cleanly to the lower hemisphere (`[+PI/2, PI]` / `[-PI, -PI/2]`) so behind targets never flip to top. |
| `ActiveCaptureHud.progress` | Signed `[-1.0, +1.0]` (`-1.0` = Dominion, `0.0` = Neutral, `+1.0` = Vanguard) | Display percentage as `(progress.abs() * 100.0).round()`; fill color follows sign (`Vanguard` blue when `> 0`, `Dominion` red when `< 0`). |
| `TargetInfoHud.closing_speed` | Meters per second (`m/s`): `+` = closing, `-` = separating | `(player_vel - target_vel).dot(dir_to_target)` |
| HUD Text Strings | Strict printable ASCII `32..=95` (uppercase) | Matches `src/render/font.rs` 64-glyph atlas (`32..=95`); never use Unicode dashes (`—`) or degree symbols (`°`). |

---

## 3. HUD Component Blueprint

### 3.1 Top Tactical Header: 360° Dynamic Compass Tape + Slim Conquest Bar
- **Dynamic 360° Compass Tape** (top center, ~`440px` wide at 720p, ~`120°` visible horizontal window):
  - Scrolls smoothly with `hud.camera_yaw_rad`, rendering cardinal & intercardinal ticks (`N / NE / E / SE / S / SW / W / NW`) every `45°` plus fine `15°` ticks and a crisp center heading caret + numeric bearing (`000`–`359`).
  - Projects **Command Post pips** (`A`–`E`, faction-colored, pulsing if `contested`) and **Nearest Pad / Active Target bearing pips** directly onto the tape via `wrap_pi(target_azimuth - camera_yaw_rad)`.
- **Slimmer Conquest & Ticket-Bleed Bar** (nested cleanly beneath the compass tape):
  - Vanguard vs. Dominion ticket counts + slim opposing progress bars + 5 compact Command Post diamonds (`A`–`E`).
  - **Live Ticket-Bleed Direction Arrows**: When `hud.dominion_ticket_bleed` is true, animated downward/inward bleed chevrons (`<<<` / pulsing red drain arrow) appear beside Dominion's ticket counter; when `hud.vanguard_ticket_bleed` is true, pulsing warning bleed arrows appear beside Vanguard's counter.
  - **Orbital Cruiser Integrity Micro-Strip**: Compact dual-cruiser hull/shield strip + 4 subsystem pips tucked beneath, slightly expanded when `in_ship || altitude > 400.0`.

### 3.2 Vertical Space-to-Ground Altitude Ribbon (Right Flank)
- Sleek vertical translucent ladder along the right-center margin (~`260px` tall, `52px` wide) active in Starfighter Mode (and softly collapsed/compact when high-altitude or piloting):
  - Displays all **5 continuous altitude bands** to scale (piecewise/log-friendly band spacing so Ground & Low Orbit both read clearly):
    - `ORBIT` (`>= 3000 m`, violet-cyan)
    - `RE-ENTRY` (`1700–3000 m`, plasma amber-orange)
    - `CLOUDS` (`900–1700 m`, sunlit cream-gold)
    - `ATMO` (`160–900 m`, sky cyan)
    - `GND` (`0–160 m`, emerald green)
  - **Live Player Altitude Marker**: Crisp sliding caret + digital readout (`ALT 1320 M`) pinned to the player's continuous `hud.altitude` position across the 5 bands.
  - **Live Vertical Climb/Dive Rate**: Dynamic signed VSI readout (`+225 M/S` green/cyan on climb, `-265 M/S` amber/red on steep dive) driven by `hud.vertical_speed`.

### 3.3 Dynamic Center Combat Avionics

#### Starfighter Mode (`hud.in_ship == true`)
- **True Tilting Artificial Horizon & Pitch/Roll Ladder**:
  - Rotated by `hud.ship_roll_rad` and shifted vertically by `hud.camera_pitch_rad` (clipped cleanly to a circular/rectangular HUD aperture around center screen so it never collides with top/bottom panels).
  - Solid level horizon wing-bars (`0°`) plus dashed climb (`+15°`, `+30°`, `+45°`) and dive (`-15°`, `-30°`, `-45°`) pitch rungs, plus a subtle top roll-bank scale arc.
- **Prograde Velocity Vector Pip (Flight Path Marker)**:
  - Drawn at `hud.velocity_screen_pos` (classic winged circle `o` with top fin & side stubs) showing true inertial travel vector during high-G banks, strafes, and orbital drifts.
- **Curved Radial HUD Arcs Flanking the Reticle**:
  - **Left Curved Arc** (outer + inner tracks): Deflector **Shield** integrity (`player_shield / player_max_shield`, electric cyan) + **Afterburner Boost** energy (`boost`, pulsing amber-gold when `is_boosting`).
  - **Right Curved Arc** (outer + inner tracks): **Weapon Heat** (`weapon_heat`, amber -> critical red when `weapon_overheated`) + **Throttle** setting (`throttle`, cool cyan + numeric `SPD` readout).
- **Live Target Info Telemetry Card & Lock-On Progression**:
  - Projected beside `hud.target_screen_pos` (de-collided away from screen edges):
    - Corner lock brackets that tighten & shift orange -> critical red as `missile_lock` progresses from `0.0` to `1.0`, plus radial lock ring & `LOCK` flash at `>= 0.95`.
    - Compact **Target Telemetry Strip** driven by `hud.target_info`: target `name` (e.g. `DOMINION INTERCEPTOR` or `IDS SOVEREIGN SHIELD GEN`), dual mini-bars (`health_frac` + `shield_frac`), distance (`420M`), and signed closing speed (`+185 M/S`).
    - Predictive **Lead Pip** at `hud.lead_pip_screen_pos` connected by a delicate dashed aim-tether line.
- **Off-Screen Directional Edge Chevrons**:
  - Iterates `hud.offscreen_markers`, placing crisp faction-tinted chevrons along an elliptical/inset screen boundary at `(sin(angle_rad), -cos(angle_rad))` with compact `label` + distance (`420M`) for off-screen locked targets, flanking orbital fighters, contested CPs, and enemy capital cruisers.

#### Infantry Mode (`hud.in_ship == false`)
- **Recoil-Blooming & ADS-Tightening Dynamic Crosshair**:
  - Four precision ticks whose center gap expands dynamically with `hud.fire_bloom` + `hud.weapon_heat` and tightens cleanly as `hud.ads_factor` approaches `1.0` (with Marksman precision dot/bracket refinement).
- **Curved Side Micro-Arcs**:
  - Compact left arc for infantry **Shield** (`player_shield / player_max_shield`) and right arc for **Weapon Heat** (`weapon_heat`), subtly fading down when full/cool to keep the sightline clean.
- **Directional Damage Indicator Arcs**:
  - For each entry in `hud.damage_indicators`, renders a glowing crimson directional arc around the center reticle ring at `rel_angle_rad`, opacity & thickness scaled by `intensity`.
- **Active Command Post Capture Ring / Banner**:
  - Shown at upper-center (below Conquest bar) ONLY when `hud.active_capture` is `Some(cap)`:
    - Displays action state (`CAPTURING`, `CONTESTED`, `DEFENDING`, `SECURED`) + `cap.name` + live percentage (`64%`), circular/horizontal progress fill, and live headcount pips (`friendly_count` blue vs `enemy_count` red).
- **Infantry Target Info Strip**:
  - When `hud.target_info` is `Some(t)` while aiming at an enemy trooper/tank/fighter, shows a sleek slim health/shield bar + name directly beneath/above reticle.
- **Class, Ordnance & Stamina Strip (Bottom-Right)**:
  - Compact health + shield bars, active class badge (`TROOPER` / `HEAVY` / `MARKSMAN` / `ENGINEER`), `[Q]` ordnance name (`hud.secondary_name`, e.g. `THERMAL FRAG`) + charge count & live cooldown progress, **Sprint/Dodge Stamina Bar** (`hud.stamina`), and contextual `[1-4] SWITCH CLASS` hint ONLY when `hud.can_switch_class == true`.
- **Nearest Starfighter Pad Cue**:
  - When `hud.nearest_pad_dist` is `Some(dist)`, renders a sleek directional wing-icon / chevron indicator (both compact HUD badge & off-screen `NearestPad` edge cue) pointing along `hud.nearest_pad_angle_rad` with distance (`480M`) so infantry players always know where to launch to orbit!

### 3.4 Contextual Dynamic Alerts & Floating Combat Score Popups
- **Contextual Alerts Stack** (`hud.combat_alerts`, top-center / upper-reticle band, max 3):
  - Styled by `AlertSeverity`:
    - `Critical` (red pulsing glass + bold border): `PULL UP`, `WEAPON OVERHEAT`
    - `Warning` (amber pulsing glass): `ATMOSPHERIC RE-ENTRY`, `SHIELD LOW`, `TICKET BLEED`
    - `Info` (cyan crisp glass): `ORBIT ACHIEVED`, `HANGAR APPROACH - [E] LAND`
- **Floating Score Popups** (`hud.score_popups`, right-of-reticle rising feed):
  - Each popup rises gently and fades out smoothly over `2.4s` (`age_sec / 2.4`): e.g. `+100 ELIMINATION`, `+150 CP CAPTURED`, `+150 STARFIGHTER DOWN`, `+250 SUBSYSTEM DESTROYED`.
- **Cursor Unlock Reminder**:
  - Only when `game_phase == Playing && !hud.cursor_locked`, displays a subtle non-intrusive top-left/bottom hint `[CLICK] LOCK AIM / [ESC] CURSOR`.

### 3.5 Animated Dynamic Tactical Radar (Bottom-Left)
- Circular glass radar (`360 m` ground / `2200 m` orbital auto-scaling) with:
  - **Rotating North (`N`) Heading Pip** orbiting the radar bezel at `-hud.camera_yaw_rad` so North stays locked to world direction!
  - **Animated Scanner Sweep Line** rotating continuously (`time * 1.4 rad/s`) with a subtle trailing phosphor wedge.
  - **Pulsing Contested Command Post Rings** and crisp distinct silhouettes for Infantry (dots), Hover Tanks (squares), Starfighters (chevrons), Command Posts (diamonds), and Capital Cruisers (bars).

---

## 4. Exact Rust Data Contract (`src/types.rs`)

```rust
pub struct ActiveCaptureHud {
    pub cp_id: usize,
    pub name: &'static str,
    pub owner: Faction,
    pub progress: f32,        // -1.0 Dominion .. 0.0 Neutral .. +1.0 Vanguard
    pub contested: bool,
    pub friendly_count: u8,
    pub enemy_count: u8,
}

pub struct DamageIndicator {
    pub rel_angle_rad: f32,   // 0=front/top, +PI/2=right, +-PI=behind/bottom, -PI/2=left
    pub intensity: f32,       // 0.0..=1.0 (fades over 1.4s)
}

pub struct TargetInfoHud {
    pub name: &'static str,
    pub faction: Faction,
    pub health_frac: f32,
    pub shield_frac: f32,
    pub distance_m: f32,
    pub closing_speed: f32,   // + closing, - separating
    pub is_subsystem: bool,
}

pub enum OffscreenMarkerKind {
    LockedTarget,
    ContestedCp,
    CapitalCruiser,
    NearestPad,
}

pub struct OffscreenMarker {
    pub angle_rad: f32,       // 0=top, +PI/2=right, +-PI=bottom, -PI/2=left
    pub faction: Faction,
    pub kind: OffscreenMarkerKind,
    pub label: &'static str,
    pub distance_m: f32,
}

pub enum AlertSeverity { Info, Warning, Critical }

pub struct CombatAlert {
    pub text: &'static str,
    pub severity: AlertSeverity,
    pub pulse: f32,           // 0.0..=1.0
}

pub struct ScorePopup {
    pub text: &'static str,
    pub points: i32,
    pub age_sec: f32,         // 0.0..2.4s
    pub faction: Faction,
}
```

Added fields on `HudState` (all initialized via `Default`):
- `camera_yaw_rad: f32`, `camera_pitch_rad: f32`, `ship_roll_rad: f32`
- `vertical_speed: f32`, `throttle: f32`, `is_boosting: bool`, `in_hangar: bool`
- `velocity_screen_pos: Option<Vec2>`
- `vanguard_ticket_bleed: bool`, `dominion_ticket_bleed: bool`
- `active_capture: Option<ActiveCaptureHud>`
- `damage_indicators: Vec<DamageIndicator>`
- `target_info: Option<TargetInfoHud>`
- `offscreen_markers: Vec<OffscreenMarker>`
- `combat_alerts: Vec<CombatAlert>`
- `score_popups: Vec<ScorePopup>`
- `stamina: f32`, `ads_factor: f32`, `fire_bloom: f32`, `can_switch_class: bool`
- `nearest_pad_dist: Option<f32>`, `nearest_pad_angle_rad: f32`
- `secondary_name: &'static str`, `cursor_locked: bool`

---

## 5. Shader & Rendering Implementation Notes

- All new HUD primitives fit inside the single instanced Metal HUD draw call (`HudQuad`, 64 bytes/instance) using the existing 5 SDF modes (`RECT`, `GLYPH`, `CIRCLE`, `DIAMOND`, `LINE`).
- Note that `fs_hud` (`mode == 2`, `CIRCLE`) currently leaves `in.params.w` unused! `hud-renderer` may optionally use `in.params.w` as an arc start-angle offset (radians) to draw curved radial arcs and directional damage arcs in **1 quad each** (minimal shader delta, ultra-smooth SDF anti-aliasing), or compose lightweight segmented line arcs if zero shader changes are preferred.
- **No float formatting via `core::fmt`**: Always format floating-point readouts via integer rounding (`round() as i32`) or `push_hud_fixed` — **NEVER** introduce `write!("{:.1}", f32)` or `format!("{:.2}", f32)`, which pulls `core::num::flt2dec` (~38 KiB) into the release binary!

---

## 6. Strict Performance, Size & Verification Guardrails

| Gate | Target |
|---|---|
| External crates | `0` (`Cargo.toml` stays dependency-free) |
| Stripped release binary (`target/release/orbital-front`) | `< 500 KiB` (`< 512,000` bytes); verify `core::num::flt2dec` stays absent |
| Runtime performance @ `1280x720` (Apple M1 Pro, Metal) | `>= 400 FPS` (avg frame time `< 2.5 ms`) |
| HUD draw calls | `1` instanced HUD pass (`< 1,800` quads/frame) |
| Visual verification (`--capture-dir`) | All 7 deterministic shots cleanly showcase infantry capture/damage/score/pad cues, starfighter bank/pitch/horizon/prograde/target-info/altitude-ribbon, cloud-deck boost ascent, orbital subsystem lock + off-screen fighter chevron, steep re-entry dive + warning alert, and `F3` telemetry |
| Automated checks | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` |
