# PRD 062: Expanded Expressive Haptics for Controller & Mobile Modes (Trackpad Unchanged)

## 1. Objective

Dramatically expand tactile richness, gameplay event coverage, and expressive dynamic range across **all non-trackpad input modes**:

1. **Native macOS Game Controllers** (Xbox, PlayStation DualSense / DualShock 4, MFi via `GCController.haptics()` + Apple CoreHaptics `CHHapticEngine`).
2. **Web Browser Game Controllers** (Chrome, Edge, Firefox, Safari via W3C `vibrationActuator.playEffect("dual-rumble", ...)` and legacy `hapticActuators[0].pulse(...)`).
3. **Mobile Web Browsers** (touch gameplay without a connected controller via `navigator.vibrate(...)` with single-pulse ticks and multi-beat signature arrays).
4. **Native Android Phone Vibration** (API 26+ `VibrationEffect.createOneShot` & `createWaveform`).
5. **Native Android Game Controllers** (API 31+ dual-motor `CombinedVibration` with `createOneShot` & `createWaveform`, plus pre-API 31 single-motor fallback).

**Strict Non-Negotiable Invariant**: **MacBook Force Touch trackpad haptics remain 100% unchanged** — identical subtle 11 cues (`0..=10`), identical `GLOBAL_COOLDOWN_SEC = 0.125 s`, identical per-cue trackpad cooldowns, identical `HapticPattern` detents, and **zero** additional trackpad buzz or preemption from the 11 new rich rumble cues.

---

## 2. Dual-Channel Architecture (`src/platform/haptics.rs`)

### 2.1 Independent Trackpad & Rumble Channels

`HapticsEngine` owns two strictly decoupled, zero-allocation throttles:

| Channel | Throttle Type | Eligible Cues | Global Cooldown | Outputs |
|---|---|---|---:|---|
| **Trackpad** | `HapticsThrottle` | `cue.trackpad_enabled() == true` (`0..=10` only) | `0.125 s` (`GLOBAL_COOLDOWN_SEC`) | macOS `NSHapticFeedbackManager::defaultPerformer()` (`actuate_trackpad`) |
| **Rich Rumble** | `RumbleThrottle` | **All 22 cues** (`0..=21`) | `0.055 s` (`RUMBLE_GLOBAL_COOLDOWN_SEC`) | macOS CoreHaptics controller (`actuate_controller`), Web `of_haptics_take()` -> `dispatchWebHaptic`, Android `nativeTakeHaptic()` -> `HapticsBridge.trigger` |

Key architectural guarantees:
- **Zero Trackpad Contamination**: `HapticsThrottle::queue` ignores every cue where `!cue.trackpad_enabled()`. Calling `HapticsEngine::flush(dt)` on macOS resolves `trackpad.resolve_cue(dt)` and `rumble.resolve_cue(dt)` independently so dense controller recoil (`PrimaryShot`, `VehicleFire`, `JetpackPulse`, `AfterburnerPulse`) never touches the trackpad or blocks a trackpad detent via global cooldown.
- **Dual-Slot Per-Tick Latch (`PendingHaptics`)**: `Simulation` maintains `PendingHaptics { trackpad: Option<HapticCue>, rumble: Option<HapticCue> }`. When an event maps to a PRD 046 trackpad cue AND a richer PRD 062 controller cue on the same tick (e.g., Hover Tank main cannon -> `HeavyShot` on trackpad + `VehicleFire` on rumble; Headshot -> `HitConfirm` on trackpad + `HeadshotConfirm` on rumble; Subsystem Destroy -> `KillConfirm` on trackpad + `SubsystemDestroy` on rumble; Starfighter/Infantry Ordnance -> `HeavyShot` on trackpad + `OrdnanceLaunch` on rumble), both channels resolve cleanly without interfering with each other.
- **Unified Pause Toggle & CLI Gating**: Pause `[H] HAPTICS: ON/OFF` (gamepad `[LB]`) and `--no-haptics` / headless runs disable **both** channels atomically, clearing pending slots, clearing `pending_rumble_packed = 0`, and stopping any active native CoreHaptics engine.
- **Strictly Player-Only**: AI-on-AI combat never triggers haptics. `ExplosionNear` triggers only for blasts/vehicle explosions within `24.0 m` of the living player (or `40.0 m` for nearby dogfight starfighter explosions while piloting a starfighter) during `GamePhase::Playing`.

---

## 3. Complete 22-Cue Catalog & Calibration

### 3.1 Original 11 Cues (`0..=10`, `trackpad_enabled() == true`)

Trackpad `Priority`, `HapticPattern`, and `Trackpad CD` are **100% unchanged from PRD 046**. Rumble `duration_ms`, `strong`, `weak`, `sharpness`, and `Rumble CD` are upgraded for expressive full-range `[0.0, 1.0]` controller & phone feel:

| `HapticCue` | ID | Tag | Priority | Trackpad Pattern | Trackpad CD | Rumble CD | `dur_ms` | `strong` | `weak` | `sharp` | CoreHaptics / Multi-Beat |
|---|---:|---:|---|---|---:|---:|---:|---:|---:|---:|---|
| `KillConfirm` | `0` | `1` | `High` | `LevelChange` | `0.14 s` | `0.10 s` | `110` | `0.72` | `0.55` | `0.82` | Multi-event (snap + punch) |
| `ShieldBreak` | `1` | `2` | `High` | `LevelChange` | `0.50 s` | `0.32 s` | `140` | `0.85` | `0.72` | `0.68` | Multi-event (shatter + drop) |
| `CpCapture` | `2` | `3` | `High` | `LevelChange` | `0.50 s` | `0.40 s` | `135` | `0.65` | `0.45` | `0.74` | Multi-event (rising chime) |
| `VehicleBoard` | `3` | `4` | `High` | `LevelChange` | `0.25 s` | `0.20 s` | `80` | `0.55` | `0.28` | `0.58` | Continuous |
| `HeavyDamage` | `4` | `5` | `Medium` | `Generic` | `0.26 s` | `0.16 s` | `145` | `0.92` | `0.60` | `0.35` | Continuous |
| `HeavyShot` | `5` | `6` | `Medium` | `Alignment` | `0.22 s` | `0.12 s` | `75` | `0.62` | `0.38` | `0.76` | Continuous |
| `TargetLock` | `6` | `7` | `Medium` | `Alignment` | `0.20 s` | `0.16 s` | `40` | `0.00` | `0.32` | `0.92` | Transient |
| `WeaponOverheat` | `7` | `8` | `Medium` | `Alignment` | `0.45 s` | `0.35 s` | `105` | `0.38` | `0.62` | `0.85` | Continuous |
| `HardLanding` | `8` | `9` | `Medium` | `Generic` | `0.30 s` | `0.22 s` | `95` | `0.70` | `0.28` | `0.28` | Continuous |
| `HitConfirm` | `9` | `10` | `Low` | `Alignment` | `0.18 s` | `0.075 s` | `28` | `0.00` | `0.30` | `0.95` | Transient |
| `UiSelect` | `10` | `11` | `Low` | `Alignment` | `0.10 s` | `0.08 s` | `22` | `0.00` | `0.18` | `0.95` | Transient |

### 3.2 New 11 Rich Rumble-Only Cues (`11..=21`, `trackpad_enabled() == false`)

Never routed to `NSHapticFeedbackManager` / MacBook Force Touch trackpad:

| `HapticCue` | ID | Tag | Priority | Rumble CD | `dur_ms` | `strong` | `weak` | `sharp` | CoreHaptics / Multi-Beat | Gameplay Triggers |
|---|---:|---:|---|---:|---:|---:|---:|---:|---|---|
| `PrimaryShot` | `11` | `12` | `Low` | `0.075 s` | `22` | `0.14` | `0.28` | `0.88` | Transient | Infantry rifle / carbine / SMG / repeater primary fire |
| `VehicleFire` | `12` | `13` | `Medium` | `0.095 s` | `42` | `0.52` | `0.32` | `0.62` | Continuous | Hover Tank main cannon & coax fire; Starfighter laser cannons |
| `OrdnanceLaunch` | `13` | `14` | `Medium` | `0.18 s` | `65` | `0.68` | `0.42` | `0.58` | Continuous | Grenades, AV/EMP rockets, tank/fighter missiles & torpedoes, cloak, dome shield, overcharge, repair pulse |
| `HeadshotConfirm` | `14` | `15` | `High` | `0.12 s` | `48` | `0.45` | `0.88` | `0.96` | Multi-event (double snap) | Landing a headshot hit or headshot kill |
| `LightDamage` | `15` | `16` | `Low` | `0.16 s` | `36` | `0.34` | `0.22` | `0.48` | Transient | Non-heavy damage taken (`< 24 dmg`), riot-shield blocks, light scrapes/fall/lava |
| `ExplosionNear` | `16` | `17` | `High` | `0.24 s` | `155` | `0.90` | `0.30` | `0.22` | Continuous | Blast/tank/vehicle detonation within `24 m` of player (`40 m` in-flight dogfight kills) |
| `DashBurst` | `17` | `18` | `Medium` | `0.18 s` | `45` | `0.48` | `0.36` | `0.66` | Continuous | Infantry dodge roll, Jet Commando mid-air jet-dash, Starfighter barrel roll |
| `JetpackPulse` | `18` | `19` | `Low` | `0.14 s` | `35` | `0.22` | `0.18` | `0.42` | Transient | Rhythmic thruster rumble while actively jetpack-thrusting / hovering |
| `AfterburnerPulse` | `19` | `20` | `Low` | `0.15 s` | `48` | `0.36` | `0.24` | `0.38` | Continuous | Starfighter boost / speed-surge, atmospheric re-entry, orbital boundary crossing |
| `SubsystemDestroy` | `20` | `21` | `High` | `0.40 s` | `210` | `1.00` | `0.65` | `0.45` | Multi-event (core blast + shockwave) | Destroying a Capital Cruiser subsystem or crippling a Capital Cruiser |
| `PlayerEliminated` | `21` | `22` | `High` | `0.50 s` | `190` | `0.92` | `0.40` | `0.25` | Multi-event (fatal impact + fade) | Player eliminated on foot, in Hover Tank, or in Starfighter |

### 3.3 Zero-Breakage 32-Bit Packed Wire Format (`pack_u32` / `unpack_u32`)

```
bits  0..=7  : duration_ms.min(255) as u8   (1..=210)
bits  8..=15 : quantize_u8(strong)          (0..=255)
bits 16..=23 : quantize_u8(weak)            (0..=255)
bits 24..=31 : (cue_id + 1) as u8           (1..=22; 0x0000_0000 = none)
```

WASM (`of_haptics_take() -> u32`) and Android JNI (`nativeTakeHaptic() -> jint`) require **zero** ABI changes and zero new exports/imports.

---

## 4. Platform Rumble Backends

### 4.1 Native macOS CoreHaptics (`src/platform/haptics.rs`)
- `macos_controller_haptics::build_pattern` constructs cached multi-event `CHHapticPattern`s (zero hot-loop allocations, cached across `[Option<Retained<CHHapticPattern>>; 22]`) for `KillConfirm`, `HeadshotConfirm`, `ShieldBreak`, `CpCapture`, `SubsystemDestroy`, and `PlayerEliminated`, and single calibrated `Transient` (`<= 40 ms`) or `Continuous` (`> 40 ms`) events across full `[0.0, 1.0]` intensity for all remaining cues.

### 4.2 Web Controllers & Mobile Web (`web/app.js`)
- Connected controllers: `gp.vibrationActuator.playEffect("dual-rumble", { startDelay: 0, duration, strongMagnitude, weakMagnitude })` (with legacy `gp.hapticActuators[0].pulse` fallback).
- Mobile browsers without a controller (`navigator.vibrate`):
  - Signature high-impact cues use crisp multi-beat vibration arrays `[ms, gap, ms]`:
    - `KillConfirm` (tag `1`): `[38, 28, 52]`
    - `ShieldBreak` (tag `2`): `[45, 25, 75]`
    - `CpCapture` (tag `3`): `[35, 35, 65]`
    - `HeadshotConfirm` (tag `15`): `[24, 20, 32]`
    - `SubsystemDestroy` (tag `21`): `[85, 35, 110]`
    - `PlayerEliminated` (tag `22`): `[90, 30, 70]`
  - Rapid ticks and continuous pulses vibrate cleanly for `clamp(duration, 14, 140)` ms (no longer silently dropping `< 30 ms` cues).

### 4.3 Native Android Phone & Controllers (`HapticsBridge.kt`)
- Signature high-impact cues (`1, 2, 3, 15, 21, 22`) emit crisp multi-beat `VibrationEffect.createWaveform(timings, amplitudes, -1)` across **both** dual-motor controllers (`CombinedVibration.startParallel()` on API 31+) and Android phones (`systemVibrator` on API 26+).
- Rapid combat ticks (`PrimaryShot`, `HitConfirm`, `JetpackPulse`, `AfterburnerPulse`, `DashBurst`, `VehicleFire`, etc.) use ultra-snappy `VibrationEffect.createOneShot(durationMs, amplitude)`.

---

## 5. Guardrails & Verification Gates

- **Zero new crates** across root, `server/`, `web/wasm/`, and `android/rust/`.
- **Zero `objc_msgSend`** literals in `src/`, **zero `core::num::flt2dec`**, empty `diff -u src/net/protocol.rs server/src/protocol.rs`.
- **macOS release binary `< 1152 KiB`**; **22/22 Android JNI symbols** preserved; **6 `env.js_*` WASM imports** preserved.
- **Unit & Integration Tests**:
  - `src/platform/haptics.rs`: verify all 11 new cues have `trackpad_enabled() == false` and are 100% ignored by `HapticsThrottle` & `HapticsEngine::flush`; verify all 11 original cues fire identically on trackpad with `0.125 s` cooldown; verify `RumbleThrottle` fires all 22 cues with `0.055 s` cooldown; verify `pack_u32` / `unpack_u32` round-trip across all 22 cues; verify Pause `[H] OFF` disables both channels cleanly.
  - `src/sim/mod.rs`: verify player primary fire, dodge/jet-dash, jetpack, tank fire, starfighter afterburner, nearby explosion, headshot, light damage, subsystem destroy, bonus class unlock, and player elimination queue the expected rumble cues while keeping trackpad unchanged and keeping AI-only actions silent.
  - `android/app/src/test/`: JVM unit tests covering `HapticsBridge.unpack` across all 22 tags and multi-beat waveform vs one-shot selection.
- **Full Multi-Platform Validation**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (root, `server/`, `web/wasm/`, `android/rust/`), `cargo test` (root + `server/`), `./scripts/build_web.sh`, `node --check web/*.js`, `./scripts/build_android_apk.sh`, `cd android && ./gradlew test`, and all GitHub Actions CI jobs green.
