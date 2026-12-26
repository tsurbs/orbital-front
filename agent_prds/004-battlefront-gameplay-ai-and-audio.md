# PRD 004: Battlefront Gameplay, AI & Procedural Audio

## 1. Conquest Mode Rules

- **Factions**:
  - **Vanguard Coalition** (Blue `#38A3FF` accents, player default faction)
  - **Iron Dominion** (Red `#FF4242` accents, opposing faction)
- **Reinforcement Tickets**: Both teams start at `150` tickets.
  - Respawning a defeated unit consumes `1` ticket.
  - Holding a majority of the 5 Ground Command Posts applies steady **ticket bleed** to the opposing team (`1 ticket / 3.0 s` per net advantage post).
  - Destroying an enemy Capital Cruiser subsystem inflicts an immediate **-15 ticket** shock penalty; destroying all 4 subsystems triggers catastrophic cruiser explosion and **-40 tickets** (or instant decisive advantage).
  - Victory when enemy tickets reach `0`; Defeat when friendly tickets reach `0`. Instant rematch via `R` or button click.

## 2. Infantry Classes & Loadouts

Selectable at the spawn screen or via number keys (`1`–`4`) before/during respawn:

| Key | Class | HP / Shield | Primary Weapon | Secondary / Ability |
|---|---|---|---|---|
| `1` | **Trooper** | `100 / 40` | Rapid Pulse Rifle (balanced heat, medium bolt speed) | Frag Thermal Grenade (`G` / Right-Click) |
| `2` | **Heavy** | `140 / 60` | Repeating Rotary Blaster (high RoF, heavy suppression) | Anti-Armor Rocket (`G` / Right-Click) |
| `3` | **Marksman** | `85 / 35` | High-Velocity Longblaster (high damage, zoom scope RMB) | Recon Overcharge |
| `4` | **Engineer / Pilot** | `100 / 50` | Scatter Carbine (close-quarters burst) | Field Repair Tool (repairs nearby friendly fighters/pads) |

- **Blaster Overheat Mechanic**: Continuous firing builds weapon heat (`0.0 .. 1.0`) shown on the HUD reticle; cooling starts automatically after a brief pause, preventing infinite spam while keeping combat fast (no tedious ammo scarcity).
- **Camera Toggle**: `V` switches seamlessly between classic Battlefront **3rd-Person over-the-shoulder** and **1st-Person** view (both on foot and in starfighter cockpit/chase cam).
- **Vehicle Boarding**: Pressing `E` near any parked friendly/neutral starfighter boards it immediately; pressing `E` while landed (or hovering low near terrain/hangar deck) disembarks onto foot.

## 3. Starfighter Combat

- **Vanguard Interceptor** (sleek swept-wing blue/white starfighter) & **Dominion Striker** (angular twin-pylon charcoal/crimson interceptor).
- **Dual Linked Laser Cannons** (LMB): High-velocity glowing bolts with heat meter, effective against fighters, ground infantry/tanks, and cruiser subsystems.
- **Lock-On Proton Torpedoes / Missiles** (RMB): Acquires lock (`0.8 s`) on enemy fighters or capital ship subsystems within the forward reticle cone, displaying a HUD lock ring and lead pip before launching a homing warhead with bright exhaust trail.
- **Regenerating Deflector Shields**: Absorbs initial hits with directional flash & `ShieldHit` sound before hull HP takes damage.

## 4. Autonomous Combined-Arms AI (`src/ai/`)

The battlefield feels alive immediately at frame 0 with **32–48 active combatants** across ground and orbit:
- **Ground Infantry Squads** (`12–16` per faction):
  - Goal-driven FSM: `AdvanceToObjective`, `CapturePost`, `EngageTarget`, `TakeCoverStrafe`, `Respawn`.
  - Squads spread across all 5 Command Posts, contesting the Central Citadel and flanking canyon outposts, firing visible glowing blaster tracers with realistic burst pacing and accuracy spread.
- **Hover Tanks / Ground Armor** (`1–2` per faction, optional patrolling canyon valley): Heavy armored support units patrolling the main valley approaches.
- **AI Starfighters** (`4–6` per faction):
  - Autonomous patrols across both **low atmosphere** (strafing ground Command Posts and enemy squads) and **low orbit** (dogfighting around the Capital Cruisers and attacking opposing cruiser subsystems).
  - Smooth obstacle/terrain avoidance (`y >= terrain_height + 45 m`), pursuit lead calculation, evade maneuvers when damaged, and missile volleys.
- **Capital Cruiser Turbolasers**:
  - Active turret batteries periodically exchange dramatic long-range green/blue/red turbolaser broadsides across the orbital battlefield, lighting up space with dynamic point lights and shield impacts.

## 5. Pure-Rust Procedural CoreAudio Synthesizer (`src/audio/`)

Zero external audio libraries or `.wav` asset files — synthesized in real time at `44.1 kHz` stereo float32 using macOS `AudioToolbox` (`AudioQueueNewOutput` with 3 low-latency buffers of `512` frames ≈ `11.6 ms`):
- **Blaster Fire**: Pitch-swept FM sine/triangle chirp (`1800 Hz -> 240 Hz` over `90 ms`) + short filtered noise transient (`BlasterFire`, deeper heavier punch for `HeavyFire`, sharp crack for `SniperFire`).
- **Explosions**: Low-pass filtered white/pink noise burst + sub-bass pitch drop (`110 Hz -> 28 Hz`) with exponential decay.
- **Engine Hum & Afterburner**: Continuous dual-oscillator detuned saw/triangle hum modulated smoothly by `EngineAudioState` (throttle, speed, boost, altitude air density).
- **Atmospheric Re-Entry**: Bandpass-swept turbulent noise roar scaled by `reentry_intensity`.
- **UI & Feedback**: Crisp metallic chirp for `HitConfirm`, harmonic chord sweep for `CaptureComplete`, rising lock tone for `MissileLaunch`, shield crackle for `ShieldHit`, triumph/somber brass-like synth chords for `Victory`/`Defeat`.
- Headless / `--capture-dir` / `--bench-frames` modes run with a no-op audio backend so automated runs never open audio devices or hang.
