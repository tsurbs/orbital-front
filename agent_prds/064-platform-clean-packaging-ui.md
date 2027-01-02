# PRD 064 — Platform-Clean Packaging & Input-Aware UI (Zero Keyboard Clutter on Mobile)

## 1. Goal & Motivation

ORBITAL FRONT ships one pure-Rust engine across three distinct platforms: **macOS Metal**, **WebGL2 / WebAssembly PWA** (Desktop & Mobile), and **Native Android arm64 APK** (GLES 3.0 + AAudio). Prior to PRD 064:

1. Mobile/touch screens displayed desktop keyboard prefixes (`[D]`, `[S]`, `[M]`, `[B]`, `[W]`, `[N]`, `[F]`, `[P]`, `[K]`, `[Q]`, `[E]`, `[R]`, `[H]`, `[L]`, `[X]`, `[ESC]`, `[1]..[6]`, `WASD/IJKL/LMB/RMB`) and opened the Controls menu onto the irrelevant `KEYBOARD & MOUSE` tab.
2. Mobile release targets (`aarch64-linux-android`, `wasm32-unknown-unknown`) still compiled desktop-only modules (`src/sim/capture.rs`, `src/render/png.rs`, `src/render/shaders.rs`, `src/net/ws_plain.rs`, `src/observability.rs` CLI/file logging, and `pico-args`).

PRD 064 establishes:
- **Zero keyboard clutter on mobile touch** across every HUD screen and overlay unless a physical hardware keyboard is actually connected or actively typed.
- **Full preservation of desktop KBM shortcuts** on macOS / desktop Web and **Xbox controller glyphs** when a gamepad is active.
- **Strict per-platform conditional compilation & clean packaging** so each platform binary bundles only its own renderer, audio, networking, and UI assets.

---

## 2. Input-Mode State Machine (`InputState` -> `Simulation` -> `HudState`)

### 2.1 Fields & Helpers (`src/types.rs`)
- `InputState`:
  - `pub using_touch: bool` — active mobile touch input mode.
  - `pub using_gamepad: bool` — active hardware controller input mode.
  - `pub has_hardware_keyboard: bool` — `true` on macOS/desktop Web (`!cfg!(target_os = "android")`), `false` on Android & mobile Web until a physical keyboard connects or emits a real keypress.
  - `InputState::set_hardware_keyboard(&mut self, connected: bool)`: sets `has_hardware_keyboard = connected`; when `true`, clears `using_touch` and `using_gamepad`; when `false`, restores `using_touch = true` if `!using_gamepad`.
  - Virtual on-screen touch buttons (`TouchOverlayView.kt` -> `nativeKey`, `web/touch.js` -> `of_key`) call `InputState::set_key(...)` directly without flipping `has_hardware_keyboard` or clearing `using_touch`.
- `HudState`:
  - `pub using_touch: bool` (default `false`)
  - `pub has_hardware_keyboard: bool` (default `true`)
  - `pub const fn is_touch_only(&self) -> bool { self.using_touch && !self.using_gamepad }`
  - `pub const fn show_keyboard_ui(&self) -> bool { !self.using_touch || self.has_hardware_keyboard }`

### 2.2 Per-Platform Detection Plumbing
| Platform | Initial State | Hardware Keyboard Detection | Touch Re-Entry |
|---|---|---|---|
| **macOS** (`src/platform/macos.rs`) | `has_hardware_keyboard = true`, `using_touch = false` | Always `true` in `poll_events` | N/A |
| **Android** (`src/android.rs`, `MainActivity.kt`, `NativeBridge.kt`) | `using_touch = true`, `has_hardware_keyboard = false` on `nativeInit` | `hasPhysicalHardwareKeyboard(config)` checks external non-virtual, non-gamepad alphabetic `InputDevice` (and `onConfigurationChanged`); genuine non-gamepad `InputDevice.SOURCE_KEYBOARD` `dispatchKeyEvent` calls `NativeBridge.nativeSetHardwareKeyboard(true)` | Touch events (`nativeTouchMove`, `nativeMouseMove`, `nativeMouseButton`) set `using_touch = true` |
| **Web / WASM** (`src/web.rs`, `web/app.js`, `web/touch.js`) | `isMobileOrTouchDevice()` -> `of_set_hardware_keyboard(0)` + `of_touch_mode(1)` on mobile; `(1, 0)` on desktop | Trusted browser `keydown` (`ev.isTrusted !== false`, outside `#mobile-kbd`) calls `of_set_hardware_keyboard(1)` + `of_touch_mode(0)` | `touchstart`/`touchmove` calls `of_touch_mode(1)` |

---

## 3. Three-Mode HUD Prompt Rules (`mode_str`)

`src/render/hud.rs` routes every prompt through `mode_str(hud, touch, gp, kbm)`:

| Screen | Touch-Only (`is_touch_only()`) | Gamepad (`using_gamepad`) | Desktop KBM |
|---|---|---|---|
| **Title** | `MODE`, `SIZE`, `TERRAIN`/`LAYOUT`, `BIOME`, `WEATHER`, `SEED`; `ONLINE`; `CONTROLS`; `TAP TO SWITCH`; `TAP TO DEPLOY`; `LEFT STICK MOVE  DRAG AIM  USE ON-SCREEN COMBAT BUTTONS` | `[DPAD]`/`[Y]`/`[RB]`/`[X]` tiles; `[VIEW] CONTROLS`; `[LB] SWITCH SIDE`; `[A] DEPLOY TO BATTLE` | `[D]`/`[S]`/`[M]`/`[L]`/`[B]`/`[W]`/`[N]` tiles; `[P] ONLINE`; `[K] CONTROLS`; `[F] SWITCH SIDE`; `[ENTER / CLICK] DEPLOY TO BATTLE`; full `WASD` guide |
| **Multiplayer Intermission** | Clean tiles + `SWITCH SIDE: ...`, `READY UP`, `LEAVE MATCH`; keyboard footer hidden | `[DPAD U] LAYOUT` (indoor MP fix), `[DPAD]`/`[Y]`/`[RB]`/`[X]` tiles | Full `[D]/[S]/[M]/[B]/[W]/[N]/[F]/[ENTER]/[L]` prompts & footer |
| **Gameplay HUD** | Unlocked cursor chip hidden; `LOCKED`; `TAP BOARD`/`TAP LAND`/`TAP LAUNCH`; `MAP`/`HIDE`; `CANNON RDY` & clean ordnance name (no `[Q]`); `[1]TRP..[6]AEG` & `[F] FIRE...` bar hidden; combat alerts stripped of `[E]`/`[5]`/`[6]` | `[RB]` lock, `[X]` interact/launch, `[VIEW] MAP`, `[RT]`/`[RB]`/`[LT]` footer | Full `[Q]`/`[E]`/`[M]`/`[1]TRP..[6]AEG`/`[F] FIRE [X] LOCK` prompts |
| **Pause / Online Pause** | `RESUME`, `SWITCH TO ...`, `CONTROLS`, `HAPTICS: ON/OFF`, `RESTART MATCH`, `MAIN MENU`, `LEAVE MATCH`; footer hidden | `[MENU/A/B]`, `[VIEW]`, `[LB]`, `[X]`, `[Y]` | `[ESC/P]`, `[F]`, `[K]`, `[H]`, `[R]`, `[M]`, `[L]` + footer |
| **Redeployment** | `SWITCH TO ...`, `TAP ZONE TO SELECT`, `INFANTRY CLASS`, clean class card names (no `[1]..[6]`), `PRIMARY WEAPON`, `DEPLOY` | `[DPAD/LS]`, `[LB/RB]`, `PRIMARY [Y]`, `[A] DEPLOY` | `CLICK/A-I`, `[1-6]`, `PRIMARY [R]`, `[ENTER / CLICK] DEPLOY` |
| **Online Lobby** | `SIDE: ...`, `QUICK PLAY`, `HOST ROOM`, `JOIN BY ROOM CODE`, `TAP ANY ROOM ROW...`, `REFRESH`, `BACK TO SOLO`; footer hidden | Same as KBM/mouse | `[1]`/`[2]`/`[3]`/`[R]`/`[F]`/`[ESC]` + footer |
| **Victory / Defeat** | `REMATCH`, `MAIN MENU` | `[A] REMATCH`, `[B / Y] MAIN MENU` | `[ENTER / R] REMATCH`, `[M / ESC] MAIN MENU` |

---

## 4. Controls Overlay Gating (`ControlsLayout` 2-Tab vs 3-Tab)

- When `!hud.show_keyboard_ui()` (mobile touch without a physical keyboard):
  - `ControlsLayout::from_logical_for(..., show_kbm_tab = false)` lays out **2 symmetric tabs** (`353px` each with `10px` gap): `CONTROLLER` (tab `0`) and `TUNING` (tab `2`). Tab `1` (`KEYBOARD & MOUSE`) has zero-area rect and is skipped by both renderer and `hit_test`.
  - Opening Controls defaults directly to tab `2` (`TUNING`).
  - Header badge reads `TOUCH CONTROLS` (or `CONTROLLER CONNECTED`), tuning subtitles omit mouse/trackpad wording, and the `[UP/DOWN] SELECT [LEFT/RIGHT] ADJUST [R] RESET [ESC] BACK` keyboard bar is hidden.
  - Gamepad `LB`/`RB` cycles cleanly between tab `0` and tab `2` without ever landing on hidden tab `1`.
- As soon as a physical hardware keyboard connects or sends a key (`has_hardware_keyboard = true, using_touch = false`), `show_keyboard_ui()` becomes `true`, immediately restoring the 3-tab layout (`[1] CONTROLLER`, `[2] KEYBOARD & MOUSE`, `[3] TUNING`) and all keyboard prompts.

---

## 5. Platform Exclusion & Packaging Matrix

| Module / Asset | macOS Release | Web WASM (`dist-web/`) | Android APK (`dist-android/`) | Gate (`#[cfg]` / Script) |
|---|---|---|---|---|
| `src/render/metal.rs` | Included | Excluded | Excluded | `#[cfg(target_os = "macos")]` |
| `src/render/shaders.rs` (Metal MSL) | Included | Excluded | Excluded | `#[cfg(target_os = "macos")]` |
| `src/render/png.rs` (BGRA PNG writer) | Included | Excluded | Excluded | `#[cfg(target_os = "macos")]` |
| `src/render/lookdev.rs` | Tests only | Excluded | Excluded | `#[cfg(all(test, target_os = "macos"))]` |
| `src/render/gles3.rs` | Tests only | Excluded | Included | `#[cfg(any(target_os = "android", test))]` |
| `src/sim/capture.rs` (`build_capture_tour`) | Included | Excluded | Excluded | `#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]` |
| `src/observability.rs` CLI `Config` & `pico-args` | Included | Excluded | Excluded | `#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]` |
| `src/net/ws_macos.rs` | Included | Excluded | Excluded | `#[cfg(target_os = "macos")]` |
| `src/net/ws_plain.rs` | Included | Excluded | Excluded | `#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]` |
| `src/net/ws_wasm.rs` + `src/web.rs` | Excluded | Included | Excluded | `#[cfg(target_arch = "wasm32")]` |
| `src/net/ws_android.rs` + `src/android.rs` | Excluded | Excluded | Included | `#[cfg(target_os = "android")]` |
| `src/audio/macos_audio.rs` | Included | Excluded | Excluded | `#[cfg(target_os = "macos")]` |
| `src/audio/android_audio.rs` | Tests only | Excluded | Included | `#[cfg(any(target_os = "android", test))]` |
| `src/platform/macos.rs` | Included | Excluded | Excluded | `#[cfg(target_os = "macos")]` |
| `dist-web/` bundle | N/A | Exact 11 static assets + `.wasm` + `.nojekyll` | N/A | `scripts/build_web.sh` allowlist |
| `dist-android/` APK | N/A | N/A | `arm64-v8a` only, R8 minification & resource shrinking, `META-INF` stripped | `android/app/build.gradle.kts` |
