# ORBITAL FRONT

A single-player, continuous space-to-ground sci-fi combined-arms combat game inspired by *Star Wars Battlefront (2005)*, built in pure Rust (`edition = "2024"`) with **zero external crate dependencies** and native macOS Metal / AppKit / QuartzCore / CoreGraphics / AudioToolbox frameworks.

## Highlights

- **Zero External Dependencies**: Pure Rust `std` + direct FFI to native macOS frameworks — no external crates, no texture packs, no audio files.
- **Continuous Space-to-Ground Battlefield**: Seamlessly board a starfighter on the canyon floor (`y = 24 m`), climb through a sunlit volumetric cloud deck (`900–1700 m`), storm orbital Capital Cruisers (`y ≈ 3600 m`), land inside open hangar bays, or dive back down through atmospheric re-entry plasma with zero loading screens.
- **Native Metal HDR PBR Renderer**: Reversed-Z `Depth32Float`, `RGBA16Float` HDR pipeline, `2048×2048` PCF directional shadows, Cook-Torrance PBR + procedural surface micro-detail, Rayleigh/Mie sky & curved planetary limb, HDR bloom, ACES filmic tonemapping, and GPU-instanced Battlefront HUD.
- **Combined-Arms Battlefront Gameplay**: Vanguard Coalition (Blue) vs. Iron Dominion (Red) Conquest (`150` tickets each), 5 ground Command Posts with walk-in bunkers, covered passageways, urban alleys & archetype strongholds, a dedicated **Procedural Indoor Base (`--indoor-base`)** generator with 180°-symmetric interconnected rooms/corridors, **Timed Motorized Blast Doors**, **Launchable Starfighter Hangar Bays**, and tactical floorplan respawn schematic, dynamic planetary weather (`Clear`, `Monsoon Storm`, `Cryo Blizzard`, `Dust Storm`, `Volcanic Ashfall`), drivable Hover Tanks, 2 destructible orbital Capital Cruisers, 6 infantry classes, doorway-aware combined-arms AI, and real-time procedural CoreAudio synthesis.
- **Tiny & Blazing Fast**: `~586 KiB` stripped arm64 release binary (`~327 KiB` gzipped), `60 Hz` fixed-timestep simulation (`~0.16 ms/tick`), and high-FPS native Metal HDR rendering on Apple Silicon.

## Play Now (macOS Apple Silicon / Metal)

```bash
# 1-line build & launch (recommended)
./scripts/play.sh

# Or directly via Cargo
cargo run --release

# Or run the prebuilt release binary with custom resolution / seeded map, mode, size, or weather
./target/release/orbital-front --width 1920 --height 1080 --seed HOTH-7 --biome cryo --archetype caldera --density mixed --map-size large --weather snow

# Launch Procedural Indoor Base mode (scratch-built room/corridor floorplan, timed Blast Doors & Launch Hangar Bays)
./target/release/orbital-front --density indoor --map-size medium --seed 42 --biome cryo
# Legacy alias also supported:
./target/release/orbital-front --indoor-base --seed 42 --biome cryo
```

### macOS Window & Focus Tips

- The game opens a centered, Retina-aware native Metal window and activates foreground focus automatically.
- On the **Title** screen, press `Enter`, `Space`, or **Left-Click** to deploy and engage mouse-look cursor lock.
- Press **`Escape`** or **`P`** at any time during gameplay to pause the match (freezes the world, mutes continuous audio, and unlocks the mouse cursor); press **`Escape`**, **`P`**, **`Enter`**, or **Left-Click** to resume, or press **`R`** to restart.
- Press **`Cmd+Q`** or **`Cmd+W`** (or close the window) to exit cleanly.
- Optional double-clickable macOS `.app` bundle: place `target/release/orbital-front` at `Orbital Front.app/Contents/MacOS/orbital-front` with a minimal `Info.plist` (`CFBundleExecutable = orbital-front`, `NSHighResolutionCapable = true`).

## Controls

### MacBook Trackpad & Keyboard-Only Quick Start

**ORBITAL FRONT** is built for effortless play on a MacBook trackpad or pure keyboard — **no external mouse required**:

| Input | Action |
|---|---|
| `Trackpad` / `Mouse` / `I` `J` `K` `L` / `Arrow Keys` | Smooth look & starfighter steering (with subtle trackpad tremor smoothing & aim-assist) |
| `F` (or `Left-Click`) | Clickless primary fire (infantry blaster & twin starfighter lasers) |
| `Z` / `Option (Alt)` (or `Right-Click`) | Aim Down Sights / Marksman zoom on foot |
| `Q` / `G` (or `Right-Click` in flight) | Infantry secondary ordnance / Starfighter lock-on concussion missile |
| Two-Finger Scroll (`Up` / `Down`) | Smooth starfighter throttle · 3P infantry zoom (or cycle class at friendly CP/hangar) |
| Two-Finger Scroll (`Left` / `Right`) | Gentle starfighter lateral roll/strafe trim |
| `[` / `]` | Adjust look & flight sensitivity live (`40%`–`220%`, default `100%`) |
| `T` | Toggle Invert Flight Pitch live |
| `Shift` (in starfighter) | Afterburner boost — auto-spools throttle even straight off a landing pad! |

### General & Match Flow

| Input | Action |
|---|---|
| `Enter` / `Space` / `F` / `Left-Click` | Deploy from Title screen / Confirm Respawn |
| `D` / `S` / `L` / `M` / `N` / `B` / `W` (Title screen) | Cycle Mode (`OUTDOOR`/`MIXED`/`INDOOR`) / Cycle Map Size (`SMALL`/`MEDIUM`/`LARGE`) / Cycle Indoor Layout / Cycle Terrain / New Seed / Biome / Weather |
| `1` / `2` / `3` / `4` | Select Class (`Trooper` / `Heavy` / `Marksman` / `Engineer`) |
| `Tab` / `A` / `D` / `←` / `→` | Cycle spawn Command Post on Respawn screen |
| `[` / `]` | Decrease / Increase look & flight sensitivity (`40%`–`220%`) |
| `T` | Toggle Invert Flight Pitch |
| `V` | Toggle 3rd-Person / 1st-Person camera |
| `F3` | Toggle live performance & telemetry HUD overlay |
| `Escape` / `P` | Pause / Resume match (unlocks cursor) |
| `R` | Instant rematch on Pause / Victory / Defeat screen |
| `Cmd+Q` / `Cmd+W` | Quit cleanly |

### Ground Infantry

| Input | Action |
|---|---|
| `W` `A` `S` `D` | Move (snappy accel, downhill slope sticking, coyote time & jump buffer) |
| `Trackpad` / `Mouse` / `I` `J` `K` `L` / `Arrow Keys` | Aim / Look |
| `F` or `Left-Click` | Fire primary blaster |
| `Z` / `Option (Alt)` or `Right-Click` | Aim Down Sights / Zoom |
| `Q` / `G` | Secondary ability (Thermal Frag / AV Rocket / Overcharge / Repair Burst) |
| `Shift` | Sprint |
| `Space` | Jump (hold airborne for glowing Jet-Hop) |
| `C` | 360° Combat dodge roll |
| Two-Finger Scroll | 3P camera zoom (or cycle class near friendly Command Post / hangar) |
| `E` | Board parked friendly/neutral Starfighter (`<=22 m`) or Hover Tank (`<=14 m`), hijack empty enemy Starfighter/Hover Tank, take command of nearby allied AI Starfighter/Hover Tank, or transfer from an empty friendly pad/hangar |

### Hover Tank (Ground Armor)

| Input | Action |
|---|---|
| `W` `A` `S` `D` | Smooth terrain-hugging repulsor hover glide & lateral strafe |
| `Shift` | Repulsor boost (`42 m/s`) |
| `Trackpad` / `Mouse` / `I` `J` `K` `L` / `Arrow Keys` | Independent plasma turret yaw & elevation aim |
| `F` or `Left-Click` | Heavy Plasma Cannon (`95 dmg`, `7.5 m` splash, `1.5x` anti-armor vs tanks) |
| `Q` / `G` or `Right-Click` | Twin rapid anti-infantry coaxial blasters |
| `V` | Toggle 3rd-Person over-turret chase / 1st-Person gunner sight |
| `E` | Disembark anytime (parks tank preserving faction & hull chassis) |

### Starfighter (Ground ↔ Cloud Deck ↔ Low Orbit)

| Input | Action |
|---|---|
| `Trackpad` / `Mouse` / `I` `J` `K` `L` / `Arrow Keys` | Critically damped Pitch & Yaw steering |
| `W` / `S` or Two-Finger Vertical Scroll | Throttle up / down |
| `Shift` | Afterburner boost (`380 m/s`, auto-spools from hover — ground to orbit in ~12 s) |
| `A` / `D` or Two-Finger Horizontal Scroll | Lateral strafe & bank |
| `Space` | VTOL lift (near ground/hangar) / 360° Barrel-roll dodge (cruise) / Orbital up |
| `Ctrl` / `C` | VTOL descend / Orbital down |
| `F` or `Left-Click` | Dual converging laser cannons |
| `Q` / `G` or `Right-Click` | Fire lock-on concussion missile (fighters, hover tanks & Cruiser subsystems) |
| `E` | Land & disembark (terrain, landing pads, or Capital Cruiser hangars — with low-hover auto-level) |

## Verification, Benchmarking & Telemetry

```bash
# Format, lint, and run all unit tests (including native Metal FFI smoke test)
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Headless performance benchmark + structured JSONL telemetry
cargo run --release -- --bench-frames 240 --telemetry-log bench.jsonl

# Deterministic 7-shot offscreen Metal PNG visual verification tour
cargo run --release -- --capture-dir captures/verify
```

## Architecture & PRDs

Design specifications live in [`agent_prds/`](agent_prds/):

- `001-architecture-and-observability.md` — Zero-dependency layout, module contracts, CLI flags, telemetry, budgets
- `002-metal-renderer-and-visuals.md` — Native Metal HDR PBR pipeline, atmosphere, clouds, bloom, PNG capture
- `003-space-to-ground-world-and-physics.md` — Continuous altitude world, terrain, Command Posts, Capital Cruisers, flight physics
- `004-battlefront-gameplay-ai-and-audio.md` — Conquest rules, classes, weapons, AI squads/pilots, procedural CoreAudio
- `005-hud-ux-and-visual-verification.md` — Battlefront HUD, radar, F3 telemetry overlay, 7-shot verification tour
- `006-size-and-performance-optimization.md` — Cargo release profiles, zero-alloc hot loops, size & frame-time gates
- `007-hud-design-and-polish.md` — Starfighter avionics, compass tape, active capture widget, damage & off-screen cues
- `008-movement-animations-and-trackpad-controls.md` — Trackpad/no-mouse controls, movement feel, spring camera & procedural animations
- `010-pause-menu.md` — Pause/resume simulation freeze, audio mute, cursor unlock, and holographic pause overlay
- `011-seeded-procedural-maps.md` — Deterministic `MapSpec`, 5 terrain archetypes, 5 space-to-ground biomes, live GPU mesh hot-swap
- `012-combat-balance-spawning-and-map-pacing.md` — Tightened theater pacing, corridor cover, safe spawns, 4-class weapon overhaul, headshots, cruiser subsystem impacts & LOS-aware AI
- `013-allied-boarding-and-enemy-ship-hijack.md` — 3-tier allied ship boarding/transfer & empty enemy starfighter hijacking with preserved hull chassis
- `016-drivable-hover-tanks.md` — Boardable & drivable Hover Tanks with repulsor hover-drive, independent turret, dual weapons, hijacking & combined-arms capture

## License

MIT — see [`LICENSE`](LICENSE).
