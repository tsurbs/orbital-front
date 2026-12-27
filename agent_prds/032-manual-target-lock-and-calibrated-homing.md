# PRD 032: Explicit Manual Target Lock (`[X]`) & Calibrated Lock-On Across Starfighters, Hover Tanks, and Infantry

## 1. Motivation & Problem Statement
The previous Starfighter targeting implementation suffered from overly aggressive passive lock-on and weapon auto-snap:
- **Uncommanded Passive Auto-Lock**: `update_target_lock` scanned a wide `~38.7°` (`cos > 0.78`) forward cone every frame and automatically locked onto whichever enemy drifted in front of the nose without any player input.
- **Aggressive Off-Axis Laser Convergence & Rotational Aim-Pull**: Starfighter twin wing lasers snapped directly onto `locked_target_pos` even when the target was far off-axis, and rotational aim-assist pulled yaw/pitch toward passing enemies — robbing dogfights of authentic skill-based leading.
- **Unconditional Missile Homing & Aggressive Turn Rate**: Starfighter missiles received homing guidance immediately upon launch even when `missile_lock < 1.0`, and steered via an unbounded `lerp(dt * 5.8)` that could bend unnaturally around abrupt maneuvers.
- **Missing Ground Unit Target Lock**: Hover Tanks and Infantry had no manual `[X]` target designation, cycling, or guided-ordnance lock workflow for Hover Tank Guided Missiles, Heavy AV Rockets, or Jet EMP Micro-Rockets.

PRD 032 replaces passive auto-lock with a unified, deliberate **`[X]` Manual Target Lock** system across Starfighters, Hover Tanks, and Infantry, removes aggressive off-axis laser snapping, enforces smooth `~0.75 s` lock acquisition before homing engages, calibrates realistic angularly-clamped missile turn rates, and upgrades HUD feedback with distinct Acquiring vs. Locked states and `[X] LOCK` / `[X] TGT` control hints.

## 2. Core Design & Architectural Specification

### 2.1 Input Binding (`src/types.rs`, `src/platform/macos.rs`)
- Add `Key::X = 42` to `enum Key` and bump `Key::COUNT` to `43`.
- Map macOS ANSI virtual keycode **`7 => Some(Key::X)`** in `map_macos_keycode` (between `6 => Key::Z` and `8 => Key::C`) with unit test coverage.

### 2.2 Disabling Passive Auto-Lock & Aggressive Auto-Snap
- **Starfighters**: Never passively acquire `locked_target` or charge `missile_lock` without an explicit `[X]` key-edge press. Remove rotational aim-pull and off-axis laser convergence; twin wing lasers converge strictly along the player's actual boresight aim ray (paired with a predictive **lead pip** on the manually locked target for crisp skill-based gunnery).
- **Hover Tanks & Infantry**: Never passively auto-lock homing onto random enemies. Remove aggressive rotational turret aim-pull on Hover Tanks. Preserve normal direct-aim IFF overhead chevrons and centered direct-aim readout when no manual target is locked so friend-or-foe readability remains immediate.

### 2.3 Unified Manual Designation, Cycling & Clearing (`[X]`)
Expand `LockTarget` to represent all valid hostile classes:
- `Starfighter(u32)`
- `HoverTank(u32)`
- `Trooper(u32)`
- `CruiserSubsystem(usize, usize)` (exterior orbital hardpoint)
- `CruiserInternalSubsystem(usize, usize)` (walkable interior core aboard Capital Cruisers)
- `CruiserHull(usize)` (enemy Capital Cruiser main hull)

Pressing **`[X]`** (edge-triggered) during `GamePhase::Playing` collects valid hostiles inside the unit's forward cone into a fixed-size stack buffer (zero heap allocation), sorted by angular proximity to the crosshair:

| Unit Mode | Valid Hostiles | Forward Cone | Max Range | LOS Check |
| :--- | :--- | :---: | :---: | :---: |
| **Starfighter** | Enemy Starfighters, Enemy Hover Tanks, Enemy Cruiser Subsystems & Cruiser Hull | `20°` (`cos >= 0.9397`) | `1600 m` | No (air/orbit) |
| **Hover Tank** | Enemy Hover Tanks, Low-Alt Enemy Starfighters (`y <= 520 m`), Enemy Troopers (omitting cloaked Infiltrators `> 8 m`) | `16°` (`cos >= 0.9613`) | `520 m` | Yes (`has_line_of_sight`) |
| **Infantry** | Enemy Troopers (omitting cloaked Infiltrators `> 8 m`), Enemy Hover Tanks, Low-Alt Enemy Starfighters (`y <= 520 m`), Enemy Cruiser Internal/External Subsystems | `14°` (`cos >= 0.9703`) | `360 m` | Yes (`has_line_of_sight`) |

- **Designate**: If unlocked and `>= 1` candidate is in the cone, lock the closest-to-crosshair hostile (`lock_progress = 0.0`, play crisp designation audio cue).
- **Cycle**: If already locked to a candidate inside the cone and another valid hostile is also in the cone, cycle to the next candidate (`(idx + 1) % count`, resetting `lock_progress = 0.0` and re-playing the designation cue). If the current target is outside the cone and a new candidate is in the cone, switch to the closest-to-crosshair candidate.
- **Clear**: If no other hostile is in the cone (only the current target or empty sky), clear the lock cleanly (`target = None`, `lock_progress = 0.0`, play soft disengage cue).

### 2.4 Auto-Drop Rules & Gradual Lock-On Progression (`lock_progress: 0.0..=1.0`)
- **Immediate Auto-Drop**:
  - Target dies / subsystem destroyed / cruiser hull reaches `0`.
  - Target becomes friendly or neutral (e.g., hijacked vehicle).
  - Target trooper cloaks (`cloak_timer > 0.0 && dist > 8.0 m`).
  - Target exceeds unit max range (`> 1600 m` Starfighter, `> 520 m` Hover Tank, `> 360 m` Infantry).
  - Player boards/disembarks a vehicle, dies, or resets match.
- **Timed Occlusion / Off-Axis Drop (`> 1.8 s`)**:
  - Track continuous `lost_timer` whenever target is off-axis (`> 48°` Starfighter, `> 55°` Hover Tank / Infantry) OR ground LOS is occluded; drop lock cleanly once `lost_timer > 1.8 s`, and reset `lost_timer = 0.0` immediately when re-aligned with clear LOS.
- **Gradual Acquisition & Decay**:
  - Inside active acquisition cone (`<= 18°` Starfighter, `<= 15°` Hover Tank & Infantry with clear LOS): `lock_progress` charges smoothly at **`+1.35 / s`** (`~0.74 s` full acquisition).
  - Outside active acquisition cone (or occluded): `lock_progress` decays smoothly at **`-0.90 / s`**.
  - **Audio Feedback**: Subtle crisp designation ping (`CaptureTick` at `1.18x` pitch) on `[X]` designation, soft disengage tick (`0.72x`) on manual clear, and a distinct one-shot lock-ready chirp (`1.62x`) when `lock_progress` crosses `1.0` (guarded by `lock_tone_played` so zero spam).

### 2.5 Calibrated Missile & Guided Secondary Homing (`src/sim/flight.rs`, `src/sim/tank.rs`, `src/sim/mod.rs`, `src/sim/combat.rs`)
- **Strict Full-Lock Gate**:
  - **Starfighter Concussion Missiles (`[Q]`/`RMB`)**: Homing target attached ONLY when `missile_lock >= 1.0` on the manually locked target; otherwise fires dumb-fire straight along the aim ray.
  - **Hover Tank Guided Missiles (`[Q]`/`RMB`)**: When `lock_progress >= 1.0` on a manually designated target and `missile_cooldown <= 0.0`, launches a Guided Anti-Armor Missile (`ProjectileKind::Missile`, `3.2 s` cooldown) homing onto the locked target; otherwise `[Q]`/`RMB` fires dumb-fire Twin Coaxial Blasters straight along the aim ray.
  - **Heavy AV Rockets (`[Q]`/`G`)** & **Jet EMP Micro-Rockets (`[Q]`/`G`)**: Attach `homing_target` ONLY when `lock_progress >= 1.0` on the manually locked target; otherwise fire dumb-fire straight along the aim ray.
- **Calibrated Angularly-Clamped Turn Rates**:
  - Replace unbounded `lerp(dt * 5.8)` with exact unit-sphere slerp clamped to realistic rad/s turn rates:
    - Starfighter / Tank `Missile`: `1.45 rad/s` (`~83°/s`)
    - Heavy AV `Rocket`: `1.25 rad/s` (`~72°/s`)
    - Jet `EmpRocket`: `1.65 rad/s` (`~95°/s`)
  - **Seeker Gimbal & Terrain/Cover Break**: If the target breaks outside the missile's `~78°` seeker FOV (`cos < 0.20`, e.g. sharp barrel roll or hard break) OR breaks LOS behind terrain/buildings below `1400 m`, `homing_target` clears to `None` and the missile continues ballistic dumb-fire.

### 2.6 Clean Visual HUD Feedback (`src/types.rs`, `src/render/hud.rs`)
- Add `pub has_manual_lock: bool` to `HudState`.
- **No manual target locked (`!has_manual_lock`)**: Clean uncluttered reticle; direct-aim IFF chevron, enemy HP bar, and centered direct-aim readout work normally when aiming directly at any enemy or ally.
- **Manually designated — Acquiring (`has_manual_lock && missile_lock < 0.99`)**:
  - Amber/gold tightening diamond + corner bracket around target (`target_screen_pos`), radial progress arc, `ACQUIRING` label, compact reticle progress bar, target telemetry card, and predictive **lead pip** for moving Starfighters/Hover Tanks.
- **Locked (`has_manual_lock && missile_lock >= 0.99`)**:
  - Crisp pulsing crimson/gold locked diamond + corner bracket + full lock ring, **`LOCKED [Q]`** badge, target telemetry card (name, distance, health/shield), off-screen directional edge chevron if target leaves screen, and predictive lead pip.
- **Control Hints**: Add compact **`[X] LOCK`** / **`[X] TGT`** hints in the bottom-right HUD footer (Starfighter, Hover Tank, Infantry) and Title controls strip — pure uppercase ASCII `32..=95`, zero overlap.

## 3. Acceptance Criteria & Verification Plan
1. `map_macos_keycode(7) == Some(Key::X)` and `Key::X.index() + 1 == Key::COUNT`.
2. **No passive auto-lock**: Facing an enemy directly ahead in Starfighter, Hover Tank, or Infantry for `2.0 s` without pressing `[X]` keeps `locked_target == None` and `lock_progress == 0.0`, and firing `[Q]` launches dumb-fire (`homing_target == None`).
3. **Manual `[X]` designation, cycling, clearing & stealth**: `[X]` locks closest-to-crosshair hostile; second `[X]` cycles to second hostile in cone; `[X]` facing empty sky or single target clears lock; cloaked enemy Infiltrator (`> 8 m`) cannot be locked and drops lock immediately upon cloaking.
4. **Gradual `~0.75 s` lock progression, decay, auto-drop & calibrated homing**: After `[X]`, `lock_progress < 1.0` at `0.3 s` (dumb-fire), reaches `1.0` by `~0.85 s` with one-shot lock-ready audio cue (missile/rocket homes with clamped turn rate), decays when turning away `> 25°`, drops after `> 1.8 s` off-axis/occluded, and drops immediately on target death/friendly hijack/out-of-range.
5. **Quality, Binary Gate & Visual QA**: Zero external crates, zero `flt2dec`, pure uppercase ASCII HUD, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, stripped release binary `<= 760 KiB`, and high-res Metal PNG visual inspection of Starfighter manual `[X]` lock-on (bracket + lead pip + `[X] LOCK` footer) and ground unit `[X]` target lock.
