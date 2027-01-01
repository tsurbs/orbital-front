# PRD 057: Landscape Fullscreen PWA & Mobile Touch Controls

## 1. Objective

Make ORBITAL FRONT installable and effortlessly playable as a **landscape fullscreen Progressive Web App (PWA)** on iOS and Android phones/tablets — with full **ergonomic multi-touch combat controls**, native mobile room-code keyboard entry, safe-area inset layout, and smart mobile performance defaults — while preserving **100% pure static web assets** and **zero desktop regression**.

## 2. Guardrails & Budgets

- **100% Pure Static Web Assets**: Zero `npm`, zero bundlers, zero CDNs, zero `SharedArrayBuffer`, strictly relative `./` asset URLs (works at `https://play.theourban.com/` and any subpath).
- **Zero New External Rust Crates**: `Cargo.toml`, `web/wasm/Cargo.toml`, and `server/Cargo.toml` remain unchanged; `web/wasm` keeps strictly its 6 `env.js_*` host imports.
- **Zero Raw `objc_msgSend` & Zero `core::num::flt2dec`**.
- **Shared Multiplayer Protocol Identity**: `diff -u src/net/protocol.rs server/src/protocol.rs` remains empty.
- **Zero Desktop Regression**: Non-touch desktop browsers never display virtual touch controls unless `?touch=1` is passed or the user actually touches the screen.
- **Size Budgets**:
  - Native macOS release binary `< 1152 KiB` (`1,179,648 B`).
  - Total `dist-web/` gzipped bundle `< 420 KiB` (procedural PNG icons `< 5 KiB` each).

## 3. Landscape Fullscreen PWA Architecture

### 3.1 Web App Manifest & Icons (`web/manifest.webmanifest`, `web/icon*`)

- `web/manifest.webmanifest`:
  - `name`: `"ORBITAL FRONT"`, `short_name`: `"ORBITAL FRONT"`
  - `start_url`: `"./"`, `scope`: `"./"`
  - `display`: `"fullscreen"`, `display_override`: `["fullscreen", "standalone"]`
  - `orientation`: `"landscape"`
  - `background_color`: `"#050912"`, `theme_color`: `"#050912"`
  - Icons: `icon.svg` (`any`), `icon-192.png` (`192x192`, `any maskable`), `icon-512.png` (`512x512`, `any maskable`).
- Procedural sci-fi orbital-crosshair icons committed under `web/` (`icon.svg`, `icon-192.png`, `icon-512.png`, `apple-touch-icon.png` at `180x180`), generated via a zero-dependency Python stdlib script, each `< 5 KiB`.

### 3.2 Mobile & iOS Standalone Meta + Safe-Area Layout (`web/index.html`)

- Viewport with notch/home-indicator coverage: `width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no, viewport-fit=cover`.
- Standalone / status bar meta tags: `theme-color` (`#050912`), `apple-mobile-web-app-capable`, `mobile-web-app-capable`, `apple-mobile-web-app-status-bar-style` (`black-translucent`), `apple-mobile-web-app-title` (`ORBITAL FRONT`).
- Links to `./manifest.webmanifest`, `./icon.svg`, and `./apple-touch-icon.png`.
- Canvas fills dynamic viewport (`100dvw` x `100dvh` with `100vw` x `100vh` fallback) with `touch-action: none` and `-webkit-touch-callout: none`.
- `#util-bar`, `#touch-hud`, and `#rotate-overlay` respect `env(safe-area-inset-top/right/bottom/left)`.

### 3.3 Network-First Service Worker (`web/sw.js`)

- Precaches the static application shell (`./`, `./index.html`, `./app.js`, `./webgl2.js`, `./touch.js`, `./audio-worklet.js`, `./orbital_front_web.wasm`, `./manifest.webmanifest`, `./icon.svg`, `./icon-192.png`, `./icon-512.png`, `./apple-touch-icon.png`).
- **Network-first with cache fallback** for same-origin `GET` requests so new GitHub Pages deployments take effect immediately while allowing offline Solo play and browser PWA installation.
- Strictly bypasses non-GET and cross-origin requests so Google Cloud Run multiplayer `/health`, `/rooms`, and `/ws` traffic is never intercepted.
- Registered in `web/app.js` when `'serviceWorker' in navigator && (window.isSecureContext || location.hostname === 'localhost' || location.hostname === '127.0.0.1')`.

### 3.4 Fullscreen Toggle, Orientation Lock & Portrait Rotate Prompt

- **`FS` button (`#fs-btn`)** in `#util-bar`: hidden automatically if `requestFullscreen` is unsupported or if the app is already running in standalone/fullscreen PWA mode. On click, toggles fullscreen and attempts `screen.orientation.lock('landscape').catch(() => {})`.
- **Portrait Rotate Overlay (`#rotate-overlay`)**: translucent prompt (`ROTATE DEVICE TO LANDSCAPE FOR FULLSCREEN COMBAT`) with a `CONTINUE ANYWAY` dismiss button, displayed **only** when `touchActive && window.innerHeight > window.innerWidth && !portraitDismissed`.
- **Smart Mobile Auto-`PERF`**: when `?perf=` is not provided and `localStorage.orbital_front_gfx` is unset, mobile touch devices (`matchMedia('(pointer: coarse)')`, mobile UA, or `?touch=1`) automatically default to `PERF` mode (`1.25x` DPR cap, fast shadow/post path) for smooth 60 FPS mobile play; users can still toggle `GFX: HIGH` anytime.

## 4. Mobile Touch Controls (`web/touch.js`, `web/app.js`, `src/web.rs`)

### 4.1 Smooth Analog WASM Move Hook (`of_touch_move`)

- Extend `InputState` (`src/types.rs`) with `pub touch_move: Vec2` (default `Vec2::ZERO`, cleared in `clear_held_inputs()`).
- Combine `input.touch_move` inside `ControlBindings::move_stick` (`src/controls.rs`), clamped to unit-circle length `<= 1.0`, so infantry, hover tank, and starfighter all receive smooth 360-degree analog movement without flipping `using_gamepad = true`.
- Export `of_touch_move(active: u32, strafe: f32, forward: f32)` in `src/web.rs` and `web/wasm/src/lib.rs`, documented in `web/wasm/ABI.md`.

### 4.2 Touch Activation, Menu Tapping & Native Lobby Keyboard

- Touch mode activates automatically when `matchMedia('(pointer: coarse)').matches || navigator.maxTouchPoints > 0` or on the first `touchstart`, and supports `?touch=1` (force on for desktop QA) and `?touch=0` (force off).
- While in gameplay (`cursorLockedWanted`) in touch mode, `of_set_cursor_locked(1)` is asserted so direct drag-to-aim deltas are accepted by `of_mouse_move` without requiring browser Pointer Lock (and the desktop `[CLICK] LOCK` prompt chip is hidden).
- **Menu Tapping (`!cursorLockedWanted`)**: gameplay touch controls stay hidden; single-finger touches on `#game-canvas` translate directly into drawable canvas coordinates (`of_mouse_move` + `of_mouse_button(0, 1/0)`) with `preventDefault()`, enabling tap & slider-drag interaction across Title, Lobby, Pause, Controls, Respawn, and Endgame overlays.
- **Native Lobby Keyboard (`#mobile-kbd`)**: when `in_lobby_text_input` (`bit 2` of `of_frame`) is active on touch devices, focuses a hidden `<input id="mobile-kbd" autocapitalize="characters">` so iOS/Android raises the native keyboard and forwards ASCII input to `of_text_char`, `of_backspace`, and `Enter`.

### 4.3 Multi-Touch Gameplay HUD (`web/touch.js`)

All touch handlers track independent `touch.identifier` values with `{ passive: false }` and `preventDefault()`:

1. **Left Zone — Floating Virtual Move Joystick**:
   - Subtle resting ring beside the bottom-left minimap (never covering radar); touching anywhere in the open left zone (`x < 46%` width) anchors the `108 px` cyan ring + glowing thumb nub at the thumb position.
   - Feeds smooth radial-deadzoned `(strafe, forward)` to `of_touch_move` and automatically asserts **Sprint (`Shift`, key `11`)** when pushed forward `> 86%` (while not zooming).
2. **Right Open Zone — Direct Touch-Drag Aim**:
   - Dragging anywhere on the open right zone sends relative look deltas to `of_mouse_move(0, 0, dx * sens, dy * sens)`, automatically benefiting from Rust's Marksman `3.0x` scope / ADS damping.
3. **Bottom-Right Ergonomic Action Cluster** (safe-area inset, translucent sci-fi glass, zero overlap with center reticle or kill feed):
   - **`FIRE` (`70 px`)**: holds primary fire (`of_mouse_button(0, 1/0)`) AND supports **drag-while-firing** (finger motion while holding `FIRE` simultaneously rotates aim!).
   - **`ZOOM` (`50 px`)**: tap-toggle ADS / Marksman `3.0x` scope (`of_mouse_button(2, 1/0)`), glowing cyan while active and auto-clearing on gameplay exit, vehicle board/exit, map open, or blur.
   - **`JUMP` (`54 px`)**: hold Jump / Jetpack / Starfighter VTOL (`Space`, key `10`).
   - **`ORD` (`48 px`)**: secondary ordnance / class gadget (`Q`, key `4`).
   - **`DASH` (`44 px`)**: dodge roll / jet dash / barrel roll (`C`, key `8`).
   - **`BOARD` (`44 px`)**: board or exit Hover Tank / Starfighter (`E`, key `5`).
   - **`LOCK` (`44 px`)**: manual target lock (`X`, key `42`).
4. **Top-Left Compact Utility Pills**:
   - **`PAUSE`** (`Escape`), **`MAP`** (`M`), and **`WEAP`** (`R`) positioned in the top-left safe area, clear of the top-center conquest bar and top-right kill feed.
5. **Telemetry Hook**:
   - `window.__orbitalFront.getStats().touch` reports `{ active, enabled, fullscreen, portrait }`.

## 5. Build, CI & Pages Integration

- `scripts/build_web.sh`, `.github/workflows/ci.yml`, and `.github/workflows/pages.yml`:
  - Validate every JS file (`web/app.js`, `web/webgl2.js`, `web/touch.js`, `web/audio-worklet.js`, `web/sw.js`) via `node --check` and validate `web/manifest.webmanifest` JSON.
  - Copy all PWA assets (`index.html`, `app.js`, `webgl2.js`, `touch.js`, `audio-worklet.js`, `sw.js`, `manifest.webmanifest`, `icon.svg`, `icon-192.png`, `icon-512.png`, `apple-touch-icon.png`, `orbital_front_web.wasm`) into `dist-web/` and print raw + gzipped size per file and total.

## 6. Verification Plan

1. **Rust & WASM Checks**:
   - Unit test `ControlBindings::move_stick` with `InputState::touch_move` (analog movement, diagonal unit-circle clamping, no `using_gamepad` side effect, `clear_held_inputs` reset).
   - `cargo fmt --check` (root, `web/wasm`, `server`), `diff -u src/net/protocol.rs server/src/protocol.rs`, `cargo clippy --all-targets -- -D warnings` (native, server, `wasm32-unknown-unknown`), `cargo test` (root + server), `cargo build --release` (`< 1152 KiB`, `0` `flt2dec`, `0` `objc_msgSend`).
2. **Static Bundle & Syntax**:
   - Per-file `node --check` on all 5 JS files + `JSON.parse` on `web/manifest.webmanifest`.
   - `./scripts/build_web.sh` confirming total gzipped `dist-web/` `< 420 KiB` and zero `SharedArrayBuffer` / external CDN URLs.
3. **Headless Chrome Playwright Visual & Functional Verification**:
   - **Mobile Landscape (`844x390`, `?touch=1`)**: auto-`PERF` active on Title, tap `DEPLOY` enters gameplay, touch HUD renders cleanly with zero overlap against reticle/minimap, `GL_ERROR: 0`, `0` console errors, manifest & icons return HTTP `200`, screenshot captured (`01_mobile_landscape_gameplay.png`).
   - **Mobile Portrait (`390x844`, `?touch=1`)**: `#rotate-overlay` renders cleanly and `CONTINUE ANYWAY` dismisses it, screenshot captured (`02_mobile_portrait_rotate.png`).
   - **Desktop (`1280x720`, default non-touch)**: virtual touch controls completely hidden (`display: none`), `FS` button sits cleanly beside `GFX` and `SFX`.
