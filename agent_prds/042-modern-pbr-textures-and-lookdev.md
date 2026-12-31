# PRD 042: Modern Realistic Procedural PBR Textures, Atmosphere & Cinematic Lookdev

## Status
In Progress — branched from `origin/main` (`30c2cdc`) in `.worktrees/modern-pbr-lookdev` (`feat/modern-pbr-textures-and-lookdev`).

## Baseline Measurements (`origin/main` / `30c2cdc`, Apple M1 Pro)
- **Binary size**: `848896` bytes (`829.0 KiB` stripped; `501930` bytes / `490.2 KiB` gzipped; CI budget `880640` bytes / `860 KiB`).
- **Metal `1280x720` (`--bench-frames 120`)**:
  - `Highland Archipelago` (Large Mixed): `p50=18.156 ms`, `p95=33.459 ms`, `p99=51.565 ms`, `avg_fps=50.9`
  - `Indoor RingComplex` (Medium): `p50=9.235 ms`, `p95=15.466 ms`, `p99=17.740 ms`, `avg_fps=103.1`
  - `Volcanic Caldera` (Medium Mixed): `p50=17.481 ms`, `p95=25.648 ms`, `p99=27.687 ms`, `avg_fps=58.7`
- **BEFORE `1920x1080` captures** saved in session brain folder (`before/{highland,canyon,volcanic,cryo,indoor}/`).

## Visual Flaws Identified in BEFORE `1920x1080` Captures
1. **Hardcoded desert sand ripples across all 5 biomes (`did == 1`)**:
   - *Verdant Highlands* (`highland/01_title_overview.png`): Hills exhibit diagonal corduroy sand-dune stripes instead of organic meadow grass breakup, moss/soil hollows, and exposed striated limestone rock on steep slopes.
   - *Cryo Tundra* (`cryo/01_title_overview.png`): Snow carries the same sand ripple pattern instead of wind-sculpted sastrugi drifts, cool subsurface shadow fill, sunlit micro-ice specular sparkle, and blue-grey alpine slate cliffs.
   - *Volcanic Ash* (`volcanic/01_title_overview.png`): Cliffs show synthetic uniform horizontal orange neon sine stripes rather than jagged obsidian basalt strata, rough matte ash grain, and fractured Voronoi molten ember seams.
   - *Concrete Plazas* (`02_ground_infantry_combat.png`): Flat, plastic bathroom-tile grid lacking aggregate grit, per-slab weathering, bevel joint AO, boot/tire scuffs, and edge grime.
2. **Flat liquid planes (`Water`, `IceWater`, `Lava` all sharing `did == 0`)**:
   - *Highland Water* reads as a solid matte-blue polygon with zero capillary waves, sky Fresnel reflections, sun glint sparkle, or shoreline foam/depth absorption.
   - *Cryo IceWater* reads as a flat pastel cyan slab with zero glacial fracture seams or specular ice sheen.
   - *Volcanic Lava* blows out into a uniform bright yellow-orange sheet (`emissive = 1.45`) with zero dark drifting basalt crust plates or incandescent magma veins.
3. **Uniform plastic grid on indoor bases & structures (`did == 2`)**:
   - *Indoor Atrium & Blast Door* (`indoor/01..03`): Walls, ceilings, and floors all share the identical `fract(lp * 0.36)` square grid with soft dark lines, flat diffuse color, zero metallic deck grating, zero brushed directional grain, zero recessed architectural bay trim, and weak local light reflections across floors.
   - *Starfighters, Cruisers, Armor & Troopers* (`highland/03`, `highland/05`, `02_ground_infantry_combat`): Lack beveled aerospace panel micro-detail, corner rivets, subtle edge-wear chipping, soot streaks, and crisp glossy clearcoat specular lobe contrasting with matte gunmetal joints.
4. **Shared generic `did == 0` on organic foliage, bark, and rocks**:
   - Pine trees, trunks, desert scrub, basalt outcrops, and asteroids all render with low-frequency `noise3 * 0.05`, producing toy-like smooth cones, cylinders, and plastic boulders.
5. **PlanetSphere & Orbital Clarity (`highland/05_orbital_space_battle.png`)**:
   - Smooth cartoon green blobs with hard-edged round cloud patches; needs multi-scale continent bump relief, turquoise coastal shelves, offset cloud shadows, sharper wispy cloud texture, and crisp Rayleigh limb scatter.
6. **Shadow Blockiness, Bloom Blowout & Grading**:
   - `sample_shadow_pcf` rotates 9 taps via `floor(wp.xz * 2.0)`, creating blocky `0.5m` rotation squares.
   - `fs_bloom_extract` starts blooming at `luma = 0.60`, causing sunlit white trooper armor, concrete, clouds, and lava to haze/clip pink-white instead of staying crisp and textured.
   - Distant mountains lack convincing Rayleigh aerial perspective separating foreground combat from layered atmospheric depth.

## Technical Upgrade Plan (Zero New Deps, Zero External Assets, Compact Binary)

### 1. Startup-Baked Seamless Tileable Mipmapped Procedural `MTLTexture`s (`src/render/metal.rs`)
Generate two `256x256` seamless tileable `RGBA8Unorm` textures with complete CPU box-filtered mip chains (`256..1`, re-normalizing tangent normals at each mip level) in `< 10 ms` at startup with zero `Cargo.toml` changes:
- **`noise_tex` (`texture(1)` in `fs_opaque`, `fs_sky`, `fs_transparent`)**:
  - `R`: seamless 4-octave periodic fBm noise
  - `G`: seamless periodic Voronoi cellular `F1` distance
  - `B`: seamless periodic high-frequency grit / aggregate noise
  - `A`: seamless periodic Voronoi edge crack distance (`F2 - F1`)
- **`detail_tex` (`texture(2)` in `fs_opaque`, `fs_transparent`)**:
  - `RG`: seamless tangent-space micro-normal `(nx, ny)` from `R+B` height gradients
  - `B`: seamless local curvature cavity AO
  - `A`: seamless directional brushed-metal / bark-furrow / strata grain

Replacing repeated per-pixel `fbm2` / `fbm3` / `noise3` ALU loops with cached trilinear mipmapped texture fetches **eliminates distant shimmering aliasing AND cuts fragment ALU cost dramatically** on Apple M1 Pro!

### 2. Distinct Tactile `detail_id` Material Classes (`src/render/shaders.rs`, `src/sim/mod.rs`, `src/world/`)
Preserve existing `did` contracts (`0`, `1`, `2`, `3`, `4`, `5`, `6`, `7`) and assign dedicated IDs for liquids, foliage, rocks, industrial floors, and trooper armor:
- `did == 1`: **Biome-Authentic Triplanar Terrain + Weathered Concrete Plazas** (detected cleanly via existing `u.b_hor.w` bands — zero `FrameUniforms` layout change!):
  - *Verdant Highlands*: layered meadow grass/clover/moss breakup, damp dark soil hollows, striated limestone/granite cliffs (`slope > 0.24`) with triplanar cliff normals.
  - *Cryo Tundra*: wind-sculpted sastrugi snow drifts, sparkling sunlit micro-ice specular glints, exposed blue-grey alpine slate rock on steep slopes.
  - *Red Canyon & Dusk Salt Flats*: stratified sedimentary canyon bands, wind-rippled dunes, polygonal Voronoi salt-crust cracking (`noise_tex.a`), talus scree darkening at cliff bases.
  - *Volcanic Ash*: rough dark basalt/ash grain, jagged stratified ridges, fractured Voronoi ember veins tucked strictly inside deep cracks (no synthetic neon sine stripes!).
  - *Concrete Plazas (`is_conc`)*: weathered poured concrete slabs with per-slab tint/grime variation, beveled expansion joints, aggregate micro-grit bump, boot/scuff marks, and damp corner crevice AO.
  - *Shoreline Wetness*: damp darkening and sharper specular roughness on terrain near liquid level (paired with `terrain.rs` vertex shoreline alpha/wetness).
- `did == 2`: **Architectural Composite Cladding Panels** (buildings, bunkers, towers, blast doors, landing pads, hover tanks, starfighters): beveled panel seams, corner rivets, directional brushed grain, subtle edge wear & rain/soot streaking, ground-contact AO darkening near floor height (`local_pos.y`).
- `did == 4`: **Capital Cruiser Hull**: multi-scale armored plating, recessed trenches, directional hull wear, crisp micro-rivet trim, illuminated viewport decks.
- `did == 6`: **PlanetSphere**: hardware-mipmapped multi-scale continent relief normal bump, richer coastal shelves, wispy cloud layers with subtle surface drop-shadowing, sharper Rayleigh limb scattering, glowing magma seas on Volcanic worlds.
- `did == 8`: **Water**: animated dual-octave scrolling capillary wave normals, deep-to-shallow emerald/cobalt absorption, crisp Fresnel sky & sparkling sun-glint reflection, animated shoreline crest ripples.
- `did == 9`: **IceWater**: glacial subsurface cyan depth, cellular Voronoi ice fracture cracks (`noise_tex.a`), frosty matte patches contrasting mirror-slick specular ice.
- `did == 10`: **Lava**: drifting dark basalt Voronoi crust plates (`noise_tex.g`, `noise_tex.a`) floating over pulsing incandescent orange-yellow-white magma fissures, normal-mapped crust relief.
- `did == 11`: **Tree Bark / Deadwood**: deeply furrowed vertical wood-grain normal & cavity AO (`detail_tex.a`).
- `did == 12`: **Foliage / Pine Needles / Leaves**: layered leaf-cluster micro-normal breakup, subtle tip/hue variation, warm sunlit translucent subsurface wrap rim.
- `did == 13`: **Rocks & Asteroids**: angular fractured granite/sandstone/obsidian multi-scale normals, cavity crevice AO, subtle mineral specular flecks.
- `did == 14`: **Industrial Grated / Brushed Deck Floor** (indoor bases & cruiser hangar/corridor floors): modular steel floorplates with slotted grate/diamond tread relief, specular micro-roughness breakup reflecting blaster bolts, doorway status lights & ceiling diffusers, traffic scuff wear & recessed channel AO.
- `did == 15`: **Armored Trooper / Hard-Surface Plate**: brushed composite micro-grain, matte seam recesses, subtle edge-wear chipping, crisp glossy clearcoat specular lobe on helmets/visors/fresh plates.

### 3. Shadows, IBL, Clearcoat, Sky & Filmic Grading
- **16-Tap Rotated Vogel-Disk Soft PCF Shadows** rotated via smooth interleaved gradient noise (eliminates blocky `0.5m` grid rotation artifacts) with slope-scaled bias.
- **Multi-Stop Sky-Hemisphere Analytic IBL + Dielectric Clearcoat Lobe**: richer zenith/horizon/warm-sun/ground bounce plus sharp secondary clearcoat GGX specular on wet rock, canopies, visors, fresh armor, and metallic floors.
- **Sky Wisps & Aerial Perspective**: mipmapped cirrus wisps & richer Mie sun halo in `fs_sky`, cleaner Rayleigh valley haze pulling distant mountain ranges into convincing cinematic scale without washing out foreground combat.
- **Balanced Bloom & ACES Filmic Color Grading**: raise bloom threshold (`0.96` soft knee) so sunlit snow, white armor, concrete, and clouds remain razor crisp while bolts, explosions, thrusters, beacons, and lava veins keep rich glow; subtle warm-highlight / cool-shadow split toning, clean contrast, micro vignette, and anti-banding dither.

### 4. Guardrails & Acceptance Criteria
- Zero external assets, zero new crates (`Cargo.toml` unchanged).
- `0` `objc_msgSend`, `0` `flt2dec`, pure uppercase ASCII HUD unchanged, zero per-frame allocations.
- Keep `src/render/shaders.rs` compact (`<= 860 KiB` stripped binary if achievable; bump minimally to `900 KiB` only if strictly required).
- `239/239` tests pass, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`.
- Preserve high-contrast gameplay readability across all factions, IFF chevrons, bolts, blast-door lights, and HUD bars.
- Match or improve Metal FPS across Highland Archipelago, Indoor RingComplex, and Volcanic Caldera!
- Visual side-by-side inspection of `before/` vs `after/` `1920x1080` captures at high resolution across all biomes & interiors.
