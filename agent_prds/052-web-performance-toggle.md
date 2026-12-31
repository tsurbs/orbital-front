# PRD 052: Web Performance Mode Toggle (`GFX: HIGH / PERF`) & PR #58 Polish Fixes

## 1. Objective

Deliver a live-switchable **Performance Mode (`GFX: HIGH / PERF`)** graphics preset for the pure-static WebGL2 browser client at `https://play.theourban.com/`, plus two targeted polish fixes identified during the PR #58 audit:

1. **Live Graphics Quality Toggle (`GFX: HIGH` / `GFX: PERF`)**: Allow browser players on integrated GPUs, Retina/4K laptops, and mobile devices to switch cleanly between full HDR fidelity and a high-framerate performance profile at any time — including mid-match from the Pause menu — with zero page reload.
2. **PR #58 Polish Fixes**:
   - Fix clicking `SFX: STANDBY` as the very first user gesture so it initializes/resumes Web Audio unmuted (`SFX: ON`) instead of toggling `muted = true` and skipping `AudioContext` startup.
   - Fix JS syntax verification in `scripts/build_web.sh`, `.github/workflows/ci.yml`, and `.github/workflows/pages.yml` so `node --check` validates every JS file in a per-file loop rather than only checking the first filename argument.

## 2. Guardrails & Constraints

- **Pure Static Web Client**: Zero `npm`, zero bundlers, zero external CDNs, zero `SharedArrayBuffer` / COOP-COEP dependencies, and strictly relative `./*` asset paths.
- **Zero Gameplay HUD Overlap**: The `GFX` pill sits cleanly alongside `SFX` in a compact bottom-right utility bar on Title, Lobby, Pause, Respawn, Victory, and Defeat screens, and hides completely (`opacity: 0; pointer-events: none`) during active `Playing` (`body.in-gameplay` and `body.pointer-locked`).
- **Zero Rust / Server / Native Scope Changes**: All changes are strictly scoped to `agent_prds/052-web-performance-toggle.md`, `web/{index.html,app.js,webgl2.js}`, `scripts/build_web.sh`, `.github/workflows/ci.yml`, and `.github/workflows/pages.yml`.

## 3. Graphics Presets & WebGL2 Optimizations (`web/webgl2.js`)

Expose `setPerfMode(enabled)` on `WebGL2Renderer` (and optional `{ perfMode }` constructor option) so switching live mid-match immediately updates GPU targets, shader uniforms, and pass execution with zero `GL_ERROR` and zero leaked textures/FBOs:

| Subsystem | `GFX: HIGH` (Default) | `GFX: PERF` | Expected GPU Impact |
|---|---|---|---|
| **Canvas DPR Cap** | `min(devicePixelRatio, 2.0)` | `min(devicePixelRatio, 1.25)` | ~2.56x fewer pixels on 2x Retina / 4K displays |
| **Directional Shadow Map** | `2048 x 2048` `DEPTH_COMPONENT24` | `1024 x 1024` `DEPTH_COMPONENT24` (reallocated live) | 4x fewer shadow depth pixels |
| **Shadow Filtering (`fs_opaque`)** | 12-tap Vogel-disk PCF (`u_perf_mode <= 0.5`) | 4-tap hardware-bilinear PCF (`u_perf_mode > 0.5`) | 3x fewer shadow fetches, zero trig/sqrt ALU |
| **Kawase HDR Bloom Pyramid** | 3-level 5-pass Kawase bloom (`1/2 -> 1/4 -> 1/8 -> 1/4 -> 1/2`) | **Bypassed completely** (`fs_composite` samples HDR directly + ACES filmic grading + vignette) | Skips 5 fullscreen FBO passes per frame |
| **Outdoor Grass Draw Distance (`vs_scene`)** | Full radius (`42.0` to `max(wind_params.w, 48.0)`) | Scaled by `0.55` (~45% shorter fade radius; far blades collapse to zero-area clip-culled triangles) | ~70% less grass ground coverage & overdraw |

### 3.1 Live Mid-Match Switching Semantics
- `WebGL2Renderer.setPerfMode(enabled)`:
  1. Updates `this.perfMode` and pushes `uniform float u_perf_mode` (`1.0` or `0.0`) to `opaque`, `transparent`, `additive`, and `composite` shader programs.
  2. Unbinds active sampler units, safely deletes the previous shadow FBO/depth texture, and reallocates the shadow target at `1024x1024` (`PERF`) or `2048x2048` (`HIGH`) with depth cleared to `1.0`.
- `web/app.js` immediately invokes `syncCanvasSize()` after `renderer.setPerfMode(enabled)` so canvas backing dimensions (`canvas.width`, `canvas.height`), WASM viewport (`of_resize`), and offscreen HDR/bloom FBOs (`renderer.resize`) resize cleanly without reloading the page.

## 4. UI Toggle, Persistence & URL Override (`web/index.html`, `web/app.js`)

- **Bottom-Right Utility Bar (`#util-bar`)**:
  - Hosts compact `#gfx-btn` (`GFX: HIGH` in sci-fi cyan / `GFX: PERF` in sci-fi emerald) immediately beside `#audio-btn` (`SFX: STANDBY / ON / MUTED / N/A`).
  - Stops `mousedown` and `click` propagation so clicking a pill never leaks clicks into the underlying WASM canvas, and restores keyboard focus to `#game-canvas`.
  - Hidden via CSS under `body.in-gameplay` and `body.pointer-locked`.
- **Persistence & Query Parameter Override**:
  - Stored in `localStorage` under key `orbital_front_gfx` with values `"high"` or `"perf"` (guarded against storage exceptions in restricted contexts).
  - URL query parameter `?perf=1` (or `?perf=true`) forces `PERF` at startup; `?perf=0` (or `?perf=false`) forces `HIGH` at startup, overriding stored preference for that session.
  - Clicking `GFX` persists the newly chosen preset to `localStorage`.
- **QA & Telemetry Hook (`window.__orbitalFront.getStats()`)**:
  - Adds `perfMode` (`boolean`) and `shadowSize` (`2048` or `1024`) alongside existing `dpr`, `width`, `height`, `drawCalls`, `audioState`, and `audioMuted` metrics.

## 5. PR #58 Audit Polish Fixes

### 5.1 First-Click `SFX: STANDBY` Audio Activation (`web/app.js`)
- Previously, `audio.toggleMute()` unconditionally inverted `this.muted` from `false` to `true`, which then bypassed `if (!this.ctx && !this.muted) this.ensureStarted()`. Clicking `SFX: STANDBY` as the first user gesture therefore jumped straight to `SFX: MUTED` without creating an `AudioContext`.
- Fix: When `!this.ctx` or `(!this.muted && this.ctx.state !== 'running')` (i.e. button is in `SFX: STANDBY`), clicking `#audio-btn` keeps `this.muted = false`, invokes `ensureStarted()` synchronously inside the user gesture, pumps initial worklet audio chunks once running, and updates the pill to `SFX: ON`. Subsequent clicks toggle between `SFX: MUTED` and `SFX: ON`.

### 5.2 Per-File `node --check` Loop (`scripts/build_web.sh`, `.github/workflows/ci.yml`, `.github/workflows/pages.yml`)
- Node's `node --check a.js b.js c.js` only syntax-checks the first file argument and silently ignores subsequent filenames.
- Fix: Replace all three invocations with:
  ```bash
  for f in web/app.js web/webgl2.js web/audio-worklet.js; do
    node --check "$f"
  done
  ```

## 6. Verification Plan

1. **Per-file JS syntax & static bundle build**: `./scripts/build_web.sh` passes cleanly with per-file `node --check` and produces `dist-web/` with zero CDN/SharedArrayBuffer references.
2. **Headless Browser / Playwright QA** (with HiDPI `deviceScaleFactor: 2`):
   - Initial boot reports `perfMode: false`, `shadowSize: 2048`, `dpr: 2`, `GL_ERROR: 0`, `0` console/page errors.
   - Clicking `SFX: STANDBY` as the very first user gesture initializes Web Audio unmuted (`audioMuted: false`, `audioState: 'running'`, button text `SFX: ON`), and a second click toggles to `SFX: MUTED`.
   - Clicking `GFX: HIGH` live switches to `GFX: PERF`: `getStats()` immediately reports `perfMode: true`, `shadowSize: 1024`, `dpr: 1.25`, reduced canvas backing dimensions, 5 fewer draw calls (bloom bypassed), `localStorage.orbital_front_gfx === 'perf'`, `GL_ERROR: 0`, and `0` console errors.
   - Reloading preserves `PERF` from `localStorage`; loading with `?perf=0` forces `HIGH` (`shadowSize: 2048`); loading with `?perf=1` forces `PERF` (`shadowSize: 1024`).
   - Clicking `GFX: PERF` back to `GFX: HIGH` restores `shadowSize: 2048`, `dpr: 2`, bloom passes, and `GL_ERROR: 0`.
3. **CI Pipeline**: Push branch `feat/web-performance-toggle`, open PR #59 against `main`, and verify all GitHub Actions checks turn green.
