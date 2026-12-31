# PRD 046: Subtle macOS Force Touch Trackpad Haptics

## 1. Objective

Add subtle, zero-allocation **macOS Force Touch trackpad haptic feedback** to **ORBITAL FRONT** tuned for a **"slightly more tactile"** combat and UI feel using Apple's native `NSHapticFeedbackManager` (`objc2-app-kit`'s `"NSHapticFeedback"` feature, zero new crates).

The system must enhance key player combat punctuation (kills, shield breaks, CP captures, boarding/disembarking, heavy ordnance shots, target lock acquisition, weapon overheat, heavy incoming hits, hard landings, and throttled hit confirmation) while strictly preventing continuous trackpad buzzing during rapid-fire combat and remaining a strict no-op in headless captures, benchmarks, `--no-haptics` runs, unit tests, and non-macOS builds.

## 2. Guardrails & Budgets

- **Zero New Crates**: Only enable the existing `"NSHapticFeedback"` feature on `objc2-app-kit` in `Cargo.toml` (no new direct or transitive dependencies; `.github/workflows/ci.yml` curated dependency check stays green).
- **Safe `objc2` Bindings Only**: Zero raw `objc_msgSend`; actuate exclusively via typed `objc2_app_kit::NSHapticFeedbackManager::defaultPerformer()` and `NSHapticFeedbackPerformer::performFeedbackPattern_performanceTime(..., NSHapticFeedbackPerformanceTime::Now)` inside an `autoreleasepool`.
- **Zero Per-Frame Heap Allocations**: Pending cue state is a single `Option<HapticCue>` in `Simulation` and `HapticsThrottle`, with fixed-size cooldown arrays on the stack (`[f32; HapticCue::COUNT]`).
- **Pure Uppercase ASCII HUD/Menu Text**: All Pause menu text stays strictly within ASCII `32..=95`.
- **Zero `flt2dec` & Binary Size Budget**: Zero float formatting symbols; stripped release binary cleanly `< 960 KiB`.
- **Strict Headless / Test / Non-macOS Safety**: Never touch `NSHapticFeedbackManager::defaultPerformer()` during `--capture-dir`, `--bench-frames`, `--no-haptics`, `#[cfg(test)]`, or `#[cfg(not(target_os = "macos"))]`.

## 3. Platform Architecture (`src/platform/haptics.rs` & `src/platform/mod.rs`)

### 3.1 Platform-Agnostic Types

- `HapticPattern`:
  - `Alignment` (`NSHapticFeedbackPattern::Alignment`) — crisp light detent for precision confirmations (`HitConfirm`, `HeavyShot`, `TargetLock`, `WeaponOverheat`, `UiSelect`).
  - `LevelChange` (`NSHapticFeedbackPattern::LevelChange`) — distinct stepped tactile click for milestone state changes (`KillConfirm`, `ShieldBreak`, `CpCapture`, `VehicleBoard`).
  - `Generic` (`NSHapticFeedbackPattern::Generic`) — slightly fuller impact pulse for heavy physical jolts (`HeavyDamage`, `HardLanding`).
- `HapticPriority`: `Low < Medium < High`.
- `HapticCue`: 11 player-only tactile cues with deterministic `(priority, pattern, cooldown_sec)` metadata.

### 3.2 Cooldown & Same-Frame Priority Coalescing (`HapticsThrottle`)

A pure-Rust, hardware-independent state machine drives all throttling and preemption:

- **Global Cooldown**: `0.125 s` (`>= 125 ms`) minimum spacing between any two hardware actuations so dense firefights never turn into a continuous buzz.
- **Same-Frame Priority Preemption**: Calling `queue(cue)` multiple times within a tick or frame retains only the highest-priority pending cue (`cue.priority() > pending.priority()` replaces `pending`). For example, `HitConfirm` (`Low`) + `KillConfirm` (`High`) on the same tick fires **only** a single crisp `KillConfirm` (`LevelChange`) detent.
- **Per-Cue Cooldowns**: Independent per-cue cooldown timers prevent any single repeating event from monopolizing the haptic budget.
- **Suppression**: When disabled (`!enabled`), `queue` ignores new cues, `set_enabled(false)` clears any pending cue, and `resolve(dt)` returns `None`.

### 3.3 "Slightly More Tactile" Event Mapping (Player-Only)

| Cue | Priority | Pattern | Cooldown | Exact Player Event Sites |
|---|---|---|---|---|
| `KillConfirm` | `High` | `LevelChange` | `0.14 s` | Player elimination, headshot, starfighter down, hover tank destroyed, cruiser subsystem destroyed, cruiser exterior auto-turret destroyed |
| `ShieldBreak` | `High` | `LevelChange` | `0.50 s` | Player's own shield dropping from `> 0` to `0` (on-foot shield, piloted starfighter shield, piloted hover tank shield, lava drain break, or forearm riot shield shatter) |
| `CpCapture` | `High` | `LevelChange` | `0.50 s` | Player's team capturing a Command Post while the player is inside the capture zone |
| `VehicleBoard` | `High` | `LevelChange` | `0.25 s` | Boarding, hijacking, transferring into, or disembarking from a starfighter or hover tank |
| `HeavyDamage` | `Medium` | `Generic` | `0.26 s` | Player taking a heavy hit (`>= 24` damage, or explosive/vehicle projectile hit, or heavy starfighter impact) |
| `HeavyShot` | `Medium` | `Alignment` | `0.22 s` | Single-shot heavy ordnance ONLY: Charge Rail Rifle, Marksman DMR, Disruptor Pistol, Arc Scattergun, Breacher Shot, Plasma Mortar, Thermal Frag, AV Rocket, Recon Overcharge, EMP Micro-Rocket, Starfighter Concussion Missile / Proton Torpedo Salvo, Hover Tank Main Cannon & Guided Missile — **never** automatic rapid-fire rifles, carbines, SMGs, rotary chaingun, twin blasters, burst carbines, fighter lasers, or tank coax blasters |
| `TargetLock` | `Medium` | `Alignment` | `0.20 s` | Acquiring `[X]` manual target designation or completing full `100%` lock-on |
| `WeaponOverheat` | `Medium` | `Alignment` | `0.45 s` | Player weapon transitioning from cool to overheated (infantry, starfighter lasers, or hover tank coax) |
| `HardLanding` | `Medium` | `Generic` | `0.30 s` | Hard jetpack/fall touchdown (`!prev_grounded && grounded && vy <= -11.0`, excluding normal flat-ground jumps) |
| `HitConfirm` | `Low` | `Alignment` | `0.18 s` | Throttled subtle confirmation tick on player direct/splash/shield/subsystem/turret hits |
| `UiSelect` | `Low` | `Alignment` | `0.10 s` | Class switch, primary weapon swap, redeploy, and toggling haptics ON in the Pause menu |

### 3.4 macOS Actuation Wrapper (`HapticsEngine`)

`HapticsEngine` embeds `HapticsThrottle` plus a `headless: bool` guard:
- `queue(cue)` forwards to `throttle.queue(cue)` when `!headless`.
- `flush(dt)` advances `throttle.resolve(dt)` and — solely on `#[cfg(all(target_os = "macos", not(test)))]` when `!headless` — invokes:
  ```rust
  autoreleasepool(|_| {
      let performer = NSHapticFeedbackManager::defaultPerformer();
      performer.performFeedbackPattern_performanceTime(
          pattern,
          NSHapticFeedbackPerformanceTime::Now,
      );
  });
  ```

## 4. Simulation, CLI, and Pause Menu Integration

- **Simulation (`src/sim/mod.rs`, `combat.rs`, `flight.rs`, `tank.rs`, `weapons.rs`)**:
  - `Simulation` holds `pub haptics_enabled: bool` (default `true`, preserved across `rebuild_map` / `reset_match` / `return_to_title`) and zero-alloc `pending_haptic: Option<HapticCue>`.
  - `Simulation::push_haptic(cue)` coalesces by priority while enabled; `Simulation::take_haptic()` drains `pending_haptic`.
  - `MatchState` carries `&mut Option<HapticCue>` so `combat.rs` and `shields.rs` emit cues with zero allocations and strictly for player-owned/player-victim events.
- **CLI (`src/observability.rs`, `src/main.rs`)**:
  - Add `--no-haptics` flag via `pico-args` (`Config.no_haptics: bool`), documented in `Config::usage()`.
  - `main.rs` initializes `sim.haptics_enabled = !config.no_haptics` and creates `HapticsEngine::new(!config.no_haptics, config.is_headless())` strictly inside `run_interactive_mode`. Each fixed step drains `sim.take_haptic()` into `haptics.queue(...)`, syncs `haptics.set_enabled(sim.haptics_enabled)`, and flushes once per render frame with wall-clock `raw_dt`.
- **Pause Menu (`src/types.rs`, `src/render/hud.rs`, `src/sim/mod.rs`)**:
  - Add `HudState.haptics_enabled: bool` and `PauseButton::Haptics` to `menu_layout::PauseMenuLayout` (expanding the centered card from `620x274` to `620x322` in 720p logical coordinates for clean 4-button vertical spacing).
  - Keyboard hotkey `[H]` (macOS keycode `4`, already mapped to `Key::H`, zero conflict in Pause menu), Xbox `[LB]`, or clicking the button toggles `sim.haptics_enabled` live while paused without resuming or advancing simulation time.
  - Displays `[H] HAPTICS: ON` (active green highlight) or `[H] HAPTICS: OFF` (muted slate). Toggling ON immediately queues a single `HapticCue::UiSelect` tick so the player feels the tactile response immediately; toggling OFF clears any pending cue silently.

## 5. Verification Plan

1. **Throttle Unit Tests (`src/platform/haptics.rs`)**:
   - Global cooldown (`0.125 s`) prevents rapid buzz across distinct cues.
   - `HitConfirm` per-cue cooldown (`0.18 s`) throttles rapid-fire spam.
   - Same-frame priority preemption (`HitConfirm` + `KillConfirm` -> single `LevelChange`).
   - Disabled / headless suppression returns `None` and clears queued cues.
2. **Simulation & Pause Menu Integration Tests (`src/sim/mod.rs`, `src/render/hud.rs`, `src/types.rs`, `src/observability.rs`)**:
   - `--no-haptics` CLI flag parsing & help documentation.
   - Pause menu `[H]` hotkey and mouse click toggle `haptics_enabled`, emit `UiSelect` only when toggled ON, stay frozen in `GamePhase::Paused`, and preserve preference across `reset_match` / `return_to_title`.
   - Pause HUD layout non-overlap and pure uppercase ASCII (`32..=95`) verification across `720p`, `1080p`, `1440p`, and Retina sizes.
   - Combat integration: automatic rapid-fire rifles/SMGs/blasters/fighter lasers do NOT emit `HeavyShot`; heavy sniper/scatter/mortar/rocket/tank cannon/fighter missile DO emit `HeavyShot`; `[X]` lock, hit confirm, kill confirm preemption, shield break, vehicle board/disembark, weapon overheat, hard landing (`vy <= -11.0`), and player CP capture emit expected cues; AI-only events emit `None`.
3. **Visual Verification**:
   - Render a `1920x1080` Pause menu PNG showing `[H] HAPTICS: ON` cleanly centered inside the Pause card without overlap, and visually inspect at high resolution.
4. **Build & CI Gates**:
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`
   - `cargo build --release` with `0` `objc_msgSend`, `0` `flt2dec`, curated deps check passing, and stripped binary `< 960 KiB`.
