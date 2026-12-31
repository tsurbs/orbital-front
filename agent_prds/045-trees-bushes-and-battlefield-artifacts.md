# PRD 045: Trees, Bushes, and Battlefield Artifacts (World Dressing)

## Status
In Progress — branched from `origin/main` (`8893929`) in `.worktrees/world-dressing` (`feat/trees-bushes-and-battlefield-artifacts`).

## Baseline Measurements (`origin/main` / `8893929`, Apple M1 Pro)
- **Binary size**: `865,408` bytes (`845.1 KiB` stripped; `507,982` bytes / `496.1 KiB` gzipped; current CI gate `860 KiB`, wave cap `960 KiB`).
- **Metal `1280x720` (`--bench-frames 120`, `--seed 42 --map-size medium`)**:
  - `Highland` (Medium Mixed): `p50=1.650 ms`, `p95=3.451 ms`, `p99=4.326 ms`, `avg_fps=510.1`, `max_instances=1590`, `avg_draw_calls=52.9`
  - `Canyon` (Medium Mixed): `p50=1.708 ms`, `p95=3.215 ms`, `p99=4.717 ms`, `avg_fps=508.4`, `max_instances=1774`, `avg_draw_calls=54.0`
  - `Volcanic` (Medium Mixed): `p50=1.597 ms`, `p95=3.621 ms`, `p99=3.797 ms`, `avg_fps=511.7`, `max_instances=1759`, `avg_draw_calls=52.0`
  - `Indoor RingComplex` (Medium): `p50=1.916 ms`, `p95=3.762 ms`, `p99=4.141 ms`, `avg_fps=459.6`, `max_instances=1462`, `avg_draw_calls=37.7`
- **BEFORE `1920x1080` captures** saved in session brain folder `before/` across `highland`, `canyon` (default + clear), `cryo`, `volcanic` (default + clear), field views, and `indoor` (atrium + corridor).

## Visual Gaps Identified in BEFORE Captures
1. **Sparse, toy-like outdoor foliage (`src/world/foliage.rs`)**:
   - Hard cap `MAX_NATURAL_VISUALS = 336` limits maps to ~25–55 trees (`3–4` primitive instances each), leaving rolling highland hills, cryo valleys, canyon shelves, and volcanic slopes mostly bare.
   - Primitive cylinders + single stacked cones look repetitive; maps lack dense forests, natural clearings, tree lines/hedgerows, varied trunk lean/height, birches, oasis palms, dead snags, fallen logs, stumps, and any bush/shrub undergrowth layer.
2. **Sterile, unfought-over battlefields and compounds**:
   - Command Post perimeters, building corners, roads, and contested front lines lack military supply crates, container stacks, fuel barrels, ammo cases, sandbag walls, concrete jersey barriers, perimeter metal fences, antenna masts, comm dishes, illuminated lamp posts, cable runs, shell craters, and smoking/charred hover tank & starfighter wreckage.
3. **Sparse indoor rooms & cruiser interiors**:
   - `Indoor Base` chambers and `CapitalCruiser` decks lack tactical clutter (crates, barrels, glowing consoles, cable runs) tucked cleanly along walls outside walk lanes and doorways.

## Architecture & Implementation Plan

### 1. Sculpted Procedural Prop & Foliage Meshes (`src/procgen/props.rs`, `src/procgen/mod.rs`, `src/types.rs`)
Add compact, vertex-colored, CCW-validated procedural `MeshId` assets (zero edits to `src/render/metal.rs` or `src/render/shaders.rs` — `metal.rs` indexes dynamically via `MeshId::COUNT`, and props reuse existing PBR `detail_id`s: `11` bark, `12` foliage SSS, `13` rock/crater, `2`/`15` armored props/wrecks, `3` beacons/screens):
- **Foliage & natural cover**:
  - `PineCanopy`: multi-tier sculpted drooping conifer bough skirt (4 irregular stepped tiers with dark underside & sunlit branch tips).
  - `BroadleafCanopy`: clustered 6-lobe asymmetric organic leafy crown made of offset sculpted spheres/blobs.
  - `TreeTrunk`: flared-root tapered trunk with upper fork limbs (reused for pines, broadleaves, white-bark birches, ironwoods).
  - `PalmCanopy`: radiating arched desert oasis palm frond crown.
  - `DeadSnag`: gnarled crooked charred/weathered deadwood trunk with splintered branches.
  - `ShrubCluster`: multi-tuft organic bush/undergrowth mass (varied via scale/tilt/tint across 3–4 variants per biome).
  - `FallenLog`: mossy/weathered horizontal felled timber log with root burl & stub branch (waist-high solid cover).
  - `TreeStump`: buttress-rooted cut/broken tree stump (small solid cover).
- **Battlefield & indoor artifacts**:
  - `SupplyCrate`: beveled military cargo crate with recessed panels, tie-down ribs, and faction accent band.
  - `FuelBarrel`: ribbed industrial pressurized fuel drum with collar rings and hazard stripe.
  - `SandbagPile`: curved stacked military sandbag emplacement (waist-high cover).
  - `JerseyBarrier`: tapered reinforced concrete highway/checkpoint barrier with hazard stripe.
  - `MetalFence`: framed industrial security fence section with posts & wire rails.
  - `AntennaMast`: latticed tactical comms tower with cross-arms and emissive warning beacon tip.
  - `CommDish`: armored pedestal with tilted parabolic dish & feed horn.
  - `LampPost`: angled armored battlefield stanchion with emissive floodlight head (paired with `PointLight`).
  - `TankWreck`: charred, breached hover-tank hull with blown turret hatch & twisted armor plates.
  - `FighterWreck`: broken starfighter nose/wing wreckage with glowing cooling thruster vents.
  - `ShellCrater`: terrain-hugging flat darkened scorch crater mesh with low raised dirt/ash rim.
  - `TechConsole`: sloped sci-fi indoor terminal desk with glowing screen & status strip.

### 2. Dense Biome Forests, Bushes, Fallen Logs & LOD (`src/world/foliage.rs`)
- **3–5x more trees** (budget scaled by `MapSize`: e.g. Medium VerdantHigh `~160–220` trees, CryoTundra `~130–175`, RedCanyon/DuskSaltFlat/VolcanicAsh `~105–150`; Small `~0.75x`; Large `~1.25x`), placed via multi-scale Perlin/fBm forest fields + clearing mask + road/ridge tree-line hedgerows + slope/elevation/moisture rules.
- **Per-biome species & silhouette diversity**:
  - *VerdantHigh*: multi-tier conifers, multi-lobe broadleaf oaks, white-barked valley birches, occasional forest-edge dead snags.
  - *CryoTundra*: snow-laden alpine pines (with snow-cap LOD detail piece), frost-dusted conifers, sheltered pale birches, weathered snags.
  - *RedCanyon / DuskSaltFlat*: desert oasis palms near water/hollows, gnarled scrub ironwoods, stratified sandstone spires, dry dead snags.
  - *VolcanicAsh*: charred twisted dead snags, obsidian basalt spires with magma-vein cores, ash-dusted gnarled deadwood.
- **Bush/shrub undergrowth layer (2–4 variants per biome)**:
  - Placed around forest perimeters, rock formation bases, and building exterior corners (outside doorways/rings).
  - Stored in `World::foliage_bushes` (`BushEntry` with position, radius, height, `blocks_los`, visual slice): **soft for movement** (troopers & tanks pass right through), while **large bushes block line of sight** (`World::has_line_of_sight`), and trunks remain solid as today.
- **Fallen logs & stumps**:
  - Added as solid cover obstacles (`NaturalObstacleKind::FallenLog` / `NaturalObstacleKind::Stump` with OBB/cylinder colliders) in clearings and forest edges; block movement, stop bolts, bank grenades, and appear in `probe_ground_obstacle`.
- **Distance culling, cheap LOD & shadow policy (`src/sim/mod.rs`)**:
  - Store lightweight metadata (`NaturalVisualEntry` / obstacle cull bounds) so `build_snapshot_with_override` distance-culls with zero per-frame allocations:
    - Trees: full detail `< 220 m`, drop secondary detail piece (`lod_detail`) beyond `220 m`, cull beyond `620 m` (expanded to `800 m` for elevated overview/flight cameras `eye.y > 90 m`), cast shadows `< 280 m`.
    - Logs & stumps: cull beyond `260 m`, cast shadows `< 150 m`.
    - Bushes: cull large `> 210 m` / small `> 140 m`; `cast_shadow = true` only for large bushes `< 80 m`, skipped for small/distant bushes.
    - Orbital altitude (`eye.y > 1400 m`): cull all ground foliage & ground dressing.

### 3. Battlefield & Indoor Artifacts (`src/world/dressing.rs`)
- New `DressingWorld` stored on `World`:
  - `visuals: Vec<DressingVisual>` (mesh, model, color, material, cull center/radius, `cull_dist`, `shadow_dist`, `is_additive`, `lod_detail`)
  - `colliders: Vec<DressingCollider>` (`Obb`, `bound_center`, `bound_radius`, `blocks_los` — large solid crates, containers, barriers, sandbag walls, fences, antenna bases, wrecks)
  - `lights: Vec<PointLight>` (lamp post lights near compounds & frontline beacons, fed through existing priority `push_light` pool)
- **Outdoor clustering**:
  - Command Post perimeter clusters (`27..46 m` outside CP capture rings) with faction-tinted crates, container stacks, fuel barrels, ammo cases, sandbags, comm dishes, antenna masts, lamp posts, and cable runs.
  - Compound & building fringe clusters (outside doorway clearance buffers) with lamp posts, crates, barrels, fences, and cable conduits.
  - Assault corridor shoulders & contested frontline zones with concrete jersey barriers, sandbag positions, shell craters, scattered debris, burned-out hover tank hulls, and crashed starfighter wrecks with smoking/glowing scorch craters.
- **Indoor Base & Cruiser interiors**:
  - Indoor mode (`BuildingDensity::Indoor`): places crates, fuel barrels, glowing `TechConsole` terminals, and floor cable runs inside `arch.floorplan_rects` rooms along walls/corners strictly clear of doorways/blast doors, CPs, nav waypoints/corridors, hangar launch mouths, and initial spawns.
  - Cruiser interiors (`emit_cruiser_interior_instances`): adds tasteful supply crates, fuel drums, consoles, and floor cable runs in hangar & corridor side alcoves (clear of patrol paths and within GPU instance budget).
- **Clearance boundary**:
  - Centralize placement checks behind `World::is_placement_clear` / shared clearance helper respecting CP rings (`>= 26 m`), landing pads (`>= 32 m`) + takeoff corridors, assault corridors, tank lanes & home tank shoulders, building footprints + doorway buffers, static structures, nav waypoints, water/lava (`liquid_level`), and spawns — ready to adopt `compact-maps-eng`'s clearance API seamlessly upon rebase.
- **Physics, ballistics & AI integration**:
  - Wire `world.dressing.colliders` into `move_and_slide_infantry`, `move_and_slide_tank`, `move_and_slide_starfighter`, `resolve_spawn_clear_of_obstacles`, `overlaps_any_structure`, `World::raycast_solid_hit`, `World::has_line_of_sight`, `raycast_camera_fraction`, and `probe_ground_obstacle`.

### 4. Guardrails & Verification Plan
- Zero external assets, zero new crates, `0` raw `objc_msgSend`, `0` `flt2dec`, zero per-frame heap allocations.
- Binary size kept lean (bump `.github/workflows/ci.yml` cap within the `<= 960 KiB` wave allowance if needed).
- M1 Pro Metal `--bench-frames 120` stays healthy (`~200+ FPS` at `1280x720` on Medium Mixed highland, canyon, volcanic, and Indoor RingComplex).
- Comprehensive tests: per-biome & per-size tree/bush/artifact counts, strict clearance invariants (CPs, pads, corridors, doorways, spawns, water/lava), solid artifact physics & bolt blocking, soft bush movement + large bush LOS blocking, 25 s AI navigation reaching all CPs with zero prolonged pinning, and seed determinism.
- Side-by-side `1920x1080` BEFORE vs AFTER visual inspection at high resolution across highland, canyon, cryo, volcanic, and indoor scenes.
