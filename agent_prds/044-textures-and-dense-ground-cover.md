# PRD 044: Better Close-Range Textures & Dense GPU-Instanced Grass / Ground Cover

## Status
Complete — branched from `origin/main` (`8893929`) in `.worktrees/ground-cover`
(`feat/textures-and-dense-grass`). Sibling waves: `compact-maps-eng` (map scale, cover,
`is_placement_clear`), `dressing-eng` (trees, bushes, artifacts).

## Problem (BEFORE `1920x1080` captures, `LOOKDEV_DIR` harness)
User: *"we just need better textures, more grasses and trees and artifacts."*

1. **Ground at 1-10 m is a smooth gradient.** Eye-height and look-down shots on every
   biome show blurred `256x256` noise magnified across metres: no pebbles, soil clumps, grit,
   cracks, snow crust or ash grain. Highland reads as a flat green carpet, cryo as white
   plaster, volcanic as brown felt with a few huge Voronoi cracks.
2. **Repetition / mush at 50-300 m.** Only single-scale samples per layer; no distance-scale
   blending, so mid-range terrain is either tiled or uniformly smooth.
3. **Weak normals.** Terrain micro-normal comes from a single blurred `detail_tex`; rock,
   concrete and metal share it; there is no height-based layer blending (rock in crevices,
   snow on tops).
4. **No ground cover at all.** No grass, flowers, scrub, lichen or moss anywhere; the only
   vegetation is sparse trees/rocks.
5. **PR #49 verifier notes:** reversed `smoothstep` edges (undefined in MSL) in `did==10`
   lava, `did==4` cruiser hull, `did==6` planet limb and the terrain orbit rim; water
   (`did==8`) and lava (`did==10`) `return` early and skip aerial fog, so distant water/lava
   glows through haze.

## Goals
- Ground at 1-10 m shows real biome detail; 50-300 m shows no visible tiling.
- Proper height-derived normal mapping on terrain, concrete, rock and metal, triplanar on
  slopes, plus height-based biome layer blending.
- Dense, wind-animated, biome-specific grass and small plants on walkable outdoor terrain,
  with no popping, receiving sun shadows, visual only.
- Keep faction colours, IFF, bolts, HUD and blast-door lights high-contrast.
- Apple M1 Pro >= ~200 FPS at `1280x720`, Medium Mixed highland with grass on.

## Non-Goals
- Grass collision, LOS or projectile blocking (visual only).
- Trees / bushes / props (owned by `dressing-eng`), map layout (owned by `compact-maps-eng`).

## Design

### 1. Textures (`src/render/metal.rs`, `src/render/shaders.rs`)
- `noise_tex` and `detail_tex` baked at **`512x512`** (mipmapped, tileable), multithreaded
  across rows with `std::thread::scope` so the bake stays a few ms.
- New **`ground_tex` (`512x512`, mipmapped)**: tileable breakup / height layer
  `[RG = tangent normal derived from height, B = height, A = albedo breakup]` built from
  rounded Voronoi pebbles, soil clumps (fBm), crack network (Voronoi edges) and fine grit.
- Terrain (`did==1`): two-scale `ground_tex` sampling (`~2 m` and `~7.7 m`, rotated) faded by
  distance + low-frequency macro variation so tiling disappears at 50-300 m; per-biome micro
  albedo (pebbles/soil/grit, sand grit/cracks, snow crust/ripples, ash grain/basalt, salt
  polygons); height-based blending (rock in crevices, snow on tops); normal = triplanar
  detail on slopes + top-projected `ground_tex` normal on flats.
- Rock (`did==13`), concrete/terrain pads and metal panels (`did==2/15`) get height-derived
  normals from `ground_tex`.
- Fix reversed `smoothstep` edges; route water / lava through the shared aerial-fog helper.

### 2. Grass & ground cover
- **Placement (`src/render/grass.rs`, CPU, platform independent):** camera-centred ring of
  `7x7` chunks (`32 m`). A chunk is (re)generated only when it enters the ring (camera crosses
  a chunk boundary), into a **preallocated fixed-capacity** instance pool (no growth, no
  per-frame allocation); nearest-first, time-sliced (`<= N` chunks per frame) except for
  forced capture snapshots. Density from `terrain_math::perlin2d`/`fbm2d` patches plus slope /
  elevation; excluded on steep slopes, under/near liquid (water, lava), concrete pads, CP
  rings, landing pads + takeoff corridor, carved corridors/roads, building footprints and
  static structures. Indoor mode and camera altitude `> 300 m` disable grass.
- Instances are stored per chunk in random-rank order, so distance LOD is a prefix of each
  chunk's range; the shader shrinks instances whose rank exceeds the distance density
  (`1.0 < 14 m`, `~0.45` at `40 m`, `0` by `~105 m`) for a pop-free fade.
- **Rendering:** dedicated `vs_grass` / `fs_grass` pipeline, one instanced draw per visible
  chunk (CPU frustum test), shared topology for all tuft variants (blades, flowers / clover,
  dry stalks / scrub, flat lichen / ember moss). Wind sway (stronger at tips, gusts from the
  weather wind), bend-away from the player / nearby vehicles within `~1.5 m`, translucency,
  sun shadow receive (no cast), aerial fog.
- Biome sets: highland meadow grass + clover/flowers; canyon & dusk dry tufts + scrub; cryo
  sparse frost grass + lichen; volcanic ash-dusted dead stalks + glowing ember moss.

## Verification
- Unit tests: exclusions (steep, liquid, pads, CP rings, buildings), rebuild only on chunk
  change, instance count bounded, no reallocation in the update path, indoor / altitude off.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`,
  `cargo build --release` (stripped + gzipped size).
- Metal `--bench-frames 120` on Medium Mixed highland, canyon, volcanic, Indoor RingComplex.
- AFTER captures at identical angles (`LOOKDEV_DIR=... cargo test --release lookdev_capture
  -- --ignored`).

## Measurements

### Baseline (`origin/main` / `8893929`, Apple M1 Pro)
- **Release binary**: `865,408` bytes (`845.1 KiB` stripped; `507,979` bytes / `496.1 KiB` gzipped; CI gate `860 KiB`, wave cap `960 KiB`).
- **Metal `1280x720` (`--bench-frames 120`, 2 runs each)**:
  - Medium Mixed `highland`: `p50=1.62–1.74 ms`, `p95=3.32–3.36 ms`, `p99=5.26–7.64 ms`, `avg_fps=489.2–518.4`
  - Medium Mixed `canyon`: `p50=1.63–1.64 ms`, `p95=3.28–3.49 ms`, `p99=4.60–7.13 ms`, `avg_fps=501.1–526.8`
  - Medium Mixed `volcanic`: `p50=1.66–1.85 ms`, `p95=3.44–3.62 ms`, `p99=6.93–8.56 ms`, `avg_fps=465.5–489.8`
  - Medium Indoor `ring`: `p50=1.90–1.92 ms`, `p95=3.72–3.87 ms`, `p99=4.61–4.93 ms`, `avg_fps=453.9–459.6`
- **BEFORE `1920x1080` captures**: `{highland,canyon,cryo,volcanic,dusk}_{eye,down,flight60}.png` + `indoor.png` saved in session brain folder `before/`.

### After (`feat/textures-and-dense-grass`, Apple M1 Pro)
- **Release binary**: `898,960` bytes (`877.9 KiB` stripped; `529,261` bytes / `516.9 KiB` gzipped; `0` `flt2dec`; `0` `objc_msgSend`; CI gate raised to `960 KiB` wave budget).
- **Metal `1280x720` (`--bench-frames 120`, 2 runs each)**:
  - Medium Mixed `highland`: `p50=2.72–2.85 ms`, `p95=4.53–4.62 ms`, `p99=6.84–7.48 ms`, `avg_fps=307.7–319.9`
  - Medium Mixed `canyon`: `p50=2.39–2.61 ms`, `p95=4.21–4.40 ms`, `p99=6.76–9.13 ms`, `avg_fps=344.8–362.7`
  - Medium Mixed `volcanic`: `p50=2.73–2.87 ms`, `p95=4.58–4.83 ms`, `p99=5.97–6.73 ms`, `avg_fps=321.5–325.7`
  - Medium Indoor `ring`: `p50=3.10–3.34 ms`, `p95=5.18–5.33 ms`, `p99=5.81–6.15 ms`, `avg_fps=283.6–296.5`
  - Dense eye-height `highland` meadow close-up (`1280x720`, `7,192` instances): `avg_ms=4.372 ms`, `avg_fps=228.8`, `avg_draw_calls=88.0`
- **Tests**: `243` passed, `0` failed (`+4` new tests for flora meshes, exclusions, chunk-crossing-only zero-alloc rebuild, indoor/altitude hide).
- **AFTER `1920x1080` captures**: `{highland,canyon,cryo,volcanic,dusk}_{eye,down,flight60}.png` + `indoor.png` saved in session brain folder `after/`.

