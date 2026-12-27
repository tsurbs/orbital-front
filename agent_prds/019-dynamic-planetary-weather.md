# PRD 019: Dynamic Planetary Weather & Atmospheric Storms

## 1. Goal & Player Experience

Elevate **ORBITAL FRONT**'s space-to-ground planetary atmosphere with dynamic, biome-aligned planetary weather that reacts seamlessly to **altitude** (ground storm -> cloud deck -> silent Low Orbit) and **indoor shelter** (PRD 018 walk-in bunkers, covered passageways, and canopies keep precipitation outside and muffle storm audio).

## 2. Weather Regimes (`WeatherKind`)

| Regime | CLI Key | HUD Label | Natural Biome Affinity | Visual & Audio Signature |
|---|---|---|---|---|
| `Clear` | `clear` | `CLEAR SKIES` | All biomes | Crisp sunlight, clean atmospheric visibility, calm breeze |
| `Rainstorm` | `rain` | `MONSOON STORM` | Verdant, Red Canyon, Dusk | Overcast storm sky, slanted rain streaks, wet reflective ground/concrete sheen, periodic sky-wide lightning flashes & rolling thunder |
| `Blizzard` | `snow` | `CRYO BLIZZARD` | Cryo Tundra, Dusk | Swirling wind-whipped snow flakes, arctic whiteout mist, howling crosswind bed |
| `Sandstorm` | `sand` | `DUST STORM` | Red Canyon, Dusk | Ochre-amber dust haze, horizontal wind-driven sand streaks, dense desert fog & gale |
| `Ashfall` | `ash` | `VOLCANIC ASHFALL` | Volcanic Ash, Red Canyon | Drifting incandescent embers & dark soot flakes, smoky overcast glow, volcanic lightning & thunder |

## 3. Core Architecture

- **Seeded Selection & Overrides**: `MapSpec` deterministically rolls a biome-authentic `WeatherKind` from the map seed (overridable via `--weather <clear|rain|snow|sand|ash>` or live Title screen `[W]` cycling).
- **Dynamic Squall & Lightning State (`WeatherState`)**:
  - Smooth squall intensity modulation (`0.55..1.0`) with deterministic wind vector and gust modulation.
  - Periodic double-flicker lightning pulses in `Rainstorm` and `Ashfall` that illuminate sky/terrain and emit a rolling `SoundEvent::Thunder`.
  - Altitude attenuation fades weather smoothly to `0.0` above the cloud deck (`720 m -> 1150 m`), keeping upper atmosphere and Low Orbit clear.
- **Indoor Shelter Integration**:
  - Camera-relative 3D toroidal precipitation volume (`~160` instanced `MeshId::Cube` streaks/flakes, `detail_id = 7.0`, single transparent draw call) tests `world.arch.ceiling_limit_y` per particle so rain/snow/sand/ash never fall inside roofed buildings.
  - Entering any roofed building attenuates storm wind/rain audio by 65%.
- **Shader & Audio**:
  - Compact `weather_params: [f32; 4]` uniform (`kind, intensity, lightning, wetness`) driving storm sky overcast, distance fog thickening, rain wetness specular sheen, lightning bounce illumination, and soft alpha-blended `did == 7` precipitation particles in `src/render/shaders.rs`.
  - Procedural storm wind + rain patter beds and a dedicated 28-byte rolling `SoundEvent::Thunder` voice patch in `src/audio/synth.rs`.

## 4. Acceptance Criteria

1. All 5 weather regimes render cleanly with distinct atmosphere, particles, and lighting across biomes, with zero particles falling through indoor roofs and zero weather above the cloud deck.
2. `--weather <name>` CLI override and Title screen `[W]` live weather cycling work seamlessly alongside `--seed`, `--biome`, and `--archetype`.
3. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, all unit/integration tests, release binary size `<= 600 KiB`, and visual PNG captures across `rain`, `snow`, `sand`, and `ash` pass cleanly.
