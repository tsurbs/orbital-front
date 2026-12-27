# PRD 008: Movement Polish, Procedural Animations & MacBook Trackpad Controls

## 1. Vision & Design Philosophy

Elevate **ORBITAL FRONT** from functional combined-arms combat into a fluid, tactile, genuinely joyful action experience on **both** a bare MacBook trackpad/keyboard (zero external mouse required!) and a traditional desktop mouse-and-keyboard setup:

- **First-Class MacBook Trackpad & No-Mouse Ergonomics**: Force-clicking a laptop trackpad while tracking moving targets is miserable. Every combat action—firing, aiming down sights, launching concussion missiles, adjusting look sensitivity, toggling flight pitch inversion, and feathering starfighter throttle—must feel effortless with clickless keyboard bindings and native macOS two-finger precision trackpad scrolling.
- **Kinetic, Responsive Movement & Camera Feel**: Infantry movement should feel snappy on starts/stops, glue smoothly to canyon slopes without downhill stutter, forgive edge-timing with coyote time & jump buffering, and communicate weight through subtle walk bob, landing dip, recoil kick, and damped FOV/camera springs. Starfighters should carve sweeping, jitter-free arcs with critically damped turn rates, dynamic banking chase-cam follow, instant afterburner throttle spooling, and low-altitude VTOL auto-level assist for effortless pad & hangar landings.
- **Expressive Procedural 3D Animations**: Bring our zero-dependency procedural rigs to life—upper/lower trooper body yaw split, sprint forward lean, strafe tilt, stride bounce, idle breathing, tucked airborne jet-hop with glowing cyan exhaust plumes, full 360° combat dodge rolls, rifle recoil kick + additive muzzle flashes, landing squash, hit flinch, shimmering throttle/boost starfighter exhausts, eased 360° barrel rolls, VTOL hover bob, wingtip laser flashes, and hover-tank repulsor float & turn bank—all strictly anchored in local bone frames with zero detached limbs.
- **Zero-Dependency, Sub-500 KiB Discipline**: Keep `Cargo.toml` at `0` external crates, stripped release binary `< 500 KiB` (`< 512,000 B`) with `__TEXT total <= 450,000 B` (zero `core::num::flt2dec`), and maintain `>= 400 FPS` at `1280x720` on Apple Silicon Metal.

---

## 2. Phase 4A: Input Layer & macOS Trackpad Foundation (PR #12)

### 2.1 Extended `Key` Enum & `InputState` Contract (`src/types.rs`)

Add 10 trackpad- and keyboard-ergonomic keys to `Key` (`Key::COUNT = 35`):

| `Key` Variant | Enum Index | macOS Virtual Keycode / Source | Primary Purpose |
|---|---|---|---|
| `Key::F` | `25` | `3` (`kVK_ANSI_F`) | Clickless keyboard primary fire (alongside LMB) |
| `Key::I` | `26` | `34` (`kVK_ANSI_I`) | Right-hand keyboard look/pitch up |
| `Key::J` | `27` | `38` (`kVK_ANSI_J`) | Right-hand keyboard look/yaw left |
| `Key::K` | `28` | `40` (`kVK_ANSI_K`) | Right-hand keyboard look/pitch down |
| `Key::L` | `29` | `37` (`kVK_ANSI_L`) | Right-hand keyboard look/yaw right |
| `Key::Z` | `30` | `6` (`kVK_ANSI_Z`) | Keyboard ADS/Zoom toggle/hold on foot (alongside RMB) |
| `Key::Alt` | `31` | `NSEventModifierFlagOption` (`1 << 19`) | Ergonomic thumb ADS/Zoom hold (Option/Alt alongside RMB) |
| `Key::BracketLeft` | `32` | `33` (`kVK_ANSI_LeftBracket`) | Decrease live look sensitivity (`-0.2x`, floor `0.4x`) |
| `Key::BracketRight` | `33` | `30` (`kVK_ANSI_RightBracket`) | Increase live look sensitivity (`+0.2x`, ceiling `2.2x`) |
| `Key::T` | `34` | `17` (`kVK_ANSI_T`) | Toggle starfighter flight pitch inversion |

> **Disambiguation note on `F` vs. `I/J/K/L`**: `F` is the dedicated clickless primary-fire key so `I/J/K/L` remains a 100% conflict-free right-hand look/steer diamond alongside the Arrow keys. Left-hand `W/A/S/D + F + Z/Alt + Q/G + C + Space + Shift` pairs cleanly with either MacBook trackpad glide, Arrow keys, or `I/J/K/L` without any keybind collision.

Added fields & helper methods on `InputState`:

- `pub scroll_delta_x: f32`: Horizontal scroll accumulator, reset to `0.0` in `begin_frame()`.
- `pub has_precise_scroll: bool`: Starts `false` in `Default`, latches `true` permanently once macOS reports `hasPreciseScrollingDeltas != 0` (NOT reset in `begin_frame()`), allowing simulation/HUD ergonomics to recognize a precision trackpad session.
- `clear_held_inputs(&mut self)`: Resets `keys_down`, `keys_pressed`, `mouse_left_down`, `mouse_left_pressed`, `mouse_right_down`, `mouse_right_pressed`, `mouse_delta`, `scroll_delta`, and `scroll_delta_x` when the window loses focus so keys never stick on `Cmd+Tab`.
- Ergonomic query helpers (`#[inline]`):
  - `primary_fire_down(&self) -> bool`: `self.mouse_left_down || self.is_down(Key::F)`
  - `primary_fire_pressed(&self) -> bool`: `self.mouse_left_pressed || self.just_pressed(Key::F)`
  - `secondary_aim_down(&self) -> bool`: `self.mouse_right_down || self.is_down(Key::Z) || self.is_down(Key::Alt)`
  - `secondary_aim_pressed(&self) -> bool`: `self.mouse_right_pressed || self.just_pressed(Key::Z) || self.just_pressed(Key::Alt)`
  - `secondary_missile_pressed(&self) -> bool`: `self.mouse_right_pressed || self.just_pressed(Key::Q) || self.just_pressed(Key::G)`
  - `look_keyboard_axis(&self) -> Vec2`: `x = (Right || L) - (Left || J)`, `y = (Up || I) - (Down || K)` in `[-1.0, 1.0]`.

### 2.2 Native macOS Trackpad Scroll & Cursor-Lock Stabilization (`src/platform/macos.rs`, `src/main.rs`)

1. **Precision Two-Finger Scroll Normalization (`NS_EVENT_SCROLL_WHEEL`)**:
   - Query `hasPreciseScrollingDeltas` (`u8 != 0`), `scrollingDeltaX` (`f64`), and `scrollingDeltaY` (`f64`).
   - Latch `input.has_precise_scroll = true` whenever `hasPreciseScrollingDeltas` is true.
   - Normalize via `normalize_scroll_delta(raw, precise)`:
     - Precise trackpad pixel deltas: `clamp((raw as f32) * 0.08, -8.0, 8.0)`.
     - Stepped external mouse wheel deltas: `clamp((raw as f32) * 1.0, -8.0, 8.0)`.
     - Non-finite values sanitize to `0.0`.
2. **Option/Alt Modifier Tracking (`NS_EVENT_FLAGS_CHANGED`)**:
   - Map `NS_EVENT_MODIFIER_OPTION = 1 << 19` to `Key::Alt`.
   - When `NS_EVENT_MODIFIER_COMMAND` is held during `NS_EVENT_KEY_DOWN`, only handle `Cmd+Q` / `Cmd+W` as clean exit and forward other `Cmd+*` shortcuts to AppKit without latching gameplay keys.
3. **Cursor-Lock First-Frame Warp-Spike Suppression**:
   - `PlatformWindow` tracks `lock_settle_events: u8`.
   - On every `unlocked -> locked` transition in `set_cursor_locked(true)`, set `lock_settle_events = 2` so the first 2 mouse-move events following `CGAssociateMouseAndMouseCursorPosition(0)` are swallowed instead of whipping the camera 180°.
   - Clamp every individual mouse-move event's `dx` and `dy` to `[-120.0, 120.0]` (sanitizing non-finite values to `0.0`).
   - Accumulate `input.mouse_delta` **only** when `self.cursor_locked || input.mouse_left_down || input.mouse_right_down`, giving an intuitive drag-look fallback when unlocked with `Esc` while preventing accidental spin during unlocked cursor travel.
4. **Clean Re-Lock Click Swallow (`src/main.rs`)**:
   - During `GamePhase::Playing`, when `cursor_released_by_esc && input.mouse_left_pressed`, re-engage cursor lock (`cursor_released_by_esc = false`) and swallow that click (`input.mouse_left_pressed = false; input.mouse_left_down = false;`) so clicking back into the window never discharges a blaster shot or wastes a concussion missile.
5. **Focus-Loss Stuck-Key Guard**:
   - Whenever `window.isKeyWindow == 0` in `poll_events`, release cursor lock AND call `input.clear_held_inputs()` so `Cmd+Tab`, Mission Control, or Spotlight never leave movement/fire/boost keys stuck down.

---

## 3. Phase 4B: Control Ergonomics, Movement Polish & Procedural Animations (PR #13)

### 3.1 Complete Control Matrix (Trackpad, Keyboard-Only & Mouse)

| Action | Infantry (Ground / Hangar) | Starfighter (Atmo / Orbit) |
|---|---|---|
| Move / Throttle & Strafe | `W/A/S/D` | `W/S` throttle, `A/D` lateral strafe/bank |
| Look / Steer | Trackpad glide / Mouse / Arrows / `I/J/K/L` | Trackpad glide / Mouse / Arrows / `I/J/K/L` |
| Two-Finger Trackpad Scroll | Vertical: 3rd-person cam zoom / class cycle at CP (`can_switch_class`) | Vertical: smooth throttle (`±0.08/unit`); Horizontal: roll/strafe trim |
| Primary Fire (Clickless!) | `F` or `LMB` | `F` or `LMB` (twin converging wingtip lasers) |
| ADS / Zoom / Missiles | Hold `Z`, `Option/Alt`, or `RMB` (ADS) | `Q`, `G`, or `RMB` (homing Concussion Missile) |
| Class Ordnance | `Q` or `G` | — |
| Sprint / Afterburner | `Shift` | `Shift` (auto-spools throttle to `>= 0.75`!) |
| Jump / Jet-Hop / VTOL / Barrel Roll | `Space` (tap jump, hold jet-hop) | `Space` (VTOL up near pad/hangar; 360° barrel roll at speed `>= 55 m/s`) |
| Dodge Roll / VTOL Descend | `C` (360° combat dodge roll) | `C` or `Ctrl` (VTOL / orbital descend) |
| Board / Land & Disembark | `E` (within 18 m of friendly/neutral ship) | `E` (speed `<= 65 m/s` and AGL `<= 22 m` or in hangar) |
| Sensitivity / Pitch Invert | `[` / `]` (`0.4x`–`2.2x`, step `0.2x`) | `[` / `]` sensitivity; `T` toggles flight pitch invert |
| Camera / Class / Cursor / Telemetry | `V` (1P/3P), `1-4` class, `Esc` cursor, `F3` perf | `V` (cockpit/chase), `Esc` cursor, `F3` perf |

### 3.2 Live Sensitivity, Pitch Invert & Subtle Aim-Assist Magnetism

- **Look Sensitivity (`look_sensitivity: f32`, default `1.0`, clamped `[0.4, 2.2]`)**:
  - `[` decrements by `0.2`, `]` increments by `0.2`.
  - Applied uniformly to both pointer delta and keyboard look (`Arrows` / `I/J/K/L`) with smooth keyboard acceleration ramp (`0.14s` ramp-in for precise micro-adjustments on quick taps and crisp full-rate turns on holds).
  - Brief non-intrusive HUD alert/toast (`SENS 120%` or `PITCH INVERT ON` / `PITCH NORMAL` via existing `CombatAlert` `Info` channel, ~`1.8s` duration; strictly integer ASCII, ZERO `flt2dec`!).
- **Flight Pitch Invert (`invert_flight_pitch: bool`, default `false`)**:
  - Toggled via `Key::T`. Multiplies starfighter pitch input by `-1.0` when enabled.
- **Skill-Respecting Battlefront Aim-Assist Magnetism**:
  - Active for player infantry (`dist <= 160 m`, enemy trooper/tank/low-alt fighter within `5.5°` of aim ray) and player starfighter (`dist <= 1100 m`, locked/forward enemy within `6.5°`).
  - **Two subtle layers**:
    1. *Friction slowdown*: reduces pointer yaw/pitch sensitivity by up to `28%` (scaled smoothly by target alignment) when sweeping across a hostile silhouette, making trackpad micro-tracking rock solid.
    2. *Gentle rotational magnetism*: while actively moving aim or firing, applies a softly capped angular pull (`<= 0.35 rad/s` on foot, `<= 0.28 rad/s` in flight; boosted slightly when ADS or `has_precise_scroll`) toward target center of mass—never snaps instantaneously, never pulls through terrain/bunkers, and yields immediately when the player flicks away.

### 3.3 Polished Movement & Camera Feel (`src/sim/mod.rs`, `src/sim/flight.rs`)

#### Infantry Movement & Camera
1. **Snappy Accel / Decel / Air-Control Split**:
   - Ground accelerating (`move_wish.length_sq() > 1e-4`): responsive blend rate `18.0 * dt`.
   - Ground braking (`move_wish.length_sq() <= 1e-4`): crisp stop blend rate `14.5 * dt` (zero floaty ice-skating).
   - Airborne (`!grounded`): controlled air-strafe blend rate `4.8 * dt` preserving jump momentum while letting players adjust landings.
2. **Slope-Sticking (Zero Downhill Stutter)**:
   - When previously `grounded`, not jumping (`velocity.y <= 0.5`), and `position.y - support_y <= 0.48`, snap `position.y = support_y`, keep `grounded = true`, and zero negative `velocity.y` so sprinting down canyon ridges never micro-bounces.
3. **Coyote Time (`0.12s`) & Jump Buffer (`0.12s`)**:
   - Track `coyote_timer: f32` (reset to `0.12` while `grounded`, decays by `dt` when airborne) and `jump_buffer_timer: f32` (set to `0.12` on `Key::Space` press, decays by `dt`).
   - Trigger jump (`velocity.y = 10.5`, clear both timers, set `grounded = false`) whenever `jump_buffer_timer > 0.0 && coyote_timer > 0.0`.
   - Engage jet-hop only when `Key::Space` is held after initial upward launch (e.g. `velocity.y < 6.0` or `air_time > 0.14s`) and `jet_fuel > 0.05`.
4. **Damped Infantry Camera Rig**:
   - **Smooth FOV**: spring/EMA blend (`10.0 * dt`) between base `65°`, sprint `71°`, dodge `69°`, ADS `48°` (`32°` Marksman).
   - **Damped Shoulder Offset & Collision Clearance**: smoothly interpolate shoulder back/right distance (`10.0 * dt`) and camera world eye position (`16.0 * dt` vertical damping over terrain bumps; instant clamp above `terrain_height + 0.65`).
   - **Tactile Feedback**:
     - Subtle walk head-bob (`sin(walk_phase) * 0.035m` vertical, `cos(walk_phase * 0.5) * 0.02m` lateral, attenuated by `(1.0 - ads_factor)` and zeroed in air).
     - Landing impact dip (`landing_dip` proportional to touchdown impact speed, dipping camera up to `0.16m` and recovering smoothly over `0.22s`).
     - Per-shot recoil pitch kick (`recoil_pitch` kicking up `0.014..0.036 rad` by weapon class and recovering smoothly at `12.0 * dt`).

#### Starfighter Flight & Chase Camera
1. **Critically Damped Angular Turn Rates**:
   - Replace raw direct `ship.yaw += yaw_input; ship.pitch += pitch_input` with smoothed angular velocity state (`yaw_rate`, `pitch_rate`):
     - Compute desired rate from mouse/trackpad delta + keyboard look (with subtle sub-pixel micro-jitter suppression `< 0.15 px` when `has_precise_scroll`).
     - Critically damp `yaw_rate` and `pitch_rate` toward target rates (`16.0 * dt` response, `12.0 * dt` settle) so trackpad glides feel weighty, responsive, and butter-smooth without staircase twitchiness.
2. **Auto-Spool Throttle on Afterburner (`Shift`)**:
   - Pressing `Shift` with `boost > 0.04` automatically spools `ship.throttle = ship.throttle.max(0.75)` (even from a hover or parked takeoff!) and engages afterburner immediately, instead of stalling when throttle `< 0.2`.
3. **Low-Altitude Auto-Level Hover Assist**:
   - When `near_surface && ship.speed < 55.0` (over ground pads or inside capital cruiser hangars) and pitch input is nearly idle, smoothly damp `ship.pitch` toward `0.0` (`3.5 * dt`) and `ship.visual_bank` toward `0.0` (`5.5 * dt`), with crisp vertical VTOL braking (`Space` up, `C`/`Ctrl` down) for effortless landings.
4. **Dynamic Chase-Cam Spring Lag & Bank Follow**:
   - Maintain smoothed chase-cam basis (`cam_ship_pos`, `cam_ship_fwd`, `cam_ship_bank`):
     - Lag chase eye softly behind high-G turns and boost surges (`chase_dist` smoothly expanding `20.5m -> 26.5m` under boost) with gentle lateral offset showing the fighter's sleek silhouette as it banks!
     - Tilt chase-cam `up` vector gently with `ship.visual_bank * 0.26` (never tumbling nauseously during 360° barrel rolls—exclude `extra_roll` from camera `up`!) so turns feel exhilarating and cinematic while keeping horizon readability rock solid.

### 3.4 Expressive Procedural Animations (`src/world/entities.rs`, `src/sim/mod.rs`)

All procedural animations reuse the existing zero-dependency `MeshId` set (`TrooperBody`, `TrooperHead`, `TrooperLimb`, `TrooperRifle`, `BlasterBolt`, `ExplosionSphere`, `Cone`, `VanguardFighter`, `DominionFighter`, `HoverTank`) with **zero** new meshes or shader changes.

#### Articulated Trooper Rig (`emit_trooper_instances`)
Add lightweight animation state fields to `Trooper` (pure `f32`/`bool`, trivial footprint):
- `legs_yaw: f32`, `recoil_timer: f32`, `muzzle_flash_timer: f32`, `landing_squash: f32`, `jet_active: bool`, `air_time: f32`.

Transform hierarchy (strictly anchored in local rig space so limbs/rifles never detach):
1. **Upper / Lower Body Yaw Split**:
   - `legs_yaw` smoothly turns toward horizontal velocity direction when moving (clamped within `±0.95 rad` / `±55°` of aim `yaw`) and aligns back to `yaw` when idle; upper torso, head, arms, and rifle follow aim `yaw` + `pitch`.
2. **Stance, Lean, Bounce & Breathing**:
   - Vertical stride bounce: `abs(sin(walk_phase)) * 0.055 * speed_frac` while grounded and moving.
   - Subtle idle breathing: `sin(time * 2.4 + id as f32) * 0.016` vertical torso heave + subtle shoulder rise when stationary.
   - Sprint forward lean: torso pitches forward up to `0.22 rad` when `sprinting`.
   - Strafe tilt: torso rolls gently (`±0.10 rad`) into lateral strafe velocity.
   - Hit flinch: brief torso pitch-back (`+0.14 rad * hit_flash_norm`) on impact.
   - Landing squash: compresses hip/torso height smoothly by up to `-0.14m` on touchdown (`landing_squash` decays over `0.22s`).
3. **Full 360° Combat Dodge Roll (`C`)**:
   - During `dodge_timer > 0.0` (`duration = 0.42s`, normalized `u = 1.0 - dodge_timer / 0.42`):
     - Compute smooth-stepped roll angle `roll_angle = smoothstep(u) * TAU` around the horizontal axis perpendicular to `dodge_dir`.
     - Lower pivot center to `y_feet + 0.72m` (smooth tuck arc) and rotate the **entire** hierarchical trooper rig (torso, head, tucked legs, arms, rifle) together around that pivot so limbs stay 100% attached throughout the full 360° roll!
4. **Tucked Airborne Pose & Glowing Cyan Jetpack Exhaust Plumes**:
   - When `!grounded`: legs tuck smoothly (`left_leg = +0.36 rad`, `right_leg = -0.22 rad`) rather than freezing mid-stride.
   - When `jet_active`: emit twin glowing cyan additive exhaust plumes (`MeshId::BlasterBolt` / `MeshId::Cone`, color `[0.22, 0.92, 1.0, 0.88]`, emissive `3.8`, shimmering length with `sin(time * 42.0)`) anchored behind the torso pack (`local (±0.14, 0.12, +0.26)` directed downward-aft) plus an optional faint cyan point light candidate!
5. **Rifle Recoil Kick & Additive Muzzle Flash Flare**:
   - `recoil_timer` kicks the rifle backward along local `+Z` by up to `0.08m` and pitches muzzle up `0.08 rad`, decaying crisply over `0.12s`.
   - `muzzle_flash_timer` (`0.055s` on every shot, player & AI!) emits a crisp faction-tinted additive muzzle flash (`MeshId::ExplosionSphere` scaled `[0.16, 0.16, 0.30]` at the rifle barrel tip in `snapshot.additive`) so firefights look electric in both live play and deterministic captures!
6. **Strict Attachment Invariant**:
   - Compute `torso_world_pos` and `torso_rot` first; derive `head_pos`, `left/right_shoulder`, and `rifle_pos` directly from `torso_world_pos + torso_rot.mul_vec3(local_anchor)` (and `hips` from `pelvis_pos + legs_rot.mul_vec3(...)`) so every body part stays tightly connected across all poses!

#### Starfighter Animations
1. **Shimmering Throttle/Boost Exhaust Cones**:
   - Scale twin aft exhaust plumes continuously by `throttle` (`0.18` idle -> `0.48` cruise -> `0.95` boost) with high-frequency shimmer (`1.0 + 0.12 * sin(time * 38.0 + id as f32)`) and brighter HDR emissive (`1.8` -> `2.8` -> `4.2`) + subtle core flare!
2. **Eased 360° Barrel Roll**:
   - Replace linear `t * TAU` with smooth-step ease `u = t * t * (3.0 - 2.0 * t); extra_roll = u * TAU * dodge_roll_dir` so barrel rolls snap into motion and settle crisply at level wings.
3. **VTOL Hover Bob**:
   - When `pilot != Parked && near_surface && speed < 35.0`, apply subtle visual vertical float `sin(time * 3.0 + id as f32) * 0.22m` to rendered ship instance (without fighting physics floor clamp).
4. **Wingtip Muzzle Flashes**:
   - Add `muzzle_flash_timer: f32` (`0.055s`) to `Starfighter`: emit twin bright faction-colored additive flash flares at wingtip cannon tips (`±3.8` right, `+5.2` forward) whenever lasers fire!

#### Hover Tank Animations
1. **Repulsor Float Bob & Turn Bank**:
   - Add `visual_bank: f32` (smoothed from angular yaw rate) to `HoverTank`.
   - Render tank with gentle repulsor float bob `sin(time * 2.6 + id as f32) * 0.16m`, subtle pitch ripple `sin(time * 1.9 + id as f32) * 0.025 rad`, and turn bank roll `clamp(visual_bank, -0.14, 0.14)` so armored patrols look genuinely repulsor-levitated!

### 3.5 Updated Trackpad-Friendly HUD Hints & Documentation (`src/render/hud.rs`, `README.md`)
- Update Title screen & bottom-right / cursor-unlock HUD hints concisely (strict uppercase printable ASCII `32..=95`, zero overflow or overlap at `1280x720`):
  - Highlight clickless `[F]/LMB FIRE`, `[Z/ALT]/RMB ADS`, `[Q/G] MISSILE/ORD`, `[C] ROLL`, `[[]/[]] SENS`, `[T] INVERT`, and two-finger scroll support.
- Update `README.md` controls table with a dedicated **MacBook Trackpad & Keyboard-Only** quick-start guide.

---

## 4. Strict Performance, Size & Verification Guardrails

| Gate | Requirement |
|---|---|
| External crates | `0` (`Cargo.toml` remains strictly zero-dependency) |
| Stripped release binary (`target/release/orbital-front`) | `< 500 KiB` (`< 512,000 B`) locally AND on GitHub Actions CI |
| Mach-O `__TEXT` section total (`size -m`) | `<= 450,000 B` (maintaining 28-page `__TEXT` headroom; ZERO `core::num::flt2dec`) |
| Runtime performance @ `1280x720` (Apple Silicon Metal) | `>= 400 FPS` target (`>= 380 FPS` verification gate via `--bench-frames 240`) |
| Automated checks | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, green GitHub Actions CI |
| Visual QA (`--capture-dir`) | High-resolution inspection of all 7 deterministic `1280x720` PNG captures confirming expressive grounded trooper stances, muzzle flashes, zero detached limbs or crooked rifles, cinematic starfighter banking/exhausts, and crisp zero-overlap HUD hints |
| Interactive macOS smoke test | Live native window (`./target/release/orbital-front --width 1280 --height 720`) launches cleanly, handles trackpad/keyboard input without stuck keys or warp spikes, and exits cleanly |
