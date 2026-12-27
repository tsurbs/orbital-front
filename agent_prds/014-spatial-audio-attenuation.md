# PRD 014: 3D Spatial Audio Attenuation & Stereo Panning

## 1. Objective & Root Cause

Eliminate full-volume cross-map explosion spam in **ORBITAL FRONT** by replacing unattenuated `SoundEvent` world triggers with a lightweight spatial `AudioCue` contract supporting 3D distance rolloff, true stereo panning, altitude isolation, and priority-scaled voice culling.

**Root Cause**: `SoundEvent` carried no gain or pan metadata, so world impacts such as `step_projectiles_and_explosions` (`combat.rs`) triggered `SoundEvent::Explosion` at 100% volume whenever AI Hover Tanks fired anywhere on the planet (even `300–450 m` away or `3,600 m` below a player dogfighting in Low Orbit).

---

## 2. Spatial Audio Contract

### 2.1 `AudioCue` (`src/types.rs`)
```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioCue {
    pub event: SoundEvent,
    pub gain: f32, // [0.0, 1.0] attenuation multiplier
    pub pan: f32,  // [-1.0, 1.0] stereo pan (-1 = Left, 0 = Center, +1 = Right)
}
```
- `AudioCue::ui(event)` constructs `{ event, gain: 1.0, pan: 0.0 }` for player-local and HUD/UI feedback.
- `AudioCue::spatial(event, gain, pan)` constructs an attenuated, stereo-panned world sound cue.

### 2.2 Synthesizer & Engine Routing (`src/audio/mod.rs`, `src/audio/synth.rs`)
- `AudioEngine::push_events(&mut self, events: &[SoundEvent])` remains intact for backward compatibility (delegating to `AudioCue::ui`).
- `AudioEngine::push_cues(&mut self, cues: &[AudioCue])` drives `SynthState::trigger_cue(&mut self, cue: AudioCue)`.
- In `SynthState::trigger_cue`:
  - **Silent cull**: Drops non-finite or quiet cues with `cue.gain <= 0.015` before touching cooldowns or allocating voices.
  - **Calibrated gain scaling**: Multiplies the patch's calibrated base gain and overlap ducking by `clamp(cue.gain, 0.0, 1.0)`.
  - **Direct stereo pan**: Applies `clamp(cue.pan, -1.0, 1.0)` directly when `cue.pan.abs() > 1e-4`; preserves randomized micro-pan and overlap widening when centered (`0.0`).
  - **Priority-scaled voice stealing**: Distant cues (`cue.gain < 0.25`) drop to effective priority `0`, ensuring distant battlefield rumbles never steal close-range explosions (priority `2`), player weapons (priority `1`), or UI feedback (priority `3–4`), and never block louder close-range impacts during the per-event cooldown window.

---

## 3. Listener Frame, Distance Rolloff & Altitude Isolation

### 3.1 Listener Frame (`Simulation::listener_frame`)
Computed once per fixed tick after movement/flight integration:
- **Piloting Starfighter**: `(ship.position, ship.rotation.right().normalize_or_zero())`
- **On Foot / Respawn**: `(player.eye_pos(), player.right_horizontal())`

### 3.2 Spatialization Law (`spatialize_cue`)
Given `(event, world_pos, listener_pos, listener_right, ref_dist, max_dist)`:
1. `dist = (world_pos - listener_pos).length()`; if `dist >= max_dist`, return `None` (silent cull).
2. Smooth quadratic distance attenuation (full `1.0` inside `ref_dist`, smooth decay to `0.0` at `max_dist`):
   ```text
   t     = clamp((dist - ref_dist) / max(max_dist - ref_dist, 1.0), 0.0, 1.0)
   atten = (1.0 - t)^2
   ```
   Cues with `atten <= 0.015` are culled silently (`None`).
3. Stereo pan along the listener's lateral axis:
   ```text
   to_src = normalize_or_zero(world_pos - listener_pos)
   pan    = clamp(dot(to_src, listener_right) * 0.85, -0.85, 0.85)
   ```

### 3.3 Distance Curves by Sound Class

| Sound Class | `ref_dist` | `max_dist` | Mix Intent |
|---|---:|---:|---|
| AI Tank shells & ground splash explosions | `24 m` | `190 m` | Punchy & panned nearby; atmospheric rumble at `120–140 m`; silent across map & in orbit |
| Player explosions (grenades, rockets, missiles) | `45 m` | `320 m` | Crisp, gratifying ordnance impact feedback at all combat ranges |
| Hover Tank deaths | `50 m` | `320 m` | Audible heavy armor detonation across local ground theater |
| Starfighter deaths | `65 m` | `480 m` | Dramatic orbital/airspace dogfight kills; completely silent from ground |
| Capital Cruiser subsystem explosions | `260 m` | `1500 m` | Colossal across Low Orbit; completely silent (`3,600 m` below) on ground |
| Player weapons, `HitConfirm`, player `ShieldHit`, `CaptureTick`, `CaptureComplete`, `ShipBoard`, `ReentryWhoosh`, `Victory`, `Defeat` | UI (`gain = 1.0`) | UI (`pan = 0.0`) | Always clear, centered, and protected from distant world culling |

### 3.4 Altitude & Occlusion Behavior
- True 3D Euclidean distance naturally isolates the ground battlefield (`y ~ 0–160 m`) from Low Orbit (`y >= 3,000 m`): ground tank shells (`max_dist = 190 m`), armor deaths (`320 m`), and orbital cruiser explosions (`1,500 m`) never leak across altitude bands.
- World SFX continue passing through the altitude-driven Low Orbit cockpit hull low-pass filter (`hull_svf`), while UI cues bypass the hull filter on the dedicated crisp UI bus.

---

## 4. Verification Matrix

| Verification Target | Assertion |
|---|---|
| `spatialize_cue` distance cull | Tank shell at `400 m` and from Low Orbit (`3,600 m`) returns `None` |
| `spatialize_cue` mid-range attenuation | Explosion at `140 m` (`ref 24, max 190`) returns `Some` with `0.015 < gain < 0.25` |
| `spatialize_cue` stereo pan | Explosion `20 m` right yields `gain == 1.0, pan > 0.7`; `20 m` left yields `gain == 1.0, pan < -0.7` |
| `SynthState::render_block` stereo & gain | Right-panned cue yields measurably higher Right RMS than Left RMS; `gain = 0.2` yields significantly lower RMS than `gain = 1.0` |
| Priority stealing & silent cull | `gain <= 0.015` spawns zero voices; `gain < 0.25` (prio `0`) never steals close explosions or UI cues |
| Live simulation distant tank fire | Simulated Hover Tanks firing far from player emit zero full-volume explosions |
| Guardrails | `0` external crates, `0` `flt2dec`, `fmt`/`clippy -D warnings`/`test` green, stripped release binary `< 550 KiB` |
