# PRD 018: Rising Hit-Confirmation Pitch Feedback

## 1. Objective

Give **ORBITAL FRONT** unmistakable, instinctive combat game-feel by smoothly raising the musical pitch of player hit-confirmation audio (`HitConfirm` and `ShieldHit`) as a target's remaining vitality drops toward defeat, adding a crisp upward accent on headshots, and culminating in a bright, unmistakable finishing-blow chime on kills and subsystem destructions.

Players immediately sense how close an infantry trooper, hover tank, starfighter, or orbital capital cruiser subsystem is to breaking — even in frantic firefights without glancing away from the crosshair.

---

## 2. Pitch-Modulated Audio Contract

### 2.1 `AudioCue` (`src/types.rs`)
```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioCue {
    pub event: SoundEvent,
    pub gain: f32,      // [0.0, 1.0] attenuation multiplier
    pub pan: f32,       // [-1.0, 1.0] stereo pan (-1 = Left, 0 = Center, +1 = Right)
    pub pitch_mul: f32, // Pitch multiplier (1.0 = nominal; clamped to [0.5, 2.2] in synth)
}
```
- `AudioCue::ui(event)` and `AudioCue::spatial(event, gain, pan)` default `pitch_mul` to `1.0`, preserving full backward compatibility across all existing callers.
- `AudioCue::ui_pitched(event, pitch_mul)` constructs a centered full-gain UI cue with explicit pitch modulation.

### 2.2 Synthesizer Pitch Routing & Musical Calibration (`src/audio/synth.rs`)
- In `SynthState::trigger_cue`:
  - Sanitizes and clamps `cue.pitch_mul` to `[0.5, 2.2]` (falling back to `1.0` if non-finite).
  - Multiplies the voice's micro-jittered `pitch_mul` by `cue_pitch`.
  - Tracks `last_trigger_pitch` per `SoundEvent` so a significantly higher-pitched cue (`>= +0.15x`, e.g., a lethal finishing blow following a same-frame direct/splash hit) bypasses cooldown deduplication while identical-pitch spam continues to coalesce cleanly.
- **Tonal Calibration**:
  - `HitConfirm` two-tone perfect-fifth bell chime is tuned to **D6 (`1174.7 Hz`) -> A6 (`1760.0 Hz`)**, locking into the game's D-major/D-minor UI soundscape (`CaptureTick`, `CaptureComplete`, `ShipBoard`, `Victory`, `Defeat`). Across `0.92x .. 1.85x`, fundamentals span `1.08–3.26 kHz` (2nd harmonics `2.16–6.51 kHz`, well below Nyquist with zero aliasing and zero 4 kHz ear-piercing harshness), with smooth `3 ms` Hermite attack and tail fade-out.
  - `HitConfirm` bandpass click (`FC_LERP`) and `ShieldHit` plasma crackle (`FC_EXP`) scale cutoff with `v.pitch_mul` alongside `OA_SHIELD_FM` (`440 Hz * pm`), while tighter jitter (`±0.8%` on `HitConfirm`, `±1.5%` on `ShieldHit`) keeps consecutive rising hits audibly monotonic.

---

## 3. Target-Vitality Pitch Curve (`src/sim/combat.rs`)

### 3.1 Pure Pitch Curve (`hit_confirm_pitch`)
```rust
pub fn hit_confirm_pitch(remaining_frac: f32, killed: bool, headshot: bool) -> f32
```
| Combat Outcome | Formula | Resulting `pitch_mul` |
|---|---|---:|
| Non-lethal body/hull hit | `0.92 + 0.63 * (1.0 - clamp(remaining_frac, 0.0, 1.0))` | `0.92x` (full HP) -> `1.55x` (sliver of HP) |
| Non-lethal headshot | `min(base + 0.12, 1.72)` | `1.04x` -> `1.67x` (`<= 1.72x`) |
| Kill / destruction | Constant finishing-blow jump | `1.75x` |
| Headshot kill | Constant radiant headshot-kill peak | `1.85x` |

### 3.2 Full Target Coverage
`MatchState::on_player_hit(shield_hit, marker, remaining_frac, killed, headshot)` routes `SoundEvent::ShieldHit` when `shield_hit && !killed` and `SoundEvent::HitConfirm` otherwise (guaranteeing one-shot kills through shields still deliver the crisp `1.75x` / `1.85x` finishing plink!):

| Target Type | Hit Modes | Vitality Fraction (`remaining_frac`) | Kill / Break Trigger |
|---|---|---|---|
| Infantry Troopers | Direct & splash | `(health + shield) / (max_health + max_shield)` | `killed` (+ `headshot` on direct) |
| Hover Tanks | Direct & splash | `(health + shield) / (max_health + max_shield)` | `killed` |
| Starfighters | Direct | `(health + shield) / (max_health + max_shield)` | `killed` |
| Capital Cruiser Subsystems | Direct | `sub.health / sub.max_health` | `just_destroyed` |
| Capital Cruiser Shields / Hull | Direct | `ship.shield / ship.max_shield` or `ship.hull / ship.max_hull` | shield break / hull zero |

Splash impacts (`apply_splash_damage`) aggregate the highest-priority (highest-pitch) enemy hit per detonation so multi-target blasts never drop a lethal `1.75x` kill confirm behind an earlier non-lethal splash hit.

---

## 4. Verification Matrix

| Target | Assertion |
|---|---|
| `hit_confirm_pitch` curve | Strictly monotonic across `remaining_frac = 1.0 -> 0.5 -> 0.1 -> 0.0`; headshot bump `+0.12` (`<= 1.72`); kill `1.75x` > all non-lethal; headshot kill `1.85x` > kill `1.75x`; NaN/out-of-range safely bounded |
| Live `Simulation` combat hits | Sequential player shots against an enemy trooper (full HP -> shield break -> mid HP -> near death -> kill) emit `AudioCue`s with strictly increasing `pitch_mul` values; headshot and splash hits emit expected pitched cues |
| `SynthState::render_block` pitch & cleanliness | `AudioCue::ui_pitched(SoundEvent::HitConfirm, 1.75)` renders finite, bounded, click-free audio with measurably higher zero-crossing frequency than `0.92x`; `ShieldHit` similarly scales cleanly; higher-pitch kill bypasses cooldown |
| Guardrails | `0` external crates, `0` `flt2dec`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, stripped release binary `<= 550,752 B` (`< 550 KiB`) |
