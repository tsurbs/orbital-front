# PRD 055: Mappable Controls for Controller & Keyboard/Mouse

## 1. Objective

Provide players with first-class, zero-dependency, live in-game control remapping and input tuning across both **Controller (Xbox / PlayStation / Switch / HID Gamepad)** and **Keyboard & Mouse**, accessible directly from the GPU-rendered **Title Screen** and **Pause Menu (Solo & Online)** with identical UX and persistence across **native macOS Metal** and **static WebGL2 WASM (`https://play.theourban.com/`)**.

## 2. Guardrails & Budgets

- **Zero New External Crates**: Root `Cargo.toml`, `web/wasm/Cargo.toml`, and `server/Cargo.toml` remain unchanged (no `serde`, no input/config crates).
- **Zero Raw `objc_msgSend` & Zero `core::num::flt2dec`**: Typed `objc2` bindings only; fixed-point integer formatting (`SENS=100`, `DEADZONE=14`) in config serialization and `fmt_fixed_bytes` in HUD rendering.
- **Zero Per-Frame Hot-Loop Heap Allocations**: `ControlBindings` is `Copy` and fixed-size; live input queries, deadzone rescaling, and HUD rendering perform zero heap allocations during `Playing`.
- **Pure Uppercase ASCII HUD (`32..=95`)**: Every action label, button badge, tab title, and tuning readout stays strictly within the embedded 5x7 font atlas (`32..=95`).
- **Strict Multiplayer Protocol Parity**: `diff -u src/net/protocol.rs server/src/protocol.rs` remains empty.
- **Binary & Web Budgets**: Compact `#[inline(never)]` menu/persistence helpers keep macOS stripped release binary under `1152 KiB` (`1,179,648` bytes) with clean `wasm32-unknown-unknown` builds and zero clippy warnings across root, `server`, and `web/wasm`.

## 3. Zero-Alloc `ControlBindings` Model (`src/controls.rs`)

### 3.1 `GameAction` Enum
10 core gameplay actions covering infantry, starfighter, hover tank, target lock, and tactical map:

| Index | Variant | HUD Label | Default Controller | Default Keyboard & Mouse | Smart Default Fallback |
|---:|---|---|---|---|---|
| 0 | `Fire` | `PRIMARY FIRE` | `RT` | `LMB` | `F` (when `LMB` is bound & `F` unbound — preserves Mac trackpad clickless fire) |
| 1 | `ZoomAds` | `ZOOM / ADS` | `LT` | `RMB` | `Z` / `ALT` (when `RMB` is bound & key unbound) |
| 2 | `Secondary` | `SECONDARY / ORDNANCE` | `RB` | `Q` | `G` (when `Q` is bound & `G` unbound); `RMB` in starfighter/tank |
| 3 | `JumpJet` | `JUMP / JETPACK` | `A` | `SPACE` | — |
| 4 | `DodgeRoll` | `DODGE / ROLL` | `B` | `C` | `LB` on controller (when `B` is bound & `LB` unbound) |
| 5 | `Interact` | `BOARD / INTERACT` | `X` | `E` | — |
| 6 | `TargetLock` | `TARGET LOCK` | `R3` | `X` | — |
| 7 | `Sprint` | `SPRINT / BOOST` | `L3` | `SHIFT` | `LT` boost in starfighter |
| 8 | `SwapWeapon` | `SWAP WEAPON` | `Y` | `R` | — |
| 9 | `MapToggle` | `TACTICAL MAP` | `VIEW` | `M` | `TAB` / `DPAD UP` (when default & unbound) |

*Note*: With `R3` bound to `TargetLock` and `Y` bound to `SwapWeapon` by default, 1P/3P camera toggling remains on `V` (keyboard, when unbound) and `DPAD DOWN` (controller, when unbound; plus `R3` if `TargetLock` is rebound off `R3`).

### 3.2 `KeyOrMouse` Enum & Middle Mouse Support
- `KeyOrMouse::{Key(Key), MouseLeft, MouseRight, MouseMiddle}` covering all 43 mapped keyboard keys plus left, right, and middle mouse buttons.
- Extends `InputState` (`src/types.rs`), `PlatformWindow` (`src/platform/macos.rs` via `OtherMouseDown`/`OtherMouseUp` button `2`), and `of_mouse_button` (`src/web.rs` button `1`) with `mouse_middle_down` / `mouse_middle_pressed` so `MMB` is bindable natively and on web.

### 3.3 Tuning Settings & Dynamic Deadzone
- `look_sensitivity: f32` clamped to `0.40..=2.50` (default `1.00`, synced with `[`/`]` hotkeys).
- `deadzone: f32` clamped to `0.05..=0.35` (default `0.14`, matching `STICK_DEADZONE`). `GamepadState` stores sanitized raw stick vectors so `ControlBindings::move_stick` and `ControlBindings::look_stick` apply custom radial deadzone and aim response curves dynamically on every frame across macOS, WebGL2, and unit tests.
- `invert_y: bool` (default `false`, synced with `[T]` toggle and applied consistently to vertical pitch across infantry, hover tank, and starfighter).

### 3.4 Conflict-Free Rebinding & Helpers
- `action_down(&self, action, input)` and `action_pressed(&self, action, input)` query both the active controller binding and KBM binding (plus safe unbound fallbacks for trackpad ergonomics).
- `rebind_gamepad(&mut self, action, btn)` and `rebind_kbm(&mut self, action, km)` automatically swap bindings if another `GameAction` already uses that input so no action is ever orphaned or duplicated.
- `reset_defaults(&mut self)` restores canonical defaults and tuning.
- Pure uppercase ASCII `label()` methods (`32..=95`) for `GameAction`, `GamepadButton`, and `KeyOrMouse`.

## 4. In-Game Controls Remapping Overlay (`src/render/hud.rs`, `src/sim/mod.rs`, `src/types.rs`)

### 4.1 Entry Points
- **Solo Pause Menu (`PauseMenuLayout`)**: Adds `[K] CONTROLS` (`[VIEW] CONTROLS` on gamepad) cleanly below `RESUME` with non-overlapping hitboxes across `1280x720`, `1920x1080`, `2560x1440`, `2880x1800`, and `3024x1964`.
- **Online Pause Menu (`OnlinePauseLayout`)**: Adds `[K] CONTROLS` cleanly in the left action column while keeping the WebSocket connection alive while editing bindings.
- **Title Screen**: Adds a clickable `[K] CONTROLS` button bottom-right (`x = vw - 224`, aligned vertically with top-right `[P] ONLINE` and cleanly separated from the centered `DEPLOY TO BATTLE` CTA and footer hints).

### 4.2 Controls Modal (`ControlsLayout`, `controls_open: bool`)
Works identically on native macOS Metal and browser WebGL2 via GPU-instanced `HudQuad` primitives:
- **Header Tabs**: `[1] CONTROLLER` | `[2] KEYBOARD & MOUSE` | `[3] TUNING` (clickable, keyboard `1`/`2`/`3`, or controller `LB`/`RB`).
- **Controller & KBM Tabs**: 10 spacious single-column action rows showing Action Name, subtle fallback hint (`ALT: F`, `ALT: Z / ALT`) where applicable, and a right-aligned binding badge (`RT`, `LT`, `LMB`, `SPACE`, etc.).
- **Live Listen-to-Rebind Mode**:
  - Clicking a row or pressing `Enter` / `A` highlights the row and switches its badge to pulsing **`PRESS ANY BUTTON...`** (Controller) or **`PRESS KEY / MOUSE...`** (KBM).
  - The triggering click/`Enter`/`A` is consumed before listening begins so it never self-binds on the entry frame.
  - Controller tab binds the next pressed `GamepadButton` (including `RT`/`LT` triggers; `Menu` and `Escape` cancel listen mode so Pause is never locked out).
  - KBM tab binds the next pressed `Key` or mouse button (`LMB`/`RMB`/`MMB`; `Escape` cancels listen mode).
  - Automatic conflict swap displays a concise `CONFLICT SWAPPED` notice.
- **Tuning Tab**: Crisp `[-]` / `[+]` stepper buttons and live gauges for `LOOK SENSITIVITY` (`0.40X..2.50X`), `STICK DEADZONE` (`5%..35%`), and an `INVERT Y: ON/OFF` toggle (clickable or `Up`/`Down` + `Left`/`Right`).
- **Footer Actions**: `[R] RESET DEFAULTS` (or controller `Y`) and `[ESC] BACK` (or controller `B` / `K`).

## 5. Persistence (Zero New Crates)

### 5.1 Compact ASCII Config Format (`serialize_bindings` / `parse_bindings`)
Fixed-format versioned key-value ASCII text (`V1`, `GP.<ACT>=<BTN>`, `KB.<ACT>=<KEY>`, `SENS=<40..250>`, `DEADZONE=<5..35>`, `INVERT_Y=<0|1>`) using pure integer serialization (zero `serde`, zero `flt2dec`). Unknown keys, malformed lines, out-of-range numbers, or corrupt files silently fall back to safe defaults while preserving uniqueness.

### 5.2 Platform Backends
- **Native macOS (`#[cfg(not(target_arch = "wasm32"))]`)**: Loads/saves `~/.config/orbital-front/controls.cfg` exclusively in interactive desktop mode (`run_interactive_mode` in `src/main.rs`). Headless runs (`--capture-dir`, `--bench-frames`) and `cargo test` leave persistence disabled so tests never touch user disk state.
- **Web WASM (`#[cfg(target_arch = "wasm32")]`)**: Exports `of_controls_export(out_ptr, cap) -> usize` and `of_controls_import(ptr, len)` in `src/web.rs` plus `FLAG_CONTROLS_DIRTY` (`1 << 3`) from `of_frame`. `web/app.js` hydrates on boot from `localStorage.orbital_front_controls` and persists automatically whenever `FLAG_CONTROLS_DIRTY` is raised.

## 6. Verification & Visual QA Plan

### 6.1 Automated Unit Tests
- Default bindings sanity, `RT` fires primary weapon, and D-pad never fires primary weapon.
- Live rebinding + automatic conflict swap (both controller and KBM) with zero orphaned bindings and dynamic gameplay dispatch (infantry, flight, tank, map toggle, weapon swap, custom deadzone, invert Y).
- `serialize_bindings` / `parse_bindings` roundtrip across custom bindings/tuning + malformed/corrupt/duplicate fallback safety.
- HUD layout non-overlap and pure uppercase ASCII (`32..=95`) verification for Title, Solo Pause, Online Pause, and Controls overlay (Controller tab, KBM tab, Tuning tab, and active Listen mode) across `1280x720`, `1920x1080`, `2560x1440`, `2880x1800`, and `3024x1964`.

### 6.2 Visual QA (`1920x1080` Metal Captures)
Opt-in `lookdev.rs` capture test producing deterministic `1920x1080` PNGs inspected at high resolution:
1. `01_controls_controller_tab.png`: Controls overlay open on `[1] CONTROLLER` tab showing controller bindings and live `PRESS ANY BUTTON...` remap state.
2. `02_controls_kbm_tab.png`: Controls overlay open on `[2] KEYBOARD & MOUSE` tab showing keyboard/mouse bindings, fallback hints, and clean layout.
