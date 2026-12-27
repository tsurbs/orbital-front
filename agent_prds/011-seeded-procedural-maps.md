# PRD 011: Procedurally Generated (Seeded) Space-to-Ground Maps

## 1. Vision & Confirmed Design Decisions

Transform **ORBITAL FRONT** from a single hardcoded canyon battlefield into a **deterministic, procedurally generated space-to-ground planetary theater engine**, where every seed creates a distinct, balanced, guaranteed-navigable planet from ground floor (`y ≈ 15–95 m`) through volumetric clouds (`800–1850 m`) up to the orbital capital ship arena (`3480–3760 m`) and curved planetary horizon.

### Confirmed Product Decisions
- **Unified New Generator (No Legacy Seed-42 Bypass)**: `--seed 42` (default) runs directly through the new procedural generator alongside all other seeds; explicit `--archetype` / `--biome` flags allow forcing any specific combination.
- **Strict 180° Rotational Symmetry by Default**: Random seeds default to `SymmetryMode::Rotational180` for fair, competitive Conquest layouts (with controlled organic scenery variation), while `--symmetry mirror` and `--symmetry asymmetric` remain available as opt-in CLI overrides.
- **Instant Live-Preview Title Screen Controls**: Title screen exposes one-key live regeneration controls — `[N]` New Seed, `[B]` Cycle Biome, `[M]` Cycle Archetype — rebuilding and hot-swapping `Terrain` and `PlanetSphere` GPU buffers in `< 5 ms` directly behind the orbiting Title camera, plus automatic new-seed rematch on `[R]`.
- **Lean Zero-Dependency Size Discipline**: Keep `Cargo.toml` at `0` external crates, avoid `core::num::flt2dec`, drive all 5 biomes from compact `const` tables and 4 `FrameUniforms` vectors, reuse existing meshes (including ground-anchored `MeshId::Asteroid` rock outcrops), and target the `< 500 KiB` stripped binary gate (relaxing the CI cap modestly only if strictly necessary after measurement).

---

## 2. Deterministic Seed Pipeline & `MapSpec` Contract (`src/terrain_math.rs`)

### 2.1 Seed Normalization & Domain Separation
- `--seed <u64 | text>`: Pure decimal values parse directly as `u64`; any non-numeric ASCII label (e.g. `--seed HOTH-7`, `--seed VOLCANO`) is uppercased and hashed via **FNV-1a 64-bit** into `u64`.
- Independent `Rng::from_seed(seed ^ SALT_*)` streams decouple:
  - `SALT_META`: Biome, archetype, sector codename, frontline rotation `axis_yaw`, sun lighting.
  - `SALT_TERRAIN`: fBM domain shifts, octave amplitudes, ridge frequencies, valley meander, mountain rim.
  - `SALT_OBJECTIVES`: Command Post placement, elevation tiers, landing pad flanks, corridor geometry.
  - `SALT_PROPS`: Fortifications, boulder outcrops, clouds, asteroids.
  - `SALT_AI`: Initial unit staging and runtime AI randomness.

### 2.2 Core Types
- `MapArchetype` (`#[repr(u8)]`):
  1. `CanyonCitadel` (`0`) — Sinuous central valley, towering flanking mesas, raised central fortress plateau.
  2. `CalderaBasin` (`1`) — High crater rim with radial breach passes overlooking a sunken central reactor basin.
  3. `TwinRidges` (`2`) — Parallel fortified escarpments split by a deep gorge crossed by sculpted causeway bridges.
  4. `Archipelago` (`3`) — Wide flat basin/salt-lake floor with 5 rising mesa islands linked by sweeping ramps.
  5. `MountainPass` (`4`) — Terraced diagonal highland spine climbing to a central mountain saddle with flank gorges.
- `BiomeId` (`#[repr(u8)]`):
  1. `RedCanyon` (`0`) — Ochre dust, stratified terracotta cliffs, warm golden sun, cobalt-to-amber sky.
  2. `CryoTundra` (`1`) — Wind-swept snowfields, glacier blue-slate rock, pale crisp sun, icy cerulean horizon.
  3. `VolcanicAsh` (`2`) — Dark obsidian basalt, ember-lit rift strata, low fiery sun, smoky indigo-amber haze.
  4. `VerdantHigh` (`3`) — Sunlit mossy highlands, limestone cliffs, golden-hour azure sky, emerald/blue planet.
  5. `DuskSaltFlat` (`4`) — High-albedo mineral salt crust over crimson cliff strata, low dramatic twilight sun.
- `SymmetryMode` (`#[repr(u8)]`): `Rotational180` (default), `MirrorAxis`, `Asymmetric`.
- `MapOverrides`: `{ biome: Option<BiomeId>, archetype: Option<MapArchetype>, symmetry: Option<SymmetryMode> }`.
- `MapSpec`: Immutable single source of truth shared by `procgen`, `world`, `sim`, `ai`, `render`, and `capture`:
  - `terrain_height(&self, x: f32, z: f32) -> f32` (analytical, zero heap allocs, `< 65 ns/query`)
  - `terrain_normal(&self, x: f32, z: f32) -> Vec3`
  - `terrain_biome_weights(&self, x: f32, z: f32) -> [f32; 4]`
  - `command_posts: [CommandPostSpec; 5]` (static uppercase ASCII generated names, exact plateaus)
  - `landing_pads: [LandingPadSpec; 6]` (strictly level, non-overlapping, obstacle-free takeoff bearings)
  - `corridors: [CorridorSpec; 6]` (explicit smooth-graded links connecting all adjacent CPs)
  - `tank_lanes: [[Vec2; 4]; 2]` (patrol loops aligned to Vanguard & Dominion home corridors)
  - `orbital: OrbitalSpec` (symmetric Capital Cruiser positions, altitude band, cloud band, asteroid pattern)
  - `biome_uniforms(&self) -> [[f32; 4]; 4]` (4 `float4` vectors driving sky, fog, terrain strata, apron, and planet)

---

## 3. Space-to-Ground Visual Cohesion (`render/metal.rs`, `render/shaders.rs`)

Add 4 `float4` vectors to `FrameUniforms` (`+64 bytes` per ring slot):
1. `biome_sky_zenith`: `rgb` zenith tint, `w` atmospheric fog density multiplier.
2. `biome_sky_horizon`: `rgb` horizon/haze tint, `w` strata emissive / contrast mode (`> 0.5` activates glowing volcanic rift seams on cliff faces).
3. `biome_ground_pole`: `rgb` outer-apron & `PlanetSphere` polar-cap harmonization tint (eliminates ground-to-orbit seam for every biome), `w` surface roughness bias.
4. `biome_planet_ocean`: `rgb` deep ocean / volcanic sea tint on `PlanetSphere`, `w` continent coastline bias.

Both `procgen::build_terrain_mesh(&MapSpec)` and `procgen::build_planet_sphere(&MapSpec)` read the exact same `BiomeDef` colors so the transition from `20 m` ground -> `1300 m` clouds -> `3600 m` orbit is completely seamless.

---

## 4. Placement, Fortifications & Fairness Invariants

1. **Plateau & Pad Exactness**: Every CP plateau (`0.6 * flat_radius`) stays within `±0.25 m` of `target_height` with `normal.y > 0.99`; every landing pad stays level within `±0.10 m`.
2. **Minimum Separation**: Inter-CP spacing `>= 320 m`; landing pads never overlap CP capture rings or other pads.
3. **Navigable Corridors**: Explicit elevation blending along all 6 CP links ensures walkable slopes (`normal.y >= 0.80`) between adjacent objectives with no impassable cliffs.
4. **Corridor-Aware Fortifications & Natural Cover**:
   - Bunkers face incoming assault lanes; towers anchor perimeter overwatch; barricades ring plazas and flank corridors.
   - 18–26 biome-tinted ground boulders (reusing `MeshId::Asteroid` with solid AABBs) provide natural cover in open flanks.
   - Strict rejection checks forbid overlaps with CP plinths (`r < 16 m`), landing pads (`r < pad.radius + 10 m`), tank lane centerlines (`r < 16 m`), steep cliffs (`normal.y < 0.84`), or existing structures.
5. **Rotational Symmetry Fairness** (default mode):
   - `|dist(CP0, CP2) - dist(CP4, CP2)| < 1.0 m`
   - `|height(CP0) - height(CP4)| < 0.5 m` and `|height(CP1) - height(CP3)| < 0.5 m`
   - Symmetric orbital cruiser standoff (`1150–1500 m` separation, clear open hangar approaches).

---

## 5. Runtime Mesh Hot-Swap, Controls, CLI & HUD

- **GPU Mesh Hot-Swap (`Renderer::upload_mesh`)**: Wait for in-flight command buffers cleanly, then replace only `MeshId::Terrain` and `MeshId::PlanetSphere` whenever `sim.map_generation_rev` changes (`< 5 ms` total rebuild + upload).
- **Title Screen Hotkeys** (new `Key::N`, `Key::B`, `Key::M` in `types.rs` and macOS keycodes `45`, `11`, `46` in `platform/macos.rs`):
  - `[N]` Randomize new seed (clears manual overrides or rolls next seed live).
  - `[B]` Cycle biome override (`RedCanyon -> CryoTundra -> VolcanicAsh -> VerdantHigh -> DuskSaltFlat`).
  - `[M]` Cycle archetype override (`CanyonCitadel -> CalderaBasin -> TwinRidges -> Archipelago -> MountainPass`).
- **Rematch (`[R]`)**: Increments seed, regenerates `MapSpec` & `World`, and triggers live GPU mesh hot-swap.
- **CLI Flags (`observability.rs`)**: `--seed <u64|text>`, `--biome <name>`, `--archetype <name>`, `--symmetry <mode>`, plus structured JSONL `"map"` generation event.
- **HUD (`render/hud.rs`)**:
  - Title screen sector strip showing generated sector codename, biome, archetype, seed, and `[N] SEED  [B] BIOME  [M] MAP` cue (strict printable ASCII `32..=95`, zero `flt2dec`).
  - `F3` telemetry overlay displays `SEED <n> <BIOME> / <ARCHETYPE>`.

---

## 6. Verification Gates

| Gate | Target |
|---|---|
| External crates | `0` (`Cargo.toml` stays zero-dependency) |
| Unit & 100-seed Fuzz Suite | Determinism, diversity, plateau/pad flatness, corridor slopes, symmetry, prop clearance, mesh winding & perimeter stitching across 100 seeds |
| Code quality | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` |
| Performance @ `1280×720` | `>= 400 FPS` (`--bench-frames 240`), `sim_ms < 0.8 ms` |
| Binary Size | `< 550 KiB` (`563,200 B`, relaxed modestly from `500 KiB` after crossing 1 Mach-O 16 KiB page to `505 KiB` / `290 KiB` gzipped) |
| Visual QA (`--capture-dir`) | Seed-agnostic 7-shot tour verified visually across multiple seeds/biomes/archetypes |
