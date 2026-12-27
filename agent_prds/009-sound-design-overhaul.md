# PRD 009: High-Quality Cohesive Sound Design Overhaul

## 1. Sonic Direction & Aesthetic Identity

Elevate **ORBITAL FRONT** from prototype procedural bleeps (PRD 004) to a cohesive, cinematic AAA sci-fi soundscape engineered specifically for both headphones and MacBook laptop speakers:

- **Warm Punch, Non-Fatiguing Highs**: Replace raw aliased sawtooths (`2 * phase - 1`) and dry sizzling white noise with **PolyBLEP band-limited oscillators**, **3-stage Paul Kellet pink noise**, and **2-pole resonant State-Variable Filters (SVF)** so blaster fire, explosions, and starfighter turbines have tactile chesty weight without harsh high-frequency buzz.
- **Unified Harmonic UI & Sting Palette (D Minor / F Major)**: Anchor every tonal HUD cue, cockpit confirmation, capture ping, and match fanfare in a shared **D** tonal center (`D3 = 146.83 Hz`, `F3 = 174.61 Hz`, `A3 = 220.00 Hz`, `Bb3 = 233.08 Hz`, `D4 = 293.66 Hz`, `F#4 = 369.99 Hz`, `A4 = 440.00 Hz`, `D5 = 587.33 Hz`, `F5 = 698.46 Hz`, `A5 = 880.00 Hz`, `D6 = 1174.66 Hz`) with overlapping smooth envelopes and zero step-frequency pitch clicks.
- **Seamless Space-to-Ground Acoustic Continuity**:
  - **Ground / Low Atmosphere (`alt < 1400 m`)**: Subtle warm canyon wind when moving/sprinting, full-spectrum crisp weapon and explosion presence.
  - **Cloud Deck / Upper Atmosphere (`1400–3000 m`)**: Silky aerodynamic slipstream whoosh transitioning cleanly into deep fiery plasma bow-shock roar during steep re-entry dives.
  - **Low Orbit (`alt >= 3000 m`)**: External slipstream wind fades cleanly to silence; a resonant **cockpit hull low-pass filter** (`~1350 Hz`, `Q = 1.15`) warms world weapon/explosion acoustics into tactile space-battle thump while keeping player HUD feedback (`HitConfirm`, `CaptureTick`, `CaptureComplete`, `ShipBoard`, `Victory`, `Defeat`) on a dry crystal-clear UI bus.
- **Spatial Battlefield Glue**: A tiny zero-allocation stereo **early-reflection micro-reverb** (`~12%` wet on the world SFX bus) turns dry mono synth shots into a cohesive spatial battlefield with zero heap allocations.

---

## 2. Mix Hierarchy, Voice Management & Loudness Consistency

### 2.1 Mix Bus Hierarchy
1. **Tier 4 — Match & Objective Stings (`Victory`, `Defeat`, `CaptureComplete`)**: Highest priority, dry/crisp UI bus with subtle shimmer send, never stolen by combat noise.
2. **Tier 3 — Player Tactile Feedback (`HitConfirm`, `ShipBoard`)**: Immediate crisp confirmation on the UI bus; cuts cleanly through explosions and Low Orbit hull filtering.
3. **Tier 2 — Heavy Ordnance & Environmental (`MissileLaunch`, `SniperFire`, `Explosion`, `ReentryWhoosh`)**: High-impact combat cues with resonant low-mid authority.
4. **Tier 1 — High-Rate Combat & Subtle Ticks (`BlasterFire`, `HeavyFire`, `ShieldHit`, `CaptureTick`)**: Deduplicated, concurrency-capped, and dynamically attenuated/widened during intense AI firefights.
5. **Continuous Bed — Twin-Ion Engine, Canyon Wind, Slipstream & Re-Entry**: Smoothly slewed under combat SFX so player cues remain intelligible at full afterburner.

### 2.2 Per-Event Cooldowns, Concurrency Caps & Calibrated Loudness Targets

All cooldowns run against a deterministic sample clock (`44,100 Hz`), guaranteeing identical deduplication behavior in real-time CoreAudio and offline unit tests without wall-clock syscalls.

| Event | Priority | Bus | Min Spacing | Max Concurrent | Duration | Pitch Jitter | Solo Peak Target |
|---|---:|---|---:|---:|---:|---:|---|
| `BlasterFire` | 1 | World | `28 ms` (`1235` smp) | 5 | `130 ms` | `±4.0%` | `0.26 – 0.62` |
| `HeavyFire` | 1 | World | `35 ms` (`1544` smp) | 4 | `175 ms` | `±3.5%` | `0.30 – 0.68` |
| `SniperFire` | 2 | World | `45 ms` (`1985` smp) | 3 | `280 ms` | `±2.5%` | `0.32 – 0.72` |
| `Explosion` | 2 | World | `55 ms` (`2426` smp) | 4 | `850 ms` | `±7.5%` | `0.42 – 0.84` |
| `HitConfirm` | 3 | UI | `45 ms` (`1985` smp) | 2 | `72 ms` | `±1.2%` | `0.22 – 0.52` |
| `CaptureTick` | 1 | UI | `120 ms` (`5292` smp) | 1 | `115 ms` | `±0.5%` | `0.18 – 0.45` |
| `CaptureComplete` | 4 | UI | `150 ms` (`6615` smp) | 1 | `620 ms` | `0.0%` | `0.28 – 0.64` |
| `ShipBoard` | 3 | UI | `120 ms` (`5292` smp) | 1 | `420 ms` | `0.0%` | `0.26 – 0.60` |
| `MissileLaunch` | 2 | World | `55 ms` (`2426` smp) | 3 | `500 ms` | `±3.0%` | `0.30 – 0.68` |
| `ShieldHit` | 1 | World | `40 ms` (`1764` smp) | 3 | `240 ms` | `±4.5%` | `0.26 – 0.58` |
| `ReentryWhoosh` | 2 | World | `160 ms` (`7056` smp) | 2 | `750 ms` | `±3.5%` | `0.28 – 0.66` |
| `Victory` | 4 | UI | `250 ms` (`11025` smp) | 1 | `1380 ms` | `0.0%` | `0.32 – 0.70` |
| `Defeat` | 4 | UI | `250 ms` (`11025` smp) | 1 | `1380 ms` | `0.0%` | `0.32 – 0.70` |

### 2.3 Overlap Attenuation, Stereo Widening & Click-Free Stealing
- **Concurrent Overlap Scaling**: Each additional concurrent voice of the same event beyond the first is attenuated by `-3 dB` (`0.708^n`) and panned progressively wider across alternating left/right stereo azimuths (`up to ±0.82`), turning dense AI firefights into wide, legible spatial combat instead of center-panned clipping.
- **Priority-Aware Voice Stealing**:
  - Low-priority spam can **never** steal a higher-priority slot (`victim.priority <= incoming.priority`).
  - When a per-event concurrency cap is reached while free slots exist, the oldest active voice of that event enters a smooth **`3 ms` micro-fade-out** while the new voice starts cleanly in a free slot.
  - When all `MAX_VOICES = 24` slots are occupied, the lowest-priority farthest-along eligible slot is stolen and its last rendered stereo sample `(last_l, last_r)` is transferred into a stereo **`3 ms` exponential de-click residue** (`declick_l`, `declick_r`), completely eliminating zero-crossing pop clicks.

---

## 3. Zero-Allocation DSP Architecture (`src/audio/synth.rs`)

### 3.1 Core DSP Primitives
1. **PolyBLEP Band-Limited Sawtooth (`polyblep_saw(phase, dt)`)**: Applies a second-order polynomial band-limited step correction around phase wraps (`t < dt` and `t > 1 - dt`), eliminating foldover aliasing on starfighter turbines, heavy cannons, and brass fanfares.
2. **2-Pole Resonant State-Variable Filter (`Svf`)**: Unconditionally stable topology-preserving transform (TPT / bilinear-matched Chamberlain) 2-pole SVF outputting simultaneous `(lp, bp, hp)` across `24 Hz – 18 kHz` and `Q in [0.5, 10.0]` with zero blow-up under rapid exponential laser/explosion cutoff sweeps.
3. **3-Stage Paul Kellet Pink Noise (`PinkNoise`)**: Economy `-3 dB/octave` spectral shaping filter running at exact `44.1 kHz` sample rate (three independent instances: `pink_atmo` for engine/wind/re-entry and two decorrelated `pink_sfx_a/b` channels for world combat SFX).
4. **Click-Free Smooth Envelopes & Polyphonic Note Helpers**:
   - Every voice applies a smooth attack (`1.5–60 ms`) and guaranteed release fade to `0.0` before `age >= duration`.
   - Multi-note musical cues (`HitConfirm`, `CaptureComplete`, `ShipBoard`, `Victory`, `Defeat`) render overlapping phase-continuous voices from per-note local time `t_note = t - onset` so every pitch starts at amplitude `0.0` and zero-phase with zero step clicks.
5. **Fixed-Array Stereo Early-Reflection Bus (`[f32; 1024]` × 2)**:
   - Power-of-two ring buffers (`& 1023` mask, zero heap allocations, zero bounds-check panics) tapped at decorrelated prime offsets:
     - Left: `613` samples (`13.9 ms`) same-side + `997` samples (`22.6 ms`) cross-side.
     - Right: `521` samples (`11.8 ms`) same-side + `887` samples (`20.1 ms`) cross-side.
   - Damped at `~3.2 kHz` with light feedback (`0.22`) so reflections add warm architectural/canyon body while decaying cleanly below `-60 dB` within `~100 ms`.
6. **Master Bus Compressor + DC Blocker + Warm Ceiling**:
   - Stereo-linked envelope follower (`~3.8 ms` attack, `~65 ms` release) feeding a transparent soft-knee compressor (`threshold = 0.52`, `ratio = 3.5:1`) that leaves solo sounds untouched (`1.0x`) while smoothly gluing multi-voice battle chaos.
   - Stereo `0.995` DC blocker followed by a warm `tanh` safety ceiling clamped to `[-1.0, 1.0]`.

---

## 4. Per-Event & Continuous Bed Specifications

### 4.1 Redesigned `SoundEvent` Palette
- **`BlasterFire`**: Iconic sci-fi blaster — exponential chirp (`2100 -> 260 Hz`) from PolyBLEP + sine body through woody resonant SVF bandpass/lowpass (`Q = 2.6`), tight low-mid punch (`280 -> 95 Hz`), and a crisp `12 ms` laser transient snap (`±4%` musical pitch jitter).
- **`HeavyFire`**: Chesty twin-cannon / rotary bolt — saturated sub-mid punch (`480 -> 78 Hz`), warm PolyBLEP body through sweeping resonant SVF LP (`1800 -> 300 Hz`), and crunchy pink-noise bolt bark.
- **`SniperFire`**: High-energy precision rail-blaster — razor high-voltage pink transient (`0–18 ms`), rapid rail sweep (`2600 -> 140 Hz`), and warm resonant metallic capacitor whine (`D6` / `A5` harmonic tail through resonant SVF BP).
- **`Explosion`**: 4-stage cinematic detonation — sharp concussive transient (`0–18 ms`), deep warm seismic sub drop (`95 -> 26 Hz`), sweeping resonant low-passed pink-noise fireball roar (`1900 -> 110 Hz`), and subtle gated stereo debris crackle.
- **`HitConfirm`**: Ultra-clean tactile modern shooter hit-tick — damped resonant woody/glass double-impulse (`1450 Hz` -> `2175 Hz` pure fifth, smoothly crossfaded with soft `2 ms` attacks, zero click or ear fatigue).
- **`CaptureTick`**: Soft warm holographic sonar ping in D-minor (`D5 = 587.33 Hz` + gentle fifth harmonic `A5 = 880 Hz` + subtle `D4` warmth) with `5 ms` bell attack.
- **`CaptureComplete`**: Lush click-free 4-voice polyphonic ascending triad shimmer (`D5 -> F5 -> A5 -> D6`, overlapping `12 ms` attacks + warm low-passed `D4` pad swell underneath).
- **`ShipBoard`**: Pressurized canopy lock thump (`150 -> 52 Hz`) + silky PolyBLEP turbine spool-up (`110 -> 360 Hz` through rising SVF LP) + warm overlapping dual cockpit-ready chime (`A4 -> D5`).
- **`MissileLaunch`**: Clean lock-confirmed chirp (`A5 = 880 Hz`) into pressurized pneumatic tube pop (`180 -> 58 Hz`) and sweeping resonant bandpass pink-noise rocket ignition whoosh.
- **`ShieldHit`**: Futuristic shimmering energy deflector — harmonic FM fifth shimmer (`440 Hz` / `660 Hz` modulated cleanly at `220 Hz`) plus fast resonant bandpass plasma arc (eliminating harsh 73 Hz buzz).
- **`ReentryWhoosh`**: Deep resonant aerodynamic bow-shock swell (`220 -> 1150 -> 260 Hz` SVF BP on pink noise) layered with warm subsonic hull rumble (`54 -> 42 Hz`).
- **`Victory`**: Lush detuned PolyBLEP brass-pad cinematic fanfare in **D major** (`D3 + A3 + D4` swelling smoothly into triumphant `F#4 + A4 + D5` lift through an opening resonant SVF LP `420 -> 1650 Hz`).
- **`Defeat`**: Noble somber descending brass cadence in **D minor -> Bb -> A** (`D3` pedal with smoothly crossfaded `D4/F4 -> Bb3/D4 -> A3/E4` voices through a darkening SVF LP `720 -> 260 Hz`).

### 4.2 Continuous Starfighter Engine & Altitude Acoustics
- **Twin-Ion Turbine**: Dual detuned PolyBLEP sawtooths (`1.0` & `1.007` stereo spread) + warm sine sub-octave + subtle silky harmonic turbine whistle, shaped through stereo 2-pole SVF low-pass filters (`190 -> 950 Hz`) plus pink-filtered afterburner jet roar dynamically scaled by throttle, speed, boost, and air density.
- **Ground Canyon Wind (`alt < 1400 m`, on foot)**: Subtle warm pink-filtered canyon breeze scaled by movement speed (`0.0` when stationary so silence decay stays exact).
- **Slipstream & Re-Entry**: Smooth atmospheric slipstream wind (`speed` × `air_density`) fading cleanly to `0.0` in Low Orbit (`alt >= 3000 m`), plus pink resonant plasma roar & stereo subsonic hull rumble driven by `reentry_intensity`.
- **Low Orbit Cockpit Hull Filter**: Smoothly blends world combat SFX through a resonant 2-pole SVF LP (`cutoff = lerp(8500 Hz, 1350 Hz, space_factor)`, `Q = 1.15`) above `2200 m` while preserving dry HUD clarity.

---

## 5. CoreAudio Real-Time Safety & Binary Size Discipline

- **Lock-Free Contention Fallback (`src/audio/macos_audio.rs`)**: `fill_and_enqueue_buffer` uses `synth.try_lock()` instead of blocking `.lock()`. If momentarily contended by a 60 Hz main-thread event push, the CoreAudio real-time thread smoothly decays from the last rendered stereo sample (`AtomicU32` bit-cast) to silence over `~3 ms` (`*= 0.96`/frame), guaranteeing zero priority inversions, zero audio thread stalls, and zero hard glitch clicks.
- **Clean Shutdown Drainage**: `shutdown()` atomically clears `running`, immediately stops and disposes the `AudioQueue`, and in-flight callbacks guard on `running` before enqueuing so no dangling buffer re-enqueue can occur during teardown.
- **Hard Size & Hygiene Budgets**:
  - `0` external crates in `Cargo.toml`.
  - Release binary `<= 501,168 B` locally (`< 512,000 B` on CI) and `__TEXT total <= 450,500 B` achieved via table-driven `EVENT_SPECS`, shared `#[inline(never)]` DSP primitives (`Svf::step`, `PinkNoise::step`, `polyblep_saw`, `osc_step`, `exp_sweep`, `chord_note`, `brass_note`), power-of-two ring masks, `.as_chunks_mut::<2>()`, and zero `flt2dec` float formatting in release code.

---

## 6. Automated DSP Verification Plan (`src/audio/mod.rs`)

1. **All 13 `SoundEvent`s End-to-End Audit**: Finite output, zero clipping (`[-1.0, 1.0]`), calibrated solo peak & active-window RMS within cohesive bounds, clean voice completion within `1.5 s`, and clean reverb tail decay to `< 0.01`.
2. **Tonal Click-Free Continuity**: Verify max sample-to-sample derivative on `HitConfirm`, `CaptureTick`, `CaptureComplete`, `ShipBoard`, `Victory`, and `Defeat` stays strictly below anti-click thresholds.
3. **Cooldown Deduplication & Spam Containment**: Firing 10 `BlasterFire` events in the same frame coalesces cleanly to 1 voice without clipping or RMS explosion; staggered bursts respect `max_concurrent` and attenuate/widen gracefully.
4. **Priority-Aware Voice Stealing**: Saturate all 24 slots with low-priority `BlasterFire`/`HeavyFire`, verify `CaptureComplete` and `HitConfirm` steal low-priority slots cleanly and CANNOT be evicted by subsequent waves of `BlasterFire` spam, with click-free output across steals.
5. **Continuous Space-to-Ground Acoustic Continuity**: Verify ground canyon movement breeze, cruise vs. boost+reentry energy ramp, smooth Low Orbit vacuum wind fade-out, orbital cockpit hull warming of world SFX vs. crispness of UI cues, and clean mute fade-out.
