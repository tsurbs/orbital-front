# PRD 054: Marksman Telescopic Sniper Scope

## 1. Objective

Give the `InfantryClass::Marksman` class a crisp, high-magnification telescopic sniper scope whenever the player holds Zoom (`[Z]` / `[Alt]` / Right-Click / Xbox Left Trigger) on foot, combining true `3.0x` optical magnification, precision aim sensitivity scaling, clean eye-height optical sightlines with zero self-clipping, pinpoint scoped ballistics, a live `600 m` laser rangefinder, and a circular tactical scope reticle rendered identically across native macOS Metal and WebGL2 (`https://play.theourban.com/`).

## 2. Guardrails & Budgets

- **Zero New External Crates**: Root `Cargo.toml`, `web/wasm/Cargo.toml`, and `server/Cargo.toml` remain untouched.
- **Zero Shader Edits Required**: Uses existing GPU-instanced `HudQuad` primitives (`HUD_MODE_RECT`, `HUD_MODE_CIRCLE`, `HUD_MODE_LINE`, `HUD_MODE_GLYPH`) with mathematically verified 1:1 parity between `src/render/shaders.rs` (`fs_hud`) and `web/webgl2.js` (`FS_HUD`).
- **Zero Web JS/HTML/CSS Edits**: All optical masking, reticle geometry, and telemetry render inside Rust (`src/render/hud.rs`), guaranteeing identical behavior in native macOS Metal and static WASM WebGL2 builds.
- **Code & Binary Budgets**:
  - `0` raw `objc_msgSend` calls in `src/`.
  - `0` exported `core::num::flt2dec` symbols in the release binary.
  - Zero per-frame hot-loop heap allocations during `Playing`.
  - Pure uppercase ASCII (`32..=95`) for all HUD labels and readouts.
  - Strict protocol byte-identity (`diff -u src/net/protocol.rs server/src/protocol.rs` empty).
  - macOS stripped release binary `< 1088 KiB` (`1,114,112` bytes).
  - Clean `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (root, `server`, and `wasm32-unknown-unknown`), `cargo test` (root + `server`), and `./scripts/build_web.sh`.

## 3. Marksman Telescopic Zoom Mechanics (`src/sim/mod.rs`, `src/sim/weapons.rs`, `src/types.rs`)

All telescopic scope mechanics activate strictly when the local player is **on foot and alive as `InfantryClass::Marksman`** (`!p.in_vehicle() && p.alive && p.class == InfantryClass::Marksman`). Non-Marksman classes (Trooper, Heavy, Engineer, Jet, Infiltrator, Aegis) and players inside a Starfighter or Hover Tank retain their existing ADS/camera behavior unchanged.

### 3.1 True 3.0x Telescopic Zoom
- Smoothly narrow camera vertical FOV from hipfire (`65.0°` standing / `70.5°` sprinting) down to **`24.0°`** at `ads_factor = 1.0` (`tan(32.5°) / tan(12.0°) = 3.00x` linear optical magnification).
- Other infantry classes keep their existing mild `48.0°` ADS FOV unchanged.
- `update_camera_spring` tracks the Marksman optical FOV smoothly (`damp` rate `12.0`) so lens magnification stays synchronized with `ads_factor`.

### 3.2 Precision Aim Sensitivity Scaling
- Scale mouse, trackpad, keyboard look, and Xbox gamepad right-stick yaw/pitch sensitivity smoothly down to **`0.34x`** at full Marksman scope zoom (`lerp(1.0, 0.34, ads_factor)`), closely matching `1 / 3.0x` magnification so 150–300 m micro-adjustments stay steady and controllable on Mac trackpads and thumbsticks.
- Non-Marksman classes retain their existing `0.58x` mouse/keyboard and `0.55x` gamepad ADS sensitivity scaling.

### 3.3 Clean Eye-Height Optical Camera & Self-Body Hide
- As `ads_factor` rises past `0.45` on `Marksman` in 3rd-person mode, smoothly blend camera position and target from the over-shoulder chase camera directly onto the trooper's eye-line (`eye_1p = p.eye_pos() + Vec3::new(0.0, bob_y - dip, 0.0)`, `target_1p = eye_1p + aim * 240.0`) using `smoothstep(0.42, 0.78, ads_factor)`, damping walk bob by `95%` at full zoom.
- Once `ads_factor > 0.45`, `update_camera_spring` switches to tight 1st-person eye tracking (`xz_r = 45.0`, `y_r = 36.0`) and skips the 3rd-person over-shoulder pullback raycast so the optical sightline never lags or nudges sideways.
- In `build_snapshot_with_override`, skip emitting the local player's own trooper body, head, limbs, and rifle meshes whenever `t.is_player && cam_override.is_none() && (self.first_person || (t.class == InfantryClass::Marksman && self.ads_factor > 0.55))` so the player never clips through their own helmet or weapon.

### 3.4 Scoped Ballistics & Optical Ray Convergence
- Tighten Marksman scoped weapon spread in `src/sim/weapons.rs` (`Charge Rail Rifle` `spread_ads = 0.0006`, `Marksman DMR` `spread_ads = 0.0008`) and cap scoped Marksman base spread to `<= 0.0008` rad whenever `ads_factor > 0.65` (yielding `< 0.16 m` dispersion at `200 m`).
- When firing while scoped (`p.class == InfantryClass::Marksman && self.ads_factor > 0.65`), originate shots directly along the optical camera eye ray (`muzzle = p.eye_pos() + aim * 0.7`, zero lateral shoulder offset) so shots converge cleanly onto the center illuminated micro-dot at all engagement ranges.

### 3.5 Live Optical Rangefinder & Extended Sniper Target IFF (`HudState`)
- Extend `HudState` (`src/types.rs`) with:
  - `pub scope_range_m: f32` (`0.0` = no surface/target within `600 m` -> displays `RNG ---`; `> 0.0` displays rounded meters `RNG 184M`).
  - `pub recon_overcharge_active: bool` (reflects a `4.5 s` active Recon Overcharge surge after firing Marksman secondary `[Q]`/`[G]`/`[RB]`, cleared on respawn/class swap).
- While `Marksman` is alive, on foot, and `ads_factor > 0.35`, perform one zero-allocation rangefinder raycast (`compute_scope_range_m`) along `(cam_eye, cam_fwd)` up to `600.0 m`:
  1. Test living non-player troopers (vertical torso/head capsule, radius `0.62 m`, respecting enemy cloak stealth), hover tanks (sphere radius `3.2 m`), starfighters (sphere radius `4.5 m`), and active cruiser interior cores along the aim ray.
  2. Test solid world geometry (`world.raycast_solid_hit`), rendered terrain heightfield (`world.terrain.raycast`), and capital cruiser interior/exterior hulls up to `best_t` so terrain crests and walls properly occlude targets behind cover.
- Extend `compute_infantry_target_info_ex(..., scoped)` when `Marksman` is scoped (`ads_factor > 0.35`) to `600.0 m` with a tighter optical alignment cone (`min_align = 0.996`) and `world.has_line_of_sight` verification so hostile targets across the battlefield turn the center micro-dot crimson without false positives through terrain.

## 4. Tactical Circular Scope Overlay (`src/render/hud.rs`) & Metal/WebGL2 Parity

### 4.1 Exact Shader Math Verification (`shaders.rs` vs `webgl2.js`)
Both `src/render/shaders.rs` (`fs_hud`) and `web/webgl2.js` (`FS_HUD`) execute identical SDF formulas:
- **`HUD_MODE_CIRCLE` (`m == 2`)** computes `aa = max(1.5 / max(rad, 1.0), 0.02)`. At viewport-scale radii (`rad >= 300 px`), the `0.02` floor creates `12–40 px` of feathering, which is soft and unsuitable for a crisp optical mask or razor-thin bezel ring.
- **`HUD_MODE_RECT` (`m == 0`)** computes an exact signed rounded-box distance with constant `e = 0.75` device-pixel anti-aliasing:
  ```glsl
  vec2 hs = s * 0.5;
  float r = min(p.y, min(hs.x, hs.y));
  vec2 q = abs((lu - 0.5) * s) - (hs - r);
  float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
  a = 1.0 - smoothstep(-e, e, d);
  if (p.z > 0.5) a = clamp(a - (1.0 - smoothstep(-e, e, d + p.z)), 0.0, 1.0);
  ```
  For a square quad `[cx - R_out, cy - R_out, 2*R_out, 2*R_out]` with `p.y = R_out` and `p.z = R_out - R_in`, `hs - r == (0, 0)` and `d == length(pixel - center) - R_out`, producing an **exact Euclidean circular ring** from `R_in` to `R_out` with razor-sharp `1.5 px` subpixel AA on BOTH Metal and WebGL2.
- Setting `R_out = hypot(vw * 0.5, vh * 0.5) + 8.0` and `R_in = lens_r = vh * 0.415` covers 100% of every viewport aspect ratio (`4:3`, `16:10`, `16:9`, `21:9`, `32:9`) in a **single quad** with mathematically uniform alpha (`0.96 * scope_alpha`), **zero seams**, **zero corner leaks**, and **zero double-alpha overlap** even during partial fade-in!

### 4.2 Visual Composition & HUD Pass Ordering
When `hud.game_phase == GamePhase::Playing && !hud.in_ship && !hud.in_tank && !hud.map_expanded && hud.player_class == InfantryClass::Marksman && hud.ads_factor > 0.30`:
- Compute smooth `scope_alpha = smoothstep(0.30, 0.80, hud.ads_factor)`.
- **Draw Order**:
  1. `draw_world_markers` and `draw_mp_nametags` render first so in-world CP diamonds, overhead IFF chevrons, and multiplayer nametags appear naturally inside the optical glass aperture and are cleanly occluded by the matte dark housing outside the lens.
  2. `draw_marksman_scope_overlay` draws:
     - Single-quad circular matte dark outer housing mask (`[0.02, 0.03, 0.05, 0.96 * scope_alpha]`, `R_in = lens_r`).
     - Subtle internal optical glass rim shadow (`HUD_MODE_CIRCLE`, `r = lens_r * 0.985`, `inner = 0.93`, strictly contained inside `lens_r`).
     - Crisp machined bezel rings (`HUD_MODE_RECT` circular rings at `lens_r + 3.0`, `lens_r`, and subtle inner stadia ring at `lens_r * 0.48`).
     - Precision illuminated reticle: thick outer stadia posts (`lens_r` inward to `0.28 * lens_r` on left/right/bottom and `0.32 * lens_r` on top), razor-thin inner hairlines (`0.28 * lens_r` inward to `0.035 * lens_r`), 4 horizontal windage/lead ticks per side, 4 lower BDC elevation ticks + 2 upper ticks, and an illuminated center micro-dot shifting bright crimson (`HOSTILE_RED`) on enemy aim or teal (`ALLY_TEAL`) on friendly aim.
     - Lower-lens optical bezel readouts (pure uppercase ASCII `32..=95`, tucked neatly left and right of the lower vertical post inside the chord at `cy + lens_r * 0.52..0.58`):
       - Left (right-aligned): `3.0X OPTIC` + active weapon short label (`CHARGE RAIL` / `MARKSMAN DMR`).
       - Right (left-aligned): live rangefinder (`RNG 184M` or `RNG ---`) + status readout (`OVERCHARGE`, `OVERHEAT`, `RAIL PIERCE`, `CHARGE XX%`, `HEAT XX%`, or `READY`) with a sleek compact charge progress strip when charging the Charge Rail Rifle.
  3. Essential combat HUD elements (`draw_top_conquest_bar`, `draw_compass_tape`, `draw_altitude_ribbon`, `draw_radar_and_pad_cue`, `draw_status_cluster`, `draw_kill_feed`, `draw_center_avionics` damage arcs / hit markers / shifted target IFF card) draw cleanly on top so situational awareness stays 100% readable while scoped.
- Normal hipfire crosshair lines, center dot, Marksman side ticks, and reticle-flanking arcs smoothly fade out by `(1.0 - scope_alpha)` as the scope engages (zero clashing center ticks). The infantry target IFF card shifts cleanly down to `cy + lens_r * 0.67` when `scope_alpha > 0.5` so the center mil-dot elevation hairlines remain completely unobstructed.

## 5. Verification & Visual QA Plan

### 5.1 Automated Tests
- **Sim & Ballistics Tests (`src/sim/mod.rs`)**:
  - Holding Zoom (`Key::Z` / `mouse_right`) as `Marksman` narrows camera FOV to `< 28°` (`~24°`), scales mouse/trackpad/keyboard/gamepad look sensitivity to `< 0.5x` (`~0.34x`), moves camera to eye-height, hides local trooper meshes when `ads_factor > 0.55`, fires along optical eye ray with tight spread, and populates finite `scope_range_m > 0.0` against enemy targets and terrain.
  - Non-Marksman classes (Trooper, Heavy, Engineer, Jet, Infiltrator, Aegis) and Marksman piloting a Starfighter or Hover Tank do NOT engage telescopic `< 28°` FOV or scope rangefinder.
- **HUD Scope Tests (`src/render/hud.rs`)**:
  - Verifies scope mask, bezel, mil-dot reticle, and optical readout quads emit when `Marksman` + `ads_factor = 1.0` across `1280x720`, `1920x1080`, `2560x1440`, and `3024x1964`.
  - Verifies zero scope quads at `ads_factor = 0.0`, for non-Marksman classes, and while in a Starfighter or Hover Tank.
  - Verifies pure uppercase ASCII (`32..=95`), zero NaN/Inf values, and clean bounds for all bezel/reticle/glyph quads.

### 5.2 Visual QA (`1920x1080` Metal Captures)
Opt-in `lookdev.rs` capture test rendering deterministic `1920x1080` frames inspected at high resolution:
1. `01_marksman_scope_active.png`: Marksman fully zoomed (`ads_factor = 1.0`) aiming across a Highland/Canyon battlefield toward an enemy trooper/outpost, verifying circular lens mask (zero corner leaks or seams), crisp mil-dot reticle, crimson hostile center dot & target IFF, `3.0X OPTIC`, live `RNG XXXM`, and zero self-body clipping.
2. `02_marksman_hipfire_compare.png`: Same position at hipfire (`ads_factor = 0.0`) showing clean transition and standard crosshair.
