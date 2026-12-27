# PRD 034: Native Zero-Dependency Xbox Controller Compatibility (macOS `GameController.framework`)

## 1. Motivation & Problem Statement
*Orbital Front* currently supports keyboard, mouse, and MacBook trackpad controls, but macOS players pairing a Bluetooth or USB-C Xbox Series X|S, Xbox One, or Xbox Elite controller cannot play natively. Adding third-party gamepad crates (`gilrs`, `sdl2`, `objc2`) would violate the project's strict **zero external crates** invariant (`Cargo.toml` `[dependencies]` empty) and bloat the stripped release binary past the 760 KiB CI budget.

PRD 034 introduces first-class, zero-dependency Xbox controller support directly on macOS via Apple's native **`GameController.framework`** Objective-C runtime FFI (`GCController` / `GCExtendedGamepad`), paired with precision radial deadzone & non-linear aim response curves, trigger hysteresis, hot-plug disconnect safety, automatic input-mode detection, full end-to-end control bindings across every gameplay mode and menu screen, and dynamic pure-ASCII HUD controller prompts.

## 2. Core Architecture & Engineering Constraints

### 2.1 Strict Guardrails
- **Zero external crates**: `[dependencies]` in `Cargo.toml` remains completely empty.
- **Direct macOS FFI**: Links `#[link(name = "GameController", kind = "framework")]` on `#[cfg(target_os = "macos")]` and uses typed `objc_msgSend` casts matching `src/platform/objc.rs` and `src/platform/macos.rs`.
- **Zero per-frame heap allocations**: All polling, stick filtering, trigger hysteresis, button bitmask edge tracking, and HUD prompt substitution operate in-place on fixed-size stack/struct types.
- **Zero `core::num::flt2dec`**: All HUD formatting continues using `StrBuf` + `fmt_fixed_bytes`.
- **Pure uppercase ASCII HUD (`32..=95`)**: Every controller button prompt uses crisp ASCII glyphs (`[A]`, `[B]`, `[X]`, `[Y]`, `[RT]`, `[LT]`, `[RB]`, `[LB]`, `[DPAD]`, `[VIEW]`, `[MENU]`).
- **Encapsulation**: All FFI polling, deadzone/curve math, trigger hysteresis, and button state live in `src/platform/gamepad.rs`, with minimal surgical wiring into `src/platform/mod.rs`, `src/platform/macos.rs`, `src/types.rs`, `src/sim/mod.rs`, `src/sim/flight.rs`, `src/sim/tank.rs`, and `src/render/hud.rs`.

### 2.2 Native macOS `GameController.framework` Poller (`src/platform/gamepad.rs`)
- Queries `+[GCController controllers]` inside an `AutoreleasePool` each frame; iterates `count` and selects the first controller exposing a non-null `extendedGamepad` (`GCExtendedGamepad`).
- Reads all Xbox Series X|S / Xbox One / Elite inputs with null checks and `respondsToSelector:` guards on newer macOS selectors (`buttonMenu`, `buttonOptions`, `leftThumbstickButton`, `rightThumbstickButton`) so older macOS versions or third-party MFi controllers never crash:
  - Left Stick `(lx, ly)` & Right Stick `(rx, ry)` in `[-1.0, 1.0]` (`+X` right, `+Y` up)
  - Analog Triggers `lt`, `rt` in `[0.0, 1.0]`
  - Shoulders `lb` (`leftShoulder`), `rb` (`rightShoulder`)
  - Face buttons `a`, `b`, `x`, `y` (`buttonA`..`buttonY`)
  - D-Pad `dpad_up`, `dpad_down`, `dpad_left`, `dpad_right`
  - System buttons `menu` (`buttonMenu` = Menu/Start) & `view` (`buttonOptions` = View/Back)
  - Thumbstick clicks `l3` (`leftThumbstickButton`) & `r3` (`rightThumbstickButton`)
- Non-finite floats from hardware are sanitized to `0.0` and clamped to canonical ranges.
- **Hot-Plug Disconnect Safety**: When `controllers.count == 0` or no `extendedGamepad` is present, all analog sticks, triggers, held button masks, and edge flags immediately zero out and `using_gamepad` resets to `false`, ensuring inputs can never stick when a Bluetooth controller sleeps or disconnects.
- **High-Refresh Edge Preservation**: Rising button edges (`pressed |= cur & !down`) latch until consumed by `InputState::begin_frame()` inside the 60 Hz fixed-timestep loop, preventing dropped presses on 120 Hz ProMotion displays.

### 2.3 Precision Stick Filtering, Aim Response Curve & Trigger Hysteresis
- **Radial Deadzone (`DEADZONE = 0.14`)**:
  - Computes Euclidean magnitude `r = sqrt(x^2 + y^2)`.
  - Inputs with `r <= 0.14` return `(0.0, 0.0)`.
  - Inputs with `r > 0.14` clamp `r_clamped = min(r, 1.0)` (normalizing square-gate diagonals so `|v| <= 1.0`) and smoothly rescale `r_scaled = (r_clamped - 0.14) / (1.0 - 0.14)` into `(0.0, 1.0]` with zero jump at the deadzone boundary.
- **Non-Linear Precision Aim Response Curve (Right Stick)**:
  - Applies `r_out = r_scaled.powf(2.15)` for micro-precision aim near center.
  - Smooth C1 turn-acceleration boost above `r_scaled > 0.92` (`boost = 1.0 + 0.35 * ((r_scaled - 0.92) / 0.08)^2`) for snappy 180-degree turns at full rim deflection while remaining strictly monotonic and sign-preserving.
  - **ADS Sensitivity Scaling (`0.55x`)**: Interpolates right-stick aim sensitivity smoothly from `1.0x` to `0.55x` by `ads_factor`, while respecting user `look_sensitivity` and `invert_flight_pitch`.
- **Trigger Hysteresis (`PRESS = 0.25`, `RELEASE = 0.15`)**:
  - Transitions unpressed -> pressed when `value > 0.25`, and pressed -> released when `value < 0.15`, eliminating chatter near the actuation threshold while preserving raw analog `lt`/`rt` values `[0.0, 1.0]`.

### 2.4 Automatic Input Mode Detection
- `InputState` exposes `gamepad_connected: bool` and `using_gamepad: bool` (propagated to `HudState`).
- Any active gamepad stick deflection, trigger pull, or button press latches `using_gamepad = true`.
- Any keyboard key press, mouse click, deliberate mouse/trackpad motion, or scroll input flips `using_gamepad = false`.
- Controller disconnect immediately resets `gamepad_connected = false` and `using_gamepad = false`.

## 3. Full End-to-End Xbox Control Mappings

### 3.1 Infantry (On Foot)
| Control | Action |
|---|---|
| Left Stick | 360-degree analog movement (proportional walk/run speed) |
| Right Stick | Smooth yaw/pitch camera look (`0.55x` ADS scale, respects sensitivity & invert) |
| `RT` | Primary Fire |
| `LT` | Aim Down Sights (ADS) |
| `RB` | Secondary Ordnance / Grenade / Rocket / Optical Camo |
| `LB` / `B` | Combat Dodge Roll / Mid-Air Jet-Dash |
| `A` | Jump / Hold to Jetpack |
| `X` | Board / Exit Vehicle / Cycle Blast Door |
| `Y` | Target Lock / Cycle (`InputState::target_lock_pressed()` bridge for PRD 032) |
| `L3` | Sprint (click toggle or hold while advancing) |
| `R3` / D-Pad Down | Toggle 1P / 3P Camera |
| D-Pad Up / `View` | Toggle Expanded Tactical Map |
| D-Pad Left / Right | Cycle Unlocked Infantry Class at friendly CP / Hangar |
| `Menu` | Pause / Resume |

### 3.2 Hover Tank
| Control | Action |
|---|---|
| Left Stick | Analog hover drive & strafe |
| `L3` | Repulsor Boost |
| Right Stick | Independent Turret Yaw & Pitch |
| `RT` | Heavy Plasma Cannon |
| `RB` / `LT` | Twin Rapid Coaxial Blasters / Secondary |
| `X` | Disembark Hover Tank |
| `R3` | Toggle 1P / 3P Camera |
| `View` / D-Pad Up | Toggle Expanded Tactical Map |
| `Menu` | Pause / Resume |

### 3.3 Starfighter
| Control | Action |
|---|---|
| Left Stick Y | Throttle Up / Down |
| Left Stick X | Lateral Bank-Strafe / Roll Slip |
| Right Stick | Smooth Flight Pitch & Yaw (respects `invert_flight_pitch`) |
| `RT` | Twin Converging Laser Cannons |
| `RB` | Concussion Missile |
| `LT` / `L3` | Afterburner Boost (auto-spools throttle) |
| `LB` / `B` | Barrel Roll Dodge (flight speed) / VTOL Descend (near surface) |
| `A` | VTOL Ascend (near surface) |
| `X` | Land & Disembark |
| `Y` | Target Lock / Cycle |
| `R3` | Toggle 1P / 3P Cockpit Camera |
| `View` / D-Pad Up | Toggle Expanded Tactical Map |
| `Menu` | Pause / Resume |

### 3.4 Menus & Overlays
- **Title Screen**: `A` Deploy to Battle; D-Pad Right = Mode (`[D]`); D-Pad Left = Size (`[S]`); D-Pad Up = Terrain (`[M]`); D-Pad Down = Layout (`[L]`); `X` = New Seed (`[N]`); `Y` = Biome (`[B]`); `RB` = Weather (`[W]`).
- **Redeployment Screen**: D-Pad Left / Right (or Left Stick horizontal nudge) = Cycle friendly Spawn CP (`A`..`I` + Orbital Hangar); `LB` / `RB` = Cycle unlocked Infantry Class (`1`–`6`); `A` = Deploy.
- **Pause Screen**: `Menu` / `A` / `B` = Resume; `X` = Restart Match; `Y` = Main Menu.
- **Victory / Defeat Screen**: `A` = Rematch; `B` / `Y` = Main Menu.

## 4. Dynamic Pure-ASCII HUD Controller Prompts (`src/render/hud.rs`)
- When `hud.using_gamepad == false`, all existing keyboard/trackpad HUD strings remain 100% unchanged.
- When `hud.gamepad_connected == true`, Title displays a subtle `XBOX PAD` badge.
- When `hud.using_gamepad == true`:
  - Title bottom prompt: `[A] DEPLOY  [DPAD] MODE/MAP  [X] SEED  [Y] BIOME  [RB] WEATHER`, CTA `[A] DEPLOY TO BATTLE`.
  - Playing bottom-right footer: `RT FIRE LT ADS RB SEC LB ROLL` (Infantry) / `RT FIRE RB MSL LT BST X EXIT` (Starfighter / Hover Tank), sized to fit cleanly inside the 286-logical-px cluster at 720p, 1080p, and 1440p with zero overlap.
  - Boarding / Interact prompts automatically substitute `[E] ` -> `[X] ` (`[X] BOARD STARFIGHTER`, `[X] BOARD HOVER TANK`, `[X] LAND & DISEMBARK`, `[X] CYCLE BLAST DOOR`).
  - Redeployment, Pause, Minimap, Expanded Map, and End-of-Match screens display concise Xbox button prompts with zero overlap or overflow.

## 5. Acceptance Criteria & Verification Plan
1. **Zero Dependencies & Binary Budget**: `Cargo.toml` `[dependencies]` empty; zero `core::num::flt2dec`; stripped release binary well under the 760 KiB CI cap.
2. **Pure-Rust Math Unit Tests**:
   - Radial deadzone: `0.0 -> 0.0`, `0.13 -> 0.0`, `0.57 -> 0.50`, `1.0 -> 1.0`, diagonal `(1.0, 1.0)` normalized to `|v| <= 1.0`.
   - Aim response curve: strict monotonicity, sign preservation, smooth full-deflection boost, `0.55x` ADS scaling.
   - Trigger hysteresis: `0.20` no press, `0.30` press, `0.18` stays held, `0.10` releases.
3. **End-to-End Headless Simulation Tests**: Virtual `GamepadSnapshot -> InputState -> Simulation::step` across Title (`[A]` deploy, `[X]` seed, `[Y]` biome, `[RB]` weather, D-Pad cycling), Infantry (analog movement, right-stick look, `[RT]` fire, `[LT]` ADS, `[RB]` secondary, `[LB]`/`[B]` dodge, `[A]` jump/jetpack, `[X]` board, `[L3]` sprint, `[R3]`/`D-Pad Down` camera, `View`/`D-Pad Up` map, `D-Pad L/R` class cycle), Hover Tank, Starfighter, Redeployment (`LB`/`RB` class cycle, `D-Pad`/Left Stick spawn cycle, `A` deploy), Pause (`Menu` toggle, `X` restart, `Y` title), Endgame (`A` rematch, `B`/`Y` title), automatic mode switching, and hot-plug disconnect zeroing.
4. **HUD Prompt Verification**: Tests confirm `using_gamepad == true` renders pure uppercase ASCII Xbox prompts with zero overflow across all phases, and `using_gamepad == false` preserves existing keyboard HUD output identically.
5. **CI Verification**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo build --release` all pass GREEN on macOS CI.
