# PRD 010: Pause Menu & Clean Cursor Release

## 1. Objective

Add a crisp, zero-allocation **Pause** state (`GamePhase::Paused`) to **ORBITAL FRONT** so players can freeze the battlefield, silence continuous engine/atmosphere audio, unlock the macOS cursor cleanly without getting killed by AI, adjust utility settings, and resume or restart with zero stray weapon fire.

## 2. Pause Triggers & State Transitions

| Current Phase | Input | Next Phase | Side Effects |
|---|---|---|---|
| `Playing` | `Esc` or `P` | `Paused` | Clears `interact_prompt`, zeroes look smoothing/ramp, freezes world, mutes continuous engine audio, unlocks cursor |
| `Paused` | `Esc`, `P`, `Enter`, or `Left-Click` | `Playing` | Re-locks cursor, unmutes continuous audio, applies resume fire guard + held-LMB suppression so resuming never fires a stray shot |
| `Paused` | `R` | `Playing` | Calls `Simulation::reset_match()` cleanly (preserving telemetry, sensitivity, and pitch-invert preferences) |
| `Paused` | `F3`, `[`, `]`, `T` | `Paused` | Toggles live telemetry overlay, adjusts look sensitivity (`40%`–`220%`), or toggles flight pitch invert while staying frozen |
| `Title`, `Respawn`, `Victory`, `Defeat` | `Esc` / `P` | Unchanged | Does not enter `Paused` |

## 3. Simulation Freeze, Audio Mute & Cursor Lifecycle

- **Full World Freeze**: While `GamePhase::Paused`, `Simulation::step` returns immediately after processing utility toggles and resume/restart triggers — `time`, clouds, asteroids, player physics, AI squads/pilots, projectiles, explosions, respawn timers, transient combat timers, and Conquest tickets do not advance.
- **Smooth Audio Mute**: `Simulation::build_engine_audio_state()` sets `muted: matches!(self.game_phase, GamePhase::Title | GamePhase::Paused)`, allowing `AudioSynth`'s slewed master mute envelope to silence engine/atmosphere beds smoothly without clicks.
- **Unified Cursor Unlock**: `run_interactive_mode` ties cursor lock strictly to `snapshot.hud.game_phase == GamePhase::Playing`, removing the redundant `cursor_released_by_esc` toggle that previously left gameplay and AI running while the cursor was unlocked.
- **Zero Stray Shots on Resume**: Resuming from `Paused` returns early before `Playing` ticks, applies a `0.15s` primary fire cooldown guard on both infantry and piloted starfighters, and suppresses primary fire until a held Left-Click is released.
- **macOS Input Mapping**: Add `Key::P` (`Key::COUNT = 36`) and map macOS virtual keycode `35` (`kVK_ANSI_P`) to `Some(Key::P)` in `map_macos_keycode`.

## 4. Holographic Pause HUD Overlay

When `hud.game_phase == GamePhase::Paused`, `build_hud_quads` renders:
1. **Top Conquest Bar**: Live frozen match tickets, Command Post pips, and Capital Cruiser hull/shield bars.
2. **Translucent Dark Scrim**: Full-viewport dark glass tint dimming the frozen 3D battlefield.
3. **Centered Chamfered Holographic Card** (`620×218` in 720p logical space, matching Title/Respawn styling):
   - Bold header: `PAUSED` with cyan accent rule
   - Primary CTA button: `[ESC / P / CLICK] RESUME`
   - Secondary prompt: `[R] RESTART MATCH`
   - Compact 1-line controls reminder: `WASD MOVE/FLY  F/LMB FIRE  Z/ALT ADS  Q/RMB MSL  E BOARD  [/] SENS  T INV`
4. **Optional Telemetry Card**: Remains toggleable via `F3` above the scrim.

## 5. Budgets & Verification Gates

- **Zero External Crates**: `Cargo.toml` untouched, zero `core::num::flt2dec`.
- **Binary Size**: Local stripped release binary `<= 501,184 B` (`489 KiB`), `__TEXT total <= 452,000 B`, GitHub Actions CI `< 512,000 B` (`500 KiB`).
- **Quality Gates**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, plus unit tests covering pause freeze, audio mute, resume click-guard, restart, `Key::P` mapping, and `GamePhase::Paused` HUD layout bounds.
