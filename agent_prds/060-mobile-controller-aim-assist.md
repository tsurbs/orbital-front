# PRD 060: Standard Aim Assist for Mobile (Touch) & Controller Players

## 1. Objective

Deliver authentic, industry-standard console and mobile aim assist (inspired by *Battlefront*, *Halo*, and *Apex Legends* — smooth, helpful, skill-preserving, never aimbot-like) for **Controller** (`using_gamepad`) and **Mobile Touch** (`using_touch`) players across **native macOS**, **Web / Mobile PWA**, and **native Android**, while guaranteeing **Mouse & Keyboard** stays **100% pure** (zero slowdown, zero rotational pull, zero snap, zero bullet magnetism) and exposing a persistent `AIM ASSIST` strength control (`OFF` / `LIGHT` / `STANDARD` / `STRONG`, default `STANDARD`) in `[K] CONTROLS -> [3] TUNING`.

## 2. Guardrails & Budgets

- **Zero New External Crates**: Root `Cargo.toml`, `web/wasm/Cargo.toml`, `android/Cargo.toml`, and `server/Cargo.toml` remain unchanged.
- **Zero Raw `objc_msgSend` & Zero `core::num::flt2dec`**: All new code uses pure Rust math and integer/ASCII formatting.
- **Zero Per-Frame Hot-Loop Heap Allocations**: `AimAssistState` and candidate evaluation are stack-only (`Copy`, zero `Vec` allocations).
- **Pure Uppercase ASCII HUD (`32..=95`)**: Every label, badge, and level token (`OFF`, `LIGHT`, `STANDARD`, `STRONG`, `AIM ASSIST (CTRL/TOUCH)`) strictly stays within ASCII `32..=95`.
- **Strict Multiplayer Protocol Parity**: `diff -u src/net/protocol.rs server/src/protocol.rs` remains empty.
- **Zero JNI ABI Breakage**: Android keeps existing `NativeBridge.*` signatures unchanged; Web adds only a single tiny `of_touch_mode(active: u32)` export documented in `web/wasm/ABI.md`.
- **Binary Size Budget**: macOS stripped release binary stays under `1152 KiB` (`1,179,648` bytes).

## 3. Reliable Input-Mode Eligibility (`using_touch` & `using_gamepad`)

`InputState` (`src/types.rs`) tracks both `using_gamepad: bool` and `using_touch: bool`:

```rust
pub fn aim_assist_eligible(&self) -> bool {
    self.using_gamepad || self.using_touch
}
```

- `set_touch_mode(active: bool)`: when `true`, sets `using_touch = true; using_gamepad = false;`; when `false`, clears `using_touch = false`.
- `set_touch_move(active, strafe, forward)`: whenever `active == true`, sets `using_touch = true; using_gamepad = false;`.
- `apply_gamepad_snapshot`: whenever active controller input occurs while connected, sets `using_gamepad = true; using_touch = false;`.
- **Per-Platform Tracking**:
  - **macOS (`src/platform/macos.rs`)**: Desktop mouse/trackpad/keyboard events keep `using_touch = false` and clear `using_gamepad = false`; Xbox/PlayStation/HID controllers flip `using_gamepad = true`.
  - **Web / Mobile PWA (`src/web.rs`, `web/wasm/src/lib.rs`, `web/touch.js`, `web/app.js`)**: Exposes `of_touch_mode(active: u32)`. `web/touch.js` calls `of_touch_mode(1)` on touchstart/touchmove and touch HUD interactions (preserving `using_touch = true` across touch-originated mouse/key calls). `web/app.js` calls `of_touch_mode(0)` on genuine desktop keyboard/mouse/wheel input (ignoring synthetic mouse events suppressed after touch).
  - **Native Android (`src/android.rs`)**: Defaults `using_touch = true` on `nativeInit`. `nativeTouchMove`, `nativeMouseMove` (touch-look), and `nativeMouseButton` (touch fire/zoom) maintain `using_touch = true; using_gamepad = false;` because `TouchOverlayView` owns them; active controller input in `nativeGamepad` flips to `using_gamepad = true; using_touch = false;`.

## 4. Configurable `AimAssistLevel` & `[K] CONTROLS -> TUNING`

`AimAssistLevel` (`src/controls.rs`) provides 4 levels persisted via `AIM_ASSIST=<TOKEN>` in `controls.cfg` and `localStorage.orbital_front_controls` (backwards-compatible: missing/unknown key defaults to `Standard`):

| Level | Token | `strength()` | Infantry Min Slowdown | Rotational Scale | Snap Coverage (Infantry) | Magnetism Scale |
|---|---|---:|---:|---:|---:|---:|
| `Off` | `OFF` | `0.00` | `1.00x` | `0.00x` | `0%` | `0.00x` |
| `Light` | `LIGHT` | `0.55` | `0.72x` | `0.55x` | `30%` | `0.60x` |
| `Standard` (Default) | `STANDARD` | `1.00` | `0.52x` | `1.00x` | `55%` | `1.00x` |
| `Strong` | `STRONG` | `1.35` | `0.42x` | `1.35x` | `69%` | `1.30x` |

In `[K] CONTROLS -> [3] TUNING`, a dedicated 4th card `AIM ASSIST (CTRL/TOUCH)` sits cleanly below `INVERT Y-AXIS` with `[-]` / `<LEVEL>` / `[+]` controls, a 4-tier visual gauge, full mouse/touch/keyboard (`Left`/`Right`/`A`/`D`/`Enter`) and controller (`D-Pad`/`A`) navigation, and zero layout overlap across all resolutions (`1280x720` through `3024x1964`).

## 5. The 4-Pillar Aim Assist Model (`src/sim/aim_assist.rs`)

Strictly disabled when `!input.aim_assist_eligible() || controls.aim_assist == AimAssistLevel::Off`.

### 5.1 Strict Fairness & Anti-Abuse Rules
- **Hostile Targets Only**: Enemy AI troopers, enemy online remote players (`mp.remotes`), enemy hover tanks, enemy starfighters, and enemy cruiser turrets/subsystems.
- **Solid Line-of-Sight Raycast**: Every candidate must pass `world.has_line_of_sight(origin, target_pos)` (plus `raycast_cruiser_interior` inside capital cruisers) — aim assist never slows, tracks, snaps, or bends bullets through terrain, buildings, props, or interior walls.
- **Infiltrator Cloak Respect**: Cloaked enemies (`cloak_timer > 0.0` or `STATE_CLOAKED`) are completely ignored beyond `8.0 m` (`CLOAK_DETECT_DIST`), matching AI detection rules.
- **Upper Center-of-Mass (Never Auto-Headshot)**: All infantry tracking, ADS snap, and bullet magnetism aim at chest height (`pos.y + 1.12 m`), preserving manual headshot skill.

### 5.2 Pillar 1 — Target Slowdown (Crosshair Friction)
- Smooth radial `smoothstep` falloff inside enemy outer bubble (`11.0 deg` hip, `8.0 deg` ADS, `4.5 deg` Marksman 3x scope; max range `95 m` infantry, `180 m` Marksman), with smooth distance taper from `70%..100%` of max range.
- Scales controller right-stick and touch-look angular speed down to `0.52x` (`Standard`), `0.72x` (`Light`), or `0.42x` (`Strong`) on-target.

### 5.3 Pillar 2 — Rotational Tracking Assist (Strafe / Look-Engaged)
- Engages **only** while actively moving (`move_mag > 0.12`), aiming (`look_mag > 0.04`), firing, or holding ADS — strictly **zero pull when idle/AFK**.
- Softly tracks a visible enemy inside the inner cone (`6.5 deg` hip, `4.8 deg` ADS, `3.0 deg` Marksman scope) with capped angular velocity (`0.75 rad/s` yaw, `0.45 rad/s` pitch at `Standard`, reduced while scoped), tapering smoothly to `0` at cone edge, distance limit, and dead-center without ever overshooting.

### 5.4 Pillar 3 — ADS Initial Snap-To-Target
- Triggers on `ads_just_pressed` with a `0.45 s` cooldown (preventing ADS-spam exploits).
- Acquires a visible enemy within `7.5 deg` (`4.5 deg` Marksman) and smoothly eases yaw/pitch over `0.16 s` covering `55%` of the angular gap toward chest center at `Standard`.
- Immediately cancels if the player releases ADS or strongly flicks away.

### 5.5 Pillar 4 — Subtle Bullet Magnetism (Projectile Cone Assist)
- Applies strictly to direct-fire primary infantry weapons (`gravity == 0.0`) and Hover Tank main cannon when `aim_assist_eligible()`.
- **Never** applies to secondary explosives (Thermal Frag, AV Rocket, EMP Micro-Rocket), lobbed mortars, guided missiles, or Mouse & Keyboard.
- Tight cone (`2.2 deg` hip, `1.4 deg` ADS, `0.8 deg` Marksman scoped, `1.8 deg` Hover Tank cannon at `Standard`) smoothly steers the spawned projectile direction toward visible enemy chest center.

### 5.6 Vehicle Integration
- **Hover Tank**: Turret slowdown (`10 deg` outer cone, `160 m`), soft rotational tracking (`6 deg` inner cone, `0.55 rad/s` yaw / `0.32 rad/s` pitch at `Standard`), and subtle main-cannon bullet magnetism (`1.8 deg`, `180 m`).
- **Starfighter**: Gentle nose slowdown (`9 deg` cone, `480 m`) and soft rotational tracking (`0.48 rad/s` yaw / `0.36 rad/s` pitch at `Standard`) toward enemy starfighters, hover tanks, cruiser turrets, and exterior subsystems — complementing `[X]`/`[Y]` Target Lock without fighting flight control.

## 6. Verification Gates

1. **Automated Unit Tests**: M+KB zero-assist guarantee, `AimAssistLevel::Off` zero-assist guarantee, all 4 pillars on both controller and touch, idle zero-rotational-pull check, LOS wall blocking, cloaked Infiltrator (`> 8 m` ignored, `<= 8 m` allowed), ADS snap cooldown & flick cancel, Marksman narrower scope cones, secondary explosive zero-magnetism, Hover Tank & Starfighter assist, and `controls.cfg` roundtrip + backwards-compatibility.
2. **Visual QA (`1920x1080` Metal Capture)**: `03_controls_tuning_tab.png` inspected visually to confirm crisp ASCII layout and zero overlap on `[K] CONTROLS -> [3] TUNING`.
3. **Full Multi-Platform Validation**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (root + `server/`), `./scripts/build_web.sh` + `node --check web/*.js`, `./scripts/build_android_apk.sh`, and release binary size/symbol guardrails.
