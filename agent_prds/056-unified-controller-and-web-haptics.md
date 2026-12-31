# PRD 056: Unified Trackpad & Controller Haptics (Native macOS & Web)

## 1. Objective

Extend ORBITAL FRONT's subtle, zero-allocation haptics system (originally introduced for macOS Force Touch trackpads in PRD 046 / PR #53) to provide **unified tactile feedback across both Native macOS and Browser Web builds**, covering:

1. **Native macOS Force Touch Trackpad** (existing `NSHapticFeedbackManager::defaultPerformer()`, preserved 100% intact).
2. **Native macOS Game Controllers** (Xbox, PlayStation DualSense / DualShock 4, MFi) via `GCController.haptics()` + Apple **CoreHaptics** (`CHHapticEngine`, `CHHapticEvent`, `CHHapticPattern`, `CHHapticPatternPlayer`).
3. **Web Browser Game Controllers** (Chrome, Edge, Firefox, Safari) via W3C Gamepad Haptics (`gp.vibrationActuator.playEffect("dual-rumble", ...)`) and legacy `gp.hapticActuators[0].pulse(...)` fallback.
4. **Pause Menu Toggle Parity**: `[H] HAPTICS: ON/OFF` (and `[LB]` on gamepad, plus click) works identically across both Native macOS and Web (offline and online pause menus).

## 2. Honest Platform Reality

| Surface | Native macOS | Web Browser (Chrome / Edge / Safari / Firefox) |
|---|---|---|
| **MacBook Force Touch Trackpad** | **Supported (Live since PR #53)** via `NSHapticFeedbackManager::defaultPerformer()` (`Alignment`, `LevelChange`, `Generic` detents). Kept 100% intact. | **Not Possible in Browsers**: Neither W3C standards nor WebKit/Chromium expose Apple's Force Touch Taptic Engine API to web pages. As a harmless mobile-only fallback when no controller haptic actuator is present and `duration >= 30 ms`, `web/app.js` calls `navigator.vibrate(Math.min(duration, 60))` (no-op on macOS Chrome/Safari). |
| **Xbox / DualSense / Gamepad** | **Supported (This PRD)** via `GameController.framework` (`GCController.haptics()`) + `CoreHaptics.framework` (`CHHapticEngine` on `GCHapticsLocalityDefault`). | **Supported (This PRD)** via W3C `gp.vibrationActuator.playEffect("dual-rumble", { startDelay: 0, duration, strongMagnitude, weakMagnitude })`, with fallback to `gp.hapticActuators[0].pulse(magnitude, duration)`. |

## 3. Guardrails & Budgets

- **Zero Raw `objc_msgSend`**: All Objective-C calls use typed `objc2` crates (`objc2-app-kit`, `objc2-game-controller`, `objc2-core-haptics`) and `objc2::msg_send!` where `objc2-game-controller 0.3.2` lacks a macOS cfg gate for Apple's macOS 11+ `-[GCDeviceHaptics createEngineWithLocality:]` method. Zero literal `objc_msgSend` symbols in `src/`.
- **Zero `core::num::flt2dec`**: No float-to-decimal formatting linked into the release binary.
- **Zero Per-Frame Hot-Loop Heap Allocations**:
  - `HapticsThrottle` remains stack-allocated (`Option<HapticCue>`, `[f32; HapticCue::COUNT]`).
  - Native macOS CoreHaptics caches `[Option<Retained<CHHapticPattern>>; HapticCue::COUNT]` and `[Option<Retained<ProtocolObject<dyn CHHapticPatternPlayer>>>; HapticCue::COUNT]` lazily per cue so repeated triggers invoke `startAtTime:CHHapticTimeImmediate` with zero heap allocations, and idle frames perform zero ObjC calls.
  - Web exports a single zero-allocation `of_haptics_take() -> u32` C-ABI function (no linear-memory allocations, no new `env.js_*` host imports).
- **WASM Zero New Crates**: `web/wasm` keeps zero external WASM/JS crates and exactly **6** `env.js_*` host imports.
- **Pure Uppercase ASCII (`32..=95`)**: All HUD and Pause menu strings stay strictly within ASCII `32..=95`.
- **Shared Multiplayer Protocol Identity**: `diff -u src/net/protocol.rs server/src/protocol.rs` remains empty.
- **macOS Binary Budget**: Stripped release binary stays cleanly `< 1152 KiB` (`1,179,648 B`).
- **Strict Headless / Disabled / Test Safety**: `--capture-dir`, `--bench-frames`, `--no-haptics`, `#[cfg(test)]`, and `#[cfg(not(target_os = "macos"))]` never touch `NSHapticFeedbackManager`, `GCController`, or `CHHapticEngine`.

## 4. Shared Dual-Motor Rumble Profile (`src/platform/haptics.rs`)

### 4.1 `RumbleSpec` & 1:1 `HapticCue` Table

All 11 existing player-only `HapticCue` events reuse the proven `HapticsThrottle` (`0.125 s` global cooldown, per-cue cooldowns, `High > Medium > Low` same-frame priority preemption) so dense automatic fire never turns into a fatiguing continuous buzz.

`HapticCue::rumble_profile(self) -> RumbleSpec` maps each cue 1:1 to calibrated **subtle & crisp** dual-motor parameters (`strong` = low-frequency heavy mass, `weak` = high-frequency crisp motor, `sharpness` = CoreHaptics harmonic sharpness in `[0.0, 1.0]`):

| `HapticCue` | `cue_id` | Priority | Trackpad Pattern | Cooldown | `duration_ms` | `strong` | `weak` | `sharpness` | CoreHaptics Event |
|---|---:|---|---|---:|---:|---:|---:|---:|---|
| `KillConfirm` | `0` | `High` | `LevelChange` | `0.14 s` | `95` | `0.55` | `0.35` | `0.80` | Continuous |
| `ShieldBreak` | `1` | `High` | `LevelChange` | `0.50 s` | `120` | `0.65` | `0.55` | `0.65` | Continuous |
| `CpCapture` | `2` | `High` | `LevelChange` | `0.50 s` | `110` | `0.45` | `0.30` | `0.70` | Continuous |
| `VehicleBoard` | `3` | `High` | `LevelChange` | `0.25 s` | `70` | `0.40` | `0.20` | `0.60` | Continuous |
| `HeavyDamage` | `4` | `Medium` | `Generic` | `0.26 s` | `130` | `0.75` | `0.45` | `0.35` | Continuous |
| `HeavyShot` | `5` | `Medium` | `Alignment` | `0.22 s` | `65` | `0.38` | `0.22` | `0.75` | Continuous |
| `TargetLock` | `6` | `Medium` | `Alignment` | `0.20 s` | `38` | `0.00` | `0.22` | `0.90` | Transient |
| `WeaponOverheat` | `7` | `Medium` | `Alignment` | `0.45 s` | `90` | `0.25` | `0.45` | `0.85` | Continuous |
| `HardLanding` | `8` | `Medium` | `Generic` | `0.30 s` | `85` | `0.50` | `0.18` | `0.30` | Continuous |
| `HitConfirm` | `9` | `Low` | `Alignment` | `0.18 s` | `28` | `0.00` | `0.18` | `0.95` | Transient |
| `UiSelect` | `10` | `Low` | `Alignment` | `0.10 s` | `22` | `0.00` | `0.12` | `0.95` | Transient |

### 4.2 Zero-Allocation Packed `u32` ABI (`HapticCue::pack_u32`)

```
bits  0..=7  : duration_ms.min(255) as u8
bits  8..=15 : quantize_u8(strong)  (round(clamp(strong, 0..=1) * 255))
bits 16..=23 : quantize_u8(weak)    (round(clamp(weak,   0..=1) * 255))
bits 24..=31 : (cue_id + 1) as u8   (1..=11; 0x0000_0000 unambiguously means none)
```

### 4.3 `HapticsThrottle` & `HapticsEngine` Extensions

- `HapticsThrottle::resolve_cue(&mut self, dt: f32) -> Option<HapticCue>`: advances global and per-cue cooldowns and returns the winning `HapticCue`. `resolve(dt)` delegates to `resolve_cue(dt).map(HapticCue::pattern)` for full backwards compatibility.
- `HapticsEngine::flush(&mut self, dt: f32) -> Option<HapticPattern>`: resolves winning `HapticCue` and, on interactive macOS builds (`!headless`), actuates **both** `NSHapticFeedbackManager::defaultPerformer()` (trackpad) and the lazy CoreHaptics controller engine (when a controller with `.haptics()` is attached).
- `HapticsEngine::flush_rumble(&mut self, dt: f32) -> Option<HapticCue>`: resolves winning `HapticCue` without invoking native OS APIs and latches `cue.pack_u32()` for zero-allocation readout via `take_rumble_packed() -> u32`.
- `HapticsEngine::set_enabled(false)` clears pending throttle cues, clears `pending_rumble_packed = 0`, and stops any active native controller haptic engine cleanly.

## 5. Native macOS CoreHaptics Controller Bridge (`src/platform/haptics.rs`)

### 5.1 Dependencies (`Cargo.toml` & `.github/workflows/ci.yml`)

- Under `[target.'cfg(target_os = "macos")'.dependencies]`:
  - Add `"GCDeviceHaptics"` feature to `objc2-game-controller`.
  - Add `objc2-core-haptics = { version = "0.3.2", default-features = false, features = ["std", "CHHapticEngine", "CHHapticEvent", "CHHapticParameter", "CHHapticPattern", "CHHapticPatternPlayer", "block2"] }` (no `objc2-avf-audio`).
- Add `objc2-core-haptics` to `ALLOWED` in `.github/workflows/ci.yml`.

### 5.2 Runtime Lifecycle & Safety

- Guarded strictly behind `#[cfg(all(target_os = "macos", not(test)))]` and `!self.headless`.
- On a resolved `HapticCue`:
  1. Keep `NSHapticFeedbackManager::defaultPerformer()` firing for MacBook trackpad feedback.
  2. Query `GCController::controllers()` inside `autoreleasepool` for the first connected controller with `.extendedGamepad()` and `.haptics()` (falling back to any connected controller with `.haptics()`).
  3. If no haptic-capable controller is connected, release any stale cached `CHHapticEngine` and return cleanly.
  4. Compare live controller pointer identity against the cached `Retained<GCController>`. If the controller changed, disconnected, or flagged `needs_rebuild`, drop the old engine and create a new `CHHapticEngine` via `-[GCDeviceHaptics createEngineWithLocality:GCHapticsLocalityDefault]` (guarded with `respondsToSelector` and called via typed `objc2::msg_send!` because `objc2-game-controller 0.3.2` omits `target_os = "macos"` on that method's cfg attribute).
  5. Configure `setPlaysHapticsOnly(true)`, `setAutoShutdownEnabled(true)`, and thread-safe `AtomicBool` `stoppedHandler` / `resetHandler` callbacks (`RcBlock` kept alive in state and cleared on `Drop`).
  6. Lazily build and cache `[Option<Retained<CHHapticPattern>>; HapticCue::COUNT]` and `[Option<Retained<ProtocolObject<dyn CHHapticPatternPlayer>>>; HapticCue::COUNT]`:
     - `duration_ms <= 40` (`UiSelect`, `HitConfirm`, `TargetLock`): `CHHapticEventTypeHapticTransient` (`intensity = max(strong, weak)`, `sharpness`).
     - `duration_ms > 40`: `CHHapticEventTypeHapticContinuous` (`intensity = max(strong, weak)`, `sharpness`, `duration = duration_ms * 0.001`).
  7. Start the cached player with `startAtTime_error(CHHapticTimeImmediate)`. If the engine auto-shutdown or stopped, attempt a single clean `startAndReturnError()`, rebuild the player, and retry once; on repeated error mark `needs_rebuild = true` and return silently without ever panicking.

## 6. Web Controller Haptics (`src/web.rs`, `web/wasm/src/lib.rs`, `web/wasm/ABI.md`, `web/app.js`)

### 6.1 WASM C-ABI Export

- `WebEngine` holds `haptics: HapticsEngine::new(true, false)` synchronized with `eng.sim.haptics_enabled` on every fixed tick and frame so Pause `[H] HAPTICS: ON/OFF` (and `[LB]`) toggles web haptics live.
- Each fixed tick routes `if let Some(cue) = eng.sim.take_haptic() { eng.haptics.queue(cue); }`.
- After the fixed-step loop in `of_frame(dt_sec)`, `eng.haptics.flush_rumble(raw_dt)` resolves at most one winning cue into `HapticsEngine`'s latched packed `u32`.
- New exported function (re-exported in `web/wasm/src/lib.rs` and documented in `web/wasm/ABI.md`):
  - `of_haptics_take() -> u32`: returns and clears the pending packed `u32` rumble descriptor (`0` if none). Zero new `env.js_*` host imports.

### 6.2 Browser Runtime (`web/app.js`)

- `pollGamepad()` retains `state.activeGamepad` for the current frame (cleared on disconnect / no pad).
- Right after `of_frame(dtSec)`, if `typeof state.exports.of_haptics_take === 'function'`, read `const packed = state.exports.of_haptics_take() >>> 0;`.
- If `packed !== 0`, unpack `duration = packed & 0xFF`, `strongMagnitude = ((packed >>> 8) & 0xFF) / 255`, `weakMagnitude = ((packed >>> 16) & 0xFF) / 255`:
  1. Active connected gamepad with `vibrationActuator.playEffect`: call `gp.vibrationActuator.playEffect('dual-rumble', { startDelay: 0, duration, strongMagnitude, weakMagnitude }).catch(() => {})` (`lastDevice = 'gamepad-dual-rumble'`).
  2. Else active connected gamepad with `hapticActuators[0].pulse`: call `gp.hapticActuators[0].pulse(Math.max(strongMagnitude, weakMagnitude), duration).catch(() => {})` (`lastDevice = 'gamepad-pulse'`).
  3. Else if `typeof navigator.vibrate === 'function'` and `duration >= 30`: call `navigator.vibrate(Math.min(duration, 60))` (`lastDevice = 'navigator-vibrate'`).
  4. Otherwise `lastDevice = 'none'`.
- Expose `haptics: { lastPacked, count, lastDevice }` inside `window.__orbitalFront.getStats()` for automated verification.

## 7. Verification Plan

1. **Pure-Rust Unit Tests (`src/platform/haptics.rs`)**:
   - Every `HapticCue` rumble profile matches the PRD 056 table (`duration_ms` in `1..=255`, `strong`/`weak`/`sharpness` in `[0.0, 1.0]`, CoreHaptics intensity/transient helpers).
   - `pack_u32` / `unpack_u32` roundtrip across all 11 cues (`packed != 0`, exact `cue_id`, exact `duration_ms`, quantized `strong`/`weak` within `<= 0.5 / 255`).
   - `HapticsThrottle::resolve_cue` and `HapticsEngine::flush_rumble` + `take_rumble_packed` verify priority preemption, global & per-cue cooldowns, single-consumption clearing to `0`, Pause toggle disabling/re-enabling suppression, and headless suppression.
2. **Web Build & Static Checks**:
   - `for f in web/app.js web/webgl2.js web/audio-worklet.js; do node --check "$f"; done`
   - `./scripts/build_web.sh`
   - Verify WASM binary imports remain strictly the 6 `env.js_*` functions and exports include `of_haptics_take`.
3. **Full CI Gate Suite**:
   - `cargo fmt --check` (root, `web/wasm`, `server`)
   - `diff -u src/net/protocol.rs server/src/protocol.rs`
   - `cargo clippy --all-targets -- -D warnings` (root, `server`, `web/wasm` on `wasm32-unknown-unknown`)
   - `cargo test` (root + `server`)
   - `cargo build --release` verifying `< 1152 KiB`, `0` `flt2dec`, `0` raw `objc_msgSend`, and curated direct dependency check.
