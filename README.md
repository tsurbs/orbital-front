# ORBITAL FRONT

A single-player, continuous space-to-ground sci-fi combined-arms combat game inspired by *Star Wars Battlefront (2005)*, built in pure Rust (`edition = "2024"`) with **zero external crate dependencies** and native macOS Metal/AppKit/CoreAudio frameworks.

## Highlights

- **Zero External Dependencies**: Pure Rust `std` + direct FFI to native macOS frameworks (`Metal`, `AppKit`, `QuartzCore`, `CoreGraphics`, `AudioToolbox`, `Foundation`).
- **Continuous Space-to-Ground World**: Seamless flight from sculpted canyon/citadel terrain (`y = 0 m`) through a sunlit cloud deck (`900–1700 m`) up to orbital capital cruisers (`y ≈ 3600 m` to `5500 m`) with zero loading screens.
- **Modern Metal HDR Renderer**: Reversed-Z depth, `RGBA16Float` HDR target, `2048×2048` PCF directional shadows, Cook-Torrance PBR + procedural detail, Rayleigh/Mie atmospheric scattering, volumetric-style cloud deck, HDR bloom, and ACES filmic tonemapping.
- **Combined-Arms Battlefront Gameplay**: Vanguard Coalition (Blue) vs. Iron Dominion (Red) Conquest with 5 ground Command Posts, 2 destructible orbital Capital Cruisers, 4 infantry classes, seamless starfighter boarding (`E`), AI squads/dogfighters, and procedural CoreAudio sound synthesis.
- **Compact & Fast**: Targets `< 500 KB` stripped release binary, `60 Hz` fixed simulation, and `>= 60 FPS` (`< 8 ms` GPU frame time on Apple M1 Pro).

## Quick Start (macOS Apple Silicon / Metal)

```bash
# Build & run
cargo run --release

# Run unit tests & linters
cargo test
cargo clippy --all-targets -- -D warnings

# Deterministic offscreen visual verification captures
cargo run --release -- --capture-dir captures/verify

# Headless performance benchmark + structured JSONL telemetry
cargo run --release -- --bench-frames 300 --telemetry-log bench.jsonl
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
