# ORBITAL FRONT

A single-player, continuous space-to-ground sci-fi combined-arms combat game inspired by *Star Wars Battlefront (2005)*, built in pure Rust (`edition = "2024"`) with **zero external crate dependencies** and native macOS Metal / AppKit / QuartzCore / CoreGraphics / AudioToolbox frameworks.

## Highlights

- **Zero External Dependencies**: Pure Rust `std` + direct FFI to native macOS frameworks — no external crates, no texture packs, no audio files.
- **Continuous Space-to-Ground Battlefield**: Seamlessly board a starfighter on the canyon floor (`y = 24 m`), climb through a sunlit volumetric cloud deck (`900–1700 m`), storm orbital Capital Cruisers (`y ≈ 3600 m`), land inside open hangar bays, or dive back down through atmospheric re-entry plasma with zero loading screens.
- **Native Metal HDR PBR Renderer**: Reversed-Z `Depth32Float`, `RGBA16Float` HDR pipeline, `2048×2048` PCF directional shadows, Cook-Torrance PBR + procedural surface micro-detail, Rayleigh/Mie sky & curved planetary limb, HDR bloom, ACES filmic tonemapping, and GPU-instanced Battlefront HUD.
- **Combined-Arms Battlefront Gameplay**: Vanguard Coalition (Blue) vs. Iron Dominion (Red) Conquest (`150` tickets each), 5 ground Command Posts with holographic beacons, 2 destructible orbital Capital Cruisers (Shield Generator, Bridge, Engines, Turrets), 4 infantry classes, autonomous combined-arms AI, and real-time procedural CoreAudio synthesis.
- **Tiny & Blazing Fast**: `< 500 KiB` stripped arm64 release binary (`~279 KiB` gzipped), `60 Hz` fixed-timestep simulation, and `> 400 FPS` Metal HDR rendering (`~2.2 ms` p50 frame time at `1280×720` on Apple M1 Pro).

## Play Now (macOS Apple Silicon / Metal)

```bash
# 1-line build & launch (recommended)
./scripts/play.sh

# Or directly via Cargo
cargo run --release

# Or run the prebuilt release binary with custom resolution / seed
./target/release/orbital-front --width 1920 --height 1080 --seed 42
```

### macOS Window & Focus Tips

- The game opens a centered, Retina-aware native Metal window and activates foreground focus automatically.
- On the **Title** screen, press `Enter`, `Space`, or **Left-Click** to deploy and engage mouse-look cursor lock.
- Press **`Escape`** at any time during gameplay to unlock the mouse cursor (move/resize the window or switch apps); click back inside the window or press `Escape` again to resume aiming.
- Press **`Cmd+Q`** or **`Cmd+W`** (or close the window) to exit cleanly.
- Optional double-clickable macOS `.app` bundle: place `target/release/orbital-front` at `Orbital Front.app/Contents/MacOS/orbital-front` with a minimal `Info.plist` (`CFBundleExecutable = orbital-front`, `NSHighResolutionCapable = true`).

## Controls

### General & Match Flow

| Input | Action |
|---|---|
| `Enter` / `Space` / `Left-Click` | Deploy from Title screen / Confirm Respawn |
| `1` / `2` / `3` / `4` | Select Class (`Trooper` / `Heavy` / `Marksman` / `Engineer`) |
| `Tab` / `A` / `D` / `←` / `→` | Cycle spawn Command Post on Respawn screen |
| `V` | Toggle 3rd-Person / 1st-Person camera |
| `F3` | Toggle live performance & telemetry HUD overlay |
| `Escape` | Unlock / re-lock mouse cursor |
| `R` | Instant rematch on Victory / Defeat screen |
| `Cmd+Q` / `Cmd+W` | Quit cleanly |

### Ground Infantry

| Input | Action |
|---|---|
| `W` `A` `S` `D` | Move |
| `Mouse` (or `Arrow Keys`) | Aim / Look |
| `Left-Click` | Fire primary blaster |
| `Right-Click` | Aim / Zoom |
| `Q` / `G` | Secondary ability (Grenade / Rocket / Overcharge / Repair) |
| `Shift` | Sprint |
| `Space` | Jump (hold airborne for short Jet-Hop) |
| `C` | Combat dodge roll |
| `E` | Board nearby friendly or neutral starfighter |

### Starfighter (Ground ↔ Cloud Deck ↔ Low Orbit)

| Input | Action |
|---|---|
| `Mouse` (or `Arrow Keys`) | Pitch & Yaw steering |
| `W` / `S` | Throttle up / down |
| `Shift` | Afterburner boost (`380 m/s` — ground to orbit in ~12 s) |
| `A` / `D` | Lateral strafe & bank |
| `Space` | VTOL lift (near ground/hangar) / Barrel-roll dodge (cruise) / Orbital up |
| `Ctrl` / `C` | VTOL descend / Orbital down |
| `Left-Click` | Dual linked laser cannons |
| `Right-Click` | Fire lock-on proton torpedo (fighters & Cruiser subsystems) |
| `E` | Land & disembark (terrain, landing pads, or Capital Cruiser hangars) |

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

## License

MIT — see [`LICENSE`](LICENSE).
